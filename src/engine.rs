//! Moteur de transcription : Whisper (whisper.cpp via whisper-rs), carte graphique (CUDA, Vulkan ou Metal) si possible,
//! sinon modèle plus petit sur CPU (repli automatique, signalé à l'appelant).
//!
//! Deux niveaux :
//! - `Engine` / `DecodeOptions` / `LoadRequest` : API bas niveau du socle (CLI `transcribe`, `bench`) ;
//! - `EngineHandle` (thread « sv-engine » de l'appli) et `OfflineEngine` (banc, tests), qui suivent
//!   `docs/ARCHITECTURE.md` §2.3-2.4 et §4.3 : modèle et état chargés une fois, bascule GPU → CPU,
//!   nettoyage et remplacements du vocabulaire.

#![allow(dead_code)]

use crate::types::{
    AppEvent, AudioOrigin, BackendKind, BackendState, EngineEvent, EngineSettings, EventSink,
    SAMPLE_RATE, SpeechSegment, Transcript, VocabSnapshot,
};
use crate::vocab;
use anyhow::{Context, Result, anyhow, bail};
use crate::apercu::{Apercu, Demande, Provisoire};
use crossbeam_channel::{Receiver, Sender};
use std::collections::VecDeque;
use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

/// Modèle GPU par défaut.
pub const GPU_MODEL: &str = "ggml-large-v3-turbo.bin";
/// Modèle CPU de secours par défaut.
pub const CPU_MODEL: &str = "ggml-small-q5_1.bin";
/// VRAM libre exigée en plus de la taille du modèle (tampons de calcul, cache KV).
const VRAM_MARGIN_BYTES: u64 = 700 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;
/// Budget de jetons du prompt : whisper.cpp ne garde que n_text_ctx/2 = 224 jetons et coupe
/// le DÉBUT (les termes prioritaires) au-delà ; on coupe donc nous-mêmes par la fin, avec marge.
pub const PROMPT_MAX_TOKENS: usize = 200;
/// Rejet d'un segment : probabilité « pas de parole » au-dessus du seuil ET moins de 3 mots.
/// Relevé de 0,6 à 0,8 : la probabilité de large-v3-turbo est peu fiable et un « Oui. » ou un
/// « D'accord. » dicté ne doit pas disparaître (à vérifier sur le banc de Florent).
const NO_SPEECH_REJECT: f32 = 0.8;
/// Segment « suspect » (hallucinations faibles, courte recopie du prompt rejetées) : probabilité
/// « pas de parole » au-dessus de ce seuil, ou audio plus court que `SUSPECT_MAX_AUDIO_MS`.
const NO_SPEECH_SUSPECT: f32 = 0.3;
const SUSPECT_MAX_AUDIO_MS: u32 = 900;
const NO_SPEECH_MAX_WORDS: usize = 3;
/// Nombre d'inférences GPU prises en compte pour détecter un GPU trop occupé.
const SLOW_WINDOW: usize = 5;
/// Tentative automatique de retour au GPU après ce délai d'inactivité en mode CPU.
const AUTO_RETRY_IDLE: Duration = Duration::from_secs(600);
/// Préfixe du marqueur posé autour de chaque inférence GPU (détection d'un abort de ggml) ;
/// le fichier est suffixé par le PID du processus (`gpu-en-cours-1234`) et contient ce PID.
const GPU_MARKER: &str = "gpu-en-cours";
/// DLL cuBLAS chargée en différé (/DELAYLOAD, voir build.rs) : vérifiée avant toute utilisation du GPU.
const CUBLAS_DLL: &str = "cublas64_13.dll";

/// Dossier des modèles : `Sooavoice/models` dans le dossier local de l'utilisateur (`sys::dossiers::local`).
pub fn models_dir() -> PathBuf {
    let base = crate::sys::dossiers::local_ou_courant();
    base.join("Sooavoice").join("models")
}

/// Comment obtenir les modèles, à la suite d'un message.
pub const OBTENIR_LES_MODELES: &str = if cfg!(windows) {
    "lancer scripts\\fetch-models.ps1"
} else if cfg!(target_os = "macos") {
    // Le programme n'est pas dans le PATH.
    "dans le Terminal, « /Applications/Sooavoice.app/Contents/MacOS/sooavoice modeles »"
} else {
    "commande « sooavoice modeles »"
};

/// Interface de calcul de la carte graphique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Api {
    Cuda,
    Vulkan,
    Metal,
}

/// Celle de ce programme. None : compilé pour le processeur seul.
const API: Option<Api> = if cfg!(feature = "vulkan") {
    Some(Api::Vulkan)
} else if cfg!(feature = "cuda") {
    Some(Api::Cuda)
} else if cfg!(feature = "metal") {
    Some(Api::Metal)
} else {
    None
};

/// Backend effectivement utilisé (API du socle, CLI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Gpu,
    /// CPU demandé explicitement
    Cpu,
    /// CPU de secours (GPU absent, VRAM insuffisante ou échec d'init)
    CpuFallback,
}

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Backend::Gpu => match API {
                Some(Api::Vulkan) => "GPU (Vulkan)",
                Some(Api::Metal) => "GPU (Metal)",
                _ => "GPU (CUDA)",
            },
            Backend::Cpu => "CPU",
            Backend::CpuFallback => "CPU de secours",
        }
    }
}

/// Un périphérique de calcul vu par ggml.
#[derive(Debug, Clone)]
pub struct Device {
    pub name: String,
    pub description: String,
    /// Carte graphique, dédiée ou intégrée au processeur.
    pub is_gpu: bool,
    /// Circuit graphique intégré (type IGPU de ggml) : il travaille dans la RAM du PC.
    pub integrated: bool,
    pub free_bytes: u64,
    pub total_bytes: u64,
}

/// Liste les périphériques ggml (backends compilés statiquement : CPU, CUDA, Vulkan, Metal...).
pub fn list_devices() -> Vec<Device> {
    use whisper_rs::whisper_rs_sys as sys;
    let mut out = Vec::new();
    // SAFETY : API C de ggml, pointeurs renvoyés valides pendant toute la vie du processus.
    unsafe {
        let n = sys::ggml_backend_dev_count();
        for i in 0..n {
            let dev = sys::ggml_backend_dev_get(i);
            if dev.is_null() {
                continue;
            }
            let cstr = |p: *const std::os::raw::c_char| {
                if p.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(p).to_string_lossy().into_owned()
                }
            };
            let (mut free, mut total) = (0usize, 0usize);
            sys::ggml_backend_dev_memory(dev, &mut free, &mut total);
            out.push(Device {
                name: cstr(sys::ggml_backend_dev_name(dev)),
                description: cstr(sys::ggml_backend_dev_description(dev)),
                // whisper.cpp compte les deux types pour `gpu_device` : même filtre ici.
                is_gpu: matches!(
                    sys::ggml_backend_dev_type(dev),
                    sys::ggml_backend_dev_type_GGML_BACKEND_DEVICE_TYPE_GPU | sys::ggml_backend_dev_type_GGML_BACKEND_DEVICE_TYPE_IGPU
                ),
                integrated: sys::ggml_backend_dev_type(dev) == sys::ggml_backend_dev_type_GGML_BACKEND_DEVICE_TYPE_IGPU,
                free_bytes: free as u64,
                total_bytes: total as u64,
            });
        }
    }
    out
}

/// Résultat de la sonde GPU.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuProbe {
    /// Rang parmi les GPU de ggml (`gpu_device` de whisper.cpp).
    pub index: i32,
    /// Circuit intégré : pas de mémoire à lui, il travaille dans la RAM.
    pub integrated: bool,
    pub name: String,
    pub free_mb: u64,
    pub total_mb: u64,
}

/// Circuit graphique intégré au processeur, d'après son nom (ggml ne donne pas son type) :
/// « Intel(R) Graphics », « Intel(R) UHD Graphics 770 », « AMD Radeon(TM) Graphics »…
fn integrated_gpu(name: &str) -> bool {
    let mut n = name.to_ascii_lowercase();
    // Pilote libre de Linux : « AMD Radeon VII (RADV VEGA20) ». Le nom de la puce ne dit rien ici.
    if let Some(i) = n.find(" (radv ") {
        n.truncate(i);
    }
    let dedicated = n.contains("arc") || n.contains(" rx ") || n.contains("rtx") || n.contains("gtx");
    // « AMD Radeon(TM) 880M Graphics », « AMD Radeon(TM) Graphics », « Radeon Vega 8 »…
    !dedicated && (n.contains("intel") || (n.contains("radeon") && n.ends_with("graphics")) || n.contains("vega"))
}

/// Carte à employer. None : pas de carte utilisable, pas de pilote, ou programme compilé sans carte.
/// Écart à l'architecture : la sonde passe par ggml (cudaMemGetInfo) et non par NVML, ce qui
/// évite une dépendance (nvml-wrapper) ; la VRAM libre lue est la même.
pub fn probe_gpu() -> Option<GpuProbe> {
    let api = API?;
    choisir_carte(api, list_devices(), std::env::var("SOOAVOICE_CARTE").ok().as_deref())
}

/// `voulue` (variable `SOOAVOICE_CARTE`) : bout du nom de la carte, quand il y en a plusieurs (« Intel »,
/// « RX 7600 »…).
fn choisir_carte(api: Api, peripheriques: Vec<Device>, voulue: Option<&str>) -> Option<GpuProbe> {
    // Metal ne donne pas ce type : les Mac Apple Silicon partagent toute leur mémoire.
    let partagee = |d: &Device| d.integrated || api == Api::Metal || integrated_gpu(&d.description);
    let mut gpus = peripheriques.into_iter().filter(|d| d.is_gpu).enumerate().collect::<Vec<_>>();
    // Vulkan liste aussi le circuit graphique du processeur : une carte dédiée passe devant
    // (tri stable, l'ordre de ggml est gardé sinon). CUDA : la première carte.
    if api == Api::Vulkan {
        gpus.sort_by_key(|(_, d)| partagee(d));
    }
    if let Some(v) = voulue.map(|v| v.trim().to_lowercase()).filter(|v| !v.is_empty()) {
        gpus.sort_by_key(|(_, d)| !d.description.to_lowercase().contains(&v));
    }
    gpus.into_iter().next().map(|(i, d)| GpuProbe {
        index: i as i32,
        integrated: partagee(&d),
        name: d.description,
        free_mb: d.free_bytes / MIB,
        total_mb: d.total_bytes / MIB,
    })
}

/// Mémoire libre (Mio) de la carte de ce nom, mesurée maintenant par ggml. None : illisible.
pub fn memoire_libre(nom: &str) -> Option<u64> {
    list_devices().into_iter().find(|d| d.is_gpu && d.description == nom).map(|d| d.free_bytes / MIB).filter(|l| *l > 0)
}

// ------------------------------------------------------------------ réglages de décodage

/// Réglages de décodage.
#[derive(Debug, Clone)]
pub struct DecodeOptions {
    /// 0 ou 1 = glouton ; >1 = recherche en faisceau
    pub beam_size: i32,
    pub threads: i32,
    pub prompt: Option<String>,
    /// Fenêtre de l'encodeur en trames de 20 ms : 0 = fenêtre complète (30 s, 1500 trames),
    /// -1 = automatique (durée de l'audio + marge), n > 0 = valeur fixe.
    /// Réduire la fenêtre accélère fortement l'encodeur pour les phrases courtes.
    pub audio_ctx: i32,
}

impl Default for DecodeOptions {
    fn default() -> Self {
        let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        Self {
            beam_size: 0,
            threads: cpus.min(8) as i32,
            prompt: None,
            audio_ctx: 0,
        }
    }
}

/// `cpu_threads` de la config : 0 = automatique (cœurs logiques - 1, au plus 8 : le socle a mesuré
/// small-q5_1 avec 8 threads ; la machine reste réactive).
pub fn default_cpu_threads(setting: u32) -> u32 {
    if setting > 0 {
        return setting;
    }
    let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) as u32;
    n.saturating_sub(1).clamp(1, 8)
}

/// Fenêtre d'encodeur effective pour un tampon de `n_samples` échantillons.
pub fn effective_audio_ctx(mode: i32, n_samples: usize) -> i32 {
    match mode {
        0 => 0,
        n if n > 0 => n.min(1500),
        // automatique : 50 trames/s + 2 s de marge, au moins 512 trames (~10 s : en dessous,
        // le WER du modèle small se dégrade et des boucles apparaissent), multiple de 64 supérieur
        _ => {
            let frames = (n_samples as i32 * 50 / SAMPLE_RATE as i32 + 100).max(512);
            ((frames + 63) / 64 * 64).min(1500)
        }
    }
}

/// Whisper hallucine plus facilement sous 1 s : on complète par du silence jusqu'à 1,1 s.
pub fn pad_min(samples: &[f32]) -> std::borrow::Cow<'_, [f32]> {
    let min_len = (SAMPLE_RATE as usize * 11) / 10;
    if samples.len() < min_len {
        let mut v = samples.to_vec();
        v.resize(min_len, 0.0);
        std::borrow::Cow::Owned(v)
    } else {
        std::borrow::Cow::Borrowed(samples)
    }
}

fn full_params<'a>(opts: &'a DecodeOptions, language: &'a str, n_samples: usize) -> FullParams<'a, 'a> {
    let strategy = if opts.beam_size > 1 {
        SamplingStrategy::BeamSearch { beam_size: opts.beam_size, patience: -1.0 }
    } else {
        SamplingStrategy::Greedy { best_of: 1 }
    };
    let mut fp = FullParams::new(strategy);
    fp.set_language(Some(language));
    fp.set_translate(false);
    fp.set_no_timestamps(true);
    fp.set_single_segment(true);
    fp.set_no_context(true);
    fp.set_n_threads(opts.threads);
    fp.set_print_progress(false);
    fp.set_print_realtime(false);
    fp.set_print_special(false);
    fp.set_print_timestamps(false);
    fp.set_suppress_blank(true);
    fp.set_suppress_nst(true);
    fp.set_temperature(0.0);
    if let Some(p) = opts.prompt.as_deref().filter(|p| !p.trim().is_empty()) {
        fp.set_initial_prompt(p);
    }
    fp.set_audio_ctx(effective_audio_ctx(opts.audio_ctx, n_samples));
    fp
}

/// Sortie brute d'une inférence.
#[derive(Debug, Clone)]
struct RawOutput {
    text: String,
    /// Maximum sur les segments (un seul segment en pratique : `single_segment`).
    no_speech: f32,
}

/// Interrompt l'inférence dès qu'elle répond vrai (consultée après l'encodeur et à chaque jeton).
type Interruption<'a> = &'a dyn Fn() -> bool;

/// Rappel C de whisper.cpp. (`FullParams::set_abort_callback_safe` de whisper-rs 0.16 relit son
/// pointeur sous un autre type que celui enregistré : inutilisable.)
unsafe extern "C" fn interrompre(data: *mut std::ffi::c_void) -> bool {
    // SAFETY : `run_full` passe l'adresse d'une `Interruption` vivante pendant tout l'appel.
    let stop = unsafe { &*(data as *const Interruption<'_>) };
    stop()
}

fn run_full(
    state: &mut WhisperState,
    samples: &[f32],
    opts: &DecodeOptions,
    language: &str,
    stop: Option<Interruption<'_>>,
) -> Result<RawOutput> {
    let input = pad_min(samples);
    let mut fp = full_params(opts, language, input.len());
    if let Some(s) = &stop {
        // Aperçu : un seul essai. Les suivants (température plus haute) tirent au sort dans le
        // générateur de l'état, que partage le faisceau de la phrase finale.
        fp.set_temperature_inc(0.0);
        // SAFETY : `stop` vit jusqu'à la fin de cette fonction, donc après `state.full`.
        unsafe {
            fp.set_abort_callback(Some(interrompre));
            fp.set_abort_callback_user_data(s as *const Interruption<'_> as *mut std::ffi::c_void);
        }
    }
    state.full(fp, &input).map_err(|e| anyhow!("whisper_full : {e:?}"))?;
    let mut text = String::new();
    let mut no_speech = 0.0f32;
    for seg in state.as_iter() {
        text.push_str(&seg.to_str_lossy().map_err(|e| anyhow!("{e:?}"))?);
        no_speech = no_speech.max(seg.no_speech_probability());
    }
    Ok(RawOutput { text: text.trim().to_string(), no_speech })
}

/// Coupe le prompt (« a, b, c. ») par la fin, terme par terme, jusqu'à `max_tokens` jetons.
pub fn fit_prompt_tokens(ctx: &WhisperContext, prompt: &str, max_tokens: usize) -> String {
    let count = |s: &str| ctx.tokenize(s, 2048).map(|t| t.len()).unwrap_or(usize::MAX);
    if prompt.trim().is_empty() || count(prompt) <= max_tokens {
        return prompt.to_string();
    }
    let body = prompt.trim_end().trim_end_matches('.');
    let mut terms: Vec<&str> = body.split(", ").collect();
    while terms.len() > 1 {
        terms.pop();
        let candidate = format!("{}.", terms.join(", "));
        if count(&candidate) <= max_tokens {
            return candidate;
        }
    }
    String::new()
}

/// Rejet d'un segment probablement sans parole (souffle, bruit) : `no_speech` élevé et texte court.
pub fn should_reject(no_speech: f32, text: &str) -> bool {
    no_speech > NO_SPEECH_REJECT && text.split_whitespace().count() < NO_SPEECH_MAX_WORDS
}

// ------------------------------------------------------------------ API du socle (CLI)

/// Demande de chargement.
#[derive(Debug, Clone, Default)]
pub struct LoadRequest {
    /// Forcer le CPU
    pub force_cpu: bool,
    /// Modèle GPU (sinon GPU_MODEL dans models_dir)
    pub gpu_model: Option<PathBuf>,
    /// Modèle CPU (sinon CPU_MODEL dans models_dir)
    pub cpu_model: Option<PathBuf>,
    /// None = choix par backend (activé sur GPU : latence divisée par 2 ; désactivé sur CPU)
    pub flash_attn: Option<bool>,
}

pub struct Engine {
    ctx: WhisperContext,
    pub backend: Backend,
    pub model_path: PathBuf,
    pub load_time: Duration,
    pub flash_attn: bool,
    /// Raison du repli CPU, s'il y a lieu
    pub fallback_reason: Option<String>,
}

impl Engine {
    /// Charge le modèle adapté : GPU + gros modèle si un GPU CUDA a assez de VRAM libre,
    /// sinon petit modèle sur CPU.
    pub fn load(req: &LoadRequest) -> Result<Self> {
        let gpu_model = req.gpu_model.clone().unwrap_or_else(|| models_dir().join(GPU_MODEL));
        let cpu_model = req.cpu_model.clone().unwrap_or_else(|| models_dir().join(CPU_MODEL));

        let fa_cpu = req.flash_attn.unwrap_or(false);
        let fa_gpu = req.flash_attn.unwrap_or(true);
        if req.force_cpu {
            return Self::load_with(&cpu_model, false, fa_cpu, Backend::Cpu, None);
        }

        let reason = match gpu_check(&gpu_model, 0) {
            Ok(_) => match Self::load_with(&gpu_model, true, fa_gpu, Backend::Gpu, None) {
                Ok(e) => return Ok(e),
                Err(e) => format!("échec du chargement GPU : {e:#}"),
            },
            Err(why) => why,
        };
        Self::load_with(&cpu_model, false, fa_cpu, Backend::CpuFallback, Some(reason))
    }

    fn load_with(
        model: &Path,
        use_gpu: bool,
        flash_attn: bool,
        backend: Backend,
        fallback_reason: Option<String>,
    ) -> Result<Self> {
        let t0 = Instant::now();
        let ctx = load_context(model, use_gpu, flash_attn)?;
        Ok(Self {
            ctx,
            backend,
            model_path: model.to_path_buf(),
            load_time: t0.elapsed(),
            flash_attn,
            fallback_reason,
        })
    }

    /// Fenêtre d'encodeur recommandée pour ce backend : complète sur GPU (large-v3-turbo
    /// part en boucle si on la réduit), automatique sur CPU (latence ÷3).
    pub fn default_audio_ctx(&self) -> i32 {
        match self.backend {
            Backend::Gpu => 0,
            Backend::Cpu | Backend::CpuFallback => -1,
        }
    }

    /// Prompt borné au budget de jetons de Whisper (voir `PROMPT_MAX_TOKENS`).
    pub fn fit_prompt(&self, prompt: &str) -> String {
        fit_prompt_tokens(&self.ctx, prompt, PROMPT_MAX_TOKENS)
    }

    /// Transcrit un segment audio (f32 mono 16 kHz) en français, sans horodatage.
    pub fn transcribe(&self, samples: &[f32], opts: &DecodeOptions) -> Result<String> {
        Ok(self.transcribe_raw(samples, opts)?.0)
    }

    /// Comme `transcribe`, avec la probabilité « pas de parole » de Whisper.
    pub fn transcribe_raw(&self, samples: &[f32], opts: &DecodeOptions) -> Result<(String, f32)> {
        self.transcribe_raw_lang(samples, opts, "fr")
    }

    /// Comme `transcribe_raw`, dans une autre langue (banc : Whisper forcé en malgache, « mg »).
    pub fn transcribe_raw_lang(
        &self,
        samples: &[f32],
        opts: &DecodeOptions,
        language: &str,
    ) -> Result<(String, f32)> {
        // Un état par appel : simple, le coût de création est inclus dans les mesures du socle.
        let mut state = self.ctx.create_state().map_err(|e| anyhow!("create_state : {e:?}"))?;
        let out = run_full(&mut state, samples, opts, language, None)?;
        Ok((out.text, out.no_speech))
    }
}

fn load_context(model: &Path, use_gpu: bool, flash_attn: bool) -> Result<WhisperContext> {
    if !model.exists() {
        bail!("modèle introuvable : {} ({OBTENIR_LES_MODELES})", model.display());
    }
    let mut params = WhisperContextParameters::default();
    let device = if use_gpu { probe_gpu().map_or(0, |g| g.index) } else { 0 };
    params.use_gpu(use_gpu).flash_attn(flash_attn).gpu_device(device);
    // whisper.cpp ouvre le fichier avec la page de code ANSI : nom court 8.3 si accents.
    let path = crate::win::ansi_safe_path(model)?;
    WhisperContext::new_with_params(&path, params).map_err(|e| anyhow!("échec du chargement du modèle ({e:?})"))
}

/// Vrai si la DLL cuBLAS est chargeable (elle est liée en différé : si elle manque, le GPU ne doit
/// jamais être utilisé, sinon le premier appel cuBLAS ferait planter le processus).
pub fn cublas_available() -> bool {
    if !cfg!(feature = "cuda") {
        return false;
    }
    static OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OK.get_or_init(|| {
        // La DLL reste chargée (c'est celle qu'utilisera ggml).
        crate::sys::processus::bibliotheque_chargeable(CUBLAS_DLL)
    })
}

/// VRAM nécessaire (Mo) : le maximum entre le réglage et taille du modèle + marge.
pub fn vram_needed_mb(model_bytes: u64, min_free_vram_mb: u32) -> u64 {
    ((model_bytes + VRAM_MARGIN_BYTES) / MIB).max(min_free_vram_mb as u64)
}

/// Vérifie qu'un GPU existe avec assez de VRAM libre pour le modèle.
fn gpu_check(model: &Path, min_free_vram_mb: u32) -> std::result::Result<GpuProbe, String> {
    let Some(api) = API else {
        return Err("binaire compilé sans GPU".into());
    };
    if cfg!(feature = "cuda") && !cublas_available() {
        return Err(format!("{CUBLAS_DLL} introuvable à côté de l'exécutable (copier les DLL CUDA, voir scripts\\install.ps1)"));
    }
    let size = std::fs::metadata(model)
        .map(|m| m.len())
        .map_err(|e| format!("modèle GPU illisible ({}) : {e}", model.display()))?;
    let Some(gpu) = probe_gpu() else {
        return Err("aucun GPU utilisable détecté".into());
    };
    assez_de_memoire(api, &gpu, vram_needed_mb(size, min_free_vram_mb))?;
    Ok(gpu)
}

fn assez_de_memoire(api: Api, gpu: &GpuProbe, need: u64) -> std::result::Result<(), String> {
    // Circuit graphique intégré (Vulkan) : il travaille dans la RAM du PC et n'annonce presque pas
    // de mémoire à lui. Metal : même mémoire que le processeur. On tente le chargement ; trop lent,
    // le moteur repasse seul sur le CPU.
    let shared = api != Api::Cuda && gpu.integrated;
    if !shared && gpu.free_mb < need {
        return Err(format!(
            "VRAM insuffisante sur {} : {} Mo libres, {} Mo nécessaires",
            gpu.name, gpu.free_mb, need
        ));
    }
    Ok(())
}

// ------------------------------------------------------------------ cœur de l'appli

/// Modèle chargé avec son état whisper réutilisé d'un segment à l'autre.
struct Model {
    ctx: WhisperContext,
    state: WhisperState,
    kind: BackendKind,
    path: PathBuf,
    device_name: String,
    load_time: Duration,
    opts: DecodeOptions,
    /// (prompt du vocabulaire, prompt borné en jetons) : recalculé seulement s'il change.
    prompt_cache: Option<(String, String)>,
}

impl Model {
    fn load(path: &Path, kind: BackendKind, settings: &EngineSettings, device_name: String) -> Result<Self> {
        let t0 = Instant::now();
        let gpu = kind == BackendKind::Gpu;
        // Flash attention : latence ÷2 mesurée sur GPU ; pas utilisée sur CPU (choix du socle).
        let ctx = load_context(path, gpu, gpu && settings.flash_attn)?;
        let state = ctx.create_state().map_err(|e| anyhow!("create_state : {e:?}"))?;
        let opts = DecodeOptions {
            beam_size: if gpu { settings.gpu_beam_size as i32 } else { 1 },
            threads: if gpu { 4 } else { default_cpu_threads(settings.cpu_threads) as i32 },
            prompt: None,
            // GPU : fenêtre complète (large-v3-turbo boucle sinon) ; CPU : fenêtre auto (latence ÷3)
            audio_ctx: if gpu { 0 } else { -1 },
        };
        Ok(Self {
            ctx,
            state,
            kind,
            path: path.to_path_buf(),
            device_name,
            load_time: t0.elapsed(),
            opts,
            prompt_cache: None,
        })
    }

    fn prompt_for(&mut self, prompt: &str) -> String {
        match &self.prompt_cache {
            Some((src, fitted)) if src == prompt => fitted.clone(),
            _ => {
                let fitted = fit_prompt_tokens(&self.ctx, prompt, PROMPT_MAX_TOKENS);
                self.prompt_cache = Some((prompt.to_string(), fitted.clone()));
                fitted
            }
        }
    }

    fn run(&mut self, samples: &[f32], prompt: &str, language: &str, stop: Option<Interruption<'_>>) -> Result<(RawOutput, String)> {
        let fitted = self.prompt_for(prompt);
        self.opts.prompt = (!fitted.is_empty()).then(|| fitted.clone());
        let out = run_full(&mut self.state, samples, &self.opts, language, stop)?;
        Ok((out, fitted))
    }
}

/// Détecteur « GPU trop occupé » : médiane des dernières inférences au-dessus du seuil.
#[derive(Debug, Clone)]
pub struct SlowMonitor {
    window: VecDeque<u32>,
    limit_ms: u32,
}

impl SlowMonitor {
    pub fn new(limit_ms: u32) -> Self {
        Self { window: VecDeque::with_capacity(SLOW_WINDOW), limit_ms }
    }
    /// Ajoute une mesure ; renvoie la médiane si elle dépasse le seuil (fenêtre pleine).
    pub fn push(&mut self, ms: u32) -> Option<u32> {
        if self.window.len() == SLOW_WINDOW {
            self.window.pop_front();
        }
        self.window.push_back(ms);
        if self.limit_ms == 0 || self.window.len() < SLOW_WINDOW {
            return None;
        }
        let mut v: Vec<u32> = self.window.iter().copied().collect();
        v.sort_unstable();
        let med = v[v.len() / 2];
        (med > self.limit_ms).then_some(med)
    }
    pub fn reset(&mut self) {
        self.window.clear();
    }
}

/// Moteur demandé pour un segment : choisi EXPLICITEMENT par l'appelant. Seule la dictée peut
/// aller au modèle malgache ; réunions (direct et passe finale), pilote, banc et `OfflineEngine`
/// restent en Whisper français.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Voie {
    /// Whisper français, quel que soit le mode de la dictée.
    Whisper,
    /// Dictée : modèle malgache si ce mode est actif (malgache.rs), sinon Whisper français.
    Dictee,
}

/// Résultat d'une transcription par le cœur.
#[derive(Debug, Clone)]
pub struct CoreOutput {
    /// Texte final (nettoyé, remplacements appliqués) ; None = segment jeté.
    pub text: Option<String>,
    pub raw_text: String,
    pub discard_reason: Option<String>,
    pub inference_ms: u32,
    pub backend: BackendKind,
}

/// Pourquoi on est passé sur CPU : seul un manque de VRAM justifie un retour automatique au GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FallbackKind {
    /// VRAM insuffisante (jeu, autre appli) : retour automatique quand elle se libère.
    Vram,
    /// GPU trop lent (occupé), erreur CUDA, arrêt brutal précédent, GPU absent ou désactivé :
    /// pas de retour automatique (menu « Réessayer la carte graphique »).
    Other,
}

/// Logique commune au thread moteur et au moteur hors ligne : choix du backend, bascule,
/// inférence, post-traitement.
struct Core {
    settings: EngineSettings,
    models_dir: PathBuf,
    gpu: Option<Model>,
    cpu: Option<Model>,
    force_cpu: bool,
    state: BackendState,
    /// Changement d'état à signaler à l'appelant (consommé par `take_state_change`).
    changed: bool,
    slow: SlowMonitor,
    fallback_kind: Option<FallbackKind>,
    /// Écoute en cours (l'App prévient) : pas de rechargement automatique pendant la dictée.
    listening: bool,
    /// Segments jetés par motif (journal et banc), sans jamais le texte.
    pub discards: std::collections::BTreeMap<String, u32>,
    /// Passe finale de réunion en cours : faisceau propre (GPU) et pas de bascule « GPU trop
    /// occupé » (des morceaux de 25 s sont normalement plus longs à transcrire qu'une phrase).
    job_beam: Option<i32>,
    /// Modèle malgache : chargé au premier passage en malgache, puis gardé (emplacement à part,
    /// `cpu` reste le repli du Whisper français).
    mg: Option<crate::malgache::Malagasy>,
    /// Dictée en malgache effective (mode demandé ET modèle chargé).
    mg_on: bool,
    /// Le dernier segment transcrit était un segment malgache coupé de force : le suivant
    /// continue sa phrase (pas de majuscule, `malgache::postprocess`).
    mg_prev_cut: bool,
}

impl Core {
    fn new(settings: EngineSettings, models_dir: PathBuf, force_cpu: bool) -> Self {
        let slow = SlowMonitor::new(settings.gpu_slow_ms);
        Self {
            settings,
            models_dir,
            gpu: None,
            cpu: None,
            force_cpu,
            state: BackendState::Loading,
            changed: false,
            slow,
            fallback_kind: None,
            listening: false,
            discards: Default::default(),
            job_beam: None,
            mg: None,
            mg_on: false,
            mg_prev_cut: false,
        }
    }

    /// Dictée en malgache (modèle chargé à la demande, puis gardé) ou en français. Échec du
    /// chargement : la dictée reste en français, raison renvoyée.
    fn set_dictation_malagasy(&mut self, on: bool) -> std::result::Result<(), String> {
        if on && self.mg.is_none() {
            match crate::malgache::Malagasy::load(&self.models_dir, crate::malgache::default_threads()) {
                Ok(m) => {
                    tracing::info!(fils = m.threads, chargement_ms = m.load_time.as_millis() as u64, "modèle malgache chargé");
                    self.mg = Some(m);
                }
                Err(e) => {
                    self.mg_on = false;
                    crate::malgache::set_active(false);
                    return Err(format!("{e:#}"));
                }
            }
        }
        self.mg_on = on;
        self.settings.dictation_language = if on { crate::malgache::LANG_CODE } else { "fr" }.into();
        crate::malgache::set_active(on);
        Ok(())
    }

    /// Segment de dictée transcrit par le modèle malgache (CPU) et son post-traitement.
    fn transcribe_malagasy(&mut self, samples: &[f32], vocab: &VocabSnapshot, forced_cut: bool, after_cut: bool) -> Result<CoreOutput> {
        let m = self.mg.as_ref().context("modèle malgache non chargé")?;
        let t0 = Instant::now();
        let raw = m.transcribe(samples)?;
        let inference_ms = t0.elapsed().as_millis().min(u32::MAX as u128) as u32;
        let (text, discard_reason) = crate::malgache::postprocess(&raw, audio_ms(samples.len()), &vocab.replacements, forced_cut, after_cut);
        if let Some(r) = &discard_reason {
            let motive = r.split(" (").next().unwrap_or(r).to_string();
            *self.discards.entry(motive).or_default() += 1;
        }
        Ok(CoreOutput { text, raw_text: raw, discard_reason, inference_ms, backend: BackendKind::Cpu })
    }

    fn model_path(&self, p: &Path) -> PathBuf {
        if p.is_absolute() { p.to_path_buf() } else { self.models_dir.join(p) }
    }

    /// Marqueur propre à CE processus : un banc lancé pendant que l'appli tourne n'interfère pas.
    fn marker_path(&self) -> Option<PathBuf> {
        self.models_dir.parent().map(|d| d.join(format!("{GPU_MARKER}-{}", std::process::id())))
    }

    /// Marqueurs laissés par un processus mort pendant une inférence GPU (arrêt brutal). Ceux d'un
    /// processus encore vivant (autre instance, banc) sont ignorés. Les marqueurs trouvés sont retirés.
    fn take_stale_markers(&self) -> usize {
        let Some(dir) = self.models_dir.parent() else { return 0 };
        let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
        let mut n = 0;
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(pid) = marker_pid(&name) else { continue };
            if pid == std::process::id() || crate::sys::processus::vivant(pid) {
                continue;
            }
            let _ = std::fs::remove_file(e.path());
            n += 1;
        }
        n
    }

    fn set_state(&mut self, s: BackendState) {
        if self.state != s {
            self.state = s;
            self.changed = true;
        }
    }

    fn take_state_change(&mut self) -> Option<BackendState> {
        std::mem::take(&mut self.changed).then(|| self.state.clone())
    }

    fn active(&self) -> Option<BackendKind> {
        match self.state {
            BackendState::Gpu { .. } if self.gpu.is_some() => Some(BackendKind::Gpu),
            BackendState::CpuFallback { .. } if self.cpu.is_some() => Some(BackendKind::Cpu),
            _ => None,
        }
    }

    /// Chargement initial (ou « Réessayer la carte graphique ») : GPU si possible, sinon CPU (§2.4).
    fn init(&mut self) {
        if let Some(reason) = self.why_not_gpu() {
            self.to_cpu(reason, FallbackKind::Other);
            return;
        }
        match self.load_gpu() {
            Ok(name) => {
                self.slow.reset();
                self.fallback_kind = None;
                // Retour stable au GPU : le modèle CPU de secours ne sert plus, on libère la RAM.
                self.cpu = None;
                self.set_state(BackendState::Gpu { device_name: name });
            }
            Err((reason, kind)) => self.to_cpu(reason, kind),
        }
    }

    /// Raison de ne pas tenter le GPU, ou None.
    fn why_not_gpu(&self) -> Option<String> {
        if self.force_cpu {
            return Some("CPU demandé".into());
        }
        if !self.settings.prefer_gpu {
            return Some("GPU désactivé dans la configuration".into());
        }
        if self.take_stale_markers() > 0 {
            // Une seule fois : le marqueur est retiré, le prochain démarrage retentera le GPU.
            let cause = if cfg!(windows) { "plantage CUDA" } else { "plantage" };
            return Some(format!(
                "Sooavoice s'est arrêté pendant une transcription GPU ({cause}, pilote réinitialisé \
                 ou arrêt forcé) : CPU par prudence"
            ));
        }
        None
    }

    fn load_gpu(&mut self) -> std::result::Result<String, (String, FallbackKind)> {
        if let Some(m) = &self.gpu {
            return Ok(m.device_name.clone());
        }
        let path = self.model_path(&self.settings.gpu_model);
        let probe = gpu_check(&path, self.settings.min_free_vram_mb).map_err(|e| {
            let kind = if e.starts_with("VRAM insuffisante") { FallbackKind::Vram } else { FallbackKind::Other };
            (e, kind)
        })?;
        let mut model = Model::load(&path, BackendKind::Gpu, &self.settings, probe.name.clone())
            .map_err(|e| (format!("échec de l'initialisation du GPU : {e:#}"), FallbackKind::Other))?;
        // Segment de chauffe (1 s de silence) : premier appel CUDA plus lent, et vérifie que tout marche.
        let silence = vec![0.0f32; SAMPLE_RATE as usize];
        let lang = self.settings.language.clone();
        let marker = self.marker_path();
        if let Some(m) = &marker {
            let _ = std::fs::write(m, std::process::id().to_string());
        }
        let r = model.run(&silence, "", &lang, None);
        if let Some(m) = &marker {
            let _ = std::fs::remove_file(m);
        }
        r.map_err(|e| (format!("échec de l'inférence de chauffe GPU : {e:#}"), FallbackKind::Other))?;
        // Circuit intégré : certains sont bien plus lents que le processeur. Un second passage,
        // chronométré (le premier compile les shaders), décide tout de suite au lieu d'attendre
        // cinq phrases lentes.
        let limit = self.settings.gpu_slow_ms as u128;
        if probe.integrated && limit > 0 {
            let t = std::time::Instant::now();
            let r = model.run(&silence, "", &lang, None);
            let ms = t.elapsed().as_millis();
            if r.is_err() || ms > limit {
                return Err((
                    format!("circuit graphique intégré trop lent ({ms} ms pour une phrase) : le processeur fera mieux"),
                    FallbackKind::Other,
                ));
            }
        }
        self.gpu = Some(model);
        Ok(probe.name)
    }

    fn load_cpu(&mut self) -> Result<()> {
        if self.cpu.is_none() {
            let path = self.model_path(&self.settings.cpu_model);
            self.cpu = Some(Model::load(&path, BackendKind::Cpu, &self.settings, "CPU".into())?);
        }
        Ok(())
    }

    /// Passe sur CPU (modèle chargé paresseusement puis gardé) et libère la VRAM.
    fn to_cpu(&mut self, reason: String, kind: FallbackKind) {
        self.gpu = None;
        self.fallback_kind = Some(kind);
        match self.load_cpu() {
            Ok(()) => self.set_state(BackendState::CpuFallback { reason }),
            Err(e) => self.set_state(BackendState::Unavailable {
                reason: format!("{reason} ; modèle CPU indisponible : {e:#}"),
            }),
        }
    }

    /// « ggml-large-v3-turbo.bin, GPU (…) » : modèle et backend actifs.
    fn describe(&self) -> String {
        let model = match self.active() {
            Some(BackendKind::Gpu) => self.gpu.as_ref().map(|m| m.path.clone()),
            Some(BackendKind::Cpu) => self.cpu.as_ref().map(|m| m.path.clone()),
            Some(BackendKind::Distant) | None => None,
        };
        let name = model.and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
        format!("{name}, {}", self.state.label())
    }

    fn retry_gpu(&mut self) {
        self.force_cpu = false;
        self.init();
    }

    /// Change le seuil de lenteur. À 0 (priorité à la qualité), un repli pour lenteur est annulé :
    /// la carte est retentée tout de suite.
    fn set_slow_ms(&mut self, ms: u32) {
        self.settings.gpu_slow_ms = ms;
        self.slow = SlowMonitor::new(ms);
        if ms == 0 && self.active() == Some(BackendKind::Cpu) && self.why_not_gpu().is_none() {
            self.init();
        }
    }

    fn set_force_cpu(&mut self, on: bool) {
        // Vaut aussi pour le réglage `prefer_gpu` (menu « Utiliser le processeur »).
        let was = self.force_cpu || !self.settings.prefer_gpu;
        self.force_cpu = on;
        self.settings.prefer_gpu = !on;
        if on == was {
            return;
        }
        if on {
            self.to_cpu("CPU demandé".into(), FallbackKind::Other);
        } else {
            self.init();
        }
    }

    /// Mode CPU de secours pour manque de VRAM, écoute coupée, inactif depuis longtemps et VRAM
    /// de nouveau disponible : retour au GPU. Jamais après un repli « GPU trop lent », une erreur
    /// CUDA ou un arrêt brutal (va-et-vient, plantage répété) : menu « Réessayer la carte graphique ».
    fn maybe_auto_retry(&mut self) {
        if self.force_cpu
            || !self.settings.prefer_gpu
            || self.listening
            || self.active() == Some(BackendKind::Gpu)
            || self.fallback_kind != Some(FallbackKind::Vram)
        {
            return;
        }
        let path = self.model_path(&self.settings.gpu_model);
        if gpu_check(&path, self.settings.min_free_vram_mb).is_ok() {
            self.init();
        }
    }

    fn run_model(
        &mut self,
        kind: BackendKind,
        samples: &[f32],
        prompt: &str,
        stop: Option<Interruption<'_>>,
    ) -> Result<(RawOutput, String)> {
        let lang = self.settings.language.clone();
        let marker = (kind == BackendKind::Gpu).then(|| self.marker_path()).flatten();
        let model = match kind {
            BackendKind::Gpu => self.gpu.as_mut(),
            BackendKind::Cpu => self.cpu.as_mut(),
            BackendKind::Distant => None,
        }
        .context("aucun modèle chargé")?;
        if let Some(m) = &marker {
            let _ = std::fs::write(m, std::process::id().to_string());
        }
        let saved = model.opts.beam_size;
        if let (Some(b), BackendKind::Gpu) = (self.job_beam, kind) {
            model.opts.beam_size = b;
        }
        let r = model.run(samples, prompt, &lang, stop);
        model.opts.beam_size = saved;
        if let Some(m) = &marker {
            let _ = std::fs::remove_file(m);
        }
        r
    }

    /// Transcrit un segment avec le backend actif ; erreur GPU → bascule CPU et nouvel essai ;
    /// GPU trop lent → bascule CPU pour les segments suivants.
    /// `pilot` : segment du mode pilote, prompt précédé des mots de contrôle (Ajanony, Tsia).
    /// `voie` : Whisper, ou dictée (malgache si ce mode est actif).
    fn transcribe(&mut self, samples: &[f32], vocab: &VocabSnapshot, forced_cut: bool, pilot: bool, voie: Voie) -> Result<CoreOutput> {
        if voie == Voie::Dictee && self.mg_on {
            let after_cut = std::mem::replace(&mut self.mg_prev_cut, forced_cut);
            return self.transcribe_malagasy(samples, vocab, forced_cut, after_cut);
        }
        self.mg_prev_cut = false;
        let prompt = match (self.settings.use_prompt, pilot) {
            (false, _) => String::new(),
            (true, false) => vocab.prompt.clone(),
            (true, true) => crate::vocab::pilot_prompt(&vocab.prompt),
        };
        let Some(mut kind) = self.active() else {
            bail!("{}", self.state.label());
        };
        let t0 = Instant::now();
        let mut res = self.run_model(kind, samples, &prompt, None);
        if let Err(e) = &res
            && kind == BackendKind::Gpu
        {
            let msg = format!("erreur GPU pendant la transcription : {e:#}");
            self.to_cpu(msg, FallbackKind::Other);
            kind = BackendKind::Cpu;
            res = self.run_model(kind, samples, &prompt, None);
        }
        let inference_ms = t0.elapsed().as_millis().min(u32::MAX as u128) as u32;
        let (raw, fitted) = res?;

        if kind == BackendKind::Gpu
            && self.job_beam.is_none()
            && let Some(med) = self.slow.push(inference_ms)
        {
            self.to_cpu(format!("GPU trop occupé (médiane {med} ms sur {SLOW_WINDOW} phrases)"), FallbackKind::Other);
        }

        let suspect = raw.no_speech >= NO_SPEECH_SUSPECT || audio_ms(samples.len()) < SUSPECT_MAX_AUDIO_MS;
        let (text, discard_reason) = postprocess(&raw.text, raw.no_speech, &fitted, vocab, suspect, forced_cut);
        if let Some(r) = &discard_reason {
            // Motif sans la valeur ni le texte (journal, compteurs du banc).
            let motive = r.split(" (").next().unwrap_or(r).to_string();
            *self.discards.entry(motive).or_default() += 1;
        }
        Ok(CoreOutput { text, raw_text: raw.text, discard_reason, inference_ms, backend: kind })
    }

    /// Texte provisoire de la phrase en cours, pour la frappe en direct : glouton, interrompu dès que
    /// la demande est périmée. Ok(None) : rien à montrer ; Err : passe sautée, interrompue ou en
    /// échec. N'a aucun effet sur la dictée (ni bascule sur le processeur, ni surveillance « GPU trop lent »).
    fn apercu(&mut self, d: &Demande, vocab: &VocabSnapshot, a: &Apercu) -> Result<Option<String>> {
        if self.mg_on || self.active() != Some(BackendKind::Gpu) {
            bail!("pas d'aperçu sans carte graphique ni en malgache");
        }
        let prompt = if self.settings.use_prompt { vocab.prompt.as_str() } else { "" };
        self.job_beam = Some(1);
        let r = self.run_model(BackendKind::Gpu, &d.samples, prompt, Some(&|| a.perimee(d)));
        self.job_beam = None;
        let (raw, fitted) = r?;
        // Même nettoyage que la phrase finale ; la phrase n'est pas finie, comme une coupe forcée.
        Ok(postprocess(&raw.text, raw.no_speech, &fitted, vocab, raw.no_speech >= NO_SPEECH_SUSPECT, true).0)
    }

    /// Transcrit une phrase venue d'un autre PC (`distant`), avec le vocabulaire de celui-ci. Sa
    /// durée ne compte pas dans la surveillance « GPU trop lent » de la dictée locale.
    fn repondre(&mut self, d: crate::distant::Demande, vocab: &VocabSnapshot) {
        if Instant::now() >= d.avant {
            return; // le client l'a déjà transcrite chez lui
        }
        let busy = Transcribing::start();
        self.job_beam = Some(self.settings.gpu_beam_size as i32);
        let r = self.transcribe(&d.samples, vocab, d.coupe, d.pilote, Voie::Whisper);
        self.job_beam = None;
        drop(busy);
        let _ = d.reponse.send(match r {
            Ok(o) => Ok(sooavoice_proto::msg::Dictee { texte: o.text, brut: o.raw_text, motif: o.discard_reason, ms: o.inference_ms }),
            Err(e) => Err(format!("{e:#}")),
        });
    }
}

/// PID d'un marqueur `gpu-en-cours-<pid>` (l'ancien marqueur sans PID compte comme mort : PID 0).
fn marker_pid(file_name: &str) -> Option<u32> {
    if file_name == GPU_MARKER {
        return Some(0);
    }
    file_name.strip_prefix(GPU_MARKER)?.strip_prefix('-')?.parse().ok()
}

/// Post-traitement d'une sortie brute : rejet « pas de parole », nettoyage, remplacements.
/// Renvoie (texte final, raison du rejet).
pub fn postprocess(
    raw: &str,
    no_speech: f32,
    prompt: &str,
    vocab: &VocabSnapshot,
    suspect: bool,
    forced_cut: bool,
) -> (Option<String>, Option<String>) {
    if should_reject(no_speech, raw) {
        return (None, Some(format!("pas de parole (no_speech = {no_speech:.2})")));
    }
    match vocab::clean_transcript_ex(raw, prompt, suspect) {
        Err(why) => (None, Some(why.label().to_string())),
        Ok(clean) => {
            let text = vocab::apply_replacements(&clean, &vocab.replacements);
            (Some(vocab::soften_unfinished_end(&text, forced_cut)), None)
        }
    }
}

// ------------------------------------------------------------------ moteur hors ligne

/// Transcription synchrone d'un tampon (banc, tests) ; crée son propre contexte.
pub struct OfflineEngine {
    core: Core,
}

impl OfflineEngine {
    pub fn load(settings: &EngineSettings, models_dir: &Path, force_cpu: bool) -> Result<Self> {
        let mut core = Core::new(settings.clone(), models_dir.to_path_buf(), force_cpu);
        core.init();
        if let BackendState::Unavailable { reason } = &core.state {
            bail!("moteur indisponible : {reason}");
        }
        Ok(Self { core })
    }

    /// État du backend (GPU, CPU de secours et sa raison).
    pub fn backend_state(&self) -> &BackendState {
        &self.core.state
    }

    /// Chemin du modèle actif.
    pub fn model_path(&self) -> Option<&Path> {
        match self.core.active()? {
            BackendKind::Gpu => self.core.gpu.as_ref().map(|m| m.path.as_path()),
            BackendKind::Cpu => self.core.cpu.as_ref().map(|m| m.path.as_path()),
            BackendKind::Distant => None,
        }
    }

    /// Durée de chargement du modèle actif.
    pub fn load_time(&self) -> Option<Duration> {
        match self.core.active()? {
            BackendKind::Gpu => self.core.gpu.as_ref().map(|m| m.load_time),
            BackendKind::Cpu => self.core.cpu.as_ref().map(|m| m.load_time),
            BackendKind::Distant => None,
        }
    }

    /// Prompt réellement envoyé à Whisper pour ce vocabulaire (borné en jetons).
    pub fn effective_prompt(&mut self, vocab: &VocabSnapshot) -> String {
        if !self.core.settings.use_prompt {
            return String::new();
        }
        let model = match self.core.active() {
            Some(BackendKind::Gpu) => self.core.gpu.as_mut(),
            Some(BackendKind::Cpu) => self.core.cpu.as_mut(),
            Some(BackendKind::Distant) | None => None,
        };
        model.map(|m| m.prompt_for(&vocab.prompt)).unwrap_or_default()
    }

    /// Texte d'un morceau (passe finale de la réunion) : None = jeté (silence, hallucination).
    /// `beam` : faisceau sur GPU pour cette passe (None = réglage de la dictée).
    pub fn transcribe_piece(&mut self, samples_16k: &[f32], vocab: &VocabSnapshot, beam: Option<i32>) -> Result<Option<String>> {
        self.core.job_beam = Some(beam.unwrap_or(self.core.settings.gpu_beam_size as i32));
        let r = self.core.transcribe(samples_16k, vocab, false, false, Voie::Whisper).map(|o| o.text);
        self.core.job_beam = None;
        r
    }

    /// Transcrit une phrase d'un autre PC (`sooavoice distant servir`).
    pub fn repondre(&mut self, d: crate::distant::Demande, vocab: &VocabSnapshot) {
        self.core.repondre(d, vocab);
    }

    /// Modèle et backend actifs (« ggml-large-v3-turbo.bin, GPU (…) »).
    pub fn describe(&self) -> String {
        self.core.describe()
    }

    /// Texte final dans `text` ; segment jeté (silence, hallucination) → `text` vide.
    pub fn transcribe(&mut self, samples_16k: &[f32], vocab: &VocabSnapshot) -> Result<Transcript> {
        let start = Instant::now();
        let out = self.core.transcribe(samples_16k, vocab, false, false, Voie::Whisper)?;
        Ok(Transcript {
            segment_id: 0,
            origin: AudioOrigin::Microphone,
            text: out.text.unwrap_or_default(),
            raw_text: out.raw_text,
            speech_start_at: start,
            pause_before_ms: 0,
            speech_end_at: start,
            detected_at: start,
            transcribed_at: Instant::now(),
            audio_ms: audio_ms(samples_16k.len()),
            inference_ms: out.inference_ms,
            backend: out.backend,
            forced_cut: false,
            meeting: false,
            pilot: false,
            ptt: false,
            malagasy: false,
        })
    }
}

fn audio_ms(n_samples: usize) -> u32 {
    (n_samples as u64 * 1000 / SAMPLE_RATE as u64).min(u32::MAX as u64) as u32
}

// ------------------------------------------------------------------ thread moteur

/// Transcriptions de dictée en cours sur le thread moteur : le correcteur ne lance
/// pas de phrase pendant ce temps quand il partage le calcul avec Whisper (`correct`).
static TRANSCRIBING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Une transcription tourne-t-elle en ce moment ?
pub fn transcription_en_cours() -> bool {
    TRANSCRIBING.load(std::sync::atomic::Ordering::Relaxed) > 0
}

/// Compte une transcription tant qu'il vit (rendu même sur une erreur ou une panique).
struct Transcribing;

impl Transcribing {
    fn start() -> Self {
        TRANSCRIBING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self
    }
}

impl Drop for Transcribing {
    fn drop(&mut self) {
        TRANSCRIBING.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Arrêt de l'appli demandé : une passe finale de réunion en cours s'interrompt au morceau suivant.
static JOB_CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Transcription d'un morceau par le modèle déjà chargé (passe finale de la réunion), avec le
/// faisceau voulu sur GPU (None = celui de la dictée).
pub type PieceFn<'a> = dyn FnMut(&[f32], Option<i32>) -> Result<Option<String>> + 'a;
/// Tâche exécutée sur le thread moteur : reçoit la fonction de transcription et la description
/// du modèle actif. Entre deux morceaux, les phrases dictées en attente passent d'abord.
pub type EngineJob = Box<dyn FnOnce(&mut PieceFn<'_>, String) + Send>;

enum Cmd {
    Job(EngineJob),
    /// Phrase d'un autre PC à transcrire.
    Distant(crate::distant::Demande),
    UpdateVocab(Arc<VocabSnapshot>),
    RetryGpu,
    ForceCpu(bool),
    SetSlowMs(u32),
    SetListening(bool),
    Shutdown,
    /// Dictée en malgache (true) ou en français (false).
    SetDictationMode(bool),
    /// Aperçu en direct : source des phrases en cours.
    BrancherApercu(Apercu),
}

/// À l'arrêt, délai maximal pour transcrire les phrases encore en file (la dernière phrase dictée
/// avant « Quitter » n'est pas perdue).
const SHUTDOWN_DRAIN: Duration = Duration::from_secs(6);

/// Thread "sv-engine". Charge le modèle (GPU puis repli CPU, §2.4) au démarrage du thread,
/// sans bloquer l'appelant ; émet EngineEvent::Backend(Loading) puis Gpu/CpuFallback/Unavailable.
pub struct EngineHandle {
    cmd: Sender<Cmd>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl EngineHandle {
    pub fn spawn(
        settings: EngineSettings,
        models_dir: PathBuf,
        vocab: Arc<VocabSnapshot>,
        segments: Receiver<SpeechSegment>,
        out: Sender<Transcript>,
        events: EventSink,
    ) -> Result<Self> {
        Self::spawn_avec(settings, models_dir, vocab, segments, out, events, crate::distant::Distant::nouveau())
    }

    /// `distant` : PC qui transcrit à la place de celui-ci quand il répond.
    pub fn spawn_avec(
        settings: EngineSettings,
        models_dir: PathBuf,
        vocab: Arc<VocabSnapshot>,
        segments: Receiver<SpeechSegment>,
        out: Sender<Transcript>,
        events: EventSink,
        distant: Option<crate::distant::Distant>,
    ) -> Result<Self> {
        JOB_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded::<Cmd>();
        let thread = std::thread::Builder::new()
            .name("sv-engine".into())
            .spawn(move || engine_thread(settings, models_dir, vocab, segments, out, events, cmd_rx, distant))
            .context("création du thread sv-engine")?;
        Ok(Self { cmd: cmd_tx, thread: Some(thread) })
    }

    /// Pris en compte à partir du segment suivant.
    pub fn update_vocab(&self, vocab: Arc<VocabSnapshot>) {
        let _ = self.cmd.send(Cmd::UpdateVocab(vocab));
    }

    /// Nouvelle tentative GPU (menu « Réessayer la carte graphique »).
    pub fn retry_gpu(&self) {
        let _ = self.cmd.send(Cmd::RetryGpu);
    }

    /// Forcer le CPU (banc `--cpu`).
    /// Seuil « carte trop lente » (0 = priorité à la qualité : la carte est gardée, même lente).
    pub fn set_slow_ms(&self, ms: u32) {
        let _ = self.cmd.send(Cmd::SetSlowMs(ms));
    }

    pub fn force_cpu(&self, on: bool) {
        let _ = self.cmd.send(Cmd::ForceCpu(on));
    }

    /// L'écoute est-elle active ? (pas de rechargement automatique du GPU pendant la dictée)
    pub fn set_listening(&self, on: bool) {
        let _ = self.cmd.send(Cmd::SetListening(on));
    }

    /// Dictée en malgache ou en français (menu). Émet Backend(Loading) au premier chargement du
    /// modèle malgache, puis l'état final et `EngineEvent::DictationMode` (avec l'erreur éventuelle).
    pub fn set_dictation_mode(&self, malagasy: bool) {
        let _ = self.cmd.send(Cmd::SetDictationMode(malagasy));
    }

    /// Aperçu en direct : le moteur transcrit aussi les phrases en cours que l'audio propose à `a`.
    pub fn brancher_apercu(&self, a: Apercu) {
        let _ = self.cmd.send(Cmd::BrancherApercu(a));
    }

    /// Envoi de tâches au thread moteur depuis un autre thread (passe finale de la réunion).
    pub fn job_sender(&self) -> JobSender {
        JobSender { cmd: self.cmd.clone() }
    }

    /// Arrête le thread après avoir transcrit les segments encore en file (au plus
    /// `SHUTDOWN_DRAIN`, jusqu'à la fermeture du canal par l'audio).
    pub fn shutdown(mut self) {
        JOB_CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.cmd.send(Cmd::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Envoi de tâches au thread moteur (clonable, utilisable depuis n'importe quel thread).
#[derive(Clone)]
pub struct JobSender {
    cmd: Sender<Cmd>,
}

impl JobSender {
    /// Faux si le moteur est arrêté.
    pub fn submit(&self, job: EngineJob) -> bool {
        self.cmd.send(Cmd::Job(job)).is_ok()
    }

    /// Phrase d'un autre PC ; faux si le moteur est arrêté.
    pub fn transcrire_distant(&self, d: crate::distant::Demande) -> bool {
        self.cmd.send(Cmd::Distant(d)).is_ok()
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        let _ = self.cmd.send(Cmd::Shutdown);
    }
}

#[allow(clippy::too_many_arguments)]
fn engine_thread(
    settings: EngineSettings,
    models_dir: PathBuf,
    mut vocab: Arc<VocabSnapshot>,
    segments: Receiver<SpeechSegment>,
    out: Sender<Transcript>,
    events: EventSink,
    cmd_rx: Receiver<Cmd>,
    distant: Option<crate::distant::Distant>,
) {
    let emit = |e: EngineEvent| events.send(AppEvent::Engine(e));
    let flush = |core: &mut Core| {
        if let Some(s) = core.take_state_change() {
            emit(EngineEvent::Backend(s));
        }
    };
    let start_mg = crate::malgache::wants_malagasy(&settings.dictation_language);
    let mut core = Core::new(settings, models_dir, false);
    emit(EngineEvent::Backend(BackendState::Loading));
    core.init();
    flush(&mut core);
    let mut last_activity = Instant::now();

    // Langue de la dictée : Loading au premier chargement du modèle malgache, puis état final
    // (comme RetryGpu) et langue effective ; échec → reste en français, erreur signalée.
    let switch_dictation = |core: &mut Core, on: bool| {
        let loading = on && core.mg.is_none();
        if loading {
            emit(EngineEvent::Backend(BackendState::Loading));
        }
        let error = core.set_dictation_malagasy(on).err();
        if loading {
            core.changed = true;
        }
        if let Some(e) = &error {
            tracing::warn!("dictée en malgache impossible : {e}");
        }
        emit(EngineEvent::DictationMode { malagasy: core.mg_on, error });
    };
    if start_mg {
        switch_dictation(&mut core, true);
        flush(&mut core);
    }

    let apercu = std::cell::RefCell::new(None::<Apercu>);

    // Applique une commande ; false = arrêt demandé.
    let apply = |core: &mut Core, vocab: &mut Arc<VocabSnapshot>, cmd: Cmd| -> bool {
        match cmd {
            Cmd::UpdateVocab(v) => *vocab = v,
            Cmd::RetryGpu => {
                emit(EngineEvent::Backend(BackendState::Loading));
                core.retry_gpu();
                // L'UI a affiché « Loading » : toujours renvoyer l'état final.
                core.changed = true;
            }
            Cmd::ForceCpu(on) => core.set_force_cpu(on),
            Cmd::SetSlowMs(ms) => core.set_slow_ms(ms),
            Cmd::SetListening(on) => core.listening = on,
            Cmd::SetDictationMode(on) => switch_dictation(core, on),
            Cmd::BrancherApercu(a) => *apercu.borrow_mut() = Some(a),
            // Traitée dans la boucle (elle a besoin de la file des segments).
            Cmd::Job(_) | Cmd::Distant(_) => {}
            Cmd::Shutdown => return false,
        }
        true
    };

    // Dictée à distance : un autre PC transcrit quand il répond, le modèle local sinon. L'état
    // affiché ne change que quand on passe de l'un à l'autre.
    let distant = std::cell::RefCell::new(distant);
    let montre = std::cell::Cell::new(None::<bool>);
    let montrer = |core: &Core, nom: Option<&str>, loin: bool| {
        let nouveau = nom.map(|_| loin);
        if montre.replace(nouveau) == nouveau {
            return;
        }
        emit(EngineEvent::Backend(match (nom, &core.state) {
            (Some(n), _) if loin => BackendState::Distant { nom: n.into() },
            (Some(n), BackendState::CpuFallback { .. }) => {
                BackendState::CpuFallback { reason: format!("{n} ne répond pas, transcription sur ce PC") }
            }
            (_, s) => s.clone(),
        }));
    };
    let ecouter = |core: &mut Core, on: bool| {
        core.listening = on;
        if on && let Some(d) = distant.borrow_mut().as_mut() {
            let loin = d.preparer();
            montrer(core, d.nom(), loin);
        }
    };
    let a_distance = |core: &Core, vocab: &VocabSnapshot, seg: &SpeechSegment| -> Option<CoreOutput> {
        let mut d = distant.borrow_mut();
        let d = d.as_mut()?;
        d.nom()?;
        let r = d.transcrire(&seg.samples, seg.forced_cut, seg.pilot);
        montrer(core, d.nom(), r.is_some());
        let r = r?;
        Some(CoreOutput {
            // Remplacements de ce PC, en plus de ceux du PC qui a transcrit.
            text: r.texte.map(|t| vocab::apply_replacements(&t, &vocab.replacements)),
            raw_text: r.brut,
            discard_reason: r.motif,
            inference_ms: r.ms,
            backend: BackendKind::Distant,
        })
    };

    // Transcrit un segment et envoie le résultat à la sortie.
    let process = |core: &mut Core, vocab: &Arc<VocabSnapshot>, seg: SpeechSegment| {
        if crate::vad::is_discarded(seg.id) {
            tracing::debug!(segment = seg.id, "segment annulé (session verrouillée)");
            return;
        }
        emit(EngineEvent::Busy { segment_id: seg.id });
        // Seule la dictée peut aller au malgache : réunion en direct et pilote restent en français.
        let voie = if seg.meeting || seg.pilot { Voie::Whisper } else { Voie::Dictee };
        // Langue de CE segment (la bascule n'a lieu qu'entre deux segments, dans ce thread).
        let malagasy = voie == Voie::Dictee && core.mg_on;
        let busy = Transcribing::start();
        // Réunion et malgache : toujours sur ce PC.
        let loin = if seg.meeting || malagasy { None } else { a_distance(core, vocab, &seg) };
        let result = match loin {
            Some(o) => Ok(o),
            None => core.transcribe(&seg.samples, vocab, seg.forced_cut, seg.pilot, voie),
        };
        drop(busy);
        match result {
            Ok(o) => {
                flush(core);
                match o.text {
                    Some(text) => {
                        let _ = out.send(Transcript {
                            segment_id: seg.id,
                            origin: seg.origin,
                            text,
                            raw_text: o.raw_text,
                            speech_start_at: seg.speech_start_at,
                            pause_before_ms: seg.pause_before_ms,
                            speech_end_at: seg.speech_end_at,
                            detected_at: seg.detected_at,
                            transcribed_at: Instant::now(),
                            audio_ms: audio_ms(seg.samples.len()),
                            inference_ms: o.inference_ms,
                            backend: o.backend,
                            forced_cut: seg.forced_cut,
                            meeting: seg.meeting,
                            pilot: seg.pilot,
                            ptt: seg.ptt,
                            malagasy,
                        });
                    }
                    None => {
                        let reason = o.discard_reason.unwrap_or_default();
                        tracing::info!(segment = seg.id, audio_ms = audio_ms(seg.samples.len()), motif = %reason, "segment jeté");
                        emit(EngineEvent::Discarded { segment_id: seg.id, reason });
                        if let Some(a) = apercu.borrow().as_ref().filter(|_| !seg.meeting && !seg.pilot) {
                            a.publier(Provisoire::Rejetee { debut: seg.speech_start_at, fin: seg.detected_at });
                        }
                    }
                }
            }
            Err(e) => {
                flush(core);
                emit(EngineEvent::Error(format!("phrase {} non transcrite : {e:#}", seg.id)));
            }
        }
    };

    let drain = |core: &mut Core, vocab: &Arc<VocabSnapshot>| {
        // Arrêt : les phrases déjà découpées (dont la dernière, vidée par l'arrêt de l'audio) sont
        // transcrites ; on s'arrête quand l'audio a fermé son canal, ou au bout du délai.
        let deadline = Instant::now() + SHUTDOWN_DRAIN;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match segments.recv_timeout(left) {
                Ok(seg) => process(core, vocab, seg),
                Err(_) => break,
            }
        }
        if !core.discards.is_empty() {
            tracing::info!(motifs = ?core.discards, "segments jetés depuis le lancement");
        }
    };

    // Tâche de la passe finale : chaque morceau est précédé des phrases dictées en attente, pour
    // que la dictée reprise pendant la passe finale ne prenne pas de retard.
    let run_job = |core: &mut Core, vocab: &Arc<VocabSnapshot>, job: EngineJob| {
        let label = core.describe();
        let mut piece = |samples: &[f32], beam: Option<i32>| -> Result<Option<String>> {
            if JOB_CANCEL.load(std::sync::atomic::Ordering::SeqCst) {
                bail!("passe finale interrompue (arrêt de l'application)");
            }
            while let Ok(seg) = segments.try_recv() {
                process(&mut *core, vocab, seg);
            }
            core.job_beam = Some(beam.unwrap_or(core.settings.gpu_beam_size as i32));
            let r = core.transcribe(samples, vocab, false, false, Voie::Whisper).map(|o| o.text);
            core.job_beam = None;
            flush(&mut *core);
            r
        };
        job(&mut piece, label);
        emit(EngineEvent::Idle);
    };

    // Phrase d'un autre PC : celles dictées ici passent d'abord.
    let servir = |core: &mut Core, vocab: &Arc<VocabSnapshot>, d: crate::distant::Demande| {
        let mut ici = false;
        while let Ok(seg) = segments.try_recv() {
            process(&mut *core, vocab, seg);
            ici = true;
        }
        core.repondre(d, vocab);
        flush(core);
        if ici {
            emit(EngineEvent::Idle);
        }
    };

    // Phrase en cours, pour la frappe en direct : seulement si rien de définitif n'attend, et sur ce PC.
    let montrer_apercu = |core: &mut Core, vocab: &VocabSnapshot, d: Demande| {
        let a = apercu.borrow();
        let Some(a) = a.as_ref() else { return };
        let ici = distant.borrow().as_ref().is_none_or(|d| d.nom().is_none());
        let t0 = Instant::now();
        let passe = (ici && segments.is_empty() && !a.perimee(&d) && !d.trop_vieille()).then(|| core.apercu(&d, vocab, a));
        a.finie(t0.elapsed(), matches!(passe, Some(Ok(_))));
        if let Some(Ok(Some(text))) = passe
            && !a.perimee(&d)
        {
            a.publier(Provisoire::Texte { phrase: d.phrase, prise: d.prise, text });
        }
    };

    loop {
        // Les commandes passent avant le segment suivant (vocabulaire à jour, arrêt).
        while let Ok(cmd) = cmd_rx.try_recv() {
            if let Cmd::SetListening(on) = cmd {
                ecouter(&mut core, on);
                continue;
            }
            if let Cmd::Distant(d) = cmd {
                servir(&mut core, &vocab, d);
                last_activity = Instant::now();
                continue;
            }
            if let Cmd::Job(job) = cmd {
                run_job(&mut core, &vocab, job);
                last_activity = Instant::now();
                continue;
            }
            if !apply(&mut core, &mut vocab, cmd) {
                drain(&mut core, &vocab);
                return;
            }
            flush(&mut core);
        }

        let phrases_en_cours = apercu.borrow().as_ref().map_or_else(crossbeam_channel::never, Apercu::demandes);
        crossbeam_channel::select! {
            recv(phrases_en_cours) -> d => if let Ok(d) = d {
                montrer_apercu(&mut core, &vocab, d);
            },
            recv(cmd_rx) -> cmd => match cmd {
                Ok(Cmd::SetListening(on)) => ecouter(&mut core, on),
                Ok(Cmd::Distant(d)) => {
                    servir(&mut core, &vocab, d);
                    last_activity = Instant::now();
                }
                Ok(Cmd::Job(job)) => {
                    run_job(&mut core, &vocab, job);
                    last_activity = Instant::now();
                }
                Ok(cmd) => {
                    if !apply(&mut core, &mut vocab, cmd) {
                        drain(&mut core, &vocab);
                        return;
                    }
                    flush(&mut core);
                }
                Err(_) => return,
            },
            recv(segments) -> seg => {
                let Ok(seg) = seg else { return };
                last_activity = Instant::now();
                process(&mut core, &vocab, seg);
                if segments.is_empty() {
                    emit(EngineEvent::Idle);
                }
            },
            default(Duration::from_secs(30)) => {
                if last_activity.elapsed() >= AUTO_RETRY_IDLE {
                    last_activity = Instant::now();
                    core.maybe_auto_retry();
                    flush(&mut core);
                }
            },
        }
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    #[test]
    fn carte_dediee_avant_circuit_integre() {
        assert!(integrated_gpu("Intel(R) Graphics") && integrated_gpu("Intel(R) UHD Graphics 770") && integrated_gpu("AMD Radeon(TM) Graphics") && integrated_gpu("AMD Radeon(TM) 880M Graphics"));
        assert!(!integrated_gpu("NVIDIA GeForce RTX 5070 Ti") && !integrated_gpu("AMD Radeon RX 7800 XT") && !integrated_gpu("Intel(R) Arc(TM) A770 Graphics"));
    }

    use super::*;
    use crate::types::Replacement;

    fn appareil(nom: &str, integrated: bool, libre_mio: u64) -> Device {
        Device { name: "x".into(), description: nom.into(), is_gpu: true, integrated, free_bytes: libre_mio * MIB, total_bytes: 16_000 * MIB }
    }

    fn processeur() -> Device {
        Device { is_gpu: false, ..appareil("CPU", false, 32_000) }
    }

    #[test]
    fn choix_de_la_carte() {
        let choix = |api, l: Vec<Device>, voulue| choisir_carte(api, l, voulue).map(|g| (g.index, g.name, g.integrated));
        let igpu = || appareil("Intel(R) Graphics (ADL GT2)", true, 12_000);
        let rtx = || appareil("NVIDIA GeForce RTX 5070 Ti", false, 15_000);
        let attendu = |i, nom: &str, integree| Some((i, nom.to_string(), integree));
        // Vulkan : la carte dédiée d'abord. Le rang ne compte que les cartes, comme whisper.cpp.
        assert_eq!(choix(Api::Vulkan, vec![processeur(), igpu(), rtx()], None), attendu(1, "NVIDIA GeForce RTX 5070 Ti", false));
        assert_eq!(choix(Api::Vulkan, vec![igpu(), processeur()], None), attendu(0, "Intel(R) Graphics (ADL GT2)", true));
        assert_eq!(choix(Api::Vulkan, vec![igpu(), rtx()], Some(" intel ")), attendu(0, "Intel(R) Graphics (ADL GT2)", true));
        assert_eq!(choix(Api::Vulkan, vec![igpu(), rtx()], Some(" ")), attendu(1, "NVIDIA GeForce RTX 5070 Ti", false));
        // CUDA : la première carte.
        assert_eq!(choix(Api::Cuda, vec![rtx(), appareil("NVIDIA RTX A2000", false, 1)], None), attendu(0, "NVIDIA GeForce RTX 5070 Ti", false));
        // Metal annonce une carte ordinaire, dont la mémoire est celle du Mac.
        assert_eq!(choix(Api::Metal, vec![appareil("Apple M2", false, 5_000), processeur()], None), attendu(0, "Apple M2", true));
        for api in [Api::Cuda, Api::Vulkan, Api::Metal] {
            assert_eq!(choix(api, vec![processeur()], None), None);
        }
    }

    /// Noms donnés par les pilotes libres de Linux.
    #[test]
    fn circuit_integre_nomme_par_mesa() {
        assert!(integrated_gpu("AMD Radeon Graphics (RADV RENOIR)") && integrated_gpu("Intel(R) Iris(R) Xe Graphics (TGL GT2)"));
        for dediee in ["AMD Radeon VII (RADV VEGA20)", "AMD Radeon Pro WX 9100 (RADV VEGA10)", "AMD Radeon RX 7600 (RADV NAVI33)", "Intel(R) Arc(tm) A770 Graphics (DG2)", "NVIDIA GeForce RTX 3060 (NVK GA106)"] {
            assert!(!integrated_gpu(dediee), "{dediee}");
        }
    }

    #[test]
    fn memoire_partagee_non_comptee() {
        let refus = |api, d: Device| assez_de_memoire(api, &choisir_carte(api, vec![d], None).unwrap(), 2_300).err();
        assert_eq!(refus(Api::Vulkan, appareil("Intel(R) Graphics", true, 100)), None);
        assert_eq!(refus(Api::Metal, appareil("Apple M1", false, 100)), None);
        assert_eq!(refus(Api::Vulkan, appareil("AMD Radeon RX 7600", false, 8_000)), None);
        for api in [Api::Cuda, Api::Vulkan] {
            let r = refus(api, appareil("NVIDIA GeForce RTX 4060", false, 2_299)).unwrap();
            assert!(r.starts_with("VRAM insuffisante") && r.contains("2299 Mo libres"), "{r}");
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sooavoice-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("models")).unwrap();
        d
    }

    #[test]
    fn audio_ctx_modes() {
        assert_eq!(effective_audio_ctx(0, 16_000 * 5), 0);
        assert_eq!(effective_audio_ctx(768, 0), 768);
        assert_eq!(effective_audio_ctx(4000, 0), 1500);
        // auto : au moins 512 trames, multiple de 64
        assert_eq!(effective_audio_ctx(-1, 16_000 * 2), 512);
        // 12 s → 600 + 100 = 700 → 704
        assert_eq!(effective_audio_ctx(-1, 16_000 * 12), 704);
        assert_eq!(effective_audio_ctx(-1, 16_000 * 60), 1500);
    }

    #[test]
    fn padding_to_1_1_s() {
        assert_eq!(pad_min(&[0.5; 100]).len(), 17_600);
        assert_eq!(pad_min(&[0.5; 100])[99], 0.5);
        assert_eq!(pad_min(&vec![0.0; 20_000]).len(), 20_000);
    }

    #[test]
    fn reject_rule() {
        assert!(should_reject(0.9, "Merci."));
        assert!(should_reject(0.81, "oui oui"));
        assert!(!should_reject(0.7, "Oui."));
        assert!(!should_reject(0.9, "Bonjour à tous les trois."));
        assert!(!should_reject(0.5, "Oui."));
    }

    #[test]
    fn slow_monitor_median() {
        let mut m = SlowMonitor::new(2000);
        for v in [100, 3000, 3000, 100] {
            assert_eq!(m.push(v), None);
        }
        // fenêtre pleine [100, 3000, 3000, 100, 2500] → médiane 2500
        assert_eq!(m.push(2500), Some(2500));
        // un pic isolé ne déclenche pas
        let mut m = SlowMonitor::new(2000);
        for v in [100, 100, 9000, 100, 100] {
            assert_eq!(m.push(v), None);
        }
        assert_eq!(SlowMonitor::new(0).push(99_999), None);
    }

    #[test]
    fn vram_need() {
        // f16 : 1549 + 700 = 2249 Mo < 3000 → 3000
        assert_eq!(vram_needed_mb(1549 * MIB, 3000), 3000);
        assert_eq!(vram_needed_mb(1549 * MIB, 0), 2249);
    }

    #[test]
    fn threads() {
        assert_eq!(default_cpu_threads(6), 6);
        assert!((1..=8).contains(&default_cpu_threads(0)));
    }

    #[test]
    fn postprocess_pipeline() {
        let vocab = VocabSnapshot {
            prompt: "Sooatek, Tsiaro, Milo, Symfony.".into(),
            words: vec![],
            personnels: 0,
            replacements: vec![Replacement { from: "soatek".into(), to: "Sooatek".into() }],
        };
        let (t, r) = postprocess(" Je travaille chez Soatek. ", 0.01, &vocab.prompt, &vocab, false, false);
        assert_eq!(t.as_deref(), Some("Je travaille chez Sooatek."));
        assert!(r.is_none());
        let (t, r) = postprocess("Merci.", 0.95, &vocab.prompt, &vocab, true, false);
        assert!(t.is_none() && r.unwrap().contains("pas de parole"));
        let (t, _) = postprocess("Sous-titres réalisés par la communauté d'Amara.org", 0.1, "", &vocab, false, false);
        assert!(t.is_none());
        // Pause d'hésitation : le point final ajouté par Whisper est retiré.
        let (t, _) = postprocess("Je pense que.", 0.01, "", &vocab, false, false);
        assert_eq!(t.as_deref(), Some("Je pense que"));
        // Coupe forcée : point retiré quel que soit le dernier mot.
        let (t, _) = postprocess("Nous avons livré la version.", 0.01, "", &vocab, false, true);
        assert_eq!(t.as_deref(), Some("Nous avons livré la version"));
        // Vraie formule de fin de mail : jamais jetée.
        let (t, _) = postprocess("Merci de votre attention.", 0.4, "", &vocab, true, false);
        assert_eq!(t.as_deref(), Some("Merci de votre attention."));
    }

    #[test]
    fn missing_models_give_unavailable() {
        let dir = tmp("engine-missing");
        let settings = EngineSettings { prefer_gpu: false, ..Default::default() };
        let err = OfflineEngine::load(&settings, &dir.join("models"), true).err().expect("doit échouer");
        assert!(format!("{err:#}").contains("introuvable"), "{err:#}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crash_marker_forces_cpu_once() {
        let dir = tmp("engine-marker");
        // Marqueur d'un processus mort (PID impossible) : détecté une fois puis retiré.
        let dead = dir.join(format!("{GPU_MARKER}-4294967290"));
        std::fs::write(&dead, b"4294967290").unwrap();
        // Marqueur du processus courant (inférence en cours ici) : ignoré.
        let mine = dir.join(format!("{GPU_MARKER}-{}", std::process::id()));
        std::fs::write(&mine, b"").unwrap();
        let core = Core::new(EngineSettings::default(), dir.join("models"), false);
        let why = core.why_not_gpu().expect("marqueur détecté");
        assert!(why.contains("arrêté pendant une transcription GPU"), "{why}");
        assert!(!dead.exists());
        assert!(mine.exists());
        assert!(core.why_not_gpu().is_none());
        // Ancien format sans PID : traité comme un arrêt brutal.
        std::fs::write(dir.join(GPU_MARKER), b"").unwrap();
        assert!(core.why_not_gpu().is_some());
        assert_eq!(marker_pid("gpu-en-cours-12"), Some(12));
        assert_eq!(marker_pid("autre"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_retry_only_after_vram_fallback() {
        let dir = tmp("engine-retry");
        let settings = EngineSettings { cpu_model: "absent.bin".into(), ..Default::default() };
        let mut core = Core::new(settings, dir.join("models"), false);
        // Repli « GPU trop occupé » : pas de retour automatique (le modèle GPU absent le prouverait
        // par un état Unavailable si une tentative avait lieu).
        core.to_cpu("GPU trop occupé".into(), FallbackKind::Other);
        let before = core.state.clone();
        core.maybe_auto_retry();
        assert_eq!(core.state, before);
        // Repli VRAM mais écoute active : pas de tentative non plus.
        core.fallback_kind = Some(FallbackKind::Vram);
        core.listening = true;
        core.maybe_auto_retry();
        assert_eq!(core.state, before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_reports_unavailable_and_shuts_down() {
        let dir = tmp("engine-handle");
        let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
        let (_seg_tx, seg_rx) = crossbeam_channel::bounded::<SpeechSegment>(16);
        let (out_tx, _out_rx) = crossbeam_channel::unbounded();
        let settings = EngineSettings { prefer_gpu: false, ..Default::default() };
        let h = EngineHandle::spawn(
            settings,
            dir.join("models"),
            Arc::new(VocabSnapshot::default()),
            seg_rx,
            out_tx,
            EventSink::detached(ev_tx),
        )
        .unwrap();
        let first = ev_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(first, AppEvent::Engine(EngineEvent::Backend(BackendState::Loading))));
        let second = ev_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(
            matches!(second, AppEvent::Engine(EngineEvent::Backend(BackendState::Unavailable { .. }))),
            "{second:?}"
        );
        h.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dictee_malgache_sans_modele_reste_en_francais() {
        let dir = tmp("engine-mg");
        let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
        let (_seg_tx, seg_rx) = crossbeam_channel::bounded::<SpeechSegment>(16);
        let (out_tx, _out_rx) = crossbeam_channel::unbounded();
        let settings = EngineSettings { prefer_gpu: false, dictation_language: "mg".into(), ..Default::default() };
        let h = EngineHandle::spawn(settings, dir.join("models"), Arc::new(VocabSnapshot::default()), seg_rx, out_tx, EventSink::detached(ev_tx)).unwrap();
        // Démarrage en malgache, modèle absent : Loading, puis langue effective française avec l'erreur.
        let next_mode = || loop {
            match ev_rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                AppEvent::Engine(EngineEvent::DictationMode { malagasy, error }) => return (malagasy, error),
                _ => continue,
            }
        };
        let (mg, err) = next_mode();
        assert!(!mg);
        assert!(err.as_deref().is_some_and(|e| e.contains("introuvable")), "{err:?}");
        assert!(!crate::malgache::dictation_is_malagasy());
        h.set_dictation_mode(false);
        assert_eq!(next_mode(), (false, None));
        h.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn voie_par_defaut_whisper_hors_dictee() {
        // Sans modèle malgache chargé, la dictée reste sur Whisper même si la voie est « Dictee ».
        let core = Core::new(EngineSettings { dictation_language: "mg".into(), ..Default::default() }, PathBuf::from("absent"), true);
        assert!(!core.mg_on && core.mg.is_none());
    }

    /// Une passe d'aperçu périmée s'arrête vite et ne change rien à la transcription suivante.
    #[test]
    #[ignore = "nécessite les modèles et une carte graphique"]
    fn apercu_interrompu_puis_phrase_finale_identique() {
        let wav = std::env::var_os("SOOAVOICE_TEST_WAV").map(PathBuf::from).expect("SOOAVOICE_TEST_WAV");
        let samples = crate::audio::load_wav_16k_mono(&wav).unwrap();
        let samples = samples[..samples.len().min(SAMPLE_RATE as usize * 18)].to_vec();
        let vocab = VocabSnapshot::default();
        let mut core = Core::new(EngineSettings::default(), models_dir(), false);
        core.init();
        assert_eq!(core.active(), Some(BackendKind::Gpu), "{}", core.state.label());
        core.transcribe(&samples, &vocab, false, false, Voie::Dictee).unwrap(); // échauffement
        let avant = core.transcribe(&samples, &vocab, false, false, Voie::Dictee).unwrap();

        let a = Apercu::new(true);
        let demande = |a: &Apercu| Demande { phrase: a.phrase(), samples: samples.clone(), prise: Instant::now() };
        let t0 = Instant::now();
        let entier = core.apercu(&demande(&a), &vocab, &a).unwrap().expect("aperçu");
        let complet = t0.elapsed();
        assert!(!entier.is_empty());

        let d = demande(&a);
        let b = a.clone();
        let fin = std::thread::spawn(move || {
            std::thread::sleep(complet / 3);
            b.phrase_close();
            Instant::now()
        });
        assert!(core.apercu(&d, &vocab, &a).is_err(), "passe interrompue");
        let retard = fin.join().unwrap().elapsed();
        eprintln!("passe complète {complet:?}, arrêt {retard:?} après la fin de la phrase");
        assert!(retard < complet / 2, "{retard:?} pour une passe de {complet:?}");

        let apres = core.transcribe(&samples, &vocab, false, false, Voie::Dictee).unwrap();
        assert_eq!(avant.text, apres.text);
        assert_eq!(core.active(), Some(BackendKind::Gpu), "une interruption n'est pas une panne");
    }

    /// Test d'intégration avec les vrais modèles (%LOCALAPPDATA%\Sooavoice\models) et un WAV
    /// de test : `cargo test --release -- --ignored engine_real`.
    #[test]
    #[ignore]
    fn engine_real_models() {
        let wav = std::env::var_os("SOOAVOICE_TEST_WAV")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/tts/onecore-julie_01.wav"));
        let samples = crate::audio::load_wav_16k_mono(&wav).unwrap();
        let vocab = VocabSnapshot::default();
        for force_cpu in [false, true] {
            // `SOOAVOICE_TEST_SLOW_MS=0` : priorité à la qualité (carte gardée même lente).
            let mut settings = EngineSettings::default();
            if let Some(ms) = std::env::var("SOOAVOICE_TEST_SLOW_MS").ok().and_then(|v| v.parse().ok()) {
                settings.gpu_slow_ms = ms;
            }
            let mut e = OfflineEngine::load(&settings, &models_dir(), force_cpu).unwrap();
            let t = e.transcribe(&samples, &vocab).unwrap();
            eprintln!("{:?} {:?} {} ms : {}", e.backend_state(), t.backend, t.inference_ms, t.text);
            assert!(!t.text.is_empty());
        }
    }
}

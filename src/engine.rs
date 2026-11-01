//! Moteur de transcription : Whisper (whisper.cpp via whisper-rs), GPU CUDA si possible,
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
const NO_SPEECH_REJECT: f32 = 0.6;
const NO_SPEECH_MAX_WORDS: usize = 3;
/// Nombre d'inférences GPU prises en compte pour détecter un GPU trop occupé.
const SLOW_WINDOW: usize = 5;
/// Tentative automatique de retour au GPU après ce délai d'inactivité en mode CPU.
const AUTO_RETRY_IDLE: Duration = Duration::from_secs(600);
/// Nom du marqueur posé autour de chaque inférence GPU (détection d'un abort de ggml).
const GPU_MARKER: &str = "gpu-en-cours";

/// Dossier des modèles : %LOCALAPPDATA%\Sooavoice\models.
pub fn models_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Sooavoice").join("models")
}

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
            Backend::Gpu => "GPU (CUDA)",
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
    pub is_gpu: bool,
    pub free_bytes: u64,
    pub total_bytes: u64,
}

/// Liste les périphériques ggml (backends compilés statiquement : CPU, CUDA...).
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
                is_gpu: sys::ggml_backend_dev_type(dev)
                    == sys::ggml_backend_dev_type_GGML_BACKEND_DEVICE_TYPE_GPU,
                free_bytes: free as u64,
                total_bytes: total as u64,
            });
        }
    }
    out
}

/// Résultat de la sonde GPU.
#[derive(Debug, Clone)]
pub struct GpuProbe {
    pub name: String,
    pub free_mb: u64,
    pub total_mb: u64,
}

/// None si pas de GPU NVIDIA / pilote, ou binaire compilé sans CUDA.
/// Écart à l'architecture : la sonde passe par ggml (cudaMemGetInfo) et non par NVML, ce qui
/// évite une dépendance (nvml-wrapper) ; la VRAM libre lue est la même.
pub fn probe_gpu() -> Option<GpuProbe> {
    if !cfg!(feature = "cuda") {
        return None;
    }
    list_devices().into_iter().find(|d| d.is_gpu).map(|d| GpuProbe {
        name: d.description,
        free_mb: d.free_bytes / MIB,
        total_mb: d.total_bytes / MIB,
    })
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

fn run_full(state: &mut WhisperState, samples: &[f32], opts: &DecodeOptions, language: &str) -> Result<RawOutput> {
    let input = pad_min(samples);
    let fp = full_params(opts, language, input.len());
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
        // Un état par appel : simple, le coût de création est inclus dans les mesures du socle.
        let mut state = self.ctx.create_state().map_err(|e| anyhow!("create_state : {e:?}"))?;
        let out = run_full(&mut state, samples, opts, "fr")?;
        Ok((out.text, out.no_speech))
    }
}

fn load_context(model: &Path, use_gpu: bool, flash_attn: bool) -> Result<WhisperContext> {
    if !model.exists() {
        bail!("modèle introuvable : {} (lancer scripts\\fetch-models.ps1)", model.display());
    }
    let mut params = WhisperContextParameters::default();
    params.use_gpu(use_gpu).flash_attn(flash_attn).gpu_device(0);
    let path = model.to_str().context("chemin de modèle non UTF-8")?;
    WhisperContext::new_with_params(path, params).map_err(|e| anyhow!("whisper_init : {e:?}"))
}

/// VRAM nécessaire (Mo) : le maximum entre le réglage et taille du modèle + marge.
pub fn vram_needed_mb(model_bytes: u64, min_free_vram_mb: u32) -> u64 {
    ((model_bytes + VRAM_MARGIN_BYTES) / MIB).max(min_free_vram_mb as u64)
}

/// Vérifie qu'un GPU existe avec assez de VRAM libre pour le modèle.
fn gpu_check(model: &Path, min_free_vram_mb: u32) -> std::result::Result<GpuProbe, String> {
    if !cfg!(feature = "cuda") {
        return Err("binaire compilé sans CUDA".into());
    }
    let size = std::fs::metadata(model)
        .map(|m| m.len())
        .map_err(|e| format!("modèle GPU illisible ({}) : {e}", model.display()))?;
    let Some(gpu) = probe_gpu() else {
        return Err("aucun GPU CUDA détecté".into());
    };
    let need = vram_needed_mb(size, min_free_vram_mb);
    if gpu.free_mb < need {
        return Err(format!(
            "VRAM insuffisante sur {} : {} Mo libres, {} Mo nécessaires",
            gpu.name, gpu.free_mb, need
        ));
    }
    Ok(gpu)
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

    fn run(&mut self, samples: &[f32], prompt: &str, language: &str) -> Result<(RawOutput, String)> {
        let fitted = self.prompt_for(prompt);
        self.opts.prompt = (!fitted.is_empty()).then(|| fitted.clone());
        let out = run_full(&mut self.state, samples, &self.opts, language)?;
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
        }
    }

    fn model_path(&self, p: &Path) -> PathBuf {
        if p.is_absolute() { p.to_path_buf() } else { self.models_dir.join(p) }
    }

    fn marker_path(&self) -> Option<PathBuf> {
        self.models_dir.parent().map(|d| d.join(GPU_MARKER))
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

    /// Chargement initial (ou « Réessayer le GPU ») : GPU si possible, sinon CPU (§2.4).
    fn init(&mut self) {
        if let Some(reason) = self.why_not_gpu() {
            self.to_cpu(reason);
            return;
        }
        match self.load_gpu() {
            Ok(name) => {
                self.slow.reset();
                self.set_state(BackendState::Gpu { device_name: name });
            }
            Err(reason) => self.to_cpu(reason),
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
        if let Some(m) = self.marker_path()
            && m.exists()
        {
            // Une seule fois : le marqueur est retiré, le prochain démarrage retentera le GPU.
            let _ = std::fs::remove_file(&m);
            return Some(
                "arrêt brutal pendant une inférence GPU au lancement précédent (erreur CUDA probable)"
                    .into(),
            );
        }
        None
    }

    fn load_gpu(&mut self) -> std::result::Result<String, String> {
        if let Some(m) = &self.gpu {
            return Ok(m.device_name.clone());
        }
        let path = self.model_path(&self.settings.gpu_model);
        let probe = gpu_check(&path, self.settings.min_free_vram_mb)?;
        let mut model = Model::load(&path, BackendKind::Gpu, &self.settings, probe.name.clone())
            .map_err(|e| format!("échec init CUDA : {e:#}"))?;
        // Segment de chauffe (1 s de silence) : premier appel CUDA plus lent, et vérifie que tout marche.
        let silence = vec![0.0f32; SAMPLE_RATE as usize];
        let lang = self.settings.language.clone();
        model
            .run(&silence, "", &lang)
            .map_err(|e| format!("échec de l'inférence de chauffe GPU : {e:#}"))?;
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
    fn to_cpu(&mut self, reason: String) {
        self.gpu = None;
        match self.load_cpu() {
            Ok(()) => self.set_state(BackendState::CpuFallback { reason }),
            Err(e) => self.set_state(BackendState::Unavailable {
                reason: format!("{reason} ; modèle CPU indisponible : {e:#}"),
            }),
        }
    }

    fn retry_gpu(&mut self) {
        self.force_cpu = false;
        self.init();
    }

    fn set_force_cpu(&mut self, on: bool) {
        if on == self.force_cpu {
            return;
        }
        self.force_cpu = on;
        if on {
            self.to_cpu("CPU demandé".into());
        } else {
            self.init();
        }
    }

    /// Mode CPU de secours, inactif depuis longtemps et VRAM disponible : retour au GPU.
    fn maybe_auto_retry(&mut self) {
        if self.force_cpu || !self.settings.prefer_gpu || self.active() == Some(BackendKind::Gpu) {
            return;
        }
        let path = self.model_path(&self.settings.gpu_model);
        if gpu_check(&path, self.settings.min_free_vram_mb).is_ok() {
            self.init();
        }
    }

    fn run_model(&mut self, kind: BackendKind, samples: &[f32], prompt: &str) -> Result<(RawOutput, String)> {
        let lang = self.settings.language.clone();
        let marker = (kind == BackendKind::Gpu).then(|| self.marker_path()).flatten();
        let model = match kind {
            BackendKind::Gpu => self.gpu.as_mut(),
            BackendKind::Cpu => self.cpu.as_mut(),
        }
        .context("aucun modèle chargé")?;
        if let Some(m) = &marker {
            let _ = std::fs::write(m, b"");
        }
        let r = model.run(samples, prompt, &lang);
        if let Some(m) = &marker {
            let _ = std::fs::remove_file(m);
        }
        r
    }

    /// Transcrit un segment avec le backend actif ; erreur GPU → bascule CPU et nouvel essai ;
    /// GPU trop lent → bascule CPU pour les segments suivants.
    fn transcribe(&mut self, samples: &[f32], vocab: &VocabSnapshot) -> Result<CoreOutput> {
        let prompt = if self.settings.use_prompt { vocab.prompt.clone() } else { String::new() };
        let Some(mut kind) = self.active() else {
            bail!("moteur indisponible : {:?}", self.state);
        };
        let t0 = Instant::now();
        let mut res = self.run_model(kind, samples, &prompt);
        if let Err(e) = &res
            && kind == BackendKind::Gpu
        {
            let msg = format!("erreur GPU pendant la transcription : {e:#}");
            self.to_cpu(msg);
            kind = BackendKind::Cpu;
            res = self.run_model(kind, samples, &prompt);
        }
        let inference_ms = t0.elapsed().as_millis().min(u32::MAX as u128) as u32;
        let (raw, fitted) = res?;

        if kind == BackendKind::Gpu
            && let Some(med) = self.slow.push(inference_ms)
        {
            self.to_cpu(format!("GPU trop occupé (médiane {med} ms sur {SLOW_WINDOW} phrases)"));
        }

        let (text, discard_reason) = postprocess(&raw.text, raw.no_speech, &fitted, vocab);
        Ok(CoreOutput { text, raw_text: raw.text, discard_reason, inference_ms, backend: kind })
    }
}

/// Post-traitement d'une sortie brute : rejet « pas de parole », nettoyage, remplacements.
/// Renvoie (texte final, raison du rejet).
pub fn postprocess(
    raw: &str,
    no_speech: f32,
    prompt: &str,
    vocab: &VocabSnapshot,
) -> (Option<String>, Option<String>) {
    if should_reject(no_speech, raw) {
        return (None, Some(format!("pas de parole (no_speech = {no_speech:.2})")));
    }
    match vocab::clean_transcript(raw, prompt) {
        None => (None, Some("vide ou hallucination après nettoyage".into())),
        Some(clean) => (Some(vocab::apply_replacements(&clean, &vocab.replacements)), None),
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
        }
    }

    /// Durée de chargement du modèle actif.
    pub fn load_time(&self) -> Option<Duration> {
        match self.core.active()? {
            BackendKind::Gpu => self.core.gpu.as_ref().map(|m| m.load_time),
            BackendKind::Cpu => self.core.cpu.as_ref().map(|m| m.load_time),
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
            None => None,
        };
        model.map(|m| m.prompt_for(&vocab.prompt)).unwrap_or_default()
    }

    /// Texte final dans `text` ; segment jeté (silence, hallucination) → `text` vide.
    pub fn transcribe(&mut self, samples_16k: &[f32], vocab: &VocabSnapshot) -> Result<Transcript> {
        let start = Instant::now();
        let out = self.core.transcribe(samples_16k, vocab)?;
        Ok(Transcript {
            segment_id: 0,
            origin: AudioOrigin::Microphone,
            text: out.text.unwrap_or_default(),
            raw_text: out.raw_text,
            speech_end_at: start,
            detected_at: start,
            transcribed_at: Instant::now(),
            audio_ms: audio_ms(samples_16k.len()),
            inference_ms: out.inference_ms,
            backend: out.backend,
        })
    }
}

fn audio_ms(n_samples: usize) -> u32 {
    (n_samples as u64 * 1000 / SAMPLE_RATE as u64).min(u32::MAX as u64) as u32
}

// ------------------------------------------------------------------ thread moteur

enum Cmd {
    UpdateVocab(Arc<VocabSnapshot>),
    RetryGpu,
    ForceCpu(bool),
    Shutdown,
}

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
        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded::<Cmd>();
        let thread = std::thread::Builder::new()
            .name("sv-engine".into())
            .spawn(move || engine_thread(settings, models_dir, vocab, segments, out, events, cmd_rx))
            .context("création du thread sv-engine")?;
        Ok(Self { cmd: cmd_tx, thread: Some(thread) })
    }

    /// Pris en compte à partir du segment suivant.
    pub fn update_vocab(&self, vocab: Arc<VocabSnapshot>) {
        let _ = self.cmd.send(Cmd::UpdateVocab(vocab));
    }

    /// Nouvelle tentative GPU (menu « Réessayer le GPU »).
    pub fn retry_gpu(&self) {
        let _ = self.cmd.send(Cmd::RetryGpu);
    }

    /// Forcer le CPU (banc `--cpu`).
    pub fn force_cpu(&self, on: bool) {
        let _ = self.cmd.send(Cmd::ForceCpu(on));
    }

    /// Arrête le thread (le segment en cours d'inférence est terminé, les suivants abandonnés).
    pub fn shutdown(mut self) {
        let _ = self.cmd.send(Cmd::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        let _ = self.cmd.send(Cmd::Shutdown);
    }
}

fn engine_thread(
    settings: EngineSettings,
    models_dir: PathBuf,
    mut vocab: Arc<VocabSnapshot>,
    segments: Receiver<SpeechSegment>,
    out: Sender<Transcript>,
    events: EventSink,
    cmd_rx: Receiver<Cmd>,
) {
    let emit = |e: EngineEvent| events.send(AppEvent::Engine(e));
    let flush = |core: &mut Core| {
        if let Some(s) = core.take_state_change() {
            emit(EngineEvent::Backend(s));
        }
    };
    let mut core = Core::new(settings, models_dir, false);
    emit(EngineEvent::Backend(BackendState::Loading));
    core.init();
    flush(&mut core);
    let mut last_activity = Instant::now();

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
            Cmd::Shutdown => return false,
        }
        true
    };

    loop {
        // Les commandes passent avant le segment suivant (vocabulaire à jour, arrêt).
        while let Ok(cmd) = cmd_rx.try_recv() {
            if !apply(&mut core, &mut vocab, cmd) {
                return;
            }
            flush(&mut core);
        }

        crossbeam_channel::select! {
            recv(cmd_rx) -> cmd => match cmd {
                Ok(cmd) => {
                    if !apply(&mut core, &mut vocab, cmd) {
                        return;
                    }
                    flush(&mut core);
                }
                Err(_) => return,
            },
            recv(segments) -> seg => {
                let Ok(seg) = seg else { return };
                last_activity = Instant::now();
                emit(EngineEvent::Busy { segment_id: seg.id });
                match core.transcribe(&seg.samples, &vocab) {
                    Ok(o) => {
                        flush(&mut core);
                        match o.text {
                            Some(text) => {
                                let _ = out.send(Transcript {
                                    segment_id: seg.id,
                                    origin: seg.origin,
                                    text,
                                    raw_text: o.raw_text,
                                    speech_end_at: seg.speech_end_at,
                                    detected_at: seg.detected_at,
                                    transcribed_at: Instant::now(),
                                    audio_ms: audio_ms(seg.samples.len()),
                                    inference_ms: o.inference_ms,
                                    backend: o.backend,
                                });
                            }
                            None => emit(EngineEvent::Discarded {
                                segment_id: seg.id,
                                reason: o.discard_reason.unwrap_or_default(),
                            }),
                        }
                    }
                    Err(e) => {
                        flush(&mut core);
                        emit(EngineEvent::Error(format!("segment {} : {e:#}", seg.id)));
                    }
                }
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
    use super::*;
    use crate::types::Replacement;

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
        assert!(should_reject(0.61, "oui oui"));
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
            replacements: vec![Replacement { from: "soatek".into(), to: "Sooatek".into() }],
        };
        let (t, r) = postprocess(" Je travaille chez Soatek. ", 0.01, &vocab.prompt, &vocab);
        assert_eq!(t.as_deref(), Some("Je travaille chez Sooatek."));
        assert!(r.is_none());
        let (t, r) = postprocess("Merci.", 0.95, &vocab.prompt, &vocab);
        assert!(t.is_none() && r.unwrap().contains("pas de parole"));
        let (t, _) = postprocess("Sous-titres réalisés par la communauté d'Amara.org", 0.1, "", &vocab);
        assert!(t.is_none());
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
        std::fs::write(dir.join(GPU_MARKER), b"").unwrap();
        let core = Core::new(EngineSettings::default(), dir.join("models"), false);
        let why = core.why_not_gpu().expect("marqueur détecté");
        assert!(why.contains("arrêt brutal"));
        assert!(!dir.join(GPU_MARKER).exists());
        assert!(core.why_not_gpu().is_none());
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

    /// Test d'intégration avec les vrais modèles (%LOCALAPPDATA%\Sooavoice\models) et un WAV
    /// de test : `cargo test --release -- --ignored engine_real`.
    #[test]
    #[ignore]
    fn engine_real_models() {
        let wav = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/tts/onecore-julie_01.wav");
        let samples = crate::audio::load_wav_16k_mono(&wav).unwrap();
        let vocab = VocabSnapshot::default();
        for force_cpu in [false, true] {
            let mut e = OfflineEngine::load(&EngineSettings::default(), &models_dir(), force_cpu).unwrap();
            let t = e.transcribe(&samples, &vocab).unwrap();
            eprintln!("{:?} {:?} {} ms : {}", e.backend_state(), t.backend, t.inference_ms, t.text);
            assert!(!t.text.is_empty());
        }
    }
}

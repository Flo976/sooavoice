//! Moteur de transcription : Whisper (whisper.cpp via whisper-rs), GPU CUDA si possible,
//! sinon modèle plus petit sur CPU (repli automatique, signalé à l'appelant).

use anyhow::{Context, Result, anyhow};
use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

/// Modèle GPU par défaut.
pub const GPU_MODEL: &str = "ggml-large-v3-turbo.bin";
/// Modèle CPU de secours par défaut.
pub const CPU_MODEL: &str = "ggml-small-q5_1.bin";
/// VRAM libre exigée en plus de la taille du modèle (tampons de calcul, cache KV).
const VRAM_MARGIN_BYTES: u64 = 700 * 1024 * 1024;

/// Dossier des modèles : %LOCALAPPDATA%\Sooavoice\models.
pub fn models_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Sooavoice").join("models")
}

/// Backend effectivement utilisé.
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
        let gpu_model = req
            .gpu_model
            .clone()
            .unwrap_or_else(|| models_dir().join(GPU_MODEL));
        let cpu_model = req
            .cpu_model
            .clone()
            .unwrap_or_else(|| models_dir().join(CPU_MODEL));

        let fa_cpu = req.flash_attn.unwrap_or(false);
        let fa_gpu = req.flash_attn.unwrap_or(true);
        if req.force_cpu {
            return Self::load_with(&cpu_model, false, fa_cpu, Backend::Cpu, None);
        }

        let reason = match gpu_check(&gpu_model) {
            Ok(()) => match Self::load_with(&gpu_model, true, fa_gpu, Backend::Gpu, None) {
                Ok(e) => return Ok(e),
                Err(e) => format!("échec du chargement GPU : {e:#}"),
            },
            Err(why) => why,
        };
        Self::load_with(
            &cpu_model,
            false,
            fa_cpu,
            Backend::CpuFallback,
            Some(reason),
        )
    }

    fn load_with(
        model: &Path,
        use_gpu: bool,
        flash_attn: bool,
        backend: Backend,
        fallback_reason: Option<String>,
    ) -> Result<Self> {
        if !model.exists() {
            return Err(anyhow!(
                "modèle introuvable : {} (lancer scripts\\fetch-models.ps1)",
                model.display()
            ));
        }
        let mut params = WhisperContextParameters::default();
        params.use_gpu(use_gpu).flash_attn(flash_attn).gpu_device(0);
        let t0 = Instant::now();
        let path = model.to_str().context("chemin de modèle non UTF-8")?;
        let ctx = WhisperContext::new_with_params(path, params)
            .map_err(|e| anyhow!("whisper_init : {e:?}"))?;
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

    /// Transcrit un segment audio (f32 mono 16 kHz) en français, sans horodatage.
    pub fn transcribe(&self, samples: &[f32], opts: &DecodeOptions) -> Result<String> {
        // Un état par appel : simple et sans fuite d'historique entre phrases.
        let mut state = self
            .ctx
            .create_state()
            .map_err(|e| anyhow!("create_state : {e:?}"))?;
        let strategy = if opts.beam_size > 1 {
            SamplingStrategy::BeamSearch {
                beam_size: opts.beam_size,
                patience: -1.0,
            }
        } else {
            SamplingStrategy::Greedy { best_of: 1 }
        };
        let mut fp = FullParams::new(strategy);
        fp.set_language(Some("fr"));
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
        if let Some(p) = opts.prompt.as_deref().filter(|p| !p.trim().is_empty()) {
            fp.set_initial_prompt(p);
        }

        // Whisper travaille sur des fenêtres de 30 s ; en dessous d'1 s il hallucine plus
        // facilement : on complète par du silence jusqu'à 1,1 s.
        let min_len = (super::audio::WHISPER_SAMPLE_RATE as usize * 11) / 10;
        let padded;
        let input = if samples.len() < min_len {
            padded = {
                let mut v = samples.to_vec();
                v.resize(min_len, 0.0);
                v
            };
            &padded[..]
        } else {
            samples
        };

        let audio_ctx = match opts.audio_ctx {
            0 => 0,
            n if n > 0 => n.min(1500),
            // automatique : 50 trames/s + 1 s de marge, arrondi au multiple de 64 supérieur
            // automatique : 50 trames/s + 2 s de marge, au moins 512 trames (~10 s :
            // en dessous, le WER du modèle small se dégrade et des boucles apparaissent),
            // arrondi au multiple de 64 supérieur
            _ => {
                let frames = (input.len() as i32 * 50 / 16_000 + 100).max(512);
                ((frames + 63) / 64 * 64).min(1500)
            }
        };
        fp.set_audio_ctx(audio_ctx);

        state
            .full(fp, input)
            .map_err(|e| anyhow!("whisper_full : {e:?}"))?;
        let mut text = String::new();
        for seg in state.as_iter() {
            text.push_str(&seg.to_str_lossy().map_err(|e| anyhow!("{e:?}"))?);
        }
        Ok(text.trim().to_string())
    }
}

/// Vérifie qu'un GPU ggml existe avec assez de VRAM libre pour le modèle.
fn gpu_check(model: &Path) -> std::result::Result<(), String> {
    if !cfg!(feature = "cuda") {
        return Err("binaire compilé sans CUDA".into());
    }
    let need = std::fs::metadata(model)
        .map(|m| m.len())
        .map_err(|e| format!("modèle GPU illisible ({}) : {e}", model.display()))?
        + VRAM_MARGIN_BYTES;
    let gpus: Vec<Device> = list_devices().into_iter().filter(|d| d.is_gpu).collect();
    let Some(gpu) = gpus.first() else {
        return Err("aucun GPU CUDA détecté".into());
    };
    if gpu.free_bytes < need {
        return Err(format!(
            "VRAM insuffisante sur {} : {} Mio libres, {} Mio nécessaires",
            gpu.description,
            gpu.free_bytes / (1024 * 1024),
            need / (1024 * 1024)
        ));
    }
    Ok(())
}

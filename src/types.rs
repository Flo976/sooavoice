//! Types partagés entre tous les modules. Toute modification passe par l'intégrateur.
//! Copie conforme de docs/ARCHITECTURE.md §4.1 (créée par l'agent audio-vad car le lot 0 manquait).
#![allow(dead_code)] // contrat partagé : certains types ne servent qu'à des modules pas encore branchés

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Fréquence d'échantillonnage attendue par Whisper et Silero.
pub const SAMPLE_RATE: u32 = 16_000;

// ---------------------------------------------------------------- audio

/// Identifiant stable d'un périphérique d'entrée (chaîne de `cpal::DeviceId`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceId(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputDeviceInfo {
    pub id: DeviceId,
    pub name: String,
    pub is_default: bool,
}

/// Source de capture. `Loopback` est réservé à la v2 (réunion) et non implémenté au MVP.
#[derive(Debug, Clone, PartialEq)]
pub enum CaptureSource {
    /// `None` = périphérique par défaut de Windows, suivi s'il change.
    Microphone(Option<DeviceId>),
    /// Rejoue un WAV (banc `--replay`) ; `realtime` = au rythme réel pour mesurer la latence.
    WavFile { path: PathBuf, realtime: bool },
    /// v2 : capture de la sortie audio (WASAPI loopback). Non implémenté au MVP.
    Loopback(Option<DeviceId>),
}

/// Origine d'un segment (la v2 distinguera « moi » et « les autres »).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioOrigin {
    Microphone,
    Loopback,
}

/// Segment de parole découpé par le VAD, mono 16 kHz f32 dans [-1, 1].
#[derive(Debug, Clone)]
pub struct SpeechSegment {
    /// Croissant, unique pour la durée du processus.
    pub id: u64,
    pub samples: Vec<f32>,
    pub origin: AudioOrigin,
    /// Instant du dernier échantillon voisé.
    pub speech_end_at: Instant,
    /// Instant où la pause a été confirmée (min_silence atteint) ou la coupe forcée faite.
    /// Point de départ du critère de latence < 1 s.
    pub detected_at: Instant,
    /// Vrai si coupé par `max_segment_ms` et non par une pause.
    pub forced_cut: bool,
}

#[derive(Debug, Clone)]
pub enum AudioEvent {
    /// Flux ouvert sur ce périphérique.
    Started(InputDeviceInfo),
    /// Écoute arrêtée normalement.
    Stopped,
    /// Micro débranché / plus de données ; le thread audio retente seul.
    DeviceLost { reason: String },
    /// Échec d'ouverture (accès refusé, format…), pas de nouvelle tentative automatique.
    Error(String),
    /// Début / fin de parole détectés (pour l'animation du bouton, facultatif).
    Speech(bool),
}

// ---------------------------------------------------------------- moteur

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackendKind {
    Gpu,
    Cpu,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BackendState {
    Loading,
    Gpu { device_name: String },
    CpuFallback { reason: String },
    Unavailable { reason: String },
}

/// Résultat final d'un segment, après nettoyage et remplacements, SANS espace de jonction.
#[derive(Debug, Clone)]
pub struct Transcript {
    pub segment_id: u64,
    pub origin: AudioOrigin,
    /// Texte final à taper.
    pub text: String,
    /// Sortie brute de Whisper (banc, débogage).
    pub raw_text: String,
    pub speech_end_at: Instant,
    pub detected_at: Instant,
    pub transcribed_at: Instant,
    pub audio_ms: u32,
    pub inference_ms: u32,
    pub backend: BackendKind,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    Backend(BackendState),
    /// Un segment est en cours de transcription.
    Busy { segment_id: u64 },
    /// File vide.
    Idle,
    /// Segment jeté (vide, hallucination, trop court) — pour le banc et les logs.
    Discarded { segment_id: u64, reason: String },
    Error(String),
}

/// Vocabulaire compilé, partagé en lecture par le moteur.
#[derive(Debug, Clone, Default)]
pub struct VocabSnapshot {
    /// Texte passé à `set_initial_prompt` (vide = pas de prompt).
    pub prompt: String,
    pub words: Vec<String>,
    pub replacements: Vec<Replacement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replacement {
    /// Forme mal transcrite, comparée sans tenir compte de la casse, sur mots entiers.
    #[serde(rename = "de")]
    pub from: String,
    /// Bonne forme, insérée telle quelle.
    #[serde(rename = "vers")]
    pub to: String,
}

// ---------------------------------------------------------------- sortie / Windows

/// Fenêtre au premier plan au moment de l'injection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    /// HWND en entier (HWND n'est pas Send).
    pub hwnd: isize,
    pub pid: u32,
    /// Nom de l'exécutable, ex. "WINWORD.EXE" ; "" si inconnu.
    pub process_name: String,
    /// `Some(true)` si le processus cible est élevé (admin), `None` si indéterminable.
    pub elevated: Option<bool>,
}

/// Dernière injection réussie, pour décider de l'espace / de la majuscule de la suivante.
#[derive(Debug, Clone)]
pub struct LastInjection {
    pub hwnd: isize,
    pub at: Instant,
    pub last_char: Option<char>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InjectOutcome {
    /// Tapé par SendInput Unicode.
    Typed { utf16_units: usize },
    /// Collé via le presse-papiers.
    Pasted,
    /// Cible élevée (UIPI) : texte laissé dans le presse-papiers.
    BlockedElevated,
    /// Modificateurs toujours enfoncés : texte laissé dans le presse-papiers.
    ModifiersHeld,
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum OutputEvent {
    Injected {
        segment_id: u64,
        app: String,
        outcome: InjectOutcome,
        /// detected_at → fin de l'injection : le critère « < 1 s ».
        latency_ms: u32,
    },
}

// ---------------------------------------------------------------- historique

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Horodatage local ISO 8601 avec fuseau.
    pub at: chrono::DateTime<chrono::Local>,
    /// Exécutable cible, ex. "chrome.exe".
    pub app: String,
    pub text: String,
    /// Vrai si le texte a bien été tapé/collé (faux : bloqué, laissé dans le presse-papiers).
    pub delivered: bool,
    pub latency_ms: u32,
    pub backend: BackendKind,
}

// ---------------------------------------------------------------- UI / événements

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenState {
    Off,
    Listening,
    Transcribing,
}

/// État affiché par l'icône et le bouton flottant.
/// Priorité d'affichage : erreur > transcription > écoute > coupé ; CPU de secours = anneau orange en plus.
#[derive(Debug, Clone, PartialEq)]
pub struct UiStatus {
    pub listen: ListenState,
    pub backend: BackendState,
    pub error: Option<String>,
}

/// Contenu dynamique du menu (reconstruit par `Tray::set_menu_state`).
#[derive(Debug, Clone, PartialEq)]
pub struct MenuState {
    pub listening: bool,
    pub float_visible: bool,
    pub autostart: bool,
    pub devices: Vec<InputDeviceInfo>,
    /// `None` = « Par défaut ».
    pub selected_device: Option<DeviceId>,
    pub hotkey_toggle: String,
    pub backend: BackendState,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    ToggleListening,
    AddSelectionToVocab,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MenuAction {
    ToggleListening,
    AddWord,
    Replacements,
    History,
    Hotkeys,
    ToggleFloat,
    ToggleAutostart,
    SelectDevice(Option<DeviceId>),
    RetryGpu,
    OpenDataDir,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatEvent {
    Clicked,
    /// Fin d'un glisser : nouvelle position (coin haut-gauche, pixels écran).
    Moved { x: i32, y: i32 },
    ContextMenu { x: i32, y: i32 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum DialogResult {
    AddWord(String),
    RemoveWord(String),
    AddReplacement(Replacement),
    RemoveReplacement { from: String },
    SetHotkeys(HotkeySettings),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Warning,
    Error,
}

/// Tous les événements reçus par l'App sur le thread principal.
#[derive(Debug, Clone)]
pub enum AppEvent {
    Hotkey(HotkeyAction),
    Menu(MenuAction),
    /// Clic gauche sur l'icône de notification.
    TrayClick,
    Float(FloatEvent),
    Audio(AudioEvent),
    Engine(EngineEvent),
    Output(OutputEvent),
    Dialog(DialogResult),
    /// Une 2e instance a été lancée.
    SecondInstance,
    /// Tick d'entretien (purge historique, retour GPU), toutes les 60 s.
    Housekeeping,
    /// Message à afficher en bulle, envoyé par un thread de travail (ex. capture de la sélection).
    /// Ajout de l'intégrateur au §4.1.
    Notify { text: String, kind: ToastKind },
}

/// Envoi d'événements vers le thread principal + réveil de sa boucle de messages.
#[derive(Clone)]
pub struct EventSink {
    tx: crossbeam_channel::Sender<AppEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl EventSink {
    pub fn new(tx: crossbeam_channel::Sender<AppEvent>, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self { tx, wake }
    }
    /// Non bloquant ; ignore silencieusement si l'App est arrêtée.
    pub fn send(&self, ev: AppEvent) {
        if self.tx.send(ev).is_ok() {
            (self.wake)();
        }
    }
    /// Pour les tests et le banc : sink sans réveil.
    pub fn detached(tx: crossbeam_channel::Sender<AppEvent>) -> Self {
        Self::new(tx, Arc::new(|| {}))
    }
}

// ---------------------------------------------------------------- réglages (config.toml)

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeySettings {
    pub toggle: String,        // "Ctrl+Alt+Space"
    pub add_selection: String, // "Ctrl+Alt+M"
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    /// `None` = périphérique par défaut.
    pub device: Option<DeviceId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VadSettings {
    pub threshold: f32,       // 0.50
    pub neg_threshold: f32,   // 0.35
    pub min_speech_ms: u32,   // 250
    pub min_silence_ms: u32,  // 500
    pub max_segment_ms: u32,  // 18_000
    pub pre_pad_ms: u32,      // 200
    pub post_pad_ms: u32,     // 150
    pub context_frames: u32,  // 16 (fenêtre glissante Silero, trames de 32 ms)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineSettings {
    /// Chemins relatifs = relatifs au dossier des modèles.
    pub gpu_model: PathBuf,       // "ggml-large-v3-turbo.bin"
    pub cpu_model: PathBuf,       // "ggml-small-q5_1.bin"
    pub vad_model: PathBuf,       // "ggml-silero-v6.2.0.bin"
    pub prefer_gpu: bool,         // true
    pub min_free_vram_mb: u32,    // 3000
    pub gpu_slow_ms: u32,         // 2000
    pub language: String,         // "fr"
    pub gpu_beam_size: u32,       // 5 (1 = greedy)
    pub cpu_threads: u32,         // 0 = nombre de cœurs physiques - 1
    pub flash_attn: bool,         // true
    pub use_prompt: bool,         // true
    pub max_prompt_chars: u32,    // 600
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InjectMode {
    Unicode,
    Clipboard,
    Auto,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InjectionSettings {
    pub mode: InjectMode,             // Unicode
    pub paste_threshold_chars: u32,   // 400 (mode Auto)
    pub chunk_chars: u32,             // 64
    pub chunk_delay_ms: u32,          // 2
    pub modifier_wait_ms: u32,        // 1500
    pub paste_restore_delay_ms: u32,  // 300
    /// Fenêtre de temps pendant laquelle une phrase suivante dans la même fenêtre est jointe par une espace.
    pub join_window_s: u32,           // 120
    /// "keep" = casse de Whisper ; "smart" = minuscule initiale si la phrase précédente ne finit pas par . ! ? …
    pub continuation_case: String,    // "keep"
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    pub float_visible: bool,              // true
    pub float_pos: Option<(i32, i32)>,    // None = bas droite
    pub float_size: u32,                  // 48 (px à 100 %)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistorySettings {
    pub enabled: bool,        // true
    pub retention_days: u32,  // 30
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogSettings {
    pub level: String,   // "info"
    pub log_text: bool,  // false
}


/// Délai utilitaire.
pub fn ms(v: u32) -> Duration {
    Duration::from_millis(v as u64)
}

// ---------------------------------------------------------------- valeurs par défaut (§4.1)

impl Default for HotkeySettings {
    fn default() -> Self {
        Self { toggle: "Ctrl+Alt+Space".into(), add_selection: "Ctrl+Alt+M".into() }
    }
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { device: None }
    }
}

impl Default for VadSettings {
    fn default() -> Self {
        Self {
            threshold: 0.50,
            neg_threshold: 0.35,
            min_speech_ms: 250,
            min_silence_ms: 500,
            max_segment_ms: 18_000,
            pre_pad_ms: 200,
            post_pad_ms: 150,
            context_frames: 16,
        }
    }
}

impl Default for EngineSettings {
    fn default() -> Self {
        Self {
            gpu_model: "ggml-large-v3-turbo.bin".into(),
            cpu_model: "ggml-small-q5_1.bin".into(),
            vad_model: "ggml-silero-v6.2.0.bin".into(),
            prefer_gpu: true,
            min_free_vram_mb: 3000,
            gpu_slow_ms: 2000,
            language: "fr".into(),
            gpu_beam_size: 5,
            cpu_threads: 0,
            flash_attn: true,
            use_prompt: true,
            max_prompt_chars: 600,
        }
    }
}

impl Default for InjectionSettings {
    fn default() -> Self {
        Self {
            mode: InjectMode::Unicode,
            paste_threshold_chars: 400,
            chunk_chars: 64,
            chunk_delay_ms: 2,
            modifier_wait_ms: 1500,
            paste_restore_delay_ms: 300,
            join_window_s: 120,
            continuation_case: "keep".into(),
        }
    }
}

impl Default for UiSettings {
    fn default() -> Self {
        Self { float_visible: true, float_pos: None, float_size: 48 }
    }
}

impl Default for HistorySettings {
    fn default() -> Self {
        Self { enabled: true, retention_days: 30 }
    }
}

impl Default for LogSettings {
    fn default() -> Self {
        Self { level: "info".into(), log_text: false }
    }
}

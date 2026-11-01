//! Application de dictée : assemble les modules (docs/ARCHITECTURE.md §4.6).
//!
//! Threads :
//! - principal : boucle de messages Win32 (icône, menus, raccourcis, bouton flottant, bulles,
//!   dialogues) ; `App` y vit seule et possède la config et le vocabulaire ;
//! - `sv-audio` (audio.rs) → `sv-engine` (engine.rs) → `sv-output` (ici) : chemin critique de
//!   latence, relié par canaux, sans passer par le thread principal.

use crate::audio::{self, AudioHandle};
use crate::config::{self, Config};
use crate::engine::EngineHandle;
use crate::history::History;
use crate::types::*;
use crate::ui::{dialogs, float::FloatButton, msgloop, toast, tray::Tray};
use crate::vocab::{self, AddOutcome, VocabStore};
use crate::win::{self, autostart, foreground, hotkeys, inject, instance, selection};
use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, unbounded};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{debug, error, info, warn};

/// Vocabulaire courant partagé avec le thread de sortie (mots pour la casse « smart »).
pub type SharedVocab = Arc<Mutex<Arc<VocabSnapshot>>>;

/// Une seule frappe simulée à la fois (sortie de la dictée et Ctrl+C de la capture de sélection).
static INPUT_LOCK: Mutex<()> = Mutex::new(());

/// Purge de l'historique : au démarrage puis toutes les 60 ticks (une heure).
const PURGE_EVERY_TICKS: u32 = 60;

// ======================================================================= sortie (sv-output)

/// Contexte du thread de sortie.
pub struct OutputCtx {
    pub injection: InjectionSettings,
    pub history: Option<Arc<History>>,
    pub vocab: SharedVocab,
    pub log_text: bool,
    pub events: EventSink,
    /// Banc d'essai de la saisie : ne taper que si cette fenêtre est au premier plan.
    pub only_into: Option<isize>,
}

/// Boucle du thread `sv-output` : se termine quand le moteur ferme son canal.
pub fn output_loop(rx: Receiver<Transcript>, ctx: OutputCtx) {
    let mut last: Option<LastInjection> = None;
    for t in rx {
        deliver(&t, &ctx, &mut last);
    }
    debug!("sv-output terminé");
}

/// Tape une phrase dans la fenêtre au premier plan À CET INSTANT, l'inscrit dans l'historique et
/// prévient l'App. Renvoie le texte réellement envoyé (avec l'espace de jonction).
pub fn deliver(t: &Transcript, ctx: &OutputCtx, last: &mut Option<LastInjection>) -> String {
    let _guard = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fg = foreground::foreground_window();
    let hwnd = fg.as_ref().map_or(0, |w| w.hwnd);
    let app = fg.as_ref().map(|w| w.process_name.clone()).unwrap_or_default();
    let snap = ctx.vocab.lock().map(|v| v.clone()).unwrap_or_default();
    let smart = ctx.injection.continuation_case.eq_ignore_ascii_case("smart");
    let text = vocab::join_with_previous(
        &t.text,
        last.as_ref(),
        hwnd,
        Instant::now(),
        Duration::from_secs(ctx.injection.join_window_s as u64),
        smart,
        &snap.words,
    );
    let outcome = match ctx.only_into {
        Some(h) if h != hwnd => InjectOutcome::Failed("fenêtre de test plus au premier plan : rien tapé".into()),
        _ => inject::inject_text(&text, &ctx.injection),
    };
    let done = Instant::now();
    let latency_ms = ms_between(t.detected_at, done);
    let delivered = matches!(outcome, InjectOutcome::Typed { .. } | InjectOutcome::Pasted);
    if delivered {
        *last = Some(LastInjection { hwnd, at: done, last_char: text.chars().last() });
    }
    info!(
        segment = t.segment_id,
        app = %app,
        chars = text.chars().count(),
        audio_ms = t.audio_ms,
        inference_ms = t.inference_ms,
        transcription_ms = ms_between(t.detected_at, t.transcribed_at),
        latence_totale_ms = latency_ms,
        backend = ?t.backend,
        resultat = ?outcome,
        "phrase livrée"
    );
    if ctx.log_text {
        info!(segment = t.segment_id, "texte : {text}");
    }
    if let Some(h) = &ctx.history {
        let entry = HistoryEntry {
            at: chrono::Local::now(),
            app: app.clone(),
            text: t.text.clone(),
            delivered,
            latency_ms,
            backend: t.backend,
        };
        if let Err(e) = h.append(&entry) {
            warn!("historique : {e:#}");
        }
    }
    ctx.events.send(AppEvent::Output(OutputEvent::Injected {
        segment_id: t.segment_id,
        app,
        outcome,
        latency_ms,
    }));
    text
}

pub fn ms_between(a: Instant, b: Instant) -> u32 {
    b.saturating_duration_since(a).as_millis().min(u32::MAX as u128) as u32
}

// ======================================================================= application

struct App {
    cfg: Config,
    cfg_path: PathBuf,
    data_dir: PathBuf,
    sink: EventSink,
    vocab: VocabStore,
    shared_vocab: SharedVocab,
    history: Arc<History>,
    engine: Option<EngineHandle>,
    audio: Option<AudioHandle>,
    /// Pourquoi l'audio est indisponible (modèle VAD absent…).
    audio_unavailable: Option<String>,
    output: Option<std::thread::JoinHandle<()>>,
    hotkeys: Option<hotkeys::Hotkeys>,
    /// Raccourcis réellement enregistrés (diffèrent de la config si un repli a été nécessaire).
    active_hotkeys: HotkeySettings,
    tray: Option<Tray>,
    float: Option<FloatButton>,
    listening: bool,
    busy: bool,
    backend: BackendState,
    error: Option<String>,
    devices: Vec<InputDeviceInfo>,
    autostart: bool,
    ticks: u32,
}

/// Lance l'application (mode normal). Renvoie le code de sortie.
pub fn run(autostart_flag: bool) -> Result<i32> {
    // 1. Instance unique : la 2e instance prévient la 1re (bulle) et s'arrête.
    let Some(_instance) = instance::acquire()? else {
        return Ok(0);
    };

    // 2. Configuration, journaux, historique.
    let data_dir = config::data_dir()?;
    let cfg_path = config::config_path()?;
    let (cfg, cfg_warnings) = Config::load_or_default(&cfg_path);
    let _log_guard = crate::logging::init(&config::logs_dir()?, &cfg.log.level, false)?;
    info!(version = env!("CARGO_PKG_VERSION"), autostart = autostart_flag, "démarrage de Sooavoice");
    for w in &cfg_warnings {
        warn!("configuration : {w}");
    }
    if !cfg_path.exists() {
        // Premier lancement : on écrit les valeurs par défaut pour qu'elles soient modifiables.
        match cfg.save(&cfg_path) {
            Ok(()) => info!("configuration par défaut écrite dans {}", cfg_path.display()),
            Err(e) => warn!("écriture de la configuration : {e:#}"),
        }
    }
    if win::in_service_session() {
        warn!("processus en session 0 (lancé depuis WSL ou un service) : ni raccourcis, ni frappe, ni icône");
    }
    whisper_rs::install_logging_hooks();
    let history = Arc::new(History::open(&data_dir, cfg.history.retention_days)?);
    match history.purge() {
        Ok(n) if n > 0 => info!("historique : {n} fichier(s) de plus de {} jours supprimé(s)", cfg.history.retention_days),
        Ok(_) => {}
        Err(e) => warn!("purge de l'historique : {e:#}"),
    }

    // 3. Fenêtre de messages et canal d'événements.
    let msgwin = msgloop::MsgWindow::create()?;
    let (tx, rx) = unbounded::<AppEvent>();
    let sink = EventSink::new(tx, msgwin.waker());
    {
        let s = sink.clone();
        msgwin.on_second_instance(Box::new(move || s.send(AppEvent::SecondInstance)));
    }

    // 4. Vocabulaire et canaux du pipeline.
    let vocab = VocabStore::load(&data_dir).context("chargement du vocabulaire")?;
    let snap = vocab.snapshot(cfg.engine.use_prompt, cfg.engine.max_prompt_chars as usize);
    info!(
        mots = snap.words.len(),
        remplacements = snap.replacements.len(),
        prompt_caracteres = snap.prompt.chars().count(),
        "vocabulaire chargé"
    );
    let shared_vocab: SharedVocab = Arc::new(Mutex::new(snap.clone()));
    let (seg_tx, seg_rx) = crossbeam_channel::bounded::<SpeechSegment>(16);
    let (tr_tx, tr_rx) = unbounded::<Transcript>();

    // 5. Moteur (chargement en arrière-plan) et audio (inactif).
    let models_dir = config::models_dir()?;
    let engine = EngineHandle::spawn(cfg.engine.clone(), models_dir.clone(), snap, seg_rx, tr_tx, sink.clone())?;
    let vad_path = model_path(&models_dir, &cfg.engine.vad_model);
    let (audio, audio_unavailable) = match AudioHandle::spawn(vad_path.clone(), cfg.vad.clone(), seg_tx, sink.clone(), None) {
        Ok(a) => (Some(a), None),
        Err(e) => {
            let msg = format!(
                "modèle VAD introuvable ou invalide ({}) : lancer scripts\\fetch-models.ps1 ({e:#})",
                vad_path.display()
            );
            error!("{msg}");
            (None, Some(msg))
        }
    };

    // 6. Thread de sortie.
    let ctx = OutputCtx {
        injection: cfg.injection.clone(),
        history: cfg.history.enabled.then(|| history.clone()),
        vocab: shared_vocab.clone(),
        log_text: cfg.log.log_text,
        events: sink.clone(),
        only_into: None,
    };
    let output = std::thread::Builder::new()
        .name("sv-output".into())
        .spawn(move || output_loop(tr_rx, ctx))
        .context("création du thread sv-output")?;

    let mut app = App {
        cfg,
        cfg_path,
        data_dir,
        sink: sink.clone(),
        vocab,
        shared_vocab,
        history,
        engine: Some(engine),
        audio,
        audio_unavailable: audio_unavailable.clone(),
        output: Some(output),
        hotkeys: None,
        active_hotkeys: HotkeySettings::default(),
        tray: None,
        float: None,
        listening: false,
        busy: false,
        backend: BackendState::Loading,
        error: audio_unavailable,
        devices: audio::list_input_devices().unwrap_or_default(),
        autostart: autostart::is_enabled().unwrap_or(false),
        ticks: 0,
    };

    // Démarrage avec Windows : si activé, on réécrit la commande (l'exe a pu être déplacé).
    if app.autostart
        && let Err(e) = autostart::set_enabled(true)
    {
        warn!("mise à jour du démarrage avec Windows : {e:#}");
    }

    // 7. Raccourcis, icône, bouton flottant.
    app.init_ui();
    for w in cfg_warnings {
        toast::show(&w, ToastKind::Warning);
    }

    // 8. Boucle de messages.
    let app = Rc::new(RefCell::new(app));
    let a1 = app.clone();
    let a2 = app.clone();
    let mut on_wake = move || {
        let mut a = a1.borrow_mut();
        while let Ok(ev) = rx.try_recv() {
            a.handle(ev);
        }
        a.refresh_ui();
    };
    let mut on_tick = move || {
        let mut a = a2.borrow_mut();
        a.housekeeping();
        a.refresh_ui();
    };
    info!("prêt (écoute coupée)");
    let code = msgloop::run(&mut on_wake, &mut on_tick);
    drop(on_wake);
    drop(on_tick);

    // 9. Arrêt dans l'ordre : UI, audio, moteur, sortie.
    let app = Rc::try_unwrap(app).ok().map(RefCell::into_inner);
    if let Some(app) = app {
        app.shutdown();
    }
    drop(msgwin);
    info!(code, "arrêt propre");
    Ok(code)
}

fn model_path(models_dir: &std::path::Path, p: &std::path::Path) -> PathBuf {
    if p.is_absolute() { p.to_path_buf() } else { models_dir.join(p) }
}

/// Raccourcis de repli si un défaut est déjà pris par une autre application (ex. Ctrl+Alt+M).
const TOGGLE_FALLBACKS: &[&str] = &["Ctrl+Alt+Shift+Space", "Ctrl+Alt+Shift+F9"];
const ADD_FALLBACKS: &[&str] = &["Ctrl+Alt+Shift+M", "Ctrl+Alt+Shift+F10"];

/// Enregistre les raccourcis demandés ; si l'un est pris, essaie des replis pour celui-là seulement
/// (l'autre reste celui de l'utilisateur). Renvoie les raccourcis réellement actifs.
fn apply_with_fallback(hk: &mut hotkeys::Hotkeys, wanted: &HotkeySettings) -> Result<HotkeySettings, hotkeys::HotkeyError> {
    let first = match hk.apply(wanted) {
        Ok(()) => return Ok(wanted.clone()),
        Err(e) => e,
    };
    if !matches!(first, hotkeys::HotkeyError::AlreadyRegistered(_)) {
        return Err(first);
    }
    let mut candidates: Vec<HotkeySettings> = Vec::new();
    for a in ADD_FALLBACKS {
        candidates.push(HotkeySettings { toggle: wanted.toggle.clone(), add_selection: (*a).into() });
    }
    for t in TOGGLE_FALLBACKS {
        candidates.push(HotkeySettings { toggle: (*t).into(), add_selection: wanted.add_selection.clone() });
    }
    for t in TOGGLE_FALLBACKS {
        for a in ADD_FALLBACKS {
            candidates.push(HotkeySettings { toggle: (*t).into(), add_selection: (*a).into() });
        }
    }
    for c in candidates {
        if hk.apply(&c).is_ok() {
            return Ok(c);
        }
    }
    Err(first)
}

/// Validation des raccourcis pour le dialogue (fonction simple, sans capture).
fn validate_hotkey(spec: &str) -> Result<(), String> {
    hotkeys::Hotkeys::validate(spec).map_err(|e| e.to_string())
}

impl App {
    fn init_ui(&mut self) {
        self.active_hotkeys = self.cfg.hotkeys.clone();
        match hotkeys::Hotkeys::new(self.sink.clone()) {
            Ok(mut hk) => {
                match apply_with_fallback(&mut hk, &self.cfg.hotkeys) {
                    Ok(used) => {
                        info!(
                            bascule = %hotkeys::display_hotkey(&used.toggle),
                            ajout = %hotkeys::display_hotkey(&used.add_selection),
                            "raccourcis enregistrés"
                        );
                        if used != self.cfg.hotkeys {
                            let msg = format!(
                                "Raccourci déjà pris par une autre application : {} / {} utilisés pour cette session (menu Raccourcis… pour choisir).",
                                hotkeys::display_hotkey(&used.toggle),
                                hotkeys::display_hotkey(&used.add_selection)
                            );
                            warn!("{msg}");
                            toast::show(&msg, ToastKind::Warning);
                            // En mémoire seulement : la config garde le choix de l'utilisateur.
                            self.active_hotkeys = used;
                        }
                    }
                    Err(e) => {
                        warn!("raccourcis : {e}");
                        toast::show(&format!("Raccourci indisponible : {e}"), ToastKind::Warning);
                    }
                }
                self.hotkeys = Some(hk);
            }
            Err(e) => warn!("raccourcis globaux indisponibles : {e:#}"),
        }
        let status = self.ui_status();
        match Tray::new(&status, &self.menu_state(), self.sink.clone()) {
            Ok(t) => {
                info!("icône de notification créée");
                self.tray = Some(t);
            }
            Err(e) => error!("icône de notification : {e:#}"),
        }
        if self.cfg.ui.float_visible {
            self.ensure_float();
        }
    }

    fn ensure_float(&mut self) {
        if let Some(f) = self.float.as_mut() {
            f.set_visible(true);
            return;
        }
        let status = self.ui_status();
        match FloatButton::create(self.cfg.ui.float_pos, self.cfg.ui.float_size, &status, self.sink.clone()) {
            Ok(f) => self.float = Some(f),
            Err(e) => error!("bouton flottant : {e:#}"),
        }
    }

    fn ui_status(&self) -> UiStatus {
        let listen = if self.busy {
            ListenState::Transcribing
        } else if self.listening {
            ListenState::Listening
        } else {
            ListenState::Off
        };
        UiStatus { listen, backend: self.backend.clone(), error: self.error.clone() }
    }

    fn menu_state(&self) -> MenuState {
        MenuState {
            listening: self.listening,
            float_visible: self.cfg.ui.float_visible,
            autostart: self.autostart,
            devices: self.devices.clone(),
            selected_device: self.cfg.audio.device.clone(),
            hotkey_toggle: hotkeys::display_hotkey(&self.active_hotkeys.toggle),
            backend: self.backend.clone(),
            last_error: self.error.clone(),
        }
    }

    fn refresh_ui(&mut self) {
        let status = self.ui_status();
        let menu = self.menu_state();
        if let Some(t) = self.tray.as_mut() {
            t.set_status(&status);
            t.set_menu_state(&menu);
        }
        if let Some(f) = self.float.as_mut() {
            f.set_status(&status);
        }
    }

    fn save_config(&self) {
        if let Err(e) = self.cfg.save(&self.cfg_path) {
            warn!("sauvegarde de la configuration : {e:#}");
            toast::show(&format!("Configuration non enregistrée : {e:#}"), ToastKind::Error);
        }
    }

    fn handle(&mut self, ev: AppEvent) {
        match ev {
            AppEvent::Hotkey(HotkeyAction::ToggleListening)
            | AppEvent::Menu(MenuAction::ToggleListening)
            | AppEvent::TrayClick
            | AppEvent::Float(FloatEvent::Clicked) => self.set_listening(!self.listening),
            AppEvent::Hotkey(HotkeyAction::AddSelectionToVocab) => self.capture_selection(),
            AppEvent::Menu(m) => self.on_menu(m),
            AppEvent::Float(FloatEvent::Moved { x, y }) => {
                self.cfg.ui.float_pos = Some((x, y));
                self.save_config();
            }
            AppEvent::Float(FloatEvent::ContextMenu { x, y }) => {
                self.refresh_devices();
                self.refresh_ui();
                if let (Some(t), Some(f)) = (self.tray.as_ref(), self.float.as_ref()) {
                    t.show_menu_at(f.hwnd(), x, y);
                }
            }
            AppEvent::Audio(a) => self.on_audio(a),
            AppEvent::Engine(e) => self.on_engine(e),
            AppEvent::Output(o) => self.on_output(o),
            AppEvent::Dialog(d) => self.on_dialog(d),
            AppEvent::SecondInstance => {
                toast::show("Sooavoice tourne déjà (icône dans la zone de notification).", ToastKind::Info)
            }
            AppEvent::Housekeeping => self.housekeeping(),
            AppEvent::Notify { text, kind } => toast::show(&text, kind),
        }
    }

    fn set_listening(&mut self, on: bool) {
        if on == self.listening {
            return;
        }
        let Some(audio) = self.audio.as_ref() else {
            let why = self.audio_unavailable.clone().unwrap_or_else(|| "audio indisponible".into());
            toast::show(&format!("Écoute impossible : {why}"), ToastKind::Error);
            return;
        };
        if on {
            if let BackendState::Unavailable { reason } = &self.backend {
                toast::show(&format!("Transcription indisponible : {reason}"), ToastKind::Error);
                return;
            }
            audio.start(CaptureSource::Microphone(self.cfg.audio.device.clone()));
            info!("écoute activée");
        } else {
            // La phrase en cours est vidée, transcrite puis tapée (audio.rs).
            audio.stop();
            self.error = self.audio_unavailable.clone();
            info!("écoute coupée");
        }
        self.listening = on;
    }

    fn capture_selection(&self) {
        let sink = self.sink.clone();
        let r = std::thread::Builder::new().name("sv-selection".into()).spawn(move || {
            let res = {
                let _g = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                selection::capture_selection(Duration::from_millis(400))
            };
            match res {
                Ok(Some(t)) => sink.send(AppEvent::Dialog(DialogResult::AddWord(t))),
                Ok(None) => sink.send(AppEvent::Notify {
                    text: "Aucun texte sélectionné : sélectionnez un mot puis refaites le raccourci.".into(),
                    kind: ToastKind::Warning,
                }),
                Err(e) => sink.send(AppEvent::Notify {
                    text: format!("Copie de la sélection impossible : {e:#}"),
                    kind: ToastKind::Error,
                }),
            }
        });
        if let Err(e) = r {
            warn!("thread de capture : {e}");
        }
    }

    fn on_menu(&mut self, m: MenuAction) {
        match m {
            MenuAction::ToggleListening => self.set_listening(!self.listening),
            MenuAction::AddWord => dialogs::open_add_word(None, self.sink.clone()),
            MenuAction::Replacements => dialogs::open_replacements(self.vocab.replacements(), self.sink.clone()),
            MenuAction::History => match self.history.recent(dialogs::HISTORY_MAX) {
                Ok(entries) => dialogs::open_history(&entries),
                Err(e) => toast::show(&format!("Historique illisible : {e:#}"), ToastKind::Error),
            },
            MenuAction::Hotkeys => dialogs::open_hotkeys(&self.active_hotkeys, validate_hotkey, self.sink.clone()),
            MenuAction::ToggleFloat => {
                self.cfg.ui.float_visible = !self.cfg.ui.float_visible;
                if self.cfg.ui.float_visible {
                    self.ensure_float();
                } else if let Some(f) = self.float.as_mut() {
                    f.set_visible(false);
                }
                self.save_config();
            }
            MenuAction::ToggleAutostart => {
                let want = !self.autostart;
                match autostart::set_enabled(want) {
                    Ok(()) => {
                        self.autostart = autostart::is_enabled().unwrap_or(want);
                        info!(actif = self.autostart, "démarrage avec Windows");
                    }
                    Err(e) => toast::show(&format!("Démarrage avec Windows : {e:#}"), ToastKind::Error),
                }
            }
            MenuAction::SelectDevice(d) => {
                self.cfg.audio.device = d.clone();
                self.save_config();
                if self.listening
                    && let Some(a) = self.audio.as_ref()
                {
                    a.start(CaptureSource::Microphone(d));
                }
            }
            MenuAction::RetryGpu => {
                if let Some(e) = self.engine.as_ref() {
                    e.retry_gpu();
                }
            }
            MenuAction::OpenDataDir => {
                if let Err(e) = std::process::Command::new("explorer.exe").arg(&self.data_dir).spawn() {
                    toast::show(&format!("Ouverture du dossier impossible : {e}"), ToastKind::Error);
                }
            }
            MenuAction::Quit => msgloop::quit(),
        }
    }

    fn on_audio(&mut self, a: AudioEvent) {
        match a {
            AudioEvent::Started(info) => {
                self.error = None;
                info!(micro = %info.name, "flux audio ouvert");
            }
            AudioEvent::Stopped => debug!("flux audio fermé"),
            AudioEvent::DeviceLost { reason } => {
                warn!("micro perdu : {reason}");
                toast::show(&reason, ToastKind::Warning);
                self.error = Some(reason);
            }
            AudioEvent::Error(e) => {
                error!("audio : {e}");
                toast::show(&e, ToastKind::Error);
                self.error = Some(e);
                self.listening = false;
            }
            AudioEvent::Speech(s) => debug!(parole = s, "VAD"),
        }
    }

    fn on_engine(&mut self, e: EngineEvent) {
        match e {
            EngineEvent::Backend(s) => {
                match &s {
                    BackendState::Loading => info!("chargement du modèle"),
                    BackendState::Gpu { device_name } => {
                        info!(gpu = %device_name, "modèle chargé sur GPU");
                        if matches!(self.backend, BackendState::CpuFallback { .. }) {
                            toast::show("GPU de nouveau utilisé.", ToastKind::Info);
                        }
                    }
                    BackendState::CpuFallback { reason } => {
                        warn!("mode CPU de secours : {reason}");
                        toast::show(&format!("Mode CPU de secours : {reason}"), ToastKind::Warning);
                    }
                    BackendState::Unavailable { reason } => {
                        error!("transcription indisponible : {reason}");
                        toast::show(&format!("Transcription indisponible : {reason}"), ToastKind::Error);
                    }
                }
                self.backend = s;
            }
            EngineEvent::Busy { .. } => self.busy = true,
            EngineEvent::Idle => self.busy = false,
            EngineEvent::Discarded { segment_id, reason } => debug!(segment = segment_id, "segment jeté : {reason}"),
            EngineEvent::Error(e) => {
                error!("moteur : {e}");
                toast::show(&format!("Erreur de transcription : {e}"), ToastKind::Error);
            }
        }
    }

    fn on_output(&mut self, o: OutputEvent) {
        let OutputEvent::Injected { outcome, app, .. } = o;
        match outcome {
            InjectOutcome::Typed { .. } | InjectOutcome::Pasted => {}
            InjectOutcome::BlockedElevated => toast::show(
                &format!("Fenêtre administrateur ({app}) : texte copié, collez avec Ctrl+V."),
                ToastKind::Warning,
            ),
            InjectOutcome::ModifiersHeld => toast::show(
                "Touche Ctrl/Alt/Maj/Win enfoncée : texte copié, collez avec Ctrl+V.",
                ToastKind::Warning,
            ),
            InjectOutcome::Failed(why) => {
                toast::show(&format!("Texte non tapé ({why}) : il est dans le presse-papiers."), ToastKind::Warning)
            }
        }
    }

    fn on_dialog(&mut self, d: DialogResult) {
        match d {
            DialogResult::AddWord(raw) => self.add_word(&raw),
            DialogResult::RemoveWord(w) => match self.vocab.remove_word(&w) {
                Ok(true) => {
                    self.push_vocab();
                    toast::show(&format!("Retiré du vocabulaire : {w}"), ToastKind::Info);
                }
                Ok(false) => toast::show(&format!("Absent du vocabulaire : {w}"), ToastKind::Info),
                Err(e) => toast::show(&format!("Vocabulaire : {e:#}"), ToastKind::Error),
            },
            DialogResult::AddReplacement(r) => {
                let label = format!("{} → {}", r.from, r.to);
                match self.vocab.add_replacement(r) {
                    Ok(()) => {
                        self.push_vocab();
                        dialogs::refresh_replacements(self.vocab.replacements());
                        info!(regles = self.vocab.replacements().len(), "remplacement ajouté");
                        toast::show(&format!("Remplacement ajouté : {label}"), ToastKind::Info);
                    }
                    Err(e) => toast::show(&format!("Remplacement : {e:#}"), ToastKind::Error),
                }
            }
            DialogResult::RemoveReplacement { from } => match self.vocab.remove_replacement(&from) {
                Ok(_) => {
                    self.push_vocab();
                    dialogs::refresh_replacements(self.vocab.replacements());
                }
                Err(e) => toast::show(&format!("Remplacement : {e:#}"), ToastKind::Error),
            },
            DialogResult::SetHotkeys(h) => {
                let canon = HotkeySettings {
                    toggle: hotkeys::canonical_hotkey(&h.toggle).unwrap_or(h.toggle),
                    add_selection: hotkeys::canonical_hotkey(&h.add_selection).unwrap_or(h.add_selection),
                };
                let Some(hk) = self.hotkeys.as_mut() else {
                    toast::show("Raccourcis globaux indisponibles dans cette session.", ToastKind::Error);
                    return;
                };
                match hk.apply(&canon) {
                    Ok(()) => {
                        toast::show(
                            &format!(
                                "Raccourcis : {} / {}",
                                hotkeys::display_hotkey(&canon.toggle),
                                hotkeys::display_hotkey(&canon.add_selection)
                            ),
                            ToastKind::Info,
                        );
                        self.cfg.hotkeys = canon.clone();
                        self.active_hotkeys = canon;
                        self.save_config();
                    }
                    Err(e) => toast::show(&format!("{e} — anciens raccourcis conservés."), ToastKind::Error),
                }
            }
        }
    }

    fn add_word(&mut self, raw: &str) {
        let word = match dialogs::validate_word(raw) {
            Ok(w) => w,
            Err(msg) => {
                toast::show(&format!("Non ajouté : {msg}"), ToastKind::Warning);
                return;
            }
        };
        match self.vocab.add_word(&word) {
            Ok(AddOutcome::Added) => {
                self.push_vocab();
                info!(caracteres = word.chars().count(), "mot ajouté au vocabulaire");
                toast::show(&format!("Ajouté au vocabulaire : {word}"), ToastKind::Info);
            }
            Ok(AddOutcome::AlreadyPresent) => {
                toast::show(&format!("Déjà dans le vocabulaire : {word}"), ToastKind::Info)
            }
            Err(e) => toast::show(&format!("Vocabulaire : {e:#}"), ToastKind::Error),
        }
    }

    /// Nouveau vocabulaire → moteur (segment suivant) et thread de sortie.
    fn push_vocab(&mut self) {
        let snap = self.vocab.snapshot(self.cfg.engine.use_prompt, self.cfg.engine.max_prompt_chars as usize);
        if let Some(e) = self.engine.as_ref() {
            e.update_vocab(snap.clone());
        }
        if let Ok(mut v) = self.shared_vocab.lock() {
            *v = snap;
        }
    }

    fn refresh_devices(&mut self) {
        match audio::list_input_devices() {
            Ok(d) => self.devices = d,
            Err(e) => debug!("liste des micros : {e:#}"),
        }
    }

    fn housekeeping(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        self.refresh_devices();
        if let Ok(on) = autostart::is_enabled() {
            self.autostart = on;
        }
        if self.ticks % PURGE_EVERY_TICKS == 0 {
            match self.history.purge() {
                Ok(n) if n > 0 => info!("historique : {n} fichier(s) purgé(s)"),
                Ok(_) => {}
                Err(e) => warn!("purge de l'historique : {e:#}"),
            }
        }
    }

    fn shutdown(mut self) {
        info!("arrêt demandé");
        dialogs::close_all();
        toast::close();
        if let Some(f) = self.float.as_ref()
            && self.cfg.ui.float_visible
        {
            let pos = f.position();
            if self.cfg.ui.float_pos != Some(pos) {
                self.cfg.ui.float_pos = Some(pos);
                self.save_config();
            }
        }
        self.float = None;
        self.tray = None;
        self.hotkeys = None;
        if let Some(a) = self.audio.take() {
            a.stop();
            a.shutdown();
        }
        if let Some(e) = self.engine.take() {
            e.shutdown();
        }
        if let Some(o) = self.output.take() {
            let _ = o.join();
        }
    }
}

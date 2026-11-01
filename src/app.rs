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
use crate::win::{self, autostart, foreground, hotkeys, inject, instance, selection, session, userinput};
use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender, unbounded};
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
    // Session verrouillée pendant la transcription : rien n'est tapé ni gardé.
    if crate::vad::is_discarded(t.segment_id) {
        debug!(segment = t.segment_id, "phrase annulée (session verrouillée)");
        return String::new();
    }
    let fg = foreground::foreground_window();
    let details = fg.as_ref().map(foreground::target_details).unwrap_or_default();
    let hwnd = fg.as_ref().map_or(0, |w| w.hwnd);
    let app = fg.as_ref().map(|w| w.process_name.clone()).unwrap_or_default();
    let snap = ctx.vocab.lock().map(|v| v.clone()).unwrap_or_default();
    let smart = ctx.injection.continuation_case.eq_ignore_ascii_case("smart");
    // Jonction (espace, casse) seulement si le curseur n'a pas pu bouger : même fenêtre, même
    // contrôle avec le focus, et aucune frappe ni aucun clic de l'utilisateur depuis.
    let input_seq = userinput::seq();
    let prev = last.as_ref().filter(|l| l.focus == details.focus && l.input_seq == input_seq);
    let text = vocab::join_with_previous(
        &t.text,
        prev,
        hwnd,
        Instant::now(),
        Duration::from_secs(ctx.injection.join_window_s as u64),
        smart,
        &snap.words,
    );
    let outcome = match (ctx.only_into, fg.as_ref()) {
        (Some(h), _) if h != hwnd => InjectOutcome::not_typed(NotTypedReason::TestWindowLost, false),
        (_, Some(w)) => inject::inject_into(&text, &ctx.injection, w, &details),
        (_, None) => inject::inject_text(&text, &ctx.injection),
    };
    let done = Instant::now();
    let latency_ms = ms_between(t.detected_at, done);
    let delivered = outcome.delivered();
    *last = delivered.then(|| LastInjection {
        hwnd,
        at: done,
        last_char: text.chars().last(),
        focus: details.focus,
        input_seq: userinput::seq(),
    });
    info!(
        segment = t.segment_id,
        chars = text.chars().count(),
        audio_ms = t.audio_ms,
        inference_ms = t.inference_ms,
        transcription_ms = ms_between(t.detected_at, t.transcribed_at),
        latence_totale_ms = latency_ms,
        backend = ?t.backend,
        resultat = %outcome_label(&outcome),
        "phrase livrée"
    );
    // L'application cible est une trace d'activité : seulement au niveau debug.
    debug!(segment = t.segment_id, app = %app, "application cible");
    if ctx.log_text {
        info!(segment = t.segment_id, "texte : {text}");
    }
    if let Some(h) = &ctx.history {
        let entry = HistoryEntry {
            at: chrono::Local::now(),
            app: app.clone(),
            text: t.text.clone(),
            delivered,
            in_clipboard: outcome.in_clipboard(),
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

/// Résumé court pour le journal (sans texte).
fn outcome_label(o: &InjectOutcome) -> String {
    match o {
        InjectOutcome::Typed { utf16_units } => format!("tapé ({utf16_units} unités)"),
        InjectOutcome::Pasted => "collé".into(),
        InjectOutcome::NotTyped(n) => format!(
            "non tapé : {} ; {} car. tapés ; presse-papiers : {}",
            n.reason.describe(),
            n.typed_chars,
            if n.in_clipboard { "oui" } else { "non" }
        ),
    }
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
    /// Pour recréer l'audio si le modèle VAD manquait au lancement (scripts\fetch-models.ps1).
    seg_tx: Option<Sender<SpeechSegment>>,
    vad_path: PathBuf,
    /// Écoute coupée par le verrouillage de la session (pour prévenir au déverrouillage).
    stopped_by_lock: bool,
    /// Dernier clic gauche sur l'icône (un double-clic ne bascule qu'une fois).
    last_tray_click: Option<Instant>,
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
pub fn run(autostart_flag: bool, after_crash: Option<u32>) -> Result<i32> {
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
    if let Some(code) = after_crash {
        warn!(code = format!("0x{code:08X}"), "relancé par le surveillant après un arrêt brutal");
    }
    for w in &cfg_warnings {
        warn!("configuration : {w}");
    }
    if cfg.migrated {
        match cfg.save(&cfg_path) {
            Ok(()) => info!("configuration mise à jour (version {})", config::CONFIG_VERSION),
            Err(e) => warn!("écriture de la configuration mise à jour : {e:#}"),
        }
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
    // Historique dans %LOCALAPPDATA% (jamais synchronisé avec un profil itinérant).
    match config::migrate_history_to_local(crate::history::HISTORY_DIR_NAME) {
        Ok(n) if n > 0 => info!("historique : {n} fichier(s) déplacé(s) de %APPDATA% vers %LOCALAPPDATA%"),
        Ok(_) => {}
        Err(e) => warn!("déplacement de l'historique vers %LOCALAPPDATA% : {e:#}"),
    }
    let history = Arc::new(History::open(&config::local_data_dir()?, cfg.history.retention_days)?);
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
    let (audio, audio_unavailable) = match AudioHandle::spawn(vad_path.clone(), cfg.vad.clone(), seg_tx.clone(), sink.clone(), None) {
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

    // 6. Thread de sortie, et compteur de frappes de l'utilisateur (espace de jonction).
    userinput::start();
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
        seg_tx: Some(seg_tx),
        vad_path,
        stopped_by_lock: false,
        last_tray_click: None,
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

    // Démarrage avec Windows : la clé Run n'est réécrite que si l'exe qu'elle désigne a disparu
    // (déplacé, `cargo clean`) ; un autre exe lancé à la main (build de test) ne la détourne pas.
    if app.autostart {
        match autostart::refresh_if_missing() {
            Ok(Some(autostart::RunKeyCheck::OtherExisting(p))) => info!(
                inscrit = %p.display(),
                "démarrage avec Windows : la clé Run désigne un autre exécutable, laissée telle quelle"
            ),
            Ok(Some(autostart::RunKeyCheck::Missing(p))) => {
                warn!(ancien = %p.display(), "démarrage avec Windows : exécutable inscrit introuvable, remplacé par celui-ci")
            }
            Ok(_) => {}
            Err(e) => warn!("vérification du démarrage avec Windows : {e:#}"),
        }
    }

    // 7. Raccourcis, icône, bouton flottant.
    app.init_ui();
    for w in cfg_warnings {
        toast::show(&w, ToastKind::Warning);
    }
    if let Some(code) = after_crash {
        toast::show(
            &format!(
                "Sooavoice s'est arrêté brutalement (code 0x{code:08X}, erreur GPU probable) et a été relancé, \
                 en CPU de secours si une transcription GPU était en cours. Écoute coupée."
            ),
            ToastKind::Warning,
        );
    }

    // Essai du surveillant (scripts\essai-appli.ps1 -Plantage N) : simule, au premier lancement
    // seulement, un abort de ggml-cuda pendant une inférence GPU (marqueur posé, puis abort()).
    if after_crash.is_none()
        && let Some(secs) = std::env::var("SOOAVOICE_ESSAI_PLANTAGE_S").ok().and_then(|v| v.parse::<u64>().ok())
    {
        let marker = config::local_data_dir()?.join(format!("gpu-en-cours-{}", std::process::id()));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(secs));
            warn!("ESSAI : arrêt brutal simulé pendant une inférence GPU");
            let _ = std::fs::write(&marker, std::process::id().to_string());
            std::process::abort();
        });
    }

    // 8. Boucle de messages, et événements de session (verrouillage, fermeture de session).
    let app = Rc::new(RefCell::new(app));
    let session_win = {
        let s = sink.clone();
        match session::SessionWindow::create(Box::new(move |locked| s.send(AppEvent::SessionLocked(locked)))) {
            Ok(w) => {
                let a = app.clone();
                w.on_end_session(Box::new(move || {
                    // Windows termine le processus au retour de WM_ENDSESSION : arrêt rapide ici.
                    info!("fermeture de la session Windows : arrêt rapide");
                    if let Ok(mut a) = a.try_borrow_mut() {
                        a.shutdown_now();
                    }
                }));
                Some(w)
            }
            Err(e) => {
                warn!("fenêtre de session : {e:#}");
                None
            }
        }
    };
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
    drop(session_win);
    let app = Rc::try_unwrap(app).ok().map(RefCell::into_inner);
    if let Some(mut app) = app {
        app.shutdown_now();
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

/// Erreur qui justifie d'essayer un raccourci de repli (pris ailleurs, ou caractère AltGr sur
/// cette disposition de clavier).
fn fallback_worthy(e: &hotkeys::HotkeyError) -> bool {
    matches!(e, hotkeys::HotkeyError::AlreadyRegistered(_) | hotkeys::HotkeyError::AltGrConflict(_))
}

/// Enregistre les raccourcis demandés ; si l'un est pris, essaie des replis pour celui-là seulement
/// (l'autre reste celui de l'utilisateur). En dernier recours, la bascule de l'écoute SEULE.
/// Renvoie les raccourcis réellement actifs (chaîne vide = aucun pour cette action).
fn apply_with_fallback(hk: &mut hotkeys::Hotkeys, wanted: &HotkeySettings) -> Result<HotkeySettings, hotkeys::HotkeyError> {
    let first = match hk.apply(wanted) {
        Ok(()) => return Ok(wanted.clone()),
        Err(e) => e,
    };
    if !fallback_worthy(&first) {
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
    // Dernier recours : au moins la bascule de l'écoute, sans raccourci d'ajout.
    for t in std::iter::once(wanted.toggle.as_str()).chain(TOGGLE_FALLBACKS.iter().copied()) {
        if hk.apply_single(HotkeyAction::ToggleListening, t).is_ok() {
            return Ok(HotkeySettings { toggle: t.to_string(), add_selection: String::new() });
        }
    }
    Err(first)
}

/// Libellé d'un raccourci actif pour le menu et les bulles (« aucun » s'il n'y en a pas).
fn hotkey_label(spec: &str) -> String {
    if spec.trim().is_empty() { "aucun".into() } else { hotkeys::display_hotkey(spec) }
}

/// Validation des raccourcis pour le dialogue (fonction simple, sans capture).
fn validate_hotkey(spec: &str) -> Result<(), String> {
    hotkeys::Hotkeys::validate(spec).map_err(|e| e.to_string())
}

impl App {
    fn init_ui(&mut self) {
        self.active_hotkeys = HotkeySettings { toggle: String::new(), add_selection: String::new() };
        match hotkeys::Hotkeys::new(self.sink.clone()) {
            Ok(mut hk) => {
                match apply_with_fallback(&mut hk, &self.cfg.hotkeys) {
                    Ok(used) => {
                        info!(
                            bascule = %hotkey_label(&used.toggle),
                            ajout = %hotkey_label(&used.add_selection),
                            "raccourcis enregistrés"
                        );
                        if used != self.cfg.hotkeys {
                            self.on_hotkey_fallback(&used);
                        }
                        self.active_hotkeys = used;
                    }
                    Err(e) => {
                        warn!("raccourcis : {e}");
                        toast::show(&format!("Aucun raccourci actif : {e}. Menu Raccourcis… pour en choisir."), ToastKind::Warning);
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

    /// Un raccourci de la configuration est pris sur ce PC. Si c'était le raccourci PAR DÉFAUT,
    /// le repli est enregistré dans la configuration (la bulle ne reviendra pas à chaque démarrage) ;
    /// si l'utilisateur l'avait choisi lui-même, son choix est gardé et le repli ne vaut que pour
    /// cette session.
    fn on_hotkey_fallback(&mut self, used: &HotkeySettings) {
        let d = HotkeySettings::default();
        let mut persisted = self.cfg.hotkeys.clone();
        let mut changed = false;
        if used.toggle != self.cfg.hotkeys.toggle && self.cfg.hotkeys.toggle == d.toggle && !used.toggle.is_empty() {
            persisted.toggle = used.toggle.clone();
            changed = true;
        }
        if used.add_selection != self.cfg.hotkeys.add_selection
            && self.cfg.hotkeys.add_selection == d.add_selection
            && !used.add_selection.is_empty()
        {
            persisted.add_selection = used.add_selection.clone();
            changed = true;
        }
        let msg = if changed {
            self.cfg.hotkeys = persisted;
            self.save_config();
            format!(
                "Raccourci par défaut déjà pris sur ce PC : {} / {} enregistrés à la place (modifiables dans Raccourcis…).",
                hotkey_label(&used.toggle),
                hotkey_label(&used.add_selection)
            )
        } else {
            format!(
                "Raccourci déjà pris par une autre application : {} / {} utilisés pour cette session (menu Raccourcis… pour choisir).",
                hotkey_label(&used.toggle),
                hotkey_label(&used.add_selection)
            )
        };
        warn!("{msg}");
        toast::show(&msg, ToastKind::Warning);
    }

    fn ensure_float(&mut self) {
        if let Some(f) = self.float.as_mut() {
            f.set_visible(true);
            return;
        }
        let status = self.ui_status();
        match create_float_shown(self.cfg.ui.float_pos, self.cfg.ui.float_size, &status, self.sink.clone()) {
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
            hotkey_toggle: if self.active_hotkeys.toggle.trim().is_empty() {
                String::new()
            } else {
                hotkeys::display_hotkey(&self.active_hotkeys.toggle)
            },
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
            AppEvent::TrayClick => {
                // Un double-clic (geste courant sur une icône) ne doit basculer qu'une fois.
                let dbl = Duration::from_millis(unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as u64);
                if self.last_tray_click.is_some_and(|t| t.elapsed() < dbl) {
                    self.last_tray_click = None;
                    return;
                }
                self.last_tray_click = Some(Instant::now());
                self.set_listening(!self.listening);
            }
            AppEvent::Hotkey(HotkeyAction::ToggleListening) | AppEvent::Float(FloatEvent::Clicked) => {
                self.set_listening(!self.listening)
            }
            AppEvent::SelectionCaptured(t) => {
                // Ajout à confirmer : une sélection prise par erreur n'entre pas dans le prompt.
                let words: Vec<String> = self.vocab.words().iter().rev().cloned().collect();
                dialogs::open_add_word(Some(&t), &words, self.sink.clone());
            }
            AppEvent::SessionLocked(locked) => self.on_session_lock(locked),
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
                    // Bloquant jusqu'à la fermeture du menu ; le menu a mis le bouton au premier
                    // plan : on rend la main à la fenêtre où l'utilisateur travaillait.
                    t.show_menu_at(f.hwnd(), x, y);
                    userinput::restore_foreground_after_menu();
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
        if on && self.audio.is_none() {
            self.retry_audio();
        }
        let Some(audio) = self.audio.as_ref() else {
            let why = self.audio_unavailable.clone().unwrap_or_else(|| "audio indisponible".into());
            toast::show(&format!("Écoute impossible : {why}"), ToastKind::Error);
            return;
        };
        if on {
            if let BackendState::Unavailable { reason } = &self.backend {
                toast::show(
                    &format!("Transcription indisponible : {reason}. Menu > Réessayer le GPU."),
                    ToastKind::Error,
                );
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
        if let Some(e) = self.engine.as_ref() {
            e.set_listening(on);
        }
        self.listening = on;
    }

    /// Le modèle VAD manquait au lancement : nouvel essai (après scripts\fetch-models.ps1).
    fn retry_audio(&mut self) {
        let Some(tx) = self.seg_tx.clone() else { return };
        match AudioHandle::spawn(self.vad_path.clone(), self.cfg.vad.clone(), tx, self.sink.clone(), None) {
            Ok(a) => {
                info!("audio disponible (modèle VAD chargé)");
                self.audio = Some(a);
                self.audio_unavailable = None;
                self.error = None;
            }
            Err(e) => {
                let msg = format!(
                    "modèle VAD introuvable ou invalide ({}) : lancer scripts\\fetch-models.ps1 ({e:#})",
                    self.vad_path.display()
                );
                self.audio_unavailable = Some(msg);
            }
        }
    }

    /// Verrouillage (Win+L), déconnexion de la console ou d'une session à distance : l'écoute est
    /// coupée SANS garder la phrase en cours ni les phrases en attente (rien n'est tapé, rien n'entre
    /// dans l'historique). Au retour, l'écoute reste coupée et une bulle le dit.
    fn on_session_lock(&mut self, locked: bool) {
        if locked {
            if self.listening {
                if let Some(a) = self.audio.as_ref() {
                    a.stop_discard();
                } else {
                    crate::vad::discard_all_pending();
                }
                if let Some(e) = self.engine.as_ref() {
                    e.set_listening(false);
                }
                self.listening = false;
                self.busy = false;
                self.stopped_by_lock = true;
                info!("session verrouillée : écoute coupée, phrases en cours jetées");
            }
        } else if std::mem::take(&mut self.stopped_by_lock) {
            info!("session rouverte : écoute toujours coupée");
            toast::show(
                "L'écoute a été coupée au verrouillage de la session (rien de ce qui a été dit n'a été tapé). Réactivez-la avec le raccourci.",
                ToastKind::Info,
            );
        }
    }

    fn capture_selection(&self) {
        let sink = self.sink.clone();
        let r = std::thread::Builder::new().name("sv-selection".into()).spawn(move || {
            let res = {
                let _g = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                selection::capture_selection(Duration::from_millis(400))
            };
            match res {
                Ok(Some(t)) => sink.send(AppEvent::SelectionCaptured(t)),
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
            MenuAction::ToggleListening => {
                self.set_listening(!self.listening);
                // Le menu a pris le premier plan : on le rend à la fenêtre de travail.
                userinput::restore_foreground_after_menu();
            }
            MenuAction::AddWord => {
                let words: Vec<String> = self.vocab.words().iter().rev().cloned().collect();
                dialogs::open_add_word(None, &words, self.sink.clone())
            }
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
                userinput::restore_foreground_after_menu();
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
                // Erreur fatale : la source est arrêtée par le thread audio.
                error!("audio : {e}");
                toast::show(&e, ToastKind::Error);
                self.error = Some(e);
                self.listening = false;
                if let Some(eng) = self.engine.as_ref() {
                    eng.set_listening(false);
                }
            }
            AudioEvent::Warning(w) => {
                // Erreur passagère (déjà limitée en fréquence par le thread audio) : l'écoute continue.
                toast::show(&w, ToastKind::Warning);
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
                        let stopped = self.listening;
                        if stopped {
                            // Sinon chaque phrase finirait en erreur, avec une bulle à chaque fois.
                            self.set_listening(false);
                        }
                        toast::show(
                            &format!(
                                "Transcription indisponible : {reason}.{} Menu > Réessayer le GPU.",
                                if stopped { " Écoute coupée." } else { "" }
                            ),
                            ToastKind::Error,
                        );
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
        let OutputEvent::Injected { outcome, .. } = o;
        if let InjectOutcome::NotTyped(n) = outcome {
            // Le message dépend de ce qui s'est réellement passé (partiel, presse-papiers ou non).
            let mut msg = n.message();
            if matches!(n.reason, NotTypedReason::OwnWindow | NotTypedReason::Shell | NotTypedReason::MenuOpen) {
                msg.push_str(" Cliquez dans la fenêtre où taper avant de dicter.");
            }
            toast::show(&msg, ToastKind::Warning);
        }
    }

    fn on_dialog(&mut self, d: DialogResult) {
        match d {
            DialogResult::AddWord(raw) => self.add_word(&raw),
            DialogResult::RemoveWord(w) => match self.vocab.remove_word(&w) {
                Ok(true) => {
                    self.push_vocab();
                    info!("mot retiré du vocabulaire");
                    let words: Vec<String> = self.vocab.words().iter().rev().cloned().collect();
                    dialogs::refresh_words(&words);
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
                let words: Vec<String> = self.vocab.words().iter().rev().cloned().collect();
                dialogs::refresh_words(&words);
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

    /// Arrêt dans l'ordre : UI, audio (la phrase en cours est vidée), moteur (transcrit ce qui
    /// reste en file, délai borné), sortie (tape les dernières phrases). Idempotent : appelé à la
    /// sortie normale, ou directement par WM_ENDSESSION (fermeture de session Windows).
    fn shutdown_now(&mut self) {
        if self.engine.is_none() && self.audio.is_none() && self.output.is_none() {
            return;
        }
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
        // Dernier émetteur de segments : le moteur voit la fin du flux et s'arrête dès la file vide.
        self.seg_tx = None;
        if let Some(e) = self.engine.take() {
            e.shutdown();
        }
        if let Some(o) = self.output.take() {
            let _ = o.join();
        }
        info!("arrêt terminé");
    }
}

/// Crée le bouton flottant ET l'affiche (la fenêtre est créée sans WS_VISIBLE).
fn create_float_shown(pos: Option<(i32, i32)>, size: u32, status: &UiStatus, sink: EventSink) -> Result<FloatButton> {
    let mut f = FloatButton::create(pos, size, status, sink)?;
    f.set_visible(true);
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Le bouton flottant doit être VISIBLE dès sa création par l'App (défaut float_visible = true).
    /// Crée une petite fenêtre ~0,1 s dans la session de l'utilisateur
    /// (scripts/test-interactive.ps1 -Filter bouton_flottant -IncludeIgnored).
    #[test]
    #[ignore]
    fn bouton_flottant_visible_au_demarrage() {
        if crate::win::in_service_session() {
            eprintln!("session 0 : pas de bureau, test ignoré");
            return;
        }
        let (tx, _rx) = unbounded();
        let status = UiStatus { listen: ListenState::Off, backend: BackendState::Loading, error: None };
        let f = create_float_shown(Some((40, 40)), 48, &status, EventSink::detached(tx)).unwrap();
        let hwnd = windows::Win32::Foundation::HWND(f.hwnd() as *mut core::ffi::c_void);
        let visible = unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd) }.as_bool();
        drop(f);
        assert!(visible, "bouton flottant créé mais invisible");
    }
}

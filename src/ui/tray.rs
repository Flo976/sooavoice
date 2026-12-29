//! Icône de la zone de notification et son menu clic droit (`tray-icon 0.24.2`, menus `muda 0.19`
//! via `tray_icon::menu`). Clic gauche = bascule de l'écoute (`AppEvent::TrayClick`).
//!
//! Le menu est mis à jour sur place (textes, coches) ; il n'est reconstruit que si sa structure change
//! (liste des micros, entrée « Réessayer le GPU »). L'ancien menu est gardé en vie une génération, au cas
//! où il serait encore affiché pendant la reconstruction.

use crate::types::{AppEvent, BackendState, DeviceId, EventSink, MenuAction, MenuState, Mode, UiStatus};
use crate::ui::icons;
use crate::voix::VOIX;
use anyhow::{Context, Result};
use tray_icon::menu::{CheckMenuItem, ContextMenu, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

// Identifiants fixes des entrées (MenuId = chaîne).
pub const ID_INFO: &str = "info";
pub const ID_OUVRIR: &str = "ouvrir";
/// Trois choix exclusifs : micro coupé, dictée (`toggle`, identifiant historique), mode pilote.
pub const ID_MODE_OFF: &str = "mode_off";
pub const ID_TOGGLE: &str = "toggle";
pub const ID_PILOT: &str = "pilot";
pub const ID_PILOT_WORDS: &str = "pilot_words";
pub const ID_PILOT_HANDS_FREE: &str = "pilot_hands_free";
pub const ID_VOIX: &str = "pilot_voice";
/// Préfixe du sous-menu « Voix » (`voix:F1`).
pub const ID_VOIX_PREFIX: &str = "voix:";
pub const ID_ADD_WORD: &str = "add_word";
pub const ID_REPLACEMENTS: &str = "replacements";
pub const ID_HISTORY: &str = "history";
pub const ID_HOTKEYS: &str = "hotkeys";
pub const ID_FLOAT: &str = "float";
pub const ID_AUTOSTART: &str = "autostart";
pub const ID_CPU_ONLY: &str = "cpu_only";
pub const ID_QUALITY: &str = "quality_first";
pub const ID_RETRY_GPU: &str = "retry_gpu";
pub const ID_OPEN_DATA: &str = "open_data";
pub const ID_PASTE_CMD: &str = "paste_cmd";
pub const ID_PAIR: &str = "pair_relay";
pub const ID_CLEAN_CMD: &str = "clean_cmd";
pub const ID_CLEAN_ALL_CMD: &str = "clean_all_cmd";
pub const ID_ENTER_CMD: &str = "enter_cmd";
pub const ID_ENTER_SOIT: &str = "enter_soit";
pub const ID_CORRECT_CMD: &str = "correct_cmd";
pub const ID_CORRECTION_AUTO: &str = "correction_auto";
pub const ID_APERCU: &str = "apercu_direct";
/// Préfixe du sous-menu « Correction automatique après » (`delai_silence:2`).
pub const ID_DELAI_SILENCE_PREFIX: &str = "delai_silence:";
/// Silences proposés dans le menu (config.toml accepte 1 à 10 s).
pub const DELAI_SILENCE_CHOICES: [u32; 5] = [1, 2, 3, 5, 10];
pub const ID_KEYWORDS: &str = "keywords";
pub const ID_LEARN_CMDS: &str = "learn_commands";
/// Préfixe du sous-menu « Fafao efface » (`clean_words:5`).
pub const ID_CLEAN_WORDS_PREFIX: &str = "clean_words:";
/// Nombres de mots proposés dans le menu (config.toml accepte 1 à 10).
pub const CLEAN_WORDS_CHOICES: [u32; 4] = [3, 4, 5, 6];
pub const ID_QUIT: &str = "quit";
pub const ID_MEETING: &str = "meeting";
pub const ID_MEETING_PAUSE: &str = "meeting_pause";
pub const ID_VOICEPRINTS: &str = "voiceprints";
pub const ID_MEETINGS_DIR: &str = "meetings_dir";
/// Case « Dictée en malgache » (`[engine] dictation_language`).
pub const ID_DICTATION_MG: &str = "dictation_malagasy";
/// Préfixe des entrées du sous-menu Micro ; `device:` seul = périphérique par défaut.
pub const ID_DEVICE_PREFIX: &str = "device:";

/// Traduit un identifiant d'entrée de menu en action. `None` pour les entrées sans action.
pub fn parse_menu_id(id: &str) -> Option<MenuAction> {
    Some(match id {
        ID_OUVRIR => MenuAction::OuvrirFenetre,
        ID_MODE_OFF => MenuAction::SetMode(Mode::Coupe),
        ID_TOGGLE => MenuAction::SetMode(Mode::Dictee),
        ID_PILOT => MenuAction::SetMode(Mode::Pilote),
        ID_PILOT_HANDS_FREE => MenuAction::TogglePilotHandsFree,
        ID_VOIX => MenuAction::ToggleVoix,
        ID_ADD_WORD => MenuAction::AddWord,
        ID_REPLACEMENTS => MenuAction::Replacements,
        ID_HISTORY => MenuAction::History,
        ID_HOTKEYS => MenuAction::Hotkeys,
        ID_FLOAT => MenuAction::ToggleFloat,
        ID_APERCU => MenuAction::ToggleApercu,
        ID_AUTOSTART => MenuAction::ToggleAutostart,
        ID_CPU_ONLY => MenuAction::ToggleCpuOnly,
        ID_QUALITY => MenuAction::ToggleQualityFirst,
        ID_RETRY_GPU => MenuAction::RetryGpu,
        ID_OPEN_DATA => MenuAction::OpenDataDir,
        ID_PASTE_CMD => MenuAction::TogglePasteCommand,
        ID_PAIR => MenuAction::PairRelay,
        ID_CLEAN_CMD => MenuAction::ToggleCleanCommand,
        ID_CLEAN_ALL_CMD => MenuAction::ToggleCleanAllCommand,
        ID_ENTER_CMD => MenuAction::ToggleEnterCommand,
        ID_ENTER_SOIT => MenuAction::ToggleEnterSoit,
        ID_CORRECT_CMD => MenuAction::ToggleCorrectCommand,
        ID_CORRECTION_AUTO => MenuAction::ToggleCorrectionAuto,
        ID_LEARN_CMDS => MenuAction::LearnCommands,
        ID_MEETING => MenuAction::MeetingToggle,
        ID_MEETING_PAUSE => MenuAction::MeetingPause,
        ID_VOICEPRINTS => MenuAction::Voiceprints,
        ID_MEETINGS_DIR => MenuAction::OpenMeetingsDir,
        ID_QUIT => MenuAction::Quit,
        ID_DICTATION_MG => MenuAction::ToggleDictationMalagasy,
        other if other.starts_with(ID_CLEAN_WORDS_PREFIX) => {
            let n: u32 = other[ID_CLEAN_WORDS_PREFIX.len()..].parse().ok()?;
            if !(1..=10).contains(&n) {
                return None;
            }
            MenuAction::SetCleanWords(n)
        }
        other if other.starts_with(ID_DELAI_SILENCE_PREFIX) => {
            let n: u32 = other[ID_DELAI_SILENCE_PREFIX.len()..].parse().ok()?;
            if !(1..=10).contains(&n) {
                return None;
            }
            MenuAction::SetDelaiSilence(n)
        }
        other if other.starts_with(ID_VOIX_PREFIX) => {
            let nom = &other[ID_VOIX_PREFIX.len()..];
            MenuAction::SetVoix(VOIX.iter().find(|v| **v == nom)?.to_string())
        }
        other => {
            let dev = other.strip_prefix(ID_DEVICE_PREFIX)?;
            if dev.is_empty() {
                MenuAction::SelectDevice(None)
            } else {
                MenuAction::SelectDevice(Some(DeviceId(dev.to_string())))
            }
        }
    })
}

/// Identifiant de menu d'un périphérique (`None` = par défaut).
pub fn device_menu_id(dev: Option<&DeviceId>) -> String {
    match dev {
        None => ID_DEVICE_PREFIX.to_string(),
        Some(d) => format!("{ID_DEVICE_PREFIX}{}", d.0),
    }
}

/// Ligne d'information grisée en tête de menu.
pub fn info_text(menu: &MenuState) -> String {
    let s = if let Some(err) = &menu.last_error {
        format!("Erreur : {}", err.trim())
    } else {
        match &menu.backend {
            BackendState::Loading => "Chargement du modèle…".to_string(),
            BackendState::Gpu { device_name } if device_name.trim().is_empty() => "GPU".to_string(),
            BackendState::Gpu { device_name } => format!("GPU : {}", device_name.trim()),
            BackendState::CpuFallback { reason } if reason.trim().is_empty() => "CPU de secours".to_string(),
            BackendState::CpuFallback { reason } => format!("CPU de secours : {}", reason.trim()),
            BackendState::Distant { nom } => format!("Transcription par {nom}"),
            BackendState::Unavailable { reason } => format!("Moteur indisponible : {}", reason.trim()),
        }
    };
    escape_menu_text(&icons::truncate_chars(&s, 80))
}

/// Texte de l'entrée « Dictée », raccourci aligné à droite (tabulation Win32).
pub fn toggle_text(menu: &MenuState) -> String {
    with_hotkey("Dictée", &menu.hotkey_toggle)
}

/// Texte de l'entrée « Mode pilote », raccourci à droite.
pub fn pilot_text(menu: &MenuState) -> String {
    with_hotkey("Mode pilote (ordres vocaux)", &menu.hotkey_pilot)
}

/// Ligne grisée des mots de contrôle du pilote.
pub const PILOT_WORDS_TEXT: &str = "Pilote : Ajanony = arrêter, Eny = oui, Tsia = non";

/// Choix de l'écoute du pilote : coché, il écoute tout ; sinon, seulement touche maintenue.
pub fn hands_free_text(menu: &MenuState) -> String {
    if menu.pilot_key.is_empty() {
        "Pilote mains libres (aucune touche réglée)".into()
    } else {
        format!("Pilote mains libres (sinon : maintenir {} pour parler)", menu.pilot_key)
    }
}

/// Libellé d'une voix dans le sous-menu.
pub fn voix_label(nom: &str) -> String {
    match nom.as_bytes().first() {
        Some(b'F') => format!("{nom} (femme)"),
        Some(b'M') => format!("{nom} (homme)"),
        _ => format!("Voix de {nom}"),
    }
}

/// Libellé d'un micro dans le sous-menu.
pub fn device_label(name: &str, is_default: bool) -> String {
    let name = escape_menu_text(&icons::truncate_chars(name.trim(), 60));
    if is_default { format!("{name} (par défaut de Windows)") } else { name }
}

/// `&` introduit un raccourci clavier dans les menus Win32 : on le double pour l'afficher.
pub fn escape_menu_text(s: &str) -> String {
    s.replace('&', "&&")
}

/// Entrée « Démarrer une réunion » / « Arrêter la réunion », raccourci à droite.
pub fn meeting_text(menu: &MenuState) -> String {
    let m = &menu.meeting;
    let base = if m.active {
        "Arrêter la réunion"
    } else if m.finishing {
        "Réunion : transcription finale…"
    } else {
        "Démarrer une réunion"
    };
    with_hotkey(base, &m.hotkey_toggle)
}

/// Entrée « Mettre la réunion en pause » / « Reprendre la réunion ».
pub fn meeting_pause_text(menu: &MenuState) -> String {
    let base = if menu.meeting.paused { "Reprendre la réunion" } else { "Mettre la réunion en pause" };
    with_hotkey(base, &menu.meeting.hotkey_pause)
}

fn with_hotkey(base: &str, hk: &str) -> String {
    if hk.trim().is_empty() { base.to_string() } else { format!("{base}\t{}", escape_menu_text(hk.trim())) }
}

/// Mots des commandes vocales actifs : malgaches, ou français en dictée malgache (contrat, D2).
/// Ordre : coller, effacer, tout effacer, Entrée.
fn command_words(menu: &MenuState) -> [&'static str; 4] {
    if menu.dictation_malagasy {
        ["Colle", "Efface", "Efface tout", "Envoie"]
    } else {
        ["Apetaho", "Fafao", "Fafao daholo", "Alefa"]
    }
}

/// Ligne grisée des mots-clés actuels des commandes vocales.
pub fn keywords_text(menu: &MenuState) -> String {
    let [colle, efface, tout, entree] = command_words(menu);
    // « Amboary » : dictée en français seulement (mot malgache ordinaire, correcteur français).
    let corriger = if menu.dictation_malagasy { "" } else { ", Amboary = corriger" };
    format!(
        "Mots-clés : {colle} = coller, {efface} = effacer {} mots, {tout} = tout effacer, {entree} = Entrée{corriger}",
        menu.clean_words
    )
}

/// Case du mode « correction auto » (silence du menu).
pub fn correction_auto_text(menu: &MenuState) -> String {
    format!("Correction automatique (après {} s de silence)", menu.delai_silence_s)
}

/// Libellé d'un silence du sous-menu.
pub fn delai_label(n: u32) -> String {
    if n == 1 { "1 seconde".into() } else { format!("{n} secondes") }
}

/// Entrée de la commande « Fafao » (nombre de mots du menu).
pub fn clean_cmd_text(menu: &MenuState) -> String {
    format!("Commande « {} » (effacer {} mots)", command_words(menu)[1], menu.clean_words)
}

/// Entrée de la commande « Apetaho » / « Colle ».
pub fn paste_cmd_text(menu: &MenuState) -> String {
    format!("Commande « {} » (coller)", command_words(menu)[0])
}

/// Entrée de la commande « Fafao daholo » / « Efface tout ».
pub fn clean_all_cmd_text(menu: &MenuState) -> String {
    format!("Commande « {} » (tout effacer)", command_words(menu)[2])
}

/// Entrée de la commande « Alefa » / « Envoie ».
pub fn enter_cmd_text(menu: &MenuState) -> String {
    format!("Commande « {} » (Entrée, après une pause)", command_words(menu)[3])
}

/// Sous-menu du nombre de mots effacés.
pub fn clean_sub_text(menu: &MenuState) -> String {
    format!("« {} » efface", command_words(menu)[1])
}

fn retry_visible(menu: &MenuState) -> bool {
    matches!(menu.backend, BackendState::CpuFallback { .. } | BackendState::Unavailable { .. })
}

/// Partie du `MenuState` qui impose une reconstruction du menu.
#[derive(Debug, Clone, PartialEq)]
struct Structure {
    devices: Vec<(DeviceId, String, bool)>,
    retry: bool,
}

impl Structure {
    fn of(menu: &MenuState) -> Self {
        Self {
            devices: menu.devices.iter().map(|d| (d.id.clone(), d.name.clone(), d.is_default)).collect(),
            retry: retry_visible(menu),
        }
    }
}

/// Entrées du menu gardées pour les mises à jour sur place.
struct Built {
    menu: Menu,
    info: MenuItem,
    mode_off: CheckMenuItem,
    toggle: CheckMenuItem,
    pilot: CheckMenuItem,
    hands_free: CheckMenuItem,
    voix: CheckMenuItem,
    voix_sub: Submenu,
    voix_noms: Vec<(&'static str, CheckMenuItem)>,
    meeting: MenuItem,
    meeting_pause: MenuItem,
    float: CheckMenuItem,
    autostart: CheckMenuItem,
    cpu_only: CheckMenuItem,
    quality: CheckMenuItem,
    keywords: MenuItem,
    paste_cmd: CheckMenuItem,
    clean_cmd: CheckMenuItem,
    clean_all_cmd: CheckMenuItem,
    enter_cmd: CheckMenuItem,
    enter_soit: CheckMenuItem,
    correct_cmd: CheckMenuItem,
    correction_auto: CheckMenuItem,
    apercu: CheckMenuItem,
    delai_silence: Vec<(u32, CheckMenuItem)>,
    clean_words: Vec<(u32, CheckMenuItem)>,
    device_default: CheckMenuItem,
    devices: Vec<(DeviceId, CheckMenuItem)>,
    structure: Structure,
    dictation_mg: CheckMenuItem,
    clean_sub: Submenu,
}

pub struct Tray {
    icon: TrayIcon,
    built: Built,
    /// Menu précédent, gardé vivant une génération (il peut être encore affiché).
    _previous: Option<Menu>,
    status: UiStatus,
}

impl Tray {
    /// Installe MenuEvent::set_event_handler et TrayIconEvent::set_event_handler → sink.
    pub fn new(status: &UiStatus, menu: &MenuState, sink: EventSink) -> Result<Self> {
        let built = build_menu(menu)?;
        let (rgba, w, h) = icons::tray_rgba(status);
        let icon = tray_icon::Icon::from_rgba(rgba, w, h).context("icône de notification")?;
        let tray = TrayIconBuilder::new()
            .with_id("sooavoice")
            .with_icon(icon)
            .with_tooltip(icons::tooltip(status))
            .with_menu(Box::new(built.menu.clone()))
            .with_menu_on_left_click(false)
            .build()
            .context("création de l'icône de notification")?;

        let menu_sink = sink.clone();
        MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
            if let Some(action) = parse_menu_id(ev.id().as_ref()) {
                menu_sink.send(AppEvent::Menu(action));
            }
        }));
        TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                sink.send(AppEvent::TrayClick);
            }
        }));

        Ok(Self { icon: tray, built, _previous: None, status: status.clone() })
    }

    pub fn set_status(&mut self, status: &UiStatus) {
        if *status == self.status {
            return;
        }
        let (rgba, w, h) = icons::tray_rgba(status);
        if let Ok(icon) = tray_icon::Icon::from_rgba(rgba, w, h) {
            let _ = self.icon.set_icon(Some(icon));
        }
        let _ = self.icon.set_tooltip(Some(icons::tooltip(status)));
        self.status = status.clone();
    }

    pub fn set_menu_state(&mut self, menu: &MenuState) {
        if Structure::of(menu) != self.built.structure {
            match build_menu(menu) {
                Ok(new) => {
                    self.icon.set_menu(Some(Box::new(new.menu.clone())));
                    let old = std::mem::replace(&mut self.built, new);
                    self._previous = Some(old.menu);
                }
                Err(_) => update_in_place(&self.built, menu),
            }
        } else {
            // Toujours réappliquer les coches : muda inverse une case cochée au clic, même si
            // l'App refuse ensuite le changement (ex. échec d'écriture du registre).
            update_in_place(&self.built, menu);
        }
    }

    /// Affiche le menu à une position écran (clic droit sur le bouton flottant).
    /// Limite connue : le menu Win32 met `owner_hwnd` au premier plan (focus de l'appli cible perdu).
    pub fn show_menu_at(&self, owner_hwnd: isize, x: i32, y: i32) {
        use windows::Win32::Foundation::{HWND, RECT};
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let mut rect = RECT::default();
        let hwnd = HWND(owner_hwnd as *mut core::ffi::c_void);
        // La position attendue par muda est relative au coin haut-gauche de la fenêtre propriétaire.
        let pos = if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
            Some(tray_icon::dpi::Position::Physical(tray_icon::dpi::PhysicalPosition::new(
                x - rect.left,
                y - rect.top,
            )))
        } else {
            None
        };
        // SAFETY : `owner_hwnd` est une fenêtre valide de ce thread (contrat de l'appelant).
        unsafe {
            self.built.menu.show_context_menu_for_hwnd(owner_hwnd, pos);
        }
    }
}

fn update_in_place(b: &Built, menu: &MenuState) {
    b.info.set_text(info_text(menu));
    b.mode_off.set_checked(menu.mode == Mode::Coupe);
    b.toggle.set_text(toggle_text(menu));
    b.toggle.set_checked(menu.mode == Mode::Dictee);
    b.pilot.set_text(pilot_text(menu));
    b.pilot.set_checked(menu.mode == Mode::Pilote);
    b.hands_free.set_text(hands_free_text(menu));
    b.hands_free.set_checked(menu.pilot_hands_free);
    b.voix.set_checked(menu.voix);
    b.voix_sub.set_enabled(menu.voix);
    for (nom, item) in &b.voix_noms {
        item.set_checked(menu.voix_nom == *nom);
    }
    b.meeting.set_text(meeting_text(menu));
    b.meeting.set_enabled(!menu.meeting.finishing || menu.meeting.active);
    b.meeting_pause.set_text(meeting_pause_text(menu));
    b.meeting_pause.set_enabled(menu.meeting.active);
    b.float.set_checked(menu.float_visible);
    b.autostart.set_checked(menu.autostart);
    b.cpu_only.set_checked(menu.cpu_only);
    b.quality.set_checked(menu.quality_first);
    b.keywords.set_text(keywords_text(menu));
    b.paste_cmd.set_text(paste_cmd_text(menu));
    b.paste_cmd.set_checked(menu.paste_command);
    b.clean_cmd.set_text(clean_cmd_text(menu));
    b.clean_cmd.set_checked(menu.clean_command);
    b.clean_all_cmd.set_text(clean_all_cmd_text(menu));
    b.clean_all_cmd.set_checked(menu.clean_all_command);
    b.enter_cmd.set_text(enter_cmd_text(menu));
    b.enter_cmd.set_checked(menu.enter_command);
    b.enter_soit.set_checked(menu.enter_accept_soit);
    b.enter_soit.set_enabled(menu.enter_command && menu.legacy_sooa);
    b.correct_cmd.set_checked(menu.correct_command);
    b.correction_auto.set_text(correction_auto_text(menu));
    b.correction_auto.set_checked(menu.correction_auto);
    b.apercu.set_checked(menu.apercu_direct);
    for (n, item) in &b.delai_silence {
        item.set_checked(menu.delai_silence_s == *n);
    }
    for (n, item) in &b.clean_words {
        item.set_checked(menu.clean_words == *n);
    }
    b.device_default.set_checked(menu.selected_device.is_none());
    for (id, item) in &b.devices {
        item.set_checked(menu.selected_device.as_ref() == Some(id));
    }
    b.dictation_mg.set_checked(menu.dictation_malagasy);
    b.clean_sub.set_text(clean_sub_text(menu));
}

fn build_menu(menu: &MenuState) -> Result<Built> {
    let m = Menu::new();
    let ouvrir = MenuItem::with_id(ID_OUVRIR, "Ouvrir Sooavoice", true, None);
    let info = MenuItem::with_id(ID_INFO, info_text(menu), false, None);
    let mode_off = CheckMenuItem::with_id(ID_MODE_OFF, "Micro coupé", true, menu.mode == Mode::Coupe, None);
    let toggle = CheckMenuItem::with_id(ID_TOGGLE, toggle_text(menu), true, menu.mode == Mode::Dictee, None);
    let pilot = CheckMenuItem::with_id(ID_PILOT, pilot_text(menu), true, menu.mode == Mode::Pilote, None);
    let hands_free = CheckMenuItem::with_id(ID_PILOT_HANDS_FREE, hands_free_text(menu), true, menu.pilot_hands_free, None);
    let voix = CheckMenuItem::with_id(ID_VOIX, "Réponses à voix haute", true, menu.voix, None);
    let voix_sub = Submenu::new("Voix", menu.voix);
    let mut voix_noms = Vec::new();
    for nom in VOIX {
        let item = CheckMenuItem::with_id(format!("{ID_VOIX_PREFIX}{nom}"), voix_label(nom), true, menu.voix_nom == nom, None);
        voix_sub.append(&item)?;
        voix_noms.push((nom, item));
    }
    let pilot_words = MenuItem::with_id(ID_PILOT_WORDS, PILOT_WORDS_TEXT, false, None);
    let add_word = MenuItem::with_id(ID_ADD_WORD, "Ajouter un mot…", true, None);
    let repl = MenuItem::with_id(ID_REPLACEMENTS, "Remplacements…", true, None);
    let hist = MenuItem::with_id(ID_HISTORY, "Historique…", true, None);
    let meeting = MenuItem::with_id(ID_MEETING, meeting_text(menu), !menu.meeting.finishing || menu.meeting.active, None);
    let meeting_pause = MenuItem::with_id(ID_MEETING_PAUSE, meeting_pause_text(menu), menu.meeting.active, None);
    let voiceprints = MenuItem::with_id(ID_VOICEPRINTS, "Empreintes vocales…", true, None);
    let meetings_dir = MenuItem::with_id(ID_MEETINGS_DIR, "Ouvrir le dossier des réunions", true, None);

    let mic = Submenu::new("Micro", true);
    let default_name = menu.devices.iter().find(|d| d.is_default).map(|d| d.name.trim().to_string());
    let default_label = match default_name {
        Some(n) if !n.is_empty() => format!("Par défaut ({})", escape_menu_text(&icons::truncate_chars(&n, 50))),
        _ => "Par défaut".to_string(),
    };
    let device_default =
        CheckMenuItem::with_id(device_menu_id(None), default_label, true, menu.selected_device.is_none(), None);
    mic.append(&device_default)?;
    let mut devices = Vec::new();
    if !menu.devices.is_empty() {
        mic.append(&PredefinedMenuItem::separator())?;
    }
    for d in &menu.devices {
        let item = CheckMenuItem::with_id(
            device_menu_id(Some(&d.id)),
            device_label(&d.name, d.is_default),
            true,
            menu.selected_device.as_ref() == Some(&d.id),
            None,
        );
        mic.append(&item)?;
        devices.push((d.id.clone(), item));
    }

    let hotkeys = MenuItem::with_id(ID_HOTKEYS, "Raccourcis…", true, None);
    let float = CheckMenuItem::with_id(ID_FLOAT, "Bouton flottant", true, menu.float_visible, None);
    let autostart = CheckMenuItem::with_id(ID_AUTOSTART, "Démarrer avec Windows", true, menu.autostart, None);
    let cpu_only = CheckMenuItem::with_id(ID_CPU_ONLY, "Utiliser le processeur (sans carte graphique)", true, menu.cpu_only, None);
    let quality = CheckMenuItem::with_id(ID_QUALITY, "Priorité à la qualité (garder la carte graphique, même lente)", true, menu.quality_first, None);
    let keywords = MenuItem::with_id(ID_KEYWORDS, keywords_text(menu), false, None);
    let paste_cmd = CheckMenuItem::with_id(ID_PASTE_CMD, paste_cmd_text(menu), true, menu.paste_command, None);
    let pair = MenuItem::with_id(ID_PAIR, "Appairer une machine Linux (relais)…", true, None);
    let clean_cmd = CheckMenuItem::with_id(ID_CLEAN_CMD, clean_cmd_text(menu), true, menu.clean_command, None);
    let clean_all_cmd = CheckMenuItem::with_id(ID_CLEAN_ALL_CMD, clean_all_cmd_text(menu), true, menu.clean_all_command, None);
    let enter_cmd = CheckMenuItem::with_id(ID_ENTER_CMD, enter_cmd_text(menu), true, menu.enter_command, None);
    let enter_soit = CheckMenuItem::with_id(
        ID_ENTER_SOIT,
        "Anciennes commandes : accepter « Soit valide »",
        menu.enter_command && menu.legacy_sooa,
        menu.enter_accept_soit,
        None,
    );
    let correct_cmd =
        CheckMenuItem::with_id(ID_CORRECT_CMD, "Commande « Amboary » (corriger)", true, menu.correct_command, None);
    let correction_auto =
        CheckMenuItem::with_id(ID_CORRECTION_AUTO, correction_auto_text(menu), true, menu.correction_auto, None);
    let apercu = CheckMenuItem::with_id(ID_APERCU, "Frappe en direct", true, menu.apercu_direct, None);
    let delai_sub = Submenu::new("Correction automatique après", true);
    let mut delai_silence = Vec::new();
    for n in DELAI_SILENCE_CHOICES {
        let item = CheckMenuItem::with_id(
            format!("{ID_DELAI_SILENCE_PREFIX}{n}"),
            delai_label(n),
            true,
            menu.delai_silence_s == n,
            None,
        );
        delai_sub.append(&item)?;
        delai_silence.push((n, item));
    }
    let learn = MenuItem::with_id(ID_LEARN_CMDS, "Apprendre les commandes vocales…", true, None);
    let clean_sub = Submenu::new(clean_sub_text(menu), true);
    let mut clean_words = Vec::new();
    for n in CLEAN_WORDS_CHOICES {
        let item = CheckMenuItem::with_id(
            format!("{ID_CLEAN_WORDS_PREFIX}{n}"),
            format!("{n} mots"),
            true,
            menu.clean_words == n,
            None,
        );
        clean_sub.append(&item)?;
        clean_words.push((n, item));
    }
    let dictation_mg = CheckMenuItem::with_id(ID_DICTATION_MG, "Dictée en malgache", true, menu.dictation_malagasy, None);
    let retry = MenuItem::with_id(ID_RETRY_GPU, "Réessayer le GPU", true, None);
    let open_data = MenuItem::with_id(ID_OPEN_DATA, "Ouvrir le dossier des données", true, None);
    let quit = MenuItem::with_id(ID_QUIT, "Quitter", true, None);

    m.append(&ouvrir)?;
    m.append(&info)?;
    m.append_items(&[&mode_off, &toggle, &pilot, &hands_free, &voix, &voix_sub, &pilot_words])?;
    m.append(&PredefinedMenuItem::separator())?;
    m.append_items(&[&meeting, &meeting_pause, &voiceprints, &meetings_dir])?;
    m.append(&PredefinedMenuItem::separator())?;
    m.append_items(&[&dictation_mg, &add_word, &repl, &hist, &mic, &hotkeys, &float, &apercu, &autostart, &cpu_only, &quality])?;
    m.append(&PredefinedMenuItem::separator())?;
    m.append_items(&[&keywords, &paste_cmd, &clean_cmd, &clean_all_cmd, &clean_sub, &enter_cmd])?;
    if menu.legacy_sooa {
        m.append(&enter_soit)?;
    }
    m.append_items(&[&correct_cmd, &correction_auto, &delai_sub, &learn, &pair])?;
    if retry_visible(menu) {
        m.append(&retry)?;
    }
    m.append(&open_data)?;
    m.append(&PredefinedMenuItem::separator())?;
    m.append(&quit)?;

    Ok(Built {
        menu: m,
        info,
        mode_off,
        toggle,
        pilot,
        hands_free,
        voix,
        voix_sub,
        voix_noms,
        meeting,
        meeting_pause,
        float,
        autostart,
        cpu_only,
        quality,
        keywords,
        paste_cmd,
        clean_cmd,
        clean_all_cmd,
        enter_cmd,
        enter_soit,
        correct_cmd,
        correction_auto,
        apercu,
        delai_silence,
        clean_words,
        device_default,
        devices,
        structure: Structure::of(menu),
        dictation_mg,
        clean_sub,
    })
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::InputDeviceInfo;

    fn state() -> MenuState {
        MenuState {
            mode: Mode::Coupe,
            hotkey_pilot: "Ctrl+Alt+Maj+O".into(),
            pilot_hands_free: false,
            pilot_key: "Ctrl droit".into(),
            voix: true,
            voix_nom: "F1".into(),
            float_visible: true,
            autostart: false,
            cpu_only: false,
            quality_first: false,
            devices: vec![
                InputDeviceInfo { id: DeviceId("{a}".into()), name: "Micro USB".into(), is_default: true },
                InputDeviceInfo { id: DeviceId("{b}".into()), name: "Casque R&D".into(), is_default: false },
            ],
            selected_device: None,
            hotkey_toggle: "Ctrl+Alt+Espace".into(),
            backend: BackendState::Gpu { device_name: "NVIDIA GeForce RTX 5070 Ti".into() },
            last_error: None,
            paste_command: true,
            clean_command: true,
            clean_all_command: true,
            enter_command: true,
            correct_command: true,
            correction_auto: false,
            apercu_direct: false,
            delai_silence_s: 2,
            enter_accept_soit: true,
            legacy_sooa: false,
            clean_words: 5,
            meeting: Default::default(),
            dictation_malagasy: false,
        }
    }

    #[test]
    fn menu_ids_round_trip() {
        let all = [
            (ID_OUVRIR, MenuAction::OuvrirFenetre),
            (ID_MODE_OFF, MenuAction::SetMode(Mode::Coupe)),
            (ID_TOGGLE, MenuAction::SetMode(Mode::Dictee)),
            (ID_PILOT, MenuAction::SetMode(Mode::Pilote)),
            (ID_PILOT_HANDS_FREE, MenuAction::TogglePilotHandsFree),
            (ID_VOIX, MenuAction::ToggleVoix),
            ("voix:M3", MenuAction::SetVoix("M3".into())),
            ("voix:Windows", MenuAction::SetVoix("Windows".into())),
            (ID_ADD_WORD, MenuAction::AddWord),
            (ID_REPLACEMENTS, MenuAction::Replacements),
            (ID_HISTORY, MenuAction::History),
            (ID_HOTKEYS, MenuAction::Hotkeys),
            (ID_FLOAT, MenuAction::ToggleFloat),
            (ID_APERCU, MenuAction::ToggleApercu),
            (ID_AUTOSTART, MenuAction::ToggleAutostart),
            (ID_CPU_ONLY, MenuAction::ToggleCpuOnly),
            (ID_QUALITY, MenuAction::ToggleQualityFirst),
            (ID_RETRY_GPU, MenuAction::RetryGpu),
            (ID_OPEN_DATA, MenuAction::OpenDataDir),
            (ID_PASTE_CMD, MenuAction::TogglePasteCommand),
            (ID_PAIR, MenuAction::PairRelay),
            (ID_CLEAN_CMD, MenuAction::ToggleCleanCommand),
            (ID_CLEAN_ALL_CMD, MenuAction::ToggleCleanAllCommand),
            (ID_ENTER_CMD, MenuAction::ToggleEnterCommand),
            (ID_ENTER_SOIT, MenuAction::ToggleEnterSoit),
            (ID_CORRECT_CMD, MenuAction::ToggleCorrectCommand),
            (ID_CORRECTION_AUTO, MenuAction::ToggleCorrectionAuto),
            ("delai_silence:1", MenuAction::SetDelaiSilence(1)),
            ("delai_silence:10", MenuAction::SetDelaiSilence(10)),
            (ID_LEARN_CMDS, MenuAction::LearnCommands),
            ("clean_words:4", MenuAction::SetCleanWords(4)),
            ("clean_words:5", MenuAction::SetCleanWords(5)),
            (ID_QUIT, MenuAction::Quit),
            (ID_MEETING, MenuAction::MeetingToggle),
            (ID_MEETING_PAUSE, MenuAction::MeetingPause),
            (ID_VOICEPRINTS, MenuAction::Voiceprints),
            (ID_MEETINGS_DIR, MenuAction::OpenMeetingsDir),
            (ID_DICTATION_MG, MenuAction::ToggleDictationMalagasy),
        ];
        for (id, action) in all {
            assert_eq!(parse_menu_id(id), Some(action));
        }
        assert_eq!(parse_menu_id(ID_INFO), None);
        assert_eq!(parse_menu_id(ID_PILOT_WORDS), None);
        assert_eq!(parse_menu_id("inconnu"), None);
        assert_eq!(parse_menu_id("voix:F9"), None);
        assert_eq!(parse_menu_id("clean_words:0"), None);
        assert_eq!(parse_menu_id("clean_words:99"), None);
        assert_eq!(parse_menu_id("clean_words:x"), None);
        assert_eq!(parse_menu_id("delai_silence:0"), None);
        assert_eq!(parse_menu_id("delai_silence:11"), None);
        assert_eq!(parse_menu_id("delai_silence:"), None);
        assert_eq!(parse_menu_id(&device_menu_id(None)), Some(MenuAction::SelectDevice(None)));
        let dev = DeviceId("{0.0.1.00000000}.{4f1c-é:x}".into());
        assert_eq!(parse_menu_id(&device_menu_id(Some(&dev))), Some(MenuAction::SelectDevice(Some(dev))));
    }

    #[test]
    fn texts() {
        let mut s = state();
        assert_eq!(info_text(&s), "GPU : NVIDIA GeForce RTX 5070 Ti");
        assert_eq!(toggle_text(&s), "Dictée\tCtrl+Alt+Espace");
        assert_eq!(pilot_text(&s), "Mode pilote (ordres vocaux)\tCtrl+Alt+Maj+O");
        s.hotkey_pilot.clear();
        assert_eq!(pilot_text(&s), "Mode pilote (ordres vocaux)");
        s.backend = BackendState::CpuFallback { reason: "VRAM insuffisante".into() };
        assert_eq!(info_text(&s), "CPU de secours : VRAM insuffisante");
        assert!(retry_visible(&s));
        s.last_error = Some("micro débranché".into());
        assert_eq!(info_text(&s), "Erreur : micro débranché");
        assert_eq!([voix_label("F1"), voix_label("M5"), voix_label("Windows")], ["F1 (femme)", "M5 (homme)", "Voix de Windows"]);
        assert_eq!(device_label("Casque R&D", false), "Casque R&&D");
        assert_eq!(device_label("Micro", true), "Micro (par défaut de Windows)");
        assert_eq!(correction_auto_text(&s), "Correction automatique (après 2 s de silence)");
        assert_eq!([delai_label(1), delai_label(5)], ["1 seconde", "5 secondes"]);
    }

    #[test]
    fn mots_des_commandes_selon_la_langue_de_la_dictee() {
        let mut s = state();
        // Mode français : libellés d'avant, à l'identique (« Amboary » du correcteur compris).
        assert_eq!(
            keywords_text(&s),
            "Mots-clés : Apetaho = coller, Fafao = effacer 5 mots, Fafao daholo = tout effacer, Alefa = Entrée, Amboary = corriger"
        );
        assert_eq!(paste_cmd_text(&s), "Commande « Apetaho » (coller)");
        assert_eq!(clean_cmd_text(&s), "Commande « Fafao » (effacer 5 mots)");
        assert_eq!(clean_all_cmd_text(&s), "Commande « Fafao daholo » (tout effacer)");
        assert_eq!(enter_cmd_text(&s), "Commande « Alefa » (Entrée, après une pause)");
        assert_eq!(clean_sub_text(&s), "« Fafao » efface");
        // Dictée en malgache : commandes françaises.
        s.dictation_malagasy = true;
        assert_eq!(
            keywords_text(&s),
            "Mots-clés : Colle = coller, Efface = effacer 5 mots, Efface tout = tout effacer, Envoie = Entrée"
        );
        assert_eq!(paste_cmd_text(&s), "Commande « Colle » (coller)");
        assert_eq!(clean_cmd_text(&s), "Commande « Efface » (effacer 5 mots)");
        assert_eq!(clean_all_cmd_text(&s), "Commande « Efface tout » (tout effacer)");
        assert_eq!(enter_cmd_text(&s), "Commande « Envoie » (Entrée, après une pause)");
        assert_eq!(clean_sub_text(&s), "« Efface » efface");
        // La case ne change pas la structure du menu (mise à jour sur place).
        assert_eq!(Structure::of(&s), Structure::of(&state()));
    }

    #[test]
    fn structure_changes_only_on_devices_or_retry() {
        let a = state();
        let mut b = a.clone();
        b.mode = Mode::Pilote;
        b.autostart = true;
        b.voix = false;
        b.voix_nom = "M2".into();
        b.selected_device = Some(DeviceId("{b}".into()));
        b.backend = BackendState::Gpu { device_name: "autre".into() };
        assert_eq!(Structure::of(&a), Structure::of(&b));
        b.devices.pop();
        assert_ne!(Structure::of(&a), Structure::of(&b));
        let mut c = a.clone();
        c.backend = BackendState::CpuFallback { reason: String::new() };
        assert_ne!(Structure::of(&a), Structure::of(&c));
    }
}

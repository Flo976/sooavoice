//! Icône de la zone de notification et son menu clic droit (`tray-icon 0.24.2`, menus `muda 0.19`
//! via `tray_icon::menu`). Clic gauche = bascule de l'écoute (`AppEvent::TrayClick`).
//!
//! Sept lignes au repos, huit au plus : tout le reste est dans la grande fenêtre (`ui::principale`). Si
//! elle ne peut pas s'ouvrir, un sous-menu « Réglages » le remplace.
//!
//! [`lignes`] décrit le menu voulu. Il est mis à jour sur place (textes, coches) et n'est reconstruit que
//! si ses entrées changent. L'ancien menu est gardé en vie une génération, au cas où il serait encore
//! affiché pendant la reconstruction.

use crate::sys::textes;
use crate::types::{AppEvent, BackendState, DeviceId, EventSink, MenuAction, MenuState, Mode, UiStatus};
use crate::ui::icons;
use crate::voix::VOIX;
use anyhow::{Context, Result};
#[cfg(windows)]
use tray_icon::menu::ContextMenu;
use tray_icon::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, MenuItemKind, PredefinedMenuItem, Submenu};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

// Identifiants fixes des entrées (MenuId = chaîne).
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
pub const ID_NOMMER: &str = "nommer";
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
        ID_NOMMER => MenuAction::Nommer,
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
    if is_default { format!("{name} ({})", textes::MICRO_DEFAUT) } else { name }
}

/// `&` introduit un raccourci clavier dans les menus Win32 : on le double pour l'afficher.
pub fn escape_menu_text(s: &str) -> String {
    s.replace('&', "&&")
}

/// Raccourci aligné à droite (tabulation Win32).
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

/// Une ligne du menu.
#[derive(Debug, Clone, PartialEq)]
pub enum Ligne {
    /// `coche` : None si l'entrée n'est pas une case.
    Entree { id: String, texte: String, actif: bool, coche: Option<bool> },
    Trait,
    Sous { texte: String, actif: bool, lignes: Vec<Ligne> },
}

impl Ligne {
    /// Même entrée, au texte et à la coche près : elle se met à jour sur place.
    fn meme_place(&self, autre: &Ligne) -> bool {
        match (self, autre) {
            (Ligne::Entree { id: a, coche: x, .. }, Ligne::Entree { id: b, coche: y, .. }) => a == b && x.is_some() == y.is_some(),
            (Ligne::Trait, Ligne::Trait) => true,
            (Ligne::Sous { lignes: a, .. }, Ligne::Sous { lignes: b, .. }) => meme_structure(a, b),
            _ => false,
        }
    }
}

fn meme_structure(a: &[Ligne], b: &[Ligne]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.meme_place(y))
}

fn entree(id: impl Into<String>, texte: impl Into<String>) -> Ligne {
    Ligne::Entree { id: id.into(), texte: texte.into(), actif: true, coche: None }
}

fn case(id: impl Into<String>, texte: impl Into<String>, coche: bool) -> Ligne {
    Ligne::Entree { id: id.into(), texte: texte.into(), actif: true, coche: Some(coche) }
}

fn si(actif: bool, l: Ligne) -> Ligne {
    match l {
        Ligne::Entree { id, texte, coche, .. } => Ligne::Entree { id, texte, actif, coche },
        Ligne::Sous { texte, lignes, .. } => Ligne::Sous { texte, actif, lignes },
        Ligne::Trait => Ligne::Trait,
    }
}

/// Nouvel essai du moteur, quand il y a lieu. Pas en réunion : le moteur n'est jamais rechargé pendant
/// qu'elle s'enregistre. Le processeur choisi exprès n'est pas une panne.
fn reessayer(menu: &MenuState) -> Option<&'static str> {
    match &menu.backend {
        _ if menu.meeting.active => None,
        BackendState::Unavailable { .. } => Some("Réessayer la transcription"),
        BackendState::CpuFallback { .. } if !menu.cpu_only => Some("Réessayer la carte graphique"),
        _ => None,
    }
}

/// Le menu voulu pour cet état.
pub fn lignes(menu: &MenuState) -> Vec<Ligne> {
    let m = &menu.meeting;
    let mode = |id, texte, hk, voulu| si(!m.active, case(id, with_hotkey(texte, hk), menu.mode == voulu));
    let mut l = Vec::new();
    if let Some(texte) = reessayer(menu) {
        l.extend([entree(ID_RETRY_GPU, texte), Ligne::Trait]);
    }
    l.extend([
        entree(ID_OUVRIR, "Ouvrir Sooavoice"),
        Ligne::Trait,
        case(ID_MODE_OFF, "Micro coupé", menu.mode == Mode::Coupe),
        mode(ID_TOGGLE, "Dictée", &menu.hotkey_toggle, Mode::Dictee),
        mode(ID_PILOT, "Mode pilote", &menu.hotkey_pilot, Mode::Pilote),
        Ligne::Trait,
    ]);
    if m.active {
        l.push(entree(ID_MEETING, with_hotkey("Arrêter la réunion", &m.hotkey_toggle)));
        l.push(entree(ID_MEETING_PAUSE, with_hotkey(if m.paused { "Reprendre la réunion" } else { "Mettre en pause" }, &m.hotkey_pause)));
    } else if m.naming {
        l.push(entree(ID_NOMMER, "Nommer les intervenants…"));
    } else if m.finishing {
        l.push(si(false, entree(ID_MEETING, "Compte rendu en préparation…")));
    } else {
        let possible = !matches!(menu.backend, BackendState::Unavailable { .. });
        l.push(si(possible, entree(ID_MEETING, with_hotkey("Démarrer une réunion", &m.hotkey_toggle))));
    }
    l.extend([entree(ID_ADD_WORD, "Ajouter un mot…"), Ligne::Trait]);
    if menu.sans_fenetre {
        l.extend([Ligne::Sous { texte: "Réglages".into(), actif: true, lignes: reglages(menu) }, Ligne::Trait]);
    }
    l.push(entree(ID_QUIT, "Quitter"));
    l
}

/// Les réglages courants, quand la grande fenêtre ne peut pas s'ouvrir ; le reste est dans config.toml.
fn reglages(menu: &MenuState) -> Vec<Ligne> {
    let choix = |prefixe: &str, n: u32, texte: String, choisi: u32| case(format!("{prefixe}{n}"), texte, n == choisi);
    let voix = VOIX.iter().map(|v| case(format!("{ID_VOIX_PREFIX}{v}"), voix_label(v), menu.voix_nom == *v)).collect();
    let par_defaut = match menu.devices.iter().find(|d| d.is_default).map(|d| d.name.trim()) {
        Some(n) if !n.is_empty() => format!("Par défaut ({})", escape_menu_text(&icons::truncate_chars(n, 50))),
        _ => "Par défaut".to_string(),
    };
    let mut micros = vec![case(device_menu_id(None), par_defaut, menu.selected_device.is_none())];
    if !menu.devices.is_empty() {
        micros.push(Ligne::Trait);
    }
    micros.extend(menu.devices.iter().map(|d| case(device_menu_id(Some(&d.id)), device_label(&d.name, d.is_default), menu.selected_device.as_ref() == Some(&d.id))));
    let delais = DELAI_SILENCE_CHOICES.map(|n| choix(ID_DELAI_SILENCE_PREFIX, n, delai_label(n), menu.delai_silence_s)).to_vec();
    let mots = CLEAN_WORDS_CHOICES.map(|n| choix(ID_CLEAN_WORDS_PREFIX, n, format!("{n} mots"), menu.clean_words)).to_vec();
    let sous = |texte: &str, lignes| Ligne::Sous { texte: texte.into(), actif: true, lignes };
    let mut l = vec![
        case(ID_PILOT_HANDS_FREE, hands_free_text(menu), menu.pilot_hands_free),
        case(ID_VOIX, "Réponses à voix haute", menu.voix),
        si(menu.voix, sous("Voix", voix)),
        si(false, entree(ID_PILOT_WORDS, PILOT_WORDS_TEXT)),
        Ligne::Trait,
        entree(ID_VOICEPRINTS, "Voix mémorisées…"),
        entree(ID_MEETINGS_DIR, "Ouvrir le dossier des réunions"),
        Ligne::Trait,
        case(ID_DICTATION_MG, "Dictée en malgache", menu.dictation_malagasy),
        entree(ID_REPLACEMENTS, "Remplacements…"),
        entree(ID_HISTORY, "Historique…"),
        sous("Micro", micros),
        entree(ID_HOTKEYS, "Raccourcis…"),
        case(ID_FLOAT, "Bouton flottant", menu.float_visible),
        case(ID_APERCU, "Frappe en direct", menu.apercu_direct),
        case(ID_AUTOSTART, textes::DEMARRER, menu.autostart),
        case(ID_CPU_ONLY, "Utiliser le processeur (sans carte graphique)", menu.cpu_only),
        case(ID_QUALITY, "Priorité à la qualité (garder la carte graphique, même lente)", menu.quality_first),
        Ligne::Trait,
        si(false, entree(ID_KEYWORDS, keywords_text(menu))),
        case(ID_PASTE_CMD, paste_cmd_text(menu), menu.paste_command),
        case(ID_CLEAN_CMD, clean_cmd_text(menu), menu.clean_command),
        case(ID_CLEAN_ALL_CMD, clean_all_cmd_text(menu), menu.clean_all_command),
        sous(&clean_sub_text(menu), mots),
        case(ID_ENTER_CMD, enter_cmd_text(menu), menu.enter_command),
    ];
    if menu.legacy_sooa {
        l.push(si(menu.enter_command, case(ID_ENTER_SOIT, "Anciennes commandes : accepter « Soit valide »", menu.enter_accept_soit)));
    }
    l.extend([
        case(ID_CORRECT_CMD, "Commande « Amboary » (corriger)", menu.correct_command),
        case(ID_CORRECTION_AUTO, correction_auto_text(menu), menu.correction_auto),
        sous("Correction automatique après", delais),
        entree(ID_LEARN_CMDS, "Apprendre les commandes vocales…"),
        Ligne::Trait,
        entree(ID_PAIR, "Associer un ordinateur Linux…"),
        entree(ID_OPEN_DATA, "Ouvrir le dossier des données"),
    ]);
    l
}

/// Lignes sans objet hors de Windows : ce qui n'y existe pas encore (mode pilote, voix, exercice des
/// commandes, relais), et les dialogues que la grande fenêtre remplace.
#[cfg_attr(windows, allow(dead_code))]
fn absente(id: &str) -> bool {
    id.starts_with(ID_VOIX_PREFIX)
        || [ID_PILOT, ID_PILOT_HANDS_FREE, ID_PILOT_WORDS, ID_VOIX, ID_LEARN_CMDS, ID_PAIR, ID_VOICEPRINTS, ID_REPLACEMENTS, ID_HISTORY, ID_HOTKEYS]
            .contains(&id)
}

/// Le même menu pour Linux et macOS : sans ces lignes, et le raccourci entre parenthèses (la tabulation ne
/// l'aligne que sous Windows).
#[cfg_attr(windows, allow(dead_code))]
fn hors_windows(l: Vec<Ligne>) -> Vec<Ligne> {
    let raccourci = |t: String| match t.split_once('\t') {
        Some((nom, hk)) => format!("{nom}  ({hk})"),
        None => t,
    };
    let mut v = Vec::new();
    for l in l {
        match l {
            Ligne::Entree { id, .. } if absente(&id) => {}
            Ligne::Entree { id, texte, actif, coche } => v.push(Ligne::Entree { id, texte: raccourci(texte), actif, coche }),
            Ligne::Trait if matches!(v.last(), None | Some(Ligne::Trait)) => {}
            Ligne::Trait => v.push(Ligne::Trait),
            Ligne::Sous { texte, actif, lignes } => {
                let lignes = hors_windows(lignes);
                if !lignes.is_empty() {
                    v.push(Ligne::Sous { texte, actif, lignes });
                }
            }
        }
    }
    if v.last() == Some(&Ligne::Trait) {
        v.pop();
    }
    v
}

/// Les lignes montrées sur ce système.
fn lignes_d_ici(menu: &MenuState) -> Vec<Ligne> {
    #[cfg(windows)]
    return lignes(menu);
    #[cfg(not(windows))]
    hors_windows(lignes(menu))
}

/// Menu affiché, et les lignes qu'il montre.
struct Built {
    menu: Menu,
    lignes: Vec<Ligne>,
}

pub struct Tray {
    icon: TrayIcon,
    built: Built,
    /// Menu précédent, gardé vivant une génération (il peut être encore affiché).
    _previous: Option<Menu>,
    status: UiStatus,
    #[cfg(not(windows))]
    menu: MenuState,
    /// Menu ouvert par le bouton flottant, ou le dernier.
    #[cfg(not(windows))]
    du_bouton: std::cell::RefCell<Option<Menu>>,
}

impl Tray {
    /// Installe MenuEvent::set_event_handler et TrayIconEvent::set_event_handler → sink.
    pub fn new(status: &UiStatus, menu: &MenuState, sink: EventSink) -> Result<Self> {
        #[cfg(target_os = "linux")]
        chercher_appindicator()?;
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

        Ok(Self {
            icon: tray,
            built,
            _previous: None,
            status: status.clone(),
            #[cfg(not(windows))]
            menu: menu.clone(),
            #[cfg(not(windows))]
            du_bouton: Default::default(),
        })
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
        #[cfg(not(windows))]
        {
            self.menu = menu.clone();
        }
        if !meme_structure(&lignes_d_ici(menu), &self.built.lignes) {
            match build_menu(menu) {
                Ok(new) => {
                    self.icon.set_menu(Some(Box::new(new.menu.clone())));
                    let old = std::mem::replace(&mut self.built, new);
                    self._previous = Some(old.menu);
                }
                Err(e) => tracing::warn!("menu de l'icône non reconstruit : {e:#}"),
            }
        } else {
            // Toujours réappliquer les coches : muda inverse une case cochée au clic, même si
            // l'App refuse ensuite le changement (ex. échec d'écriture du registre).
            mettre_a_jour(&self.built.menu.items(), &lignes_d_ici(menu));
        }
    }

    /// Affiche le menu à une position écran (clic droit sur le bouton flottant).
    /// Limite connue : le menu Win32 met `owner_hwnd` au premier plan (focus de l'appli cible perdu).
    #[cfg(windows)]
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

    /// Affiche le menu à une position de l'écran, en points. Pas celui de l'icône : libdbusmenu le cache dès
    /// qu'il lui est donné, et il se refermerait à chaque changement d'état.
    #[cfg(target_os = "linux")]
    pub fn show_menu_at(&self, _proprietaire: isize, x: i32, y: i32) {
        use gtk::gdk::{self, Gravity, Rectangle, Screen};
        use gtk::glib::translate::ToGlibPtr;
        use gtk::prelude::{GtkMenuExt, SeatExt};
        use tray_icon::menu::ContextMenu;
        let Some(racine) = Screen::default().and_then(|e| e.root_window()) else { return };
        // Un appui daté de maintenant : sans lui, le menu se referme dès que le bouton droit se relève.
        // `muda` fait de même.
        let mut appui = gdk::Event::new(gdk::EventType::ButtonPress);
        appui.set_device(racine.display().default_seat().and_then(|s| s.pointer()).as_ref());
        let brut: *mut gdk::ffi::GdkEvent = appui.to_glib_none().0;
        // SAFETY : évènement non nul, créé juste au-dessus avec le type ButtonPress, donc le champ `button`.
        unsafe { (*brut).button.time = (gtk::glib::monotonic_time() / 1000) as u32 };
        let menu = match build_menu(&self.menu) {
            Ok(b) => b.menu,
            Err(e) => return tracing::warn!("menu du bouton flottant : {e:#}"),
        };
        // Gardé tant qu'il peut être ouvert.
        let precedent = self.du_bouton.replace(Some(menu.clone()));
        let menu = menu.gtk_context_menu();
        menu.popup_at_rect(&racine, &Rectangle::new(x, y, 1, 1), Gravity::NorthWest, Gravity::NorthWest, Some(&appui));
        drop(precedent);
    }

    #[cfg(target_os = "macos")]
    pub fn show_menu_at(&self, _proprietaire: isize, x: i32, y: i32) {
        use tray_icon::menu::ContextMenu;
        let Some(mtm) = sooavoice_mac::MainThreadMarker::new() else { return };
        // Pas celui de l'icône, remplacé quand l'état change alors que celui-ci peut être ouvert.
        let menu = match build_menu(&self.menu) {
            Ok(b) => b.menu,
            Err(e) => return tracing::warn!("menu du bouton flottant : {e:#}"),
        };
        // SAFETY : menu vivant, gardé dans `du_bouton` tant qu'il peut être ouvert.
        unsafe { sooavoice_mac::menu::montrer(menu.ns_menu(), f64::from(x), f64::from(y), mtm) };
        self.du_bouton.replace(Some(menu));
    }
}

/// La bibliothèque de l'icône est chargée à l'usage, et `tray-icon` s'arrête net sans elle : on la cherche
/// avant. Mêmes noms que `libappindicator-sys`.
#[cfg(target_os = "linux")]
fn chercher_appindicator() -> Result<()> {
    const NOMS: [&std::ffi::CStr; 4] = [c"libayatana-appindicator3.so.1", c"libappindicator3.so.1", c"libayatana-appindicator3.so", c"libappindicator3.so"];
    // SAFETY : noms constants ; la bibliothèque trouvée reste chargée, `tray-icon` s'en sert ensuite.
    let trouvee = NOMS.iter().any(|n| !unsafe { libc::dlopen(n.as_ptr(), libc::RTLD_LAZY) }.is_null());
    anyhow::ensure!(trouvee, "libayatana-appindicator3 n'est pas installée");
    Ok(())
}

/// Barre des menus de macOS : sans elle, ni Cmd+C ni Cmd+V dans les pages. Son « Quitter » demande
/// confirmation pendant une réunion, comme celui de l'icône.
#[cfg(target_os = "macos")]
pub(super) fn menu_de_l_application() {
    thread_local! {
        static BARRE: std::cell::RefCell<Option<Menu>> = const { std::cell::RefCell::new(None) };
    }
    let construire = || -> Result<Menu> {
        use tray_icon::menu::accelerator::{Accelerator, Code, Modifiers};
        let quitter = MenuItem::with_id(ID_QUIT, "Quitter Sooavoice", true, Some(Accelerator::new(Some(Modifiers::META), Code::KeyQ)));
        let app = Submenu::with_items("Sooavoice", true, &[&PredefinedMenuItem::hide(Some("Masquer Sooavoice")), &PredefinedMenuItem::separator(), &quitter])?;
        let edition = Submenu::with_items(
            "Édition",
            true,
            &[
                &PredefinedMenuItem::undo(Some("Annuler")),
                &PredefinedMenuItem::redo(Some("Rétablir")),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::cut(Some("Couper")),
                &PredefinedMenuItem::copy(Some("Copier")),
                &PredefinedMenuItem::paste(Some("Coller")),
                &PredefinedMenuItem::select_all(Some("Tout sélectionner")),
            ],
        )?;
        let fenetre = Submenu::with_items("Fenêtre", true, &[&PredefinedMenuItem::minimize(Some("Réduire")), &PredefinedMenuItem::close_window(Some("Fermer"))])?;
        Ok(Menu::with_items(&[&app, &edition, &fenetre])?)
    };
    match construire() {
        Ok(m) => {
            m.init_for_nsapp();
            BARRE.with(|b| *b.borrow_mut() = Some(m));
        }
        Err(e) => tracing::warn!("barre des menus : {e:#}"),
    }
}

fn mettre_a_jour(entrees: &[MenuItemKind], voulues: &[Ligne]) {
    for (e, v) in entrees.iter().zip(voulues) {
        match (e, v) {
            (MenuItemKind::MenuItem(e), Ligne::Entree { texte, actif, .. }) => {
                e.set_text(texte);
                e.set_enabled(*actif);
            }
            (MenuItemKind::Check(e), Ligne::Entree { texte, actif, coche, .. }) => {
                e.set_text(texte);
                e.set_enabled(*actif);
                e.set_checked(coche.unwrap_or_default());
            }
            (MenuItemKind::Submenu(e), Ligne::Sous { texte, actif, lignes }) => {
                e.set_text(texte);
                e.set_enabled(*actif);
                mettre_a_jour(&e.items(), lignes);
            }
            _ => {}
        }
    }
}

fn construire(l: &Ligne) -> Result<Box<dyn IsMenuItem>> {
    Ok(match l {
        Ligne::Entree { id, texte, actif, coche: None } => Box::new(MenuItem::with_id(id, texte, *actif, None)),
        Ligne::Entree { id, texte, actif, coche: Some(c) } => Box::new(CheckMenuItem::with_id(id, texte, *actif, *c, None)),
        Ligne::Trait => Box::new(PredefinedMenuItem::separator()),
        Ligne::Sous { texte, actif, lignes } => {
            let s = Submenu::new(texte, *actif);
            for l in lignes {
                s.append(&*construire(l)?)?;
            }
            Box::new(s)
        }
    })
}

fn build_menu(menu: &MenuState) -> Result<Built> {
    let lignes = lignes_d_ici(menu);
    let m = Menu::new();
    for l in &lignes {
        m.append(&*construire(l)?)?;
    }
    // « Ouvrir Sooavoice » en gras, comme l'entrée principale des menus de Windows.
    #[cfg(windows)]
    if let Some(i) = lignes.iter().position(|l| matches!(l, Ligne::Entree { id, .. } if id == ID_OUVRIR)) {
        use windows::Win32::UI::WindowsAndMessaging::{HMENU, SetMenuDefaultItem};
        // SAFETY : menu vivant, position existante.
        let _ = unsafe { SetMenuDefaultItem(HMENU(m.hpopupmenu() as *mut core::ffi::c_void), i as u32, 1) };
    }
    Ok(Built { menu: m, lignes })
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::types::InputDeviceInfo;

    pub(in crate::ui) fn state() -> MenuState {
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
            sans_fenetre: false,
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
            (ID_NOMMER, MenuAction::Nommer),
            (ID_VOICEPRINTS, MenuAction::Voiceprints),
            (ID_MEETINGS_DIR, MenuAction::OpenMeetingsDir),
            (ID_DICTATION_MG, MenuAction::ToggleDictationMalagasy),
        ];
        for (id, action) in all {
            assert_eq!(parse_menu_id(id), Some(action));
        }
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
        let s = state();
        assert_eq!([voix_label("F1"), voix_label("M5"), voix_label("Windows")], ["F1 (femme)", "M5 (homme)", "Voix de Windows"]);
        assert_eq!(device_label("Casque R&D", false), "Casque R&&D");
        assert_eq!(device_label("Micro", true), format!("Micro ({})", textes::MICRO_DEFAUT));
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
    }

    /// Lignes du menu, sans les traits ; `~` devant une ligne grisée.
    fn montrees(l: &[Ligne]) -> Vec<String> {
        l.iter()
            .filter_map(|l| match l {
                Ligne::Entree { texte, actif, coche, .. } => Some(format!("{}{texte}{}", if *actif { "" } else { "~" }, if *coche == Some(true) { " [x]" } else { "" })),
                Ligne::Sous { texte, .. } => Some(format!("{texte} >")),
                Ligne::Trait => None,
            })
            .collect()
    }

    /// Conception, partie 2 modifiée par la partie 10 : sept lignes au repos, huit au plus.
    #[test]
    fn lignes_par_situation() {
        let voir = |f: &dyn Fn(&mut MenuState)| {
            let mut s = state();
            s.meeting.hotkey_toggle = "Ctrl+Alt+M".into();
            s.meeting.hotkey_pause = "Ctrl+Alt+P".into();
            f(&mut s);
            let l = lignes(&s);
            assert!(l.windows(2).all(|p| p[0] != Ligne::Trait || p[1] != Ligne::Trait) && l.last() != Some(&Ligne::Trait), "traits en trop");
            montrees(&l)
        };
        assert_eq!(
            voir(&|_| ()),
            [
                "Ouvrir Sooavoice",
                "Micro coupé [x]",
                "Dictée\tCtrl+Alt+Espace",
                "Mode pilote\tCtrl+Alt+Maj+O",
                "Démarrer une réunion\tCtrl+Alt+M",
                "Ajouter un mot…",
                "Quitter"
            ]
        );
        assert_eq!(
            voir(&|s| s.meeting.active = true),
            [
                "Ouvrir Sooavoice",
                "Micro coupé [x]",
                "~Dictée\tCtrl+Alt+Espace",
                "~Mode pilote\tCtrl+Alt+Maj+O",
                "Arrêter la réunion\tCtrl+Alt+M",
                "Mettre en pause\tCtrl+Alt+P",
                "Ajouter un mot…",
                "Quitter"
            ]
        );
        let l = voir(&|s| (s.meeting.active, s.meeting.paused) = (true, true));
        assert_eq!((l.len(), l[5].as_str()), (8, "Reprendre la réunion\tCtrl+Alt+P"));
        let secours = |s: &mut MenuState| s.backend = BackendState::CpuFallback { reason: "mémoire".into() };
        let l = voir(&secours);
        assert_eq!((l.len(), l[0].as_str(), l[1].as_str()), (8, "Réessayer la carte graphique", "Ouvrir Sooavoice"));
        // Choisi exprès, ou réunion en cours : rien à réessayer.
        assert_eq!(voir(&|s| (secours(s), s.cpu_only = true).0).len(), 7);
        let l = voir(&|s| (secours(s), s.meeting.active = true).0);
        assert_eq!((l.len(), l[0].as_str()), (8, "Ouvrir Sooavoice"));
        let l = voir(&|s| s.backend = BackendState::Unavailable { reason: "modèle".into() });
        assert_eq!((l.len(), l[0].as_str(), l[5].as_str()), (8, "Réessayer la transcription", "~Démarrer une réunion\tCtrl+Alt+M"));
        let l = voir(&|s| s.meeting.finishing = true);
        assert_eq!((l.len(), l[4].as_str()), (7, "~Compte rendu en préparation…"));
        let l = voir(&|s| (s.meeting.finishing, s.meeting.naming) = (true, true));
        assert_eq!((l.len(), l[4].as_str()), (7, "Nommer les intervenants…"));
        // Sans raccourci : le texte seul.
        assert_eq!(voir(&|s| s.hotkey_pilot.clear())[3], "Mode pilote");
        // Sans grande fenêtre : un sous-menu de plus.
        let l = voir(&|s| s.sans_fenetre = true);
        assert_eq!((l.len(), l[6].as_str(), l[7].as_str()), (8, "Réglages >", "Quitter"));
    }

    /// Linux et macOS : rien de ce qui n'y existe pas, ni trait en trop.
    #[test]
    fn lignes_hors_de_windows() {
        fn traits(l: &[Ligne]) -> bool {
            l.first() != Some(&Ligne::Trait)
                && l.last() != Some(&Ligne::Trait)
                && l.windows(2).all(|p| p[0] != Ligne::Trait || p[1] != Ligne::Trait)
                && l.iter().all(|l| if let Ligne::Sous { lignes, .. } = l { !lignes.is_empty() && traits(lignes) } else { true })
        }
        let mut s = state();
        s.meeting.hotkey_toggle = "Ctrl+Alt+M".into();
        assert_eq!(
            montrees(&hors_windows(lignes(&s))),
            ["Ouvrir Sooavoice", "Micro coupé [x]", "Dictée  (Ctrl+Alt+Espace)", "Démarrer une réunion  (Ctrl+Alt+M)", "Ajouter un mot…", "Quitter"]
        );
        s.sans_fenetre = true;
        let l = hors_windows(lignes(&s));
        assert!(traits(&l));
        let Some(Ligne::Sous { lignes, .. }) = l.iter().find(|l| matches!(l, Ligne::Sous { .. })) else { panic!("réglages absents") };
        let m = montrees(lignes).join("|");
        for absent in ["ilote", "Voix", "voix", "Linux", "Apprendre", "Historique", "Raccourcis", "\t"] {
            assert!(!m.contains(absent), "{absent} : {m}");
        }
        for garde in ["Dictée en malgache", "Micro >", "Bouton flottant", "Ouvrir le dossier des données"] {
            assert!(m.contains(garde), "{garde} : {m}");
        }
    }

    /// Sans grande fenêtre, chaque action du menu reste accessible.
    #[test]
    fn reglages_sans_grande_fenetre() {
        fn ids(l: &[Ligne], out: &mut Vec<String>) {
            for l in l {
                match l {
                    Ligne::Entree { id, actif: true, .. } => out.push(id.clone()),
                    Ligne::Sous { lignes, .. } => ids(lignes, out),
                    _ => {}
                }
            }
        }
        let mut s = state();
        (s.sans_fenetre, s.legacy_sooa) = (true, true);
        let mut vus = Vec::new();
        ids(&lignes(&s), &mut vus);
        assert!(vus.iter().all(|i| parse_menu_id(i).is_some()), "{vus:?}");
        for id in [
            ID_PILOT_HANDS_FREE, ID_VOIX, "voix:M3", ID_REPLACEMENTS, ID_HISTORY, ID_HOTKEYS, ID_FLOAT, ID_APERCU, ID_AUTOSTART, ID_CPU_ONLY, ID_QUALITY,
            ID_OPEN_DATA, ID_PASTE_CMD, ID_PAIR, ID_CLEAN_CMD, ID_CLEAN_ALL_CMD, ID_ENTER_CMD, ID_ENTER_SOIT, ID_CORRECT_CMD, ID_CORRECTION_AUTO,
            "delai_silence:3", "clean_words:4", ID_LEARN_CMDS, ID_VOICEPRINTS, ID_MEETINGS_DIR, ID_DICTATION_MG, "device:", "device:{b}",
        ] {
            assert!(vus.iter().any(|v| v == id), "{id} absent");
        }
    }

    #[test]
    fn reconstruit_seulement_si_les_entrees_changent() {
        let pareil = |a: &MenuState, b: &MenuState| meme_structure(&lignes(a), &lignes(b));
        let mut a = state();
        a.sans_fenetre = true;
        let mut b = a.clone();
        b.mode = Mode::Pilote;
        b.autostart = true;
        b.voix = false;
        b.voix_nom = "M2".into();
        b.selected_device = Some(DeviceId("{b}".into()));
        b.backend = BackendState::Gpu { device_name: "autre".into() };
        b.dictation_malagasy = true;
        assert!(pareil(&a, &b));
        b.devices.pop();
        assert!(!pareil(&a, &b));
        let mut c = a.clone();
        c.backend = BackendState::CpuFallback { reason: String::new() };
        assert!(!pareil(&a, &c));
        c = a.clone();
        c.meeting.active = true;
        assert!(!pareil(&a, &c));
    }

    /// Le vrai menu Win32 suit la description, cases et textes compris (rien n'est affiché).
    #[cfg(windows)]
    #[test]
    fn vrai_menu_mis_a_jour() {
        let etat = |b: &Built| -> Vec<(String, bool, bool)> {
            b.menu
                .items()
                .iter()
                .filter_map(|e| match e {
                    MenuItemKind::MenuItem(e) => Some((e.text(), e.is_enabled(), false)),
                    MenuItemKind::Check(e) => Some((e.text(), e.is_enabled(), e.is_checked())),
                    _ => None,
                })
                .collect()
        };
        let mut s = state();
        let b = build_menu(&s).unwrap();
        assert_eq!(etat(&b).len(), 7);
        s.mode = Mode::Dictee;
        s.hotkey_toggle = "F9".into();
        s.backend = BackendState::Loading;
        mettre_a_jour(&b.menu.items(), &lignes(&s));
        assert_eq!(etat(&b)[1..3], [("Micro coupé".to_string(), true, false), ("Dictée".to_string(), true, true)]);
        // Ce que Windows affichera : raccourci à droite, et l'entrée principale en gras.
        use windows::Win32::UI::WindowsAndMessaging::{GMDI_USEDISABLED, GetMenuDefaultItem, GetMenuStringW, HMENU, MF_BYPOSITION};
        let h = HMENU(b.menu.hpopupmenu() as *mut core::ffi::c_void);
        let mut t = [0u16; 64];
        // SAFETY : menu vivant, tampon local.
        let (n, gras) = unsafe { (GetMenuStringW(h, 3, Some(&mut t), MF_BYPOSITION), GetMenuDefaultItem(h, 1, GMDI_USEDISABLED)) };
        assert_eq!((String::from_utf16_lossy(&t[..n as usize]), gras), ("Dictée\tF9".to_string(), 0));
    }
}

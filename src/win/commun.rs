//! Ce que tous les systèmes partagent sous `crate::win` : types, règles et textes sans appel au système.
//! Chaque sous-module réexporte ce qui le concerne : les chemins habituels restent valables.

use std::borrow::Cow;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use crate::types::{ActiveScreen, InjectMode, InjectOutcome, InjectionSettings, NotTyped, NotTypedReason, WindowInfo};

/// Ce que ce système permet. Windows : tout.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub struct Capacites {
    /// La fenêtre au premier plan est connue.
    pub fenetre_lisible: bool,
    /// Les frappes et les clics de l'utilisateur sont suivis (`userinput`).
    pub saisies_suivies: bool,
    pub raccourcis_globaux: bool,
    /// Le texte et la nature du champ qui a le curseur sont lisibles.
    pub champ_lisible: bool,
    pub icone_notification: bool,
}

/// À vérifier avant tout Retour arrière, quels que soient les réglages. Fenêtre inconnue : ni les
/// terminaux ni un changement de fenêtre ne seraient vus. Frappes non suivies : la place du curseur est
/// inconnue. La frappe en direct et la correction, qui se reprennent en effaçant, suivent la même règle.
pub fn effacement_permis(c: Capacites) -> Result<(), NotTypedReason> {
    if c.fenetre_lisible && c.saisies_suivies { Ok(()) } else { Err(NotTypedReason::InputTrackingOff) }
}

// ------------------------------------------------------------------ fenêtre au premier plan

/// Fenêtre à page web (la grande, ou la fin de réunion) dont un champ de texte a le curseur, dit par
/// sa page : on peut y dicter. 0 : aucune.
pub static CHAMP_DE_PAGE: AtomicIsize = AtomicIsize::new(0);
/// Change chaque fois que le curseur va dans un autre champ d'une page, ou ailleurs dans le même.
pub static CURSEUR_DE_PAGE: AtomicIsize = AtomicIsize::new(0);

/// Pour Windows, une page n'est qu'un contrôle, le même pour tous ses champs. Ce faux contrôle, un par
/// place du curseur, fait voir ses changements comme dans un dialogue. Aucune fenêtre n'a une
/// valeur aussi basse.
pub(super) fn focus_de_page() -> isize {
    isize::MIN + CURSEUR_DE_PAGE.load(Ordering::Relaxed)
}

/// Vrai pour un [`TargetDetails::focus`] qui n'est pas une fenêtre, mais un champ d'une page.
pub fn est_focus_de_page(focus: isize) -> bool {
    focus < isize::MIN / 2
}

/// État de la cible au moment de taper, au-delà de `WindowInfo`.
#[derive(Debug, Clone, Default)]
pub struct TargetDetails {
    /// Classe de la fenêtre au premier plan.
    pub class: String,
    /// Contrôle qui a le focus clavier dans le thread de la cible (0 = inconnu), ou place du curseur
    /// dans une page de Sooavoice ([`est_focus_de_page`]).
    pub focus: isize,
    /// Un menu (contextuel, barre de menus, menu système) est ouvert dans ce thread.
    pub in_menu: bool,
    /// Grande fenêtre de Sooavoice, avec le curseur dans un champ de sa page.
    pub champ_de_page: bool,
}

/// Raison de NE PAS taper dans cette fenêtre, dans l'ordre commun aux systèmes ; None = on peut taper.
/// `saisies` : classes des fenêtres de Sooavoice (`own_pid`) où l'on peut dicter, en plus d'un champ de
/// page. `ailleurs` : règles du système pour les autres programmes, jamais demandées pour les nôtres.
pub(super) fn raison_de_refus(
    w: &WindowInfo,
    d: &TargetDetails,
    own_pid: u32,
    saisies: &[&str],
    ailleurs: impl FnOnce() -> Option<NotTypedReason>,
) -> Option<NotTypedReason> {
    if d.in_menu {
        return Some(NotTypedReason::MenuOpen);
    }
    if w.pid == own_pid {
        let editable = d.champ_de_page || saisies.iter().any(|c| d.class.eq_ignore_ascii_case(c));
        return (!editable).then_some(NotTypedReason::OwnWindow);
    }
    ailleurs()
}

/// Attend le relâchement de Ctrl, Alt, Maj, Win ; false si toujours enfoncés après `timeout`.
pub fn wait_modifiers_released(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if !super::foreground::modifiers_down() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ------------------------------------------------------------------ frappe

/// Une seule frappe simulée à la fois (sortie de la dictée, Ctrl+C de la capture de sélection,
/// ordres simples du mode pilote).
pub static INPUT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Texte pour un terminal : retours à la ligne et tabulations remplacés par une espace (« \r\n »
/// compte pour une). Aucune touche Entrée n'est donc jamais envoyée à un terminal.
pub fn terminal_safe(text: &str) -> Cow<'_, str> {
    if !text.contains(['\n', '\r', '\t']) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.replace("\r\n", " ").replace(['\n', '\r', '\t'], " "))
}

/// Refus « terminal » (`allow_terminals = false`, défaut).
pub fn terminal_refusal(settings: &InjectionSettings, target: &WindowInfo, details: &TargetDetails) -> Option<NotTypedReason> {
    (!settings.allow_terminals && super::foreground::is_terminal(&target.process_name, &details.class))
        .then(|| NotTypedReason::Terminal(target.process_name.clone()))
}

/// Vrai si ce texte doit passer par le presse-papiers selon le mode.
pub(crate) fn use_clipboard(text: &str, settings: &InjectionSettings) -> bool {
    match settings.mode {
        InjectMode::Unicode => false,
        InjectMode::Clipboard => true,
        InjectMode::Auto => text.chars().count() > settings.paste_threshold_chars as usize,
    }
}

/// Laisse `text` (la phrase, ou ce qui n'a pas été tapé) dans le presse-papiers, sans
/// restauration : le contenu précédent est remplacé, ce que dit le message de la bulle.
pub fn leave_in_clipboard(text: &str, reason: NotTypedReason, typed_chars: usize, total_chars: usize) -> InjectOutcome {
    let in_clipboard = super::clipboard::set_text_private(text).is_ok();
    let total_chars = if total_chars == 0 { text.chars().count() } else { total_chars };
    InjectOutcome::NotTyped(NotTyped { reason, typed_chars, total_chars, in_clipboard })
}

// ------------------------------------------------------------------ sélection

/// Retire les espaces et sauts de ligne autour ; `None` si rien ne reste.
pub(crate) fn normalize_selection(s: String) -> Option<String> {
    let t = s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if t.is_empty() { None } else { Some(t.to_string()) }
}

// ------------------------------------------------------------------ touche du pilote

pub const DEFAULT_KEY: &str = "Ctrl droit";

/// Touches admises : (nom, code virtuel). Aucune ne tape de caractère.
const KEYS: &[(&str, u16)] = &[
    ("Ctrl droit", 0xA3),
    ("Maj droite", 0xA1),
    ("Windows droite", 0x5C),
    ("Menu", 0x5D),
    ("Pause", 0x13),
    ("Arrêt défil", 0x91),
    ("Inser", 0x2D),
];

/// Noms de toutes les touches admises, dans l'ordre proposé.
pub fn noms() -> Vec<String> {
    KEYS.iter().map(|(n, _)| n.to_string()).chain((13..=24).map(|f| format!("F{f}"))).collect()
}

/// Touche de ce nom (sans casse ni accents) : nom affiché et code virtuel. F13 à F24 aussi.
pub fn parse_key(name: &str) -> Option<(String, u16)> {
    let n = crate::voicecmd::normalize(name);
    if let Some((label, vk)) = KEYS.iter().find(|(k, _)| crate::voicecmd::normalize(k) == n) {
        return Some((label.to_string(), *vk));
    }
    let f: u16 = n.strip_prefix('f')?.parse().ok()?;
    (13..=24).contains(&f).then(|| (format!("F{f}"), 0x70 + f - 1))
}

// ------------------------------------------------------------------ lancement

/// Ce lancement vient-il de l'utilisateur (menu Démarrer, bureau) ? Il ouvre alors la grande
/// fenêtre. Pas le démarrage de Windows (`--autostart`), ni la tâche administrateur (`run`), ni la
/// relance après un plantage.
pub fn demande_la_fenetre(args: &[String]) -> bool {
    args.is_empty()
}

/// Que faire de la clé Run au lancement, l'option étant active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunKeyCheck {
    /// Elle désigne l'exe en cours : rien à faire.
    Current,
    /// Elle désigne un autre exe qui existe (installation de référence) : on n'y touche pas.
    OtherExisting(std::path::PathBuf),
    /// Elle désigne un exe disparu (déplacé, `cargo clean`) : on la réécrit avec l'exe en cours.
    Missing(std::path::PathBuf),
}

// ------------------------------------------------------------------ écran actif (Synergy)

/// Nom affiché quand la machine distante n'a pas pu être identifiée.
pub const UNKNOWN_REMOTE: &str = "autre machine";

/// D'où vient la décision (journal, historique de mise au point).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Aucun serveur Synergy en cours : écran local.
    NoSynergy,
    /// Journal de Synergy à jour.
    Log,
    /// Fenêtre de Synergy visible au centre de l'écran.
    DeskWindow,
    /// Curseur caché, au centre de l'écran.
    HiddenCursor,
    /// Aucun signe de départ du curseur : écran local.
    Default,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::NoSynergy => "Synergy absent",
            Source::Log => "journal Synergy",
            Source::DeskWindow => "fenêtre SynergyDesk",
            Source::HiddenCursor => "curseur caché au centre",
            Source::Default => "curseur sur Windows",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detection {
    pub screen: ActiveScreen,
    pub source: Source,
}

// ------------------------------------------------------------------ dictionnaire

/// Pas de dictionnaire fr-FR sur ce poste : ne sait rien, donc rien n'est appris.
pub struct Absent;

impl sooavoice_correcteur::Dictionnaire for Absent {
    fn est_francais(&self, _: &str) -> Option<bool> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choix_du_mode() {
        let mut s = InjectionSettings::default();
        s.paste_threshold_chars = 5;
        s.mode = InjectMode::Unicode;
        assert!(!use_clipboard("phrase très longue", &s));
        s.mode = InjectMode::Clipboard;
        assert!(use_clipboard("a", &s));
        s.mode = InjectMode::Auto;
        assert!(!use_clipboard("ééééé", &s)); // 5 caractères (pas 10 octets)
        assert!(use_clipboard("éééééé", &s));
    }

    #[test]
    fn normalisation() {
        assert_eq!(normalize_selection("  Sooatek\r\n".into()).as_deref(), Some("Sooatek"));
        assert_eq!(normalize_selection("\u{feff} Antananarivo ".into()).as_deref(), Some("Antananarivo"));
        assert_eq!(normalize_selection(" \r\n\t".into()), None);
        assert_eq!(normalize_selection("Jean-Marc Dupré".into()).as_deref(), Some("Jean-Marc Dupré"));
    }

    #[test]
    fn noms_de_touches() {
        assert_eq!(parse_key(DEFAULT_KEY), Some(("Ctrl droit".into(), 0xA3)));
        assert_eq!(parse_key("CTRL DROIT").map(|k| k.1), Some(0xA3));
        assert_eq!(parse_key("arret defil").map(|k| k.1), Some(0x91));
        assert_eq!(parse_key("f13"), Some(("F13".into(), 0x7C)));
        assert_eq!(parse_key("F24").map(|k| k.1), Some(0x87));
        for n in ["", "a", "F5", "Ctrl", "Espace"] {
            assert_eq!(parse_key(n), None, "{n}");
        }
    }

    #[test]
    fn seul_un_lancement_par_l_utilisateur_ouvre_la_fenetre() {
        let a = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(demande_la_fenetre(&a(&[])));
        assert!(!demande_la_fenetre(&a(&["--autostart"])));
        assert!(!demande_la_fenetre(&a(&["run"])), "lancé par la tâche, peut-être au démarrage de Windows");
        assert!(!demande_la_fenetre(&a(&["--apres-plantage=3221226505"])));
    }

    #[test]
    fn refus_communs() {
        let w = |pid| WindowInfo { hwnd: 1, pid, process_name: "x".into(), elevated: None };
        let d = |class: &str| TargetDetails { class: class.into(), ..Default::default() };
        let refus = |pid, d: &TargetDetails, ailleurs| raison_de_refus(&w(pid), d, 100, &["Saisie"], || ailleurs);
        let jamais = |pid, d: &TargetDetails| {
            raison_de_refus(&w(pid), d, 100, &["Saisie"], || panic!("règle du système demandée à tort"))
        };
        // Autre programme : le système décide.
        assert_eq!(refus(5, &d("Saisie"), None), None);
        assert_eq!(refus(5, &d("x"), Some(NotTypedReason::Shell)), Some(NotTypedReason::Shell));
        // Menu ouvert : refus avant tout, même dans une fenêtre de saisie de Sooavoice.
        for pid in [5, 100] {
            assert_eq!(jamais(pid, &TargetDetails { in_menu: true, champ_de_page: true, ..d("Saisie") }), Some(NotTypedReason::MenuOpen));
        }
        // Fenêtres de Sooavoice : seulement ses saisies et les champs de ses pages.
        assert_eq!(jamais(100, &d("Flottant")), Some(NotTypedReason::OwnWindow));
        assert_eq!(jamais(100, &d("")), Some(NotTypedReason::OwnWindow));
        assert_eq!(jamais(100, &d("saisie")), None);
        assert_eq!(jamais(100, &TargetDetails { champ_de_page: true, ..d("Flottant") }), None);
    }

    /// Ne peut pas envoyer de touche : la règle elle-même, dans tous les cas.
    #[test]
    fn effacement_seulement_si_la_fenetre_et_les_saisies_sont_connues() {
        for (fenetre_lisible, saisies_suivies) in [(true, true), (true, false), (false, true), (false, false)] {
            let c = Capacites { fenetre_lisible, saisies_suivies, raccourcis_globaux: true, champ_lisible: true, icone_notification: true };
            assert_eq!(effacement_permis(c).is_ok(), fenetre_lisible && saisies_suivies, "{c:?}");
        }
    }
}

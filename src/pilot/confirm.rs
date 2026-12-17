//! Politique des confirmations de Freefall (`[pilot] confirmations`, `motifs_benins`,
//! `toujours_demander_apps`, `titres_messagerie`, `auto_confirm_apps`).
//!
//! Sous Windows, Freefall n'a pas l'arbre d'accessibilité : il ne voit pas l'élément qui a le
//! focus et demande une confirmation pour presque chaque Entrée ou frappe (« the focused element
//! is unknown »), et pour Win+R (« opens Run or locks the PC: cmd+r »). Répondre à la voix à
//! chaque fois tue la réactivité. Ces motifs BÉNINS sont donc accordés d'office (journal et
//! bulle), sauf là où Entrée envoie un message : messageries et courrier au premier plan
//! (programme de `toujours_demander_apps`, ou titre de fenêtre contenant un mot de
//! `titres_messagerie`, ex. « Boîte de réception - Gmail » dans Chrome) et terminaux (Entrée y
//! exécute une commande). Tout autre motif (envoi, suppression, paiement, mot de passe,
//! fermeture, motif inconnu) reste demandé à la voix (« Eny » / « Tsia »).
//!
//! Fonctions pures : la fenêtre au premier plan est lue par l'appelant (`Desktop::foreground`).

use super::freefall::ConfirmPrompt;
use crate::types::{ConfirmMode, PilotSettings};
use crate::voicecmd::normalize;

/// Fenêtre visible au premier plan : programme (nom de l'exe) et titre.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Foreground {
    pub exe: String,
    pub title: String,
}

/// Décision pour une demande de confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Policy {
    /// « y » répondu tout de suite ; texte = pourquoi (journal, bulle).
    Accorde(String),
    /// Question posée à la voix ; texte = pourquoi (journal).
    Demande(String),
}

/// Nom d'exe comparable : sans « .exe », minuscules.
fn exe_base(name: &str) -> String {
    let n = name.trim().to_ascii_lowercase();
    n.strip_suffix(".exe").unwrap_or(&n).to_string()
}

/// Vrai si `exe` est dans la liste (casse et « .exe » ignorés).
fn exe_in(exe: &str, list: &[String]) -> bool {
    let e = exe_base(exe);
    !e.is_empty() && list.iter().any(|a| exe_base(a) == e)
}

/// Motif bénin : égal à un motif de la liste, ou « motif: détail » (sans casse).
pub fn is_benign(reason: &str, benign: &[String]) -> bool {
    let r = reason.trim().to_lowercase();
    !r.is_empty()
        && benign.iter().map(|b| b.trim().to_lowercase()).filter(|b| !b.is_empty()).any(|b| {
            r == b || r.strip_prefix(b.as_str()).is_some_and(|rest| rest.starts_with(':'))
        })
}

/// Mot de `titres_messagerie` trouvé dans le titre (mots entiers, sans casse ni accents).
pub fn messaging_title<'a>(title: &str, words: &'a [String]) -> Option<&'a str> {
    let t = format!(" {} ", normalize(title));
    words
        .iter()
        .find(|w| {
            let n = normalize(w);
            !n.is_empty() && t.contains(&format!(" {n} "))
        })
        .map(String::as_str)
}

/// Win+L verrouille le PC : jamais accordé d'office, même si « opens Run or locks the PC » est
/// dans les motifs bénins (personne ne pourrait déverrouiller).
fn locks_pc(p: &ConfirmPrompt) -> bool {
    let c = p.command.to_lowercase();
    let r = p.reason.to_lowercase();
    c.contains("win+l") || c.contains("cmd+l") || r.trim_end().ends_with("+l")
}

/// Décide pour une demande de confirmation de Freefall.
pub fn decide(p: &ConfirmPrompt, s: &PilotSettings, fg: Option<&Foreground>) -> Policy {
    if s.confirmations == ConfirmMode::Toujours {
        return Policy::Demande("réglage confirmations = \"toujours\"".into());
    }
    if !is_benign(&p.reason, &s.motifs_benins) {
        let r = if p.reason.is_empty() { "inconnu" } else { p.reason.as_str() };
        return Policy::Demande(format!("motif à risque ou inconnu ({r})"));
    }
    if locks_pc(p) {
        return Policy::Demande("Win+L verrouille le PC".into());
    }
    let Some(fg) = fg.filter(|f| !f.exe.trim().is_empty()) else {
        return Policy::Demande("fenêtre au premier plan inconnue".into());
    };
    if exe_in(&fg.exe, &s.toujours_demander_apps) {
        return Policy::Demande(format!("{} : messagerie, toujours demandé", fg.exe));
    }
    if crate::win::foreground::is_terminal(&fg.exe, "") {
        return Policy::Demande(format!("{} : terminal, Entrée y exécute une commande", fg.exe));
    }
    if exe_in(&fg.exe, &s.auto_confirm_apps) {
        return Policy::Accorde(format!("{}, programme sûr", fg.exe));
    }
    if let Some(w) = messaging_title(&fg.title, &s.titres_messagerie) {
        return Policy::Demande(format!("fenêtre « {} » : messagerie ({w})", fg.title));
    }
    Policy::Accorde(format!("motif bénin dans {}", fg.exe))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pilot::freefall::parse_confirm;

    fn fg(exe: &str, title: &str) -> Foreground {
        Foreground { exe: exe.into(), title: title.into() }
    }

    fn accorde(what: &str, s: &PilotSettings, f: Option<&Foreground>) -> bool {
        matches!(decide(&parse_confirm(what), s, f), Policy::Accorde(_))
    }

    const ENTREE: &str = "press return  (the focused element is unknown)";
    const WIN_R: &str = "press win+r  (opens Run or locks the PC: cmd+r)";

    #[test]
    fn motifs_benins_dans_une_fenetre_ordinaire() {
        let s = PilotSettings::default();
        let bloc = fg("Notepad.exe", "Sans titre - Bloc-notes");
        assert!(accorde(ENTREE, &s, Some(&bloc)));
        assert!(accorde("press enter  (the focused element is unknown)", &s, Some(&bloc)));
        assert!(accorde("type \"bonjour Florent\"  (the focused element is unknown)", &s, Some(&bloc)));
        assert!(accorde("type \"écris à Élodie\"  (The Focused Element Is Unknown)", &s, Some(&bloc)));
        assert!(accorde(WIN_R, &s, Some(&fg("explorer.exe", "Téléchargements"))));
        assert!(accorde(ENTREE, &s, Some(&fg("chrome.exe", "Météo Paris - Recherche Google - Google Chrome"))));
        assert!(accorde(ENTREE, &s, Some(&fg("SearchHost.exe", ""))));
        match decide(&parse_confirm(ENTREE), &s, Some(&bloc)) {
            Policy::Accorde(why) => assert_eq!(why, "motif bénin dans Notepad.exe"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn messageries_toujours_demandees() {
        let s = PilotSettings::default();
        for exe in ["WhatsApp.Root.exe", "whatsapp.exe", "Signal.exe", "Telegram.exe", "ms-teams.exe", "Slack.exe", "Discord.exe", "olk.exe", "OUTLOOK.EXE", "thunderbird.exe"] {
            assert!(!accorde(ENTREE, &s, Some(&fg(exe, "Conversation"))), "{exe}");
            assert!(!accorde(WIN_R, &s, Some(&fg(exe, ""))), "{exe}");
        }
        // Applications web de messagerie dans un navigateur : par le titre.
        for (exe, title) in [
            ("chrome.exe", "Boîte de réception (3) - florent@example.com - Gmail - Google Chrome"),
            ("chrome.exe", "Boîte de réception - Gmail"),
            ("msedge.exe", "Courrier - Florent Didelot - Outlook"),
            ("firefox.exe", "(2) WhatsApp — Mozilla Firefox"),
            ("chrome.exe", "Messenger | Facebook"),
            ("msedge.exe", "Discussion | Microsoft Teams"),
        ] {
            assert!(!accorde(ENTREE, &s, Some(&fg(exe, title))), "{title}");
        }
        // Mot entier seulement : « Outlookish » n'est pas Outlook.
        assert!(accorde(ENTREE, &s, Some(&fg("chrome.exe", "Outlookish recettes - Google Chrome"))));
        // Terminal : Entrée exécute une commande.
        assert!(!accorde(ENTREE, &s, Some(&fg("WindowsTerminal.exe", "Version Windows de freefall"))));
    }

    #[test]
    fn motifs_a_risque_et_inconnus_demandes() {
        let s = PilotSettings::default();
        let bloc = fg("Notepad.exe", "Sans titre - Bloc-notes");
        for what in [
            "click 812 640 « Envoyer » → Paul  (sends: cmd+return)",
            "press shift+delete  (deletes: shift+forwarddelete)",
            "press alt+f4  (quits or closes: option+f4)",
            "click 500 300 « Payer »  (risk 0.93 >= 0.5)",
            "type \"a\"  (multiline text presses Return)",
            "press return  (the focused element is a text field « Message », where Return may send)",
            "press win+l  (opens Run or locks the PC: cmd+l)",
            "press return",
            "press return  (no usable risk score: local)",
        ] {
            assert!(!accorde(what, &s, Some(&bloc)), "{what}");
        }
        // Fenêtre inconnue : à la voix.
        assert!(!accorde(ENTREE, &s, None));
        assert!(!accorde(ENTREE, &s, Some(&fg("", "Sans titre"))));
    }

    #[test]
    fn reglages_jamais_toujours_et_listes() {
        let bloc = fg("Notepad.exe", "Sans titre - Bloc-notes");
        let toujours = PilotSettings { confirmations: ConfirmMode::Toujours, ..Default::default() };
        assert!(!accorde(ENTREE, &toujours, Some(&bloc)));
        assert!(!accorde(ENTREE, &toujours, Some(&fg("SearchHost.exe", ""))));
        // « jamais » : --no-confirm ; ce que Freefall demande encore (fermer) reste à la voix.
        let jamais = PilotSettings { confirmations: ConfirmMode::Jamais, ..Default::default() };
        assert!(accorde(ENTREE, &jamais, Some(&bloc)));
        assert!(!accorde("press alt+f4  (quits or closes: option+f4)", &jamais, Some(&bloc)));
        // Motifs bénins vides : tout à la voix.
        let aucun = PilotSettings { motifs_benins: vec![], ..Default::default() };
        assert!(!accorde(ENTREE, &aucun, Some(&bloc)));
        // Programme sûr : le titre n'est pas regardé ; liste de messageries personnalisée.
        let s = PilotSettings { auto_confirm_apps: vec!["CalculatorApp".into()], toujours_demander_apps: vec!["Notepad".into()], ..Default::default() };
        assert!(accorde(ENTREE, &s, Some(&fg("CalculatorApp.exe", "Gmail"))));
        assert!(!accorde(ENTREE, &s, Some(&bloc)));
    }

    #[test]
    fn motif_benin_exact_ou_avec_detail() {
        let b = vec!["opens Run or locks the PC".to_string(), "the focused element is unknown".to_string()];
        assert!(is_benign("opens Run or locks the PC: cmd+r", &b));
        assert!(is_benign("the focused element is unknown", &b));
        assert!(!is_benign("the focused element is unknown, where Return may send", &b));
        assert!(!is_benign("", &b));
        assert!(!is_benign("sends: cmd+return", &b));
    }
}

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

/// Fenêtre visible au premier plan : programme (nom de l'exe), titre et classe de fenêtre.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Foreground {
    pub exe: String,
    pub title: String,
    /// Classe de la fenêtre (`ConsoleWindowClass`, `CASCADIA_HOSTING_WINDOW_CLASS`…) : une console
    /// classique a pour programme son client (python.exe, node.exe, diskpart.exe), pas un terminal
    /// connu ; seule la classe la trahit.
    pub class: String,
    /// Boîte « Exécuter » (Win+R) au premier plan : texte de sa zone de saisie (vide si illisible).
    /// Entrée y lance n'importe quelle commande : seul `shell:<dossier>` est accordé d'office.
    pub run_box: Option<String>,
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
pub(crate) fn exe_in(exe: &str, list: &[String]) -> bool {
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

/// Vrai si le titre est celui d'un nouveau document jamais enregistré. Le nom du document (avant
/// le premier « - » ou « — » qui sépare le nom du programme, sans « * » de modification) est,
/// sans casse ni accents, un mot de `titres_nouveau_document` seul ou suivi d'un numéro
/// (« Document1 », « new 1 », « Sans titre ») ; « Document 2024 contrat.docx » ou
/// « new clients.txt » sont des documents enregistrés.
pub fn new_document_title(title: &str, markers: &[String]) -> bool {
    let doc = title.trim().trim_start_matches('*');
    let doc = doc.split(" - ").next().unwrap_or(doc);
    let doc = doc.split(" \u{2014} ").next().unwrap_or(doc);
    let t = normalize(doc);
    markers.iter().map(|m| normalize(m)).filter(|m| !m.is_empty()).any(|m| {
        t.strip_prefix(m.as_str()).is_some_and(|rest| {
            let num = rest.strip_prefix(' ').unwrap_or(rest);
            rest.is_empty() || (!num.is_empty() && num.chars().all(|c| c.is_ascii_digit()))
        })
    })
}

/// Vrai si le geste appuie sur Entrée (`press return`, `key enter`, `press ctrl+return`…) ;
/// une frappe de texte (`type "…"`) n'en est pas un.
pub fn presses_enter(command: &str) -> bool {
    let c = command.trim().to_lowercase();
    !c.starts_with("type ")
        && c.split(|ch: char| ch.is_whitespace() || ch == '+').any(|t| matches!(t, "return" | "enter" | "kp_enter"))
}

/// Menu Démarrer et sa recherche : Entrée y lance le premier résultat, et la recherche Windows
/// exécute une ligne de commande tapée (« Exécuter la commande »), comme la boîte Exécuter, sans
/// que son texte soit lisible. Entrée y est toujours demandée, même si l'utilisateur a mis ces
/// programmes dans `auto_confirm_apps`.
const START_HOSTS: &[&str] = &["StartMenuExperienceHost.exe", "SearchHost.exe", "SearchApp.exe"];

/// Motif « opens Run or locks the PC: <touches> » : accordé d'office seulement pour Win+R seul
/// (`cmd+r`). Win+L verrouille le PC (personne ne pourrait déverrouiller) ; Freefall écrit les
/// touches triées, tenues comprises (`cmd+l+shift`, `cmd+l+r`) : toute autre combinaison, ou un
/// geste qui nomme L, est demandée.
fn system_combo_refused(p: &ConfirmPrompt) -> Option<&'static str> {
    let r = p.reason.trim().to_lowercase();
    let combo = r.split_once(':').map(|(_, c)| c.trim()).unwrap_or("");
    let c = p.command.to_lowercase();
    let names_l = c.contains("win+l") || c.contains("cmd+l") || combo.split('+').any(|k| k.trim() == "l");
    if names_l {
        return Some("Win+L verrouille le PC");
    }
    if !r.starts_with("opens run or locks the pc") {
        return None;
    }
    let mut keys: Vec<&str> = combo.split('+').map(str::trim).filter(|k| !k.is_empty()).collect();
    keys.sort_unstable();
    (keys != ["cmd", "r"]).then_some("combinaison système autre que Win+R")
}

/// Texte de la boîte Exécuter accordé d'office : `shell:<dossier>` (lettres, chiffres, espaces,
/// tirets), comme le demandent les consignes. Tout autre texte (programme, commande, chemin)
/// est demandé à la voix.
pub fn run_text_safe(text: &str) -> bool {
    let t = text.trim();
    // Comparaison sur les octets : un caractère multi-octets à cheval sur l'octet 6 (« C:\éé »)
    // ferait paniquer un découpage `t[..6]` (et mourir le thread du pilote en pleine tâche).
    t.len() > 6
        && t.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("shell:"))
        && t[6..].chars().all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-')
}

/// Seconde lecture de la fenêtre au premier plan avant un « y » d'office : si elle a changé
/// (une application qui s'ouvre, un clic sur une autre), la question passe à la voix.
pub fn recheck(first: &Foreground, now: Option<&Foreground>) -> Option<Policy> {
    match now {
        Some(f) if f == first => None,
        Some(f) => Some(Policy::Demande(format!("fenêtre au premier plan en train de changer ({} → {})", first.exe, f.exe))),
        None => Some(Policy::Demande("fenêtre au premier plan en train de changer".into())),
    }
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
    if let Some(why) = system_combo_refused(p) {
        return Policy::Demande(why.into());
    }
    let Some(fg) = fg.filter(|f| !f.exe.trim().is_empty()) else {
        return Policy::Demande("fenêtre au premier plan inconnue".into());
    };
    if exe_in(&fg.exe, &s.toujours_demander_apps) {
        return Policy::Demande(format!("{} : toujours demandé (messagerie, terminal intégré, bureau à distance)", fg.exe));
    }
    if crate::win::foreground::is_terminal(&fg.exe, &fg.class) {
        return Policy::Demande(format!("{} : terminal ou console, Entrée y exécute une commande", fg.exe));
    }
    if let Some(text) = &fg.run_box
        && !p.command.trim_start().to_lowercase().starts_with("type ")
        && !run_text_safe(text)
    {
        return Policy::Demande(format!("boîte Exécuter : « {text} » serait lancé"));
    }
    if presses_enter(&p.command) {
        if exe_in(&fg.exe, &START_HOSTS.iter().map(|s| s.to_string()).collect::<Vec<_>>()) {
            return Policy::Demande(format!("{} : Entrée dans la recherche Windows lancerait une commande", fg.exe));
        }
        // Explorateur et bureau : Entrée ouvre ou EXÉCUTE le fichier sélectionné (setup.exe,
        // .bat téléchargé). Seule la boîte Exécuter avec `shell:<dossier>` est accordée.
        if fg.run_box.is_none() && exe_base(&fg.exe) == "explorer" {
            return Policy::Demande("explorateur ou bureau : Entrée ouvrirait ou exécuterait le fichier sélectionné".into());
        }
    }
    if exe_in(&fg.exe, &s.auto_confirm_apps) {
        return Policy::Accorde(format!("{}, programme sûr", fg.exe));
    }
    if let Some(w) = messaging_title(&fg.title, &s.titres_messagerie) {
        return Policy::Demande(format!("fenêtre « {} » : messagerie ({w})", fg.title));
    }
    if exe_in(&fg.exe, &s.editeurs_documents) && !new_document_title(&fg.title, &s.titres_nouveau_document) {
        return Policy::Demande(format!("document existant « {} » : la frappe le modifierait", fg.title));
    }
    Policy::Accorde(format!("motif bénin dans {}", fg.exe))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pilot::freefall::parse_confirm;

    fn fg(exe: &str, title: &str) -> Foreground {
        Foreground { exe: exe.into(), title: title.into(), ..Default::default() }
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
        // Recherche Windows : la frappe passe, Entrée (qui lancerait une commande) est demandée.
        assert!(accorde("type \"calculatrice\"  (the focused element is unknown)", &s, Some(&fg("SearchHost.exe", ""))));
        assert!(!accorde(ENTREE, &s, Some(&fg("SearchHost.exe", ""))));
        match decide(&parse_confirm(ENTREE), &s, Some(&bloc)) {
            Policy::Accorde(why) => assert_eq!(why, "motif bénin dans Notepad.exe"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn documents_existants_demandes() {
        let s = PilotSettings::default();
        let taper = "type \"bonjour Florent\"  (the focused element is unknown)";
        // Banc d'essai : onglet restauré du Bloc-notes, document de Florent.
        for title in ["LISEZ-MOI.txt - Bloc-notes", "*LISEZ-MOI.txt - Bloc-notes", "Documents.txt - Bloc-notes", "Rapport.docx - Word", "Newsletter.txt - Notepad++"] {
            let exe = if title.ends_with("Word") { "WINWORD.EXE" } else if title.ends_with("++") { "notepad++.exe" } else { "Notepad.exe" };
            assert!(!accorde(taper, &s, Some(&fg(exe, title))), "{title}");
            assert!(!accorde(ENTREE, &s, Some(&fg(exe, title))), "{title}");
        }
        // Nouveau document : accordé d'office.
        for (exe, title) in [
            ("Notepad.exe", "Sans titre - Bloc-notes"),
            ("Notepad.exe", "*Sans titre - Bloc-notes"),
            ("notepad.exe", "Untitled - Notepad"),
            ("WINWORD.EXE", "Document1 - Word"),
            ("EXCEL.EXE", "Classeur1 - Excel"),
            ("notepad++.exe", "new 1 - Notepad++"),
        ] {
            assert!(accorde(taper, &s, Some(&fg(exe, title))), "{title}");
        }
        // Liste vide : plus de distinction.
        let libre = PilotSettings { editeurs_documents: vec![], ..Default::default() };
        assert!(accorde(taper, &libre, Some(&fg("Notepad.exe", "LISEZ-MOI.txt - Bloc-notes"))));
        match decide(&parse_confirm(taper), &s, Some(&fg("Notepad.exe", "LISEZ-MOI.txt - Bloc-notes"))) {
            Policy::Demande(why) => assert!(why.contains("document existant"), "{why}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn titres_de_nouveau_document() {
        let m: Vec<String> = DEFAULT_TITRES.iter().map(|s| s.to_string()).collect();
        assert!(new_document_title("Sans titre - Bloc-notes", &m));
        assert!(new_document_title("*Sans titre - Bloc-notes", &m));
        assert!(new_document_title("Document12 - Word", &m));
        assert!(!new_document_title("Documents.txt - Bloc-notes", &m));
        assert!(!new_document_title("Sans titrebis.txt - Bloc-notes", &m));
        assert!(!new_document_title("Notes sans titre.txt - Bloc-notes", &m));
        assert!(!new_document_title("", &m));
    }

    const DEFAULT_TITRES: &[&str] = crate::types::DEFAULT_TITRES_NOUVEAU_DOCUMENT;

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

    /// Contournements trouvés à la relecture.
    #[test]
    fn contournements_refuses() {
        let s = PilotSettings::default();
        let bloc = fg("Notepad.exe", "Sans titre - Bloc-notes");
        // Win+L avec une touche de plus (touches triées par Freefall, tenues comprises).
        for what in [
            "press win+shift+l  (opens Run or locks the PC: cmd+l+shift)",
            "press win+r  (opens Run or locks the PC: cmd+l+r)",
            "press l  (opens Run or locks the PC: cmd+l)",
            "press win+shift+r  (opens Run or locks the PC: cmd+r+shift)",
            "press win+r  (opens Run or locks the PC)",
        ] {
            assert!(!accorde(what, &s, Some(&bloc)), "{what}");
        }
        assert!(accorde("press win+r  (opens Run or locks the PC: r+cmd)", &s, Some(&bloc)));
        // Boîte Exécuter : Entrée lance la commande ; seul shell:<dossier> passe.
        let run = |t: &str| Foreground { exe: "explorer.exe".into(), title: "Exécuter".into(), run_box: Some(t.into()), ..Default::default() };
        assert!(accorde(ENTREE, &s, Some(&run("shell:Downloads"))));
        assert!(accorde(ENTREE, &s, Some(&run(" shell:My Music "))));
        for t in ["cmd /c del /q C:\\x", "powershell", "shell:Downloads & calc", "", "C:\\x\\setup.exe", "shell:"] {
            assert!(!accorde(ENTREE, &s, Some(&run(t))), "{t}");
        }
        // Taper dans la boîte n'exécute rien.
        assert!(accorde("type \"cmd\"  (the focused element is unknown)", &s, Some(&run(""))));
        // Messageries, courrier, SMS, éditeurs à terminal intégré, bureau à distance.
        for exe in ["PhoneExperienceHost.exe", "HxOutlook.exe", "Code.exe", "Cursor.exe", "mstsc.exe", "Skype.exe"] {
            assert!(!accorde(ENTREE, &s, Some(&fg(exe, "x"))), "{exe}");
        }
        // Applications web de messagerie, paiement, connexion (titres).
        for title in [
            "Messagerie | LinkedIn - Google Chrome",
            "Instagram - Google Chrome",
            "Facebook - Google Chrome",
            "Google Messages pour le Web",
            "Proton Mail - Boîte de réception",
            "Yahoo Mail",
            "Paiement sécurisé - Google Chrome",
            "Checkout - Amazon.fr",
            "PayPal : payer",
            "Connexion - Comptes Google",
            "Sign in to GitHub · GitHub",
            "Votre panier - Amazon.fr",
        ] {
            assert!(!accorde(ENTREE, &s, Some(&fg("chrome.exe", title))), "{title}");
        }
    }

    #[test]
    fn fenetre_qui_change_avant_le_oui() {
        let a = fg("Notepad.exe", "Sans titre - Bloc-notes");
        assert_eq!(recheck(&a, Some(&a.clone())), None);
        assert!(matches!(recheck(&a, Some(&fg("WhatsApp.Root.exe", "WhatsApp"))), Some(Policy::Demande(_))));
        assert!(matches!(recheck(&a, None), Some(Policy::Demande(_))));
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

    /// Relecture (constats du 18/12) : panique sur un texte non ASCII de la boîte Exécuter,
    /// recherche Windows, explorateur, consoles, documents enregistrés au nom trompeur.
    #[test]
    fn constats_de_relecture() {
        // Octet 6 au milieu d'un « é » : plus de panique, et refusé.
        for t in ["C:\\éé", "aaaaé", "shellé:x", "éééé", "shell:é"] {
            assert!(!run_text_safe(t), "{t}");
        }
        assert!(run_text_safe("SHELL:Downloads"));
        let s = PilotSettings::default();
        let run = |t: &str| Foreground { exe: "explorer.exe".into(), title: "Exécuter".into(), run_box: Some(t.into()), ..Default::default() };
        assert!(!accorde(ENTREE, &s, Some(&run("C:\\éé"))));
        // Recherche Windows : Entrée toujours demandée, même listée dans auto_confirm_apps.
        let listee = PilotSettings { auto_confirm_apps: vec!["SearchHost.exe".into(), "StartMenuExperienceHost".into()], ..Default::default() };
        for exe in ["SearchHost.exe", "StartMenuExperienceHost.exe", "SearchApp.exe"] {
            assert!(!accorde(ENTREE, &listee, Some(&fg(exe, ""))), "{exe}");
            assert!(!accorde("key enter  (the focused element is unknown)", &s, Some(&fg(exe, ""))), "{exe}");
        }
        assert!(!crate::types::DEFAULT_AUTO_CONFIRM_APPS.iter().any(|a| START_HOSTS.contains(a)));
        // Explorateur et bureau : Entrée demandée (fichier exécuté) ; Win+R et la frappe passent.
        for title in ["Téléchargements", "", "Program Manager"] {
            assert!(!accorde(ENTREE, &s, Some(&fg("explorer.exe", title))), "{title}");
        }
        assert!(accorde(WIN_R, &s, Some(&fg("explorer.exe", "Téléchargements"))));
        assert!(accorde("type \"setup\"  (the focused element is unknown)", &s, Some(&fg("explorer.exe", "Téléchargements"))));
        assert!(accorde(ENTREE, &s, Some(&run("shell:Downloads"))));
        // Console classique d'un programme quelconque : reconnue par sa classe.
        for exe in ["python.exe", "node.exe", "diskpart.exe"] {
            let c = Foreground { exe: exe.into(), title: exe.into(), class: "ConsoleWindowClass".into(), run_box: None };
            assert!(!accorde(ENTREE, &s, Some(&c)), "{exe}");
        }
        // Documents enregistrés dont le nom commence par un mot de nouveau document.
        let taper = "type \"bonjour\"  (the focused element is unknown)";
        for (exe, title) in [
            ("WINWORD.EXE", "Document 2024 contrat.docx - Word"),
            ("notepad++.exe", "new clients.txt - Notepad++"),
            ("EXCEL.EXE", "Book 2023 comptes.xlsx - Excel"),
            ("POWERPNT.EXE", "Presentation client.pptx - PowerPoint"),
            ("Notepad.exe", "Sans titre 2.txt - Bloc-notes"),
        ] {
            assert!(!accorde(taper, &s, Some(&fg(exe, title))), "{title}");
        }
        assert!(presses_enter("press ctrl+return"));
        assert!(presses_enter("key Enter"));
        assert!(!presses_enter("type \"press return\""));
        assert!(!presses_enter("press win+r"));
    }
}

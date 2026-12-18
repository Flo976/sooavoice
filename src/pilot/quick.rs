//! Ordres simples du mode pilote, exécutés par Sooavoice sans modèle (docs de conception §4.4).
//!
//! Correspondance sur la PHRASE ENTIÈRE normalisée (minuscules, sans accents ni ponctuation) :
//! « défile » est un ordre, « défile jusqu'aux commentaires » part à Freefall. On préfère envoyer
//! un ordre simple à Freefall (plus lent, mais juste) que déclencher un raccourci par surprise.
//!
//! « ouvre X » / « lance X » : table d'applications et de dossiers connus (`ShellExecute`), de
//! sites connus (adresse dans le navigateur par défaut) ; sinon, si X est court et sans mot de
//! liaison (« et », « puis », « pour »…), recherche du menu Démarrer (Win, X, Entrée). Une phrase
//! plus riche (« ouvre Gmail et écris un brouillon ») part à Freefall.
//!
//! « ferme la fenêtre » / « ferme cette fenêtre » : Alt+F4 sur la fenêtre au premier plan (les
//! applications proposent d'enregistrer). « ferme X » : Alt+F4 seulement si le programme ou le
//! titre de la fenêtre au premier plan contient X (sinon bulle « Fenêtre X pas au premier plan ») ;
//! jamais de processus tué, jamais d'Alt+F4 sur le bureau (il ouvrirait « Arrêter Windows »).

use crate::voicecmd::normalize;

/// Touche d'un raccourci (codes virtuels Windows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Ctrl,
    Shift,
    Alt,
    Win,
    Tab,
    Enter,
    Esc,
    PageUp,
    PageDown,
    Left,
    Right,
    Up,
    Down,
    F4,
    F5,
    /// « + » du pavé numérique (zoom : accepté partout, quelle que soit la disposition).
    NumPlus,
    NumMinus,
    /// Lettre ou chiffre (code virtuel = caractère ASCII majuscule).
    Char(char),
}

/// Ordre simple reconnu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickCommand {
    /// Raccourci clavier (touches enfoncées dans l'ordre, relâchées à l'envers).
    Keys { label: &'static str, keys: Vec<Key> },
    /// Molette : crans (positif = vers le haut), là où est la souris.
    Scroll { notches: i32 },
    /// Ouvrir une application, un dossier ou un document connu (`ShellExecute`), `name` = ce qui a été dit.
    Open { name: String, target: String },
    /// Ouvrir un site connu dans le navigateur par défaut.
    Url { name: String, url: String },
    /// Inconnu de la table : recherche du menu Démarrer.
    StartSearch { name: String },
    /// Alt+F4 sur la fenêtre au premier plan ; `name` (tel que dit) : seulement si elle est à X.
    CloseWindow { name: Option<String> },
}

impl QuickCommand {
    /// Description pour le journal, l'historique et l'essai.
    pub fn describe(&self) -> String {
        match self {
            QuickCommand::Keys { label, .. } => (*label).to_string(),
            QuickCommand::Scroll { notches } if *notches < 0 => format!("molette vers le bas ({} crans)", -notches),
            QuickCommand::Scroll { notches } => format!("molette vers le haut ({notches} crans)"),
            QuickCommand::Open { name, target } => format!("ouvre {name} ({target})"),
            QuickCommand::Url { name, url } => format!("ouvre {name} ({url})"),
            QuickCommand::StartSearch { name } => format!("recherche « {name} » dans le menu Démarrer"),
            QuickCommand::CloseWindow { name: None } => "Alt+F4 (ferme la fenêtre au premier plan)".to_string(),
            QuickCommand::CloseWindow { name: Some(n) } => format!("Alt+F4 (ferme {n})"),
        }
    }
}

/// Crans de molette pour « défile » (≈ un demi-écran dans un navigateur).
const SCROLL_NOTCHES: i32 = 5;

/// Raccourcis : phrases normalisées acceptées → (libellé, touches).
fn key_table() -> &'static [(&'static [&'static str], &'static str, &'static [Key])] {
    use Key::*;
    &[
        (&["page suivante", "page du dessous"], "Page suivante", &[PageDown]),
        (&["page precedente", "page du dessus"], "Page précédente", &[PageUp]),
        (&["onglet suivant", "prochain onglet"], "Ctrl+Tab", &[Ctrl, Tab]),
        (&["onglet precedent"], "Ctrl+Maj+Tab", &[Ctrl, Shift, Tab]),
        (&["nouvel onglet", "ouvre un nouvel onglet", "ouvre un onglet"], "Ctrl+T", &[Ctrl, Char('T')]),
        (
            &["ferme l onglet", "ferme cet onglet", "fermer l onglet", "ferme l onglet actif"],
            "Ctrl+W",
            &[Ctrl, Char('W')],
        ),
        (
            &["retour", "reviens", "reviens en arriere", "retour en arriere", "page precedente du navigateur", "precedent"],
            "Alt+Gauche",
            &[Alt, Left],
        ),
        (&["avance", "page suivante du navigateur", "va en avant"], "Alt+Droite", &[Alt, Right]),
        (&["actualise", "actualiser", "rafraichis", "rafraichir", "recharge", "recharge la page", "actualise la page"], "F5", &[F5]),
        (&["copie", "copier", "copie ca", "copie la selection"], "Ctrl+C", &[Ctrl, Char('C')]),
        (&["colle", "coller", "colle ca"], "Ctrl+V", &[Ctrl, Char('V')]),
        (&["coupe", "couper", "coupe ca"], "Ctrl+X", &[Ctrl, Char('X')]),
        (&["annule", "annuler", "annule ca"], "Ctrl+Z", &[Ctrl, Char('Z')]),
        (&["retablis", "retablir", "refais"], "Ctrl+Y", &[Ctrl, Char('Y')]),
        (&["tout selectionner", "selectionne tout", "selectionner tout"], "Ctrl+A", &[Ctrl, Char('A')]),
        (&["zoom avant", "zoome", "zoomer", "agrandis le texte"], "Ctrl+Plus", &[Ctrl, NumPlus]),
        (&["zoom arriere", "dezoome", "dezoomer", "reduis le texte"], "Ctrl+Moins", &[Ctrl, NumMinus]),
        (&["fenetre suivante", "change de fenetre", "fenetre precedente"], "Alt+Tab", &[Alt, Tab]),
        (&["bureau", "affiche le bureau", "montre le bureau", "va sur le bureau"], "Win+D", &[Win, Char('D')]),
        (&["agrandis la fenetre", "agrandis", "maximise", "maximise la fenetre", "plein ecran"], "Win+Haut", &[Win, Up]),
        (&["reduis la fenetre", "reduis", "minimise", "minimise la fenetre"], "Win+Bas", &[Win, Down]),
        (&["entree", "valide", "appuie sur entree"], "Entrée", &[Enter]),
        (&["echap", "echappe", "appuie sur echap"], "Échap", &[Esc]),
    ]
}

/// Phrases de défilement : (phrases, crans).
const SCROLL_DOWN: &[&str] = &[
    "defile", "defiler", "fais defiler", "defile vers le bas", "defile en bas", "descends", "descend", "plus bas",
    "descends un peu", "defile un peu",
];
const SCROLL_UP: &[&str] = &["monte", "remonte", "defile vers le haut", "defile en haut", "plus haut", "remonte un peu"];

/// Verbes d'ouverture (premier mot de la phrase).
const OPEN_VERBS: &[&str] = &["ouvre", "ouvrez", "ouvrir", "lance", "lancez", "lancer", "demarre", "demarrer"];

/// Articles et mots de remplissage retirés après le verbe (« ouvre le dossier Téléchargements »).
const OPEN_FILLERS: &[&str] =
    &["moi", "le", "la", "les", "l", "mes", "mon", "ma", "un", "une", "dossier", "application", "appli", "logiciel", "site", "programme"];

/// Mots de liaison : leur présence fait d'« ouvre X » une tâche à planifier (Freefall).
const LINK_WORDS: &[&str] = &[
    "et", "puis", "pour", "avec", "dans", "sur", "en", "a", "de", "du", "des", "qui", "que", "ensuite", "apres",
    "avant", "sans", "chez", "vers", "par", "au", "aux", "ou",
];

/// Applications, dossiers et réglages connus : noms dits (normalisés) → cible `ShellExecute`.
fn app_table() -> &'static [(&'static [&'static str], &'static str)] {
    &[
        (&["bloc notes", "bloc note", "blocnotes", "notepad"], "notepad.exe"),
        (&["calculatrice", "calculette"], "calc.exe"),
        (&["explorateur", "explorateur de fichiers", "explorateur windows", "fichiers"], "explorer.exe"),
        (&["telechargements", "telechargement"], "shell:Downloads"),
        (&["documents", "document"], "shell:Personal"),
        (&["images", "photos"], "shell:My Pictures"),
        (&["parametres", "reglages", "parametres windows"], "ms-settings:"),
        (&["chrome", "google chrome"], "chrome.exe"),
        (&["edge", "microsoft edge"], "msedge.exe"),
        (&["firefox"], "firefox.exe"),
        (&["word", "microsoft word"], "winword.exe"),
        (&["excel", "microsoft excel"], "excel.exe"),
        (&["powerpoint", "power point"], "powerpnt.exe"),
        (&["outlook"], "outlook.exe"),
        (&["teams", "microsoft teams"], "ms-teams:"),
        (&["vs code", "vscode", "visual studio code"], "code"),
        (&["terminal", "invite de commandes"], "wt.exe"),
        (&["gestionnaire des taches", "gestionnaire de taches"], "taskmgr.exe"),
        (&["paint"], "mspaint.exe"),
        (&["corbeille"], "shell:RecycleBinFolder"),
    ]
}

/// Sites connus : noms dits (normalisés) → adresse.
fn site_table() -> &'static [(&'static [&'static str], &'static str)] {
    &[
        (&["gmail", "mes mails", "mails", "messagerie gmail"], "https://mail.google.com/"),
        (&["youtube"], "https://www.youtube.com/"),
        (&["google"], "https://www.google.com/"),
        (&["google agenda", "agenda", "calendrier"], "https://calendar.google.com/"),
        (&["google drive", "drive"], "https://drive.google.com/"),
        (&["google maps", "maps"], "https://maps.google.com/"),
        (&["wikipedia", "wikipedia en francais"], "https://fr.wikipedia.org/"),
        (&["linkedin"], "https://www.linkedin.com/"),
        (&["facebook"], "https://www.facebook.com/"),
        (&["whatsapp", "whatsapp web"], "https://web.whatsapp.com/"),
        // « Malt » est souvent transcrit « Malte ».
        (&["malt", "malte"], "https://www.malt.fr/"),
        (&["amazon", "amazone"], "https://www.amazon.fr/"),
        (&["leboncoin", "le bon coin", "bon coin"], "https://www.leboncoin.fr/"),
        (&["netflix"], "https://www.netflix.com/"),
        (&["instagram"], "https://www.instagram.com/"),
        (&["twitter", "x com"], "https://x.com/"),
        (&["github", "git hub"], "https://github.com/"),
        (&["outlook web", "hotmail"], "https://outlook.live.com/"),
        (&["deepl"], "https://www.deepl.com/translator"),
        (&["google traduction", "traducteur", "google translate"], "https://translate.google.com/"),
        (&["impots", "impots gouv"], "https://www.impots.gouv.fr/"),
        (&["ameli"], "https://www.ameli.fr/"),
        (&["doctolib"], "https://www.doctolib.fr/"),
        (&["cdiscount"], "https://www.cdiscount.com/"),
        (&["fnac"], "https://www.fnac.com/"),
        (&["airbnb"], "https://www.airbnb.fr/"),
        (&["booking"], "https://www.booking.com/"),
        (&["spotify web"], "https://open.spotify.com/"),
        (&["le monde"], "https://www.lemonde.fr/"),
    ]
}

/// Extensions reconnues dans une adresse dite ou écrite (« malt.fr », « malt point fr »).
const TLDS: &[&str] = &["fr", "com", "org", "net", "io", "eu", "be", "ch", "ca", "mg", "re", "info", "dev", "app", "ai", "co", "gouv"];

/// Site désigné par les mots restants (`words`, normalisés) : table des sites connus, adresse
/// écrite (« malt.fr », vue dans `original`) ou dite (« malt point fr »), sinon — si « site » a été
/// dit — recherche Google des mots (le site cherché est presque toujours le premier résultat).
/// Renvoie (nom, adresse).
fn resolve_site(words: &[&str], original: &str, said_site: bool) -> Option<(String, String)> {
    if words.is_empty() {
        return None;
    }
    let name = words.join(" ");
    let known = |n: &str| site_table().iter().find(|(names, _)| names.contains(&n)).map(|(_, u)| (*u).to_string());
    if let Some(url) = known(&name) {
        return Some((name, url));
    }
    // Adresse : mots finissant par une extension, avec « point » dit ou un point écrit.
    let last = *words.last()?;
    let labels: Vec<&str> = words.iter().copied().filter(|w| *w != "point").collect();
    let spoken_point = words.contains(&"point");
    let written = original.to_lowercase().contains(&format!(".{last}"));
    if words.len() >= 2 && labels.len() >= 2 && labels.len() <= 4 && TLDS.contains(&last) && (spoken_point || written || said_site) {
        let host = labels.join(".");
        // « malte.fr » transcrit pour « malt.fr » : le nom de base passe par la table.
        let base = labels.iter().find(|l| **l != "www").copied().unwrap_or(labels[0]);
        if let Some(url) = known(base) {
            return Some((host, url));
        }
        return Some((host.clone(), format!("https://{host}/")));
    }
    if said_site && words.len() <= 4 && !words.iter().any(|w| LINK_WORDS.contains(w)) {
        let q: String = name
            .bytes()
            .map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else if b == b' ' { "+".into() } else { format!("%{b:02X}") })
            .collect();
        return Some((name, format!("https://www.google.com/search?q={q}")));
    }
    None
}

/// L'ordre simple, si la phrase ENTIÈRE en est un ; None : la phrase part à Freefall.
pub fn match_quick(text: &str) -> Option<QuickCommand> {
    let norm = normalize(text);
    if norm.is_empty() {
        return None;
    }
    let n = norm.as_str();
    if SCROLL_DOWN.contains(&n) {
        return Some(QuickCommand::Scroll { notches: -SCROLL_NOTCHES });
    }
    if SCROLL_UP.contains(&n) {
        return Some(QuickCommand::Scroll { notches: SCROLL_NOTCHES });
    }
    for (phrases, label, keys) in key_table() {
        if phrases.contains(&n) {
            return Some(QuickCommand::Keys { label, keys: keys.to_vec() });
        }
    }
    match_open(n, text).or_else(|| match_close(n, text))
}

/// Verbes de fermeture (premier mot de la phrase).
const CLOSE_VERBS: &[&str] = &["ferme", "fermez", "fermer"];
/// Mots retirés après le verbe (« ferme le bloc-notes », « ferme cette application »).
const CLOSE_FILLERS: &[&str] = &["moi", "le", "la", "l", "mon", "ma", "cette", "ce", "cet", "application", "appli", "logiciel", "programme"];
/// Désigne la fenêtre au premier plan elle-même (« ferme la fenêtre active »).
const THIS_WINDOW: &[&str] = &["active", "courante", "actuelle", "ouverte"];
/// Plusieurs fenêtres, un onglet (Ctrl+W, table des raccourcis) : la phrase part à Freefall.
const CLOSE_REFUSED: &[&str] = &["les", "mes", "tout", "tous", "toutes", "onglet", "onglets", "fenetres"];

/// « ferme la fenêtre » (fenêtre au premier plan) ou « ferme X » (X court, sans mot de liaison).
fn match_close(norm: &str, original: &str) -> Option<QuickCommand> {
    let mut words: Vec<&str> = norm.split(' ').collect();
    if !CLOSE_VERBS.contains(&words[0]) {
        return None;
    }
    words.remove(0);
    if words.iter().any(|w| CLOSE_REFUSED.contains(w)) {
        return None;
    }
    while words.first().is_some_and(|w| CLOSE_FILLERS.contains(w)) {
        words.remove(0);
    }
    if words.first() == Some(&"fenetre") {
        words.remove(0);
        if words.is_empty() || (words.len() == 1 && THIS_WINDOW.contains(&words[0])) {
            return Some(QuickCommand::CloseWindow { name: None });
        }
        // « ferme la fenêtre de Chrome », « … du bloc-notes ».
        if words.first().is_some_and(|w| matches!(*w, "de" | "du" | "d")) {
            words.remove(0);
        }
        while words.first().is_some_and(|w| CLOSE_FILLERS.contains(w)) {
            words.remove(0);
        }
    }
    if words.is_empty() {
        return None;
    }
    let name = words.join(" ");
    if words.len() > 3 || name.chars().count() > 30 || words.iter().any(|w| LINK_WORDS.contains(w)) {
        return None;
    }
    Some(QuickCommand::CloseWindow { name: Some(spoken_name(original, words.len(), &name)) })
}

/// Vrai si la fenêtre (programme `exe`, titre `title`) est celle de X : nom du programme
/// égal à X, ou contenant X d'au moins `CLOSE_EXE_MIN_CHARS` caractères (« Chrome » → chrome.exe, « Word » →
/// WINWORD.EXE ; « ça » ne désigne pas CalculatorApp.exe), titre contenant X en mots
/// entiers (« bloc-notes » → « Sans titre - Bloc-notes »), ou programme de la table des
/// applications pour ce nom (« explorateur » → explorer.exe). Sans casse ni accents.
pub fn close_matches(name: &str, exe: &str, title: &str) -> bool {
    let n = normalize(name);
    let compact: String = n.chars().filter(|c| *c != ' ').collect();
    if compact.chars().count() < 2 {
        return false;
    }
    let exe_n = normalize(exe.trim().strip_suffix(".exe").or_else(|| exe.trim().strip_suffix(".EXE")).unwrap_or(exe.trim()));
    let exe_compact: String = exe_n.chars().filter(|c| *c != ' ').collect();
    if exe_compact == compact || (compact.chars().count() >= CLOSE_EXE_MIN_CHARS && exe_compact.contains(&compact)) {
        return true;
    }
    if format!(" {} ", normalize(title)).contains(&format!(" {n} ")) {
        return true;
    }
    app_table().iter().any(|(names, target)| {
        names.contains(&n.as_str()) && !exe_n.is_empty() && normalize(target.trim_end_matches(".exe")) == exe_n
    })
}

/// « ferme la fenêtre » sans nom sur un terminal : refusé (le focus a déjà sauté sur le terminal
/// d'une autre session pendant les essais ; Alt+F4 y tue ce qui tourne). Il faut le nommer
/// (« ferme le terminal »). Pur : testé sans fenêtre.
pub fn close_refused(name: Option<&str>, exe: &str, class: &str) -> Option<String> {
    (name.is_none() && crate::win::foreground::is_terminal(exe, class))
        .then(|| "Terminal au premier plan : dites « ferme le terminal » pour le fermer".to_string())
}

/// Longueur minimale d'un nom comparé au nom du programme (sous-chaîne) : « ça », « on » ne
/// désignent pas CalculatorApp.exe ou OneNote.
const CLOSE_EXE_MIN_CHARS: usize = 4;

/// Bulle quand X n'est pas au premier plan.
pub fn not_in_front(name: &str) -> String {
    format!("Fenêtre {name} pas au premier plan")
}

/// Mots qui enchaînent une suite après « ouvre X » (« ouvre la calculatrice et calcule… »).
const CHAIN_WORDS: &[&str] = &["et", "puis", "ensuite"];

/// « Ouvre X et / puis … » avec X connu (table des applications ou des sites) et une suite :
/// l'ouverture de X, que Sooavoice fait lui-même (ShellExecute) avant de passer la phrase à
/// Freefall. Sinon Freefall ouvre X par Win, le nom, Entrée, et Entrée dans la recherche Windows
/// est toujours demandée à la voix (« Eny » à chaque « ouvre X et … »). X inconnu : None, la
/// phrase part telle quelle (recherche du menu Démarrer par Freefall, confirmée à la voix).
pub fn open_prefix(text: &str) -> Option<QuickCommand> {
    let norm = normalize(text);
    let mut words: Vec<&str> = norm.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() || !OPEN_VERBS.contains(&words[0]) {
        return None;
    }
    words.remove(0);
    while words.first().is_some_and(|w| OPEN_FILLERS.contains(w)) {
        words.remove(0);
    }
    // Nom le plus long d'abord (« google drive » avant « google »), suivi d'un mot d'enchaînement
    // et d'au moins un mot de suite.
    for n in (1..=words.len().min(4)).rev() {
        if words.len() < n + 2 || !CHAIN_WORDS.contains(&words[n]) {
            continue;
        }
        let name = words[..n].join(" ");
        if let Some((_, target)) = app_table().iter().find(|(names, _)| names.contains(&name.as_str())) {
            return Some(QuickCommand::Open { name, target: (*target).to_string() });
        }
        if let Some((name, url)) = resolve_site(&words[..n], text, false) {
            return Some(QuickCommand::Url { name, url });
        }
    }
    None
}

/// « ouvre X » : X connu (application, dossier, site) ou court et sans mot de liaison.
fn match_open(norm: &str, original: &str) -> Option<QuickCommand> {
    let mut words: Vec<&str> = norm.split(' ').collect();
    if !OPEN_VERBS.contains(&words[0]) {
        return None;
    }
    words.remove(0);
    let mut said_site = false;
    while words.first().is_some_and(|w| OPEN_FILLERS.contains(w) || (*w == "de" && said_site)) {
        said_site |= words[0] == "site";
        words.remove(0);
    }
    if words.is_empty() {
        return None;
    }
    let name = words.join(" ");
    if !said_site {
        if let Some((_, target)) = app_table().iter().find(|(names, _)| names.contains(&name.as_str())) {
            return Some(QuickCommand::Open { name, target: (*target).to_string() });
        }
    }
    if let Some((name, url)) = resolve_site(&words, original, said_site) {
        return Some(QuickCommand::Url { name, url });
    }
    if said_site {
        return None;
    }
    if words.len() > 3 || name.chars().count() > 30 || words.iter().any(|w| LINK_WORDS.contains(w)) {
        return None;
    }
    // Recherche du menu Démarrer avec les mots tels qu'ils ont été dits (accents, majuscules).
    Some(QuickCommand::StartSearch { name: spoken_name(original, words.len(), &name) })
}

/// Les `n` derniers mots de la phrase d'origine, découpés comme `normalize` (suites de lettres et
/// chiffres), avec ce qui les sépare et sans ponctuation autour (« Ouvre Spotify. » → « Spotify »,
/// « Ouvre Visual-Studio. » → « Visual-Studio », « Ouvre l'Adobe » → « Adobe »). Découpage
/// différent de celui de `normalize` (caractère rare) : le nom normalisé, `norm_name`.
fn spoken_name(original: &str, n: usize, norm_name: &str) -> String {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in original.char_indices() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                runs.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        runs.push((s, original.len()));
    }
    let total = normalize(original).split(' ').filter(|w| !w.is_empty()).count();
    if n == 0 || runs.len() != total || n > runs.len() {
        return norm_name.to_string();
    }
    original[runs[runs.len() - n].0..runs[runs.len() - 1].1].to_string()
}

// ------------------------------------------------------------------ exécution (Win32)

/// Exécute l'ordre simple sur CE PC. Garde-fous : bureau sécurisé (écran verrouillé, UAC) et
/// modificateurs encore tenus.
pub fn execute(cmd: &QuickCommand) -> Result<(), String> {
    use crate::win::foreground;
    if !foreground::input_desktop_is_default() {
        return Err("écran verrouillé ou fenêtre de sécurité (UAC)".into());
    }
    if !foreground::wait_modifiers_released(std::time::Duration::from_millis(1500)) {
        return Err("Ctrl, Alt, Maj ou Windows encore enfoncé".into());
    }
    let _guard = crate::win::inject::INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    match cmd {
        QuickCommand::Keys { keys, .. } => win::chord(keys),
        QuickCommand::Scroll { notches } => win::wheel(*notches),
        QuickCommand::Open { target, .. } => win::shell_open(target).or_else(|e| {
            // Application absente de « App Paths » : le menu Démarrer la trouve souvent.
            tracing::debug!("ShellExecute {target} : {e} ; recherche du menu Démarrer");
            let name = target.trim_end_matches(".exe").trim_end_matches(':');
            win::start_search(name)
        }),
        QuickCommand::Url { url, .. } => win::shell_open(url),
        QuickCommand::StartSearch { name } => win::start_search(name),
        QuickCommand::CloseWindow { name } => win::close_foreground(name.as_deref()),
    }
}

mod win {
    use super::Key;
    use std::time::Duration;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
        KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MOUSEEVENTF_WHEEL, MOUSEINPUT, MapVirtualKeyW, SendInput,
        VIRTUAL_KEY, VK_ADD, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F4, VK_F5, VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR,
        VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SUBTRACT, VK_TAB, VK_UP,
    };

    fn vk(k: Key) -> (VIRTUAL_KEY, bool) {
        match k {
            Key::Ctrl => (VK_CONTROL, false),
            Key::Shift => (VK_SHIFT, false),
            Key::Alt => (VK_MENU, false),
            Key::Win => (VK_LWIN, true),
            Key::Tab => (VK_TAB, false),
            Key::Enter => (VK_RETURN, false),
            Key::Esc => (VK_ESCAPE, false),
            Key::PageUp => (VK_PRIOR, true),
            Key::PageDown => (VK_NEXT, true),
            Key::Left => (VK_LEFT, true),
            Key::Right => (VK_RIGHT, true),
            Key::Up => (VK_UP, true),
            Key::Down => (VK_DOWN, true),
            Key::F4 => (VK_F4, false),
            Key::F5 => (VK_F5, false),
            Key::NumPlus => (VK_ADD, false),
            Key::NumMinus => (VK_SUBTRACT, false),
            Key::Char(c) => (VIRTUAL_KEY(c.to_ascii_uppercase() as u16), false),
        }
    }

    fn key_input(k: Key, up: bool) -> INPUT {
        let (v, ext) = vk(k);
        // SAFETY : conversion de table, sans effet de bord.
        let scan = unsafe { MapVirtualKeyW(v.0 as u32, MAPVK_VK_TO_VSC) as u16 };
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if ext {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: v, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
        }
    }

    fn send(inputs: &[INPUT]) -> u32 {
        // SAFETY : tableau valide, taille de structure exacte.
        unsafe { SendInput(inputs, size_of::<INPUT>() as i32) }
    }

    /// Touches enfoncées dans l'ordre puis relâchées à l'envers, d'un seul bloc.
    pub fn chord(keys: &[Key]) -> Result<(), String> {
        let mut v: Vec<INPUT> = keys.iter().map(|k| key_input(*k, false)).collect();
        v.extend(keys.iter().rev().map(|k| key_input(*k, true)));
        let sent = send(&v) as usize;
        if sent != v.len() {
            // Relâche ce qui a pu rester enfoncé.
            let ups: Vec<INPUT> = keys.iter().rev().map(|k| key_input(*k, true)).collect();
            send(&ups);
            return Err(format!("touches refusées par Windows ({sent}/{}) : fenêtre administrateur ?", v.len()));
        }
        Ok(())
    }

    /// Échap deux fois en moins d'une seconde : arrêt propre de Freefall (son « kill switch »).
    pub fn escape_twice() {
        let _ = chord(&[Key::Esc]);
        std::thread::sleep(Duration::from_millis(120));
        let _ = chord(&[Key::Esc]);
    }

    /// Touches relâchées (KEYUP) et boutons levés pour ce qui est enfoncé selon GetAsyncKeyState.
    pub fn release_held() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTUP, VK_LBUTTON,
            VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MBUTTON, VK_RBUTTON, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
        };
        // SAFETY : lecture d'état clavier, sans effet de bord.
        let down = |v: VIRTUAL_KEY| unsafe { GetAsyncKeyState(v.0 as i32) } as u16 & 0x8000 != 0;
        let mut v: Vec<INPUT> = Vec::new();
        for (key, ext) in [
            (VK_LSHIFT, false),
            (VK_RSHIFT, false),
            (VK_LCONTROL, false),
            (VK_RCONTROL, true),
            (VK_LMENU, false),
            (VK_RMENU, true),
            (VK_LWIN, true),
            (VK_RWIN, true),
        ] {
            if down(key) {
                // SAFETY : conversion de table, sans effet de bord.
                let scan = unsafe { MapVirtualKeyW(key.0 as u32, MAPVK_VK_TO_VSC) as u16 };
                let mut flags = KEYEVENTF_KEYUP;
                if ext {
                    flags |= KEYEVENTF_EXTENDEDKEY;
                }
                v.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
                });
            }
        }
        for (button, flag) in [(VK_LBUTTON, MOUSEEVENTF_LEFTUP), (VK_RBUTTON, MOUSEEVENTF_RIGHTUP), (VK_MBUTTON, MOUSEEVENTF_MIDDLEUP)] {
            if down(button) {
                v.push(INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flag, time: 0, dwExtraInfo: 0 },
                    },
                });
            }
        }
        if !v.is_empty() {
            let sent = send(&v);
            tracing::info!(touches = v.len(), envoyees = sent, "pilote : touches ou boutons tenus relâchés");
        }
    }

    pub fn wheel(notches: i32) -> Result<(), String> {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: (notches * 120) as u32, dwFlags: MOUSEEVENTF_WHEEL, time: 0, dwExtraInfo: 0 },
            },
        };
        if send(&[input]) != 1 {
            return Err("molette refusée par Windows".into());
        }
        Ok(())
    }

    /// `ShellExecuteW(open)` : application, dossier `shell:…`, réglage `ms-settings:` ou adresse web.
    pub fn shell_open(target: &str) -> Result<(), String> {
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows::core::{HSTRING, PCWSTR, w};
        // SAFETY : chaînes valides le temps de l'appel.
        let h = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(target), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
        let code = h.0 as isize;
        if code <= 32 {
            return Err(format!("ShellExecute a échoué (code {code})"));
        }
        Ok(())
    }

    /// Processus du menu Démarrer et de sa recherche (Windows 11, Windows 10).
    const START_HOSTS: &[&str] = &["StartMenuExperienceHost.exe", "SearchHost.exe", "SearchApp.exe"];
    /// Attente de l'ouverture du menu Démarrer après Win.
    const START_OPEN_WAIT: Duration = Duration::from_secs(2);

    /// Vrai si la fenêtre au premier plan est le menu Démarrer (ou sa recherche) OUVERT. Fermé, il
    /// peut rester au premier plan mais masqué (« cloaked » par le shell) : refusé.
    fn start_menu_in_front() -> bool {
        let Some(w) = crate::win::foreground::foreground_window() else { return false };
        let host = START_HOSTS.iter().any(|e| w.process_name.eq_ignore_ascii_case(e))
            || (w.process_name.is_empty() && crate::win::foreground::class_name(w.hwnd) == "Windows.UI.Core.CoreWindow");
        host && shown(w.hwnd)
    }

    /// Vrai si le shell n'a pas masqué la fenêtre (« cloaked »).
    fn shown(hwnd: isize) -> bool {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
        let mut cloaked = 0u32;
        // SAFETY : sortie de 4 octets dans une variable locale.
        let r = unsafe {
            DwmGetWindowAttribute(
                HWND(hwnd as *mut core::ffi::c_void),
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast(),
                size_of::<u32>() as u32,
            )
        };
        r.is_ok() && cloaked == 0
    }

    /// Fenêtre au premier plan si elle est visible : programme (nom de l'exe) et titre ; le menu
    /// Démarrer sans nom de processus lisible compte pour StartMenuExperienceHost.exe.
    pub fn visible_foreground() -> Option<super::super::confirm::Foreground> {
        let w = crate::win::foreground::foreground_window()?;
        if !shown(w.hwnd) {
            return None;
        }
        let exe = if w.process_name.is_empty() {
            if crate::win::foreground::class_name(w.hwnd) != "Windows.UI.Core.CoreWindow" {
                return None;
            }
            START_HOSTS[0].to_string()
        } else {
            w.process_name
        };
        let run_box = run_box_text(w.hwnd, &exe);
        let class = crate::win::foreground::class_name(w.hwnd);
        Some(super::super::confirm::Foreground { exe, title: window_text(w.hwnd), class, run_box })
    }

    /// Boîte « Exécuter » (Win+R) : dialogue (#32770) d'explorer.exe avec une liste déroulante
    /// modifiable. Renvoie le texte de sa zone de saisie (vide s'il est illisible), sinon `None`.
    fn run_box_text(hwnd: isize, exe: &str) -> Option<String> {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_GETTEXT};
        use windows::core::w;
        if !exe.eq_ignore_ascii_case("explorer.exe") || crate::win::foreground::class_name(hwnd) != "#32770" {
            return None;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY : fenêtres d'un autre processus seulement interrogées ; tampon local de taille
        // connue, délai borné (fenêtre bloquée).
        unsafe {
            let combo = FindWindowExW(Some(h), None, w!("ComboBox"), None).ok()?;
            let Ok(edit) = FindWindowExW(Some(combo), None, w!("Edit"), None) else {
                return Some(String::new());
            };
            let mut buf = [0u16; 1024];
            let mut got = 0usize;
            let r = SendMessageTimeoutW(
                edit,
                WM_GETTEXT,
                WPARAM(buf.len()),
                LPARAM(buf.as_mut_ptr() as isize),
                SMTO_ABORTIFHUNG,
                200,
                Some(&mut got),
            );
            if r.0 == 0 {
                return Some(String::new());
            }
            Some(String::from_utf16_lossy(&buf[..got.min(buf.len())]))
        }
    }

    fn window_text(hwnd: isize) -> String {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW};
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY : tampon local de la taille demandée.
        unsafe {
            let n = GetWindowTextLengthW(h);
            if n <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; n as usize + 1];
            let got = GetWindowTextW(h, &mut buf);
            String::from_utf16_lossy(&buf[..got.max(0) as usize])
        }
    }

    /// Alt+F4 sur la fenêtre visible au premier plan (`name` : seulement si c'est celle de X).
    /// Refusé sur le bureau et la barre des tâches : Alt+F4 y ouvre « Arrêter Windows ».
    pub fn close_foreground(name: Option<&str>) -> Result<(), String> {
        let w = crate::win::foreground::foreground_window().ok_or("aucune fenêtre au premier plan")?;
        let class = crate::win::foreground::class_name(w.hwnd);
        if crate::win::foreground::is_shell_class(&class) {
            return Err("le bureau ou la barre des tâches est au premier plan : rien à fermer".into());
        }
        if !shown(w.hwnd) {
            return Err("aucune fenêtre visible au premier plan".into());
        }
        if let Some(why) = super::close_refused(name, &w.process_name, &class) {
            return Err(why);
        }
        if let Some(n) = name
            && !super::close_matches(n, &w.process_name, &window_text(w.hwnd))
        {
            return Err(super::not_in_front(n));
        }
        chord(&[Key::Alt, Key::F4])
    }

    /// Menu Démarrer : Win, attente de son ouverture (premier plan vérifié), le nom (frappe
    /// Unicode), un temps pour la recherche, nouvelle vérification, Entrée. Jamais de frappe ni
    /// d'Entrée dans une autre fenêtre (un ordre tapé comme du texte, un formulaire envoyé).
    pub fn start_search(name: &str) -> Result<(), String> {
        if !start_menu_in_front() {
            chord(&[Key::Win])?;
            let deadline = std::time::Instant::now() + START_OPEN_WAIT;
            loop {
                std::thread::sleep(Duration::from_millis(50));
                if start_menu_in_front() {
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    return Err("menu Démarrer non ouvert".into());
                }
            }
            // Le champ de recherche prend le focus un instant après l'apparition du menu.
            std::thread::sleep(Duration::from_millis(250));
        }
        if !start_menu_in_front() {
            return Err("menu Démarrer fermé avant la frappe".into());
        }
        let mut v = Vec::new();
        for u in name.encode_utf16() {
            for up in [false, true] {
                v.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(0),
                            wScan: u,
                            dwFlags: if up { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP } else { KEYEVENTF_UNICODE },
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                });
            }
        }
        if send(&v) as usize != v.len() {
            return Err("frappe refusée dans le menu Démarrer".into());
        }
        std::thread::sleep(Duration::from_millis(700));
        if !start_menu_in_front() {
            return Err("menu Démarrer fermé avant Entrée (rien n'a été lancé)".into());
        }
        chord(&[Key::Enter])
    }
}

/// Échap deux fois (arrêt d'une tâche Freefall).
pub fn escape_twice() {
    let _guard = crate::win::inject::INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    win::escape_twice();
}

/// Fenêtre visible au premier plan, programme et titre (confirmations, « ferme X »).
pub fn visible_foreground() -> Option<super::confirm::Foreground> {
    win::visible_foreground()
}

/// Relâche Ctrl, Alt, Maj, Windows et les boutons de la souris encore enfoncés (état logique),
/// après une fin forcée de Freefall : son `release_all` n'a pas tourné, un `keydown shift` ou un
/// `mousedown` resterait tenu. Faux si le bureau de saisie n'est pas celui de l'utilisateur
/// (session verrouillée) : à réessayer au retour.
pub fn release_held() -> bool {
    if !crate::win::foreground::input_desktop_is_default() {
        return false;
    }
    let _guard = crate::win::inject::INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    win::release_held();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(t: &str) -> Option<&'static str> {
        match match_quick(t)? {
            QuickCommand::Keys { label, .. } => Some(label),
            _ => None,
        }
    }

    #[test]
    fn ordres_simples_reconnus() {
        assert_eq!(match_quick("Défile."), Some(QuickCommand::Scroll { notches: -5 }));
        assert_eq!(match_quick("Défile vers le bas !"), Some(QuickCommand::Scroll { notches: -5 }));
        assert_eq!(match_quick("descends"), Some(QuickCommand::Scroll { notches: -5 }));
        assert_eq!(match_quick("Remonte."), Some(QuickCommand::Scroll { notches: 5 }));
        assert_eq!(keys("Page suivante."), Some("Page suivante"));
        assert_eq!(keys("Onglet suivant"), Some("Ctrl+Tab"));
        assert_eq!(keys("Onglet précédent."), Some("Ctrl+Maj+Tab"));
        assert_eq!(keys("Nouvel onglet"), Some("Ctrl+T"));
        assert_eq!(keys("Ferme l'onglet."), Some("Ctrl+W"));
        assert_eq!(keys("Retour."), Some("Alt+Gauche"));
        assert_eq!(keys("Actualise"), Some("F5"));
        assert_eq!(keys("Copie."), Some("Ctrl+C"));
        assert_eq!(keys("Colle !"), Some("Ctrl+V"));
        assert_eq!(keys("Annule"), Some("Ctrl+Z"));
        assert_eq!(keys("Rétablis."), Some("Ctrl+Y"));
        assert_eq!(keys("Tout sélectionner"), Some("Ctrl+A"));
        assert_eq!(keys("Zoom avant."), Some("Ctrl+Plus"));
        assert_eq!(keys("Zoom arrière"), Some("Ctrl+Moins"));
        assert_eq!(keys("Fenêtre suivante"), Some("Alt+Tab"));
        assert_eq!(keys("Affiche le bureau."), Some("Win+D"));
        assert_eq!(keys("Agrandis la fenêtre"), Some("Win+Haut"));
        assert_eq!(keys("Réduis la fenêtre."), Some("Win+Bas"));
        assert_eq!(keys("Entrée."), Some("Entrée"));
        assert_eq!(keys("Valide"), Some("Entrée"));
        match match_quick("Ferme l'onglet.").unwrap() {
            QuickCommand::Keys { keys, .. } => assert_eq!(keys, vec![Key::Ctrl, Key::Char('W')]),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn ouvre_x() {
        let open = |t: &str| match match_quick(t) {
            Some(QuickCommand::Open { target, .. }) => target,
            other => panic!("{t} : {other:?}"),
        };
        assert_eq!(open("Ouvre le bloc-notes."), "notepad.exe");
        assert_eq!(open("Ouvre la calculatrice"), "calc.exe");
        assert_eq!(open("Ouvre le dossier Téléchargements."), "shell:Downloads");
        assert_eq!(open("Ouvre mes documents"), "shell:Personal");
        assert_eq!(open("Ouvre les paramètres."), "ms-settings:");
        assert_eq!(open("Lance Chrome"), "chrome.exe");
        assert_eq!(open("Ouvre Excel."), "excel.exe");
        assert_eq!(open("Lance VS Code"), "code");
        assert_eq!(open("Ouvre l'explorateur de fichiers"), "explorer.exe");
        assert_eq!(
            match_quick("Ouvre Gmail."),
            Some(QuickCommand::Url { name: "gmail".into(), url: "https://mail.google.com/".into() })
        );
        assert_eq!(
            match_quick("Ouvre YouTube !"),
            Some(QuickCommand::Url { name: "youtube".into(), url: "https://www.youtube.com/".into() })
        );
        // Inconnu, court : recherche du menu Démarrer avec les mots dits.
        assert_eq!(match_quick("Ouvre Spotify."), Some(QuickCommand::StartSearch { name: "Spotify".into() }));
        assert_eq!(
            match_quick("Lance l'application Adobe Acrobat."),
            Some(QuickCommand::StartSearch { name: "Adobe Acrobat".into() })
        );
        // Trait d'union et apostrophe : le verbe et l'article ne partent pas dans la recherche.
        assert_eq!(match_quick("Ouvre Visual-Studio."), Some(QuickCommand::StartSearch { name: "Visual-Studio".into() }));
        assert_eq!(match_quick("Lance l'Audacity !"), Some(QuickCommand::StartSearch { name: "Audacity".into() }));
        assert_eq!(
            match_quick("Ouvre l'appli Notion-Calendar"),
            Some(QuickCommand::StartSearch { name: "Notion-Calendar".into() })
        );
    }

    #[test]
    fn ouvre_un_site() {
        let url = |t: &str| match match_quick(t) {
            Some(QuickCommand::Url { url, .. }) => url,
            other => panic!("{t} : {other:?}"),
        };
        // Cas réels (18/12) : partis dans la recherche du menu Démarrer.
        assert_eq!(url("Lance le site Malte"), "https://www.malt.fr/");
        assert_eq!(url("Lance le site de malte.fr."), "https://www.malt.fr/");
        assert_eq!(url("Ouvre Amazon."), "https://www.amazon.fr/");
        assert_eq!(url("Lance le site Malt.fr"), "https://www.malt.fr/");
        // Adresse écrite ou dite.
        assert_eq!(url("Ouvre lemonde.fr"), "https://lemonde.fr/");
        assert_eq!(url("Ouvre le site exemple point com"), "https://exemple.com/");
        assert_eq!(url("Ouvre www.exemple.org"), "https://www.exemple.org/");
        // « site X » inconnu : recherche Google.
        assert_eq!(url("Ouvre le site de la SNCF"), "https://www.google.com/search?q=sncf");
        assert_eq!(url("Lance le site Welcome to the Jungle"), "https://www.google.com/search?q=welcome+to+the+jungle");
        // « site » dit : pas d'application (« le site Word » n'ouvre pas Word).
        assert_eq!(url("Ouvre le site Paint"), "https://www.google.com/search?q=paint");
        // Sans « site » ni adresse : toujours la recherche du menu Démarrer.
        assert_eq!(match_quick("Ouvre Spotify"), Some(QuickCommand::StartSearch { name: "Spotify".into() }));
        // « ouvre X et … » avec un site : ouverture par Sooavoice, suite à Freefall.
        assert_eq!(
            open_prefix("Ouvre Amazon et cherche une souris"),
            Some(QuickCommand::Url { name: "amazon".into(), url: "https://www.amazon.fr/".into() })
        );
    }

    #[test]
    fn ferme_la_fenetre_ou_x() {
        let close = |t: &str| match match_quick(t) {
            Some(QuickCommand::CloseWindow { name }) => name,
            other => panic!("{t} : {other:?}"),
        };
        for t in ["Ferme la fenêtre.", "Ferme cette fenêtre", "fermer la fenêtre active", "Ferme la fenêtre !"] {
            assert_eq!(close(t), None, "{t}");
        }
        assert_eq!(close("Ferme Chrome."), Some("Chrome".into()));
        assert_eq!(close("Ferme le Bloc-notes"), Some("Bloc-notes".into()));
        assert_eq!(close("Ferme la fenêtre de Chrome"), Some("Chrome".into()));
        assert_eq!(close("Ferme la fenêtre du bloc-notes."), Some("bloc-notes".into()));
        assert_eq!(close("Fermez l'explorateur"), Some("explorateur".into()));
        assert_eq!(close("Ferme Visual Studio Code"), Some("Visual Studio Code".into()));
        // « Ferme l'onglet » reste Ctrl+W.
        assert_eq!(keys("Ferme l'onglet."), Some("Ctrl+W"));
        // Moins de 3 mots : ordre simple quand même (la règle des 3 mots ne s'applique qu'aux tâches).
        let words = crate::voicecmd::PilotWords::from_settings(&crate::types::PilotSettings::default());
        assert!(matches!(super::super::classify("Ferme Chrome.", &words, true), super::super::Decision::Quick(QuickCommand::CloseWindow { .. })));
        assert!(matches!(super::super::classify("Ferme la fenêtre", &words, true), super::super::Decision::Quick(QuickCommand::CloseWindow { name: None })));
    }

    #[test]
    fn ferme_x_seulement_au_premier_plan() {
        assert!(close_matches("Chrome", "chrome.exe", "Nouvel onglet - Google Chrome"));
        assert!(close_matches("chrome", "CHROME.EXE", ""));
        assert!(close_matches("Word", "WINWORD.EXE", "Document1 - Word"));
        assert!(close_matches("Bloc-notes", "Notepad.exe", "Sans titre - Bloc-notes"));
        assert!(close_matches("bloc notes", "Notepad.exe", ""));
        assert!(close_matches("explorateur", "explorer.exe", "Téléchargements"));
        assert!(close_matches("Téléchargements", "explorer.exe", "Téléchargements"));
        assert!(close_matches("teams", "ms-teams.exe", ""));
        assert!(close_matches("WhatsApp", "WhatsApp.Root.exe", "WhatsApp"));
        // Pas au premier plan.
        assert!(!close_matches("Chrome", "Notepad.exe", "Sans titre - Bloc-notes"));
        assert!(!close_matches("Excel", "chrome.exe", "Excellence - Google Chrome"));
        assert!(!close_matches("bloc notes", "chrome.exe", "Blocage - Google Chrome"));
        assert!(!close_matches("x", "x.exe", "x"));
        // Nom court : seulement le nom exact du programme, jamais une sous-chaîne.
        assert!(!close_matches("ça", "CalculatorApp.exe", "Calculatrice"));
        assert!(!close_matches("on", "ONENOTE.EXE", "Notes - OneNote"));
        assert!(!close_matches("app", "CalculatorApp.exe", ""));
        assert!(close_matches("VLC", "vlc.exe", "Lecteur multimédia VLC"));
        assert!(close_matches("vlc", "vlc.exe", ""));
        assert!(!close_matches("Chrome", "", ""));
        assert_eq!(not_in_front("Chrome"), "Fenêtre Chrome pas au premier plan");
        // « ferme la fenêtre » sans nom : jamais sur un terminal.
        assert!(close_refused(None, "WindowsTerminal.exe", "CASCADIA_HOSTING_WINDOW_CLASS").is_some());
        assert!(close_refused(None, "", "ConsoleWindowClass").is_some());
        assert!(close_refused(Some("terminal"), "WindowsTerminal.exe", "").is_none());
        assert!(close_refused(None, "Notepad.exe", "Notepad").is_none());
        assert!(close_matches("terminal", "WindowsTerminal.exe", ""));
    }

    #[test]
    fn phrases_longues_vers_freefall() {
        for t in [
            "Ouvre Gmail et écris un brouillon à Paul.",
            "Ouvre le document de Paul",
            "Ouvre le dernier fichier téléchargé dans Excel",
            "Ouvre un nouvel onglet et cherche la météo",
            "Défile jusqu'aux commentaires.",
            "Défile vers le bas de la page des résultats",
            "Copie le texte du deuxième paragraphe",
            "Colle ça dans le mail",
            "Retour à la page d'accueil",
            "Je voudrais que tu actualises la page",
            "Ferme l'onglet YouTube",
            "Ferme tous les onglets",
            "Ferme les fenêtres",
            "Ferme Chrome et ouvre Edge",
            "Ferme la fenêtre de gauche puis la suivante",
            "Ouvre",
            "Ouvre le",
            "Clique sur envoyer",
            "Monte le son",
            "Valide le formulaire",
            "Entrée dans le menu",
            "",
            "…",
        ] {
            assert_eq!(match_quick(t), None, "« {t} » ne doit pas être un ordre simple");
        }
    }

    /// « Ouvre X et … » : X connu ouvert par Sooavoice avant Freefall ; X inconnu, sans suite,
    /// ou sans mot d'enchaînement : rien (la phrase part telle quelle).
    #[test]
    fn ouvre_x_puis_suite() {
        let target = |t: &str| match open_prefix(t) {
            Some(QuickCommand::Open { target, .. }) => Some(target),
            Some(QuickCommand::Url { url, .. }) => Some(url),
            _ => None,
        };
        assert_eq!(target("Ouvre la calculatrice et calcule 12 fois 7."), Some("calc.exe".into()));
        assert_eq!(target("Ouvre la calculatrice puis calcule 1 plus 1 puis 2 plus 2."), Some("calc.exe".into()));
        assert_eq!(target("Ouvre le bloc-notes, puis écris bonjour Florent."), Some("notepad.exe".into()));
        assert_eq!(target("Lance Google Drive et ouvre le dossier Factures"), Some("https://drive.google.com/".into()));
        assert_eq!(target("Ouvre Google et cherche la météo"), Some("https://www.google.com/".into()));
        assert_eq!(target("Ouvre le dossier Téléchargements et trie par date"), Some("shell:Downloads".into()));
        assert_eq!(
            open_prefix("Ouvre la calculatrice et calcule 12 fois 7."),
            Some(QuickCommand::Open { name: "calculatrice".into(), target: "calc.exe".into() })
        );
        for t in [
            "Ouvre la calculatrice.",
            "Ouvre la calculatrice et",
            "Ouvre Spotify et mets de la musique",
            "Ouvre la calculatrice scientifique et calcule 2 fois 3",
            "Dans le navigateur, ouvre Gmail et écris à Paul",
            "Calcule 12 fois 7 et ouvre la calculatrice",
            "Ouvre le fichier rapport et imprime-le",
            "",
        ] {
            assert_eq!(open_prefix(t), None, "« {t} »");
        }
    }
}

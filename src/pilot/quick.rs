//! Ordres simples du mode pilote, exécutés par Sooavoice sans modèle (docs de conception §4.4).
//!
//! Correspondance sur la PHRASE ENTIÈRE normalisée (minuscules, sans accents ni ponctuation) :
//! « défile » est un ordre, « défile jusqu'aux commentaires » part à Freefall. On préfère envoyer
//! un ordre simple à Freefall (plus lent, mais juste) que déclencher un raccourci par surprise.
//!
//! « ouvre X » / « lance X » (docs/superpowers/specs/2026-12-18-pilote-connaissance-delegation-design.md) :
//! 1. alias appris (« Retiens : mon CRM, c'est app.exemple.fr ») ;
//! 2. table intégrée d'applications, de dossiers et de sites connus ;
//! 3. base de connaissance du PC (`kb`), correspondance floue stricte (dans le doute : rien) :
//!    avant l'adresse, « Ouvre Paint.net » lance l'application Paint.NET installée ;
//! 4. adresse dite ou écrite (« malt.fr », « malt point fr ») : avec le profil Chrome de la base si
//!    le site y est ;
//! 5. inconnu, court et sans mot de liaison : recherche Google, dans le profil Chrome par défaut
//!    (« Default ») si la base connaît Chrome, sinon dans le navigateur par défaut (ou, si
//!    `[pilot] repli_menu_demarrer`, recherche du menu Démarrer : Win, X, Entrée).
//!
//! Un site de la base s'ouvre dans le profil Chrome où il est le plus visité ; « ouvre X avec le
//! profil Y » le choisit à la voix. Une phrase plus riche (« ouvre Gmail et écris un brouillon »)
//! part à Freefall, X ouvert d'abord par Sooavoice (`open_prefix_with`).
//!
//! « ferme la fenêtre » / « ferme cette fenêtre » : Alt+F4 sur la fenêtre au premier plan (les
//! applications proposent d'enregistrer). « ferme X » : Alt+F4 seulement si le programme ou le
//! titre de la fenêtre au premier plan contient X (sinon bulle « Fenêtre X pas au premier plan ») ;
//! jamais de processus tué, jamais d'Alt+F4 sur le bureau (il ouvrirait « Arrêter Windows »).

use super::kb::{self, AliasTarget, Index, Kind};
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
    /// Ouvrir Chrome dans un profil (`--profile-directory`), sur une adresse ou sa page de
    /// démarrage. `label` : nom du profil pour la bulle ; `exe` : chrome.exe trouvé par le scan.
    Chrome { name: String, profile: String, label: String, url: Option<String>, exe: Option<String> },
    /// Inconnu : recherche Google (rien n'est appris), dans le profil Chrome `profile` (le profil
    /// par défaut, « Default », si la base connaît Chrome) ou sinon le navigateur par défaut.
    Search { name: String, url: String, profile: Option<String>, exe: Option<String> },
    /// Inconnu (`[pilot] repli_menu_demarrer`) : recherche du menu Démarrer.
    StartSearch { name: String },
    /// Ordre compris mais impossible (profil Chrome inconnu…) : bulle, rien n'est fait.
    Refused { message: String },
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
            QuickCommand::Chrome { name, label, url: Some(u), .. } => format!("ouvre {name} dans Chrome, profil {label} ({u})"),
            QuickCommand::Chrome { label, url: None, .. } => format!("ouvre Chrome, profil {label}"),
            QuickCommand::Search { name, profile: Some(p), .. } => format!("recherche Google « {name} » (Chrome, profil {p})"),
            QuickCommand::Search { name, .. } => format!("recherche Google « {name} »"),
            QuickCommand::StartSearch { name } => format!("recherche « {name} » dans le menu Démarrer"),
            QuickCommand::Refused { message } => message.clone(),
            QuickCommand::CloseWindow { name: None } => "Alt+F4 (ferme la fenêtre au premier plan)".to_string(),
            QuickCommand::CloseWindow { name: Some(n) } => format!("Alt+F4 (ferme {n})"),
        }
    }
}

impl QuickCommand {
    /// Cible dont le score de succès augmente après une ouverture réussie (`kb::Index::usage`) :
    /// cible `ShellExecute`, ou domaine (sans « www. ») d'un site. Jamais une recherche, même ouverte
    /// dans un profil (« ouvre Inconnu avec le profil Travail » : google.com ne gagne rien).
    pub fn learn_key(&self) -> Option<String> {
        let site = |u: &str| (!is_google_search(u)).then(|| kb::privacy::host_of(u).map(|h| kb::privacy::site_key(&h).to_string())).flatten();
        match self {
            QuickCommand::Open { target, .. } => Some(target.clone()),
            QuickCommand::Url { url, .. } | QuickCommand::Chrome { url: Some(url), .. } => site(url),
            _ => None,
        }
    }
}

/// Contexte de résolution de « ouvre X » : index en mémoire de la base de connaissance (aucune
/// requête SQLite, quelques millisecondes) et réglages `[pilot]`.
#[derive(Debug, Clone, Copy)]
pub struct Resolver<'a> {
    pub kb: Option<&'a Index>,
    /// `[pilot] seuil_correspondance`.
    pub threshold: f64,
    /// `[pilot] repli_menu_demarrer` : inconnu → menu Démarrer au lieu de Google.
    pub start_menu_fallback: bool,
}

impl Default for Resolver<'_> {
    fn default() -> Self {
        Self { kb: None, threshold: kb::DEFAULT_THRESHOLD, start_menu_fallback: false }
    }
}

impl<'a> Resolver<'a> {
    pub fn new(kb: Option<&'a Index>, s: &crate::types::PilotSettings) -> Self {
        Self { kb, threshold: s.seuil_correspondance, start_menu_fallback: s.repli_menu_demarrer }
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

/// Verbes admis seulement devant un nom connu.
const SHOW_VERBS: &[&str] = &["affiche", "affichez", "montre", "montrez"];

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

/// Programme (sans « .exe ») de la table intégrée pour un nom dit normalisé (« bloc notes » →
/// « notepad », « vs code » → « code ») ; `None` pour un dossier, un réglage ou un protocole.
pub fn table_exe(norm: &str) -> Option<&'static str> {
    app_table()
        .iter()
        .find(|(names, _)| names.contains(&norm))
        .map(|(_, t)| t.strip_suffix(".exe").unwrap_or(t))
        .filter(|t| !t.contains(':'))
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

/// Adresse de recherche Google des mots dits.
pub fn google_url(name: &str) -> String {
    // Encodage octet par octet de l'UTF-8 (jamais de découpe de chaîne).
    let q: String = name
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else if b == b' ' { "+".into() } else { format!("%{b:02X}") })
        .collect();
    format!("https://www.google.com/search?q={q}")
}

/// Vrai pour une adresse de recherche Google (`google_url`).
fn is_google_search(url: &str) -> bool {
    url.trim().to_ascii_lowercase().starts_with("https://www.google.com/search?")
}

/// Profil Chrome de la recherche Google d'un nom inconnu : le profil par défaut.
const DEFAULT_PROFILE: &str = "Default";

/// Recherche Google de `query` : dans le profil Chrome par défaut si la base connaît chrome.exe et
/// ce profil, sinon dans le navigateur par défaut.
fn search_command(name: String, query: &str, r: &Resolver) -> QuickCommand {
    let chrome = r.kb.filter(|i| i.chrome_exe.is_some() && i.profiles.iter().any(|p| p.dir == DEFAULT_PROFILE));
    QuickCommand::Search {
        name,
        url: google_url(query),
        profile: chrome.map(|_| DEFAULT_PROFILE.to_string()),
        exe: chrome.and_then(|i| i.chrome_exe.clone()),
    }
}

/// Site de la table intégrée pour ce nom (normalisé).
fn known_site(name: &str) -> Option<String> {
    site_table().iter().find(|(names, _)| names.contains(&name)).map(|(_, u)| (*u).to_string())
}

/// Application ou dossier de la table intégrée pour ce nom (normalisé).
fn known_app(name: &str) -> Option<&'static str> {
    app_table().iter().find(|(names, _)| names.contains(&name)).map(|(_, t)| *t)
}

/// Adresse dite ou écrite (« malt.fr » vu dans `original`, « malt point fr ») : mots finissant par
/// une extension, avec « point » dit, un point écrit, ou « site » dit. Renvoie (hôte, adresse) ;
/// « malte.fr » transcrit pour « malt.fr » passe par la table des sites.
fn address(words: &[&str], original: &str, said_site: bool) -> Option<(String, String)> {
    let last = *words.last()?;
    let labels: Vec<&str> = words.iter().copied().filter(|w| *w != "point").collect();
    let spoken_point = words.contains(&"point");
    let written = original.to_lowercase().contains(&format!(".{last}"));
    if words.len() >= 2 && labels.len() >= 2 && labels.len() <= 4 && TLDS.contains(&last) && (spoken_point || written || said_site) {
        let host = labels.join(".");
        let base = labels.iter().find(|l| **l != "www").copied().unwrap_or(labels[0]);
        if let Some(url) = known_site(base) {
            return Some((host, url));
        }
        return Some((host.clone(), format!("https://{host}/")));
    }
    None
}

/// Ouverture d'un site : dans le profil Chrome où il est le plus visité (base), sinon dans le
/// navigateur par défaut.
fn site_command(name: String, url: String, r: &Resolver) -> QuickCommand {
    if let Some(idx) = r.kb
        && let Some(host) = kb::privacy::host_of(&url)
        && let Some(dir) = idx.site_profile(&host)
        && kb::chrome::valid_profile_dir(dir)
    {
        let label = idx.profiles.iter().find(|p| p.dir == dir).map(|p| p.label().to_string()).unwrap_or_else(|| dir.to_string());
        return QuickCommand::Chrome { name, profile: dir.to_string(), label, url: Some(url), exe: idx.chrome_exe.clone() };
    }
    QuickCommand::Url { name, url }
}

/// Ce que désigne X (`words` normalisés, `original` : la phrase dite), sans repli : alias appris,
/// table intégrée, base de connaissance, adresse. `said_site` : « le site X » (sites seulement).
fn resolve_named(words: &[&str], original: &str, said_site: bool, r: &Resolver) -> Option<QuickCommand> {
    if words.is_empty() {
        return None;
    }
    let name = words.join(" ");
    // 1. Alias appris.
    if let Some(a) = r.kb.and_then(|i| i.alias(&name)) {
        match &a.target {
            AliasTarget::Site(url) => return Some(site_command(a.name.clone(), url.clone(), r)),
            AliasTarget::Shell(t) if !said_site => return Some(QuickCommand::Open { name: a.name.clone(), target: t.clone() }),
            AliasTarget::Profile(dir) if !said_site => {
                let idx = r.kb?;
                let label = idx.profiles.iter().find(|p| &p.dir == dir).map(|p| p.label().to_string()).unwrap_or_else(|| dir.clone());
                return Some(QuickCommand::Chrome { name: a.name.clone(), profile: dir.clone(), label, url: None, exe: idx.chrome_exe.clone() });
            }
            _ => {}
        }
    }
    // 2. Table intégrée.
    if !said_site && let Some(target) = known_app(&name) {
        return Some(QuickCommand::Open { name, target: target.to_string() });
    }
    if let Some(url) = known_site(&name) {
        return Some(site_command(name, url, r));
    }
    // 3. Base de connaissance, correspondance floue stricte (avant l'adresse : « Paint.net » est
    //    l'application installée Paint.NET, pas le site).
    if let Some(idx) = r.kb {
        let kinds: &[Kind] = if said_site { &[Kind::Site] } else { &[] };
        if let Some(e) = idx.resolve(&name, kinds, r.threshold) {
            return Some(match e.kind {
                Kind::Site => site_command(e.name.clone(), format!("https://{}/", e.target), r),
                _ => QuickCommand::Open { name: e.name.clone(), target: e.target.clone() },
            });
        }
    }
    // 4. Adresse explicite (le site de la base a la priorité pour son profil).
    let (host, url) = address(words, original, said_site)?;
    Some(site_command(host, url, r))
}

/// L'ordre simple, si la phrase ENTIÈRE en est un ; None : la phrase part à Freefall. Sans base
/// de connaissance (contexte par défaut).
#[cfg(test)]
pub fn match_quick(text: &str) -> Option<QuickCommand> {
    match_quick_with(text, &Resolver::default())
}

/// `match_quick` avec la base de connaissance et les réglages.
pub fn match_quick_with(text: &str, r: &Resolver) -> Option<QuickCommand> {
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
    match_open(n, text, r).or_else(|| match_close(n, text))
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

/// Ouverture faite par Sooavoice avant de passer la phrase à Freefall.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefix {
    pub cmd: QuickCommand,
    /// La suite demande de se connecter au site : consigne de connexion ajoutée pour Freefall.
    pub login: bool,
}

/// Verbes de connexion (« connecte-toi sur Supabase », « identifie-toi »).
const LOGIN_VERBS: &[&str] = &["connecte", "connectes", "connectez", "connecter", "reconnecte", "identifie", "identifiez", "identifier", "logue", "loggue"];
/// Pronoms autour du verbe de connexion (« connecte-toi », « me connecter »).
const LOGIN_PRONOUNS: &[&str] = &["toi", "moi", "vous", "me", "te", "se", "nous"];
/// Prépositions avant le site de connexion.
const LOGIN_PREPS: &[&str] = &["sur", "a", "au", "dans", "chez", "avec"];

/// Suite « connecte-toi [sur Z] » : Some(mots de Z, éventuellement vides) ; None si la suite est
/// autre chose qu'une connexion.
fn login_rest<'w>(rest: &'w [&'w str]) -> Option<&'w [&'w str]> {
    let mut i = 0;
    while rest.get(i).is_some_and(|w| LOGIN_PRONOUNS.contains(w)) {
        i += 1;
    }
    if !rest.get(i).is_some_and(|w| LOGIN_VERBS.contains(w)) {
        return None;
    }
    i += 1;
    while rest.get(i).is_some_and(|w| LOGIN_PRONOUNS.contains(w)) {
        i += 1;
    }
    while rest.get(i).is_some_and(|w| LOGIN_PREPS.contains(w) || OPEN_FILLERS.contains(w)) {
        i += 1;
    }
    let site = &rest[i.min(rest.len())..];
    // « connecte-toi sur Supabase et vérifie… » : la connexion n'est pas toute la suite, mais le
    // site est ce qui précède le prochain enchaînement.
    let end = site.iter().position(|w| CHAIN_WORDS.contains(w)).unwrap_or(site.len());
    Some(&site[..end.min(4)])
}

/// La phrase demande de se connecter à un site (« ouvre X et connecte-toi », « connecte-toi sur
/// X », « va sur X puis identifie-toi ») : consigne de connexion pour Freefall, que X soit ouvert
/// par Sooavoice ou non.
pub fn wants_login(text: &str) -> bool {
    let norm = normalize(text);
    let words: Vec<&str> = norm.split(' ').filter(|w| !w.is_empty()).collect();
    login_rest(&words).is_some() || words.iter().enumerate().any(|(i, w)| CHAIN_WORDS.contains(w) && login_rest(&words[i + 1..]).is_some())
}

/// Noms du navigateur lui-même (« ouvre Chrome avec le profil X »).
const BROWSER_NAMES: &[&str] = &["chrome", "google chrome", "navigateur", "le navigateur", "chrome google"];
/// Mots qui annoncent un profil (« avec le profil X », « dans mon profil X »).
const PROFILE_PREPS: &[&str] = &["avec", "dans", "sur", "sous"];
const PROFILE_WORDS: &[&str] = &["profil", "profile", "profils"];

/// « X avec le profil Y » dans `words` : (X, Y, position après Y).
fn split_profile<'w>(words: &'w [&'w str]) -> Option<(&'w [&'w str], &'w [&'w str], usize)> {
    for i in 0..words.len() {
        if !PROFILE_PREPS.contains(&words[i]) {
            continue;
        }
        let mut j = i + 1;
        while words.get(j).is_some_and(|w| matches!(*w, "le" | "la" | "l" | "mon" | "ma")) {
            j += 1;
        }
        if !words.get(j).is_some_and(|w| PROFILE_WORDS.contains(w)) {
            continue;
        }
        j += 1;
        // « avec le profil de Florent » (« sur le profil de Paul » : une page LinkedIn).
        if words[i] == "avec" && words.len() > j + 1 && matches!(words[j], "de" | "d") {
            j += 1;
        }
        let end = words[j..].iter().position(|w| CHAIN_WORDS.contains(w)).map_or(words.len(), |p| j + p);
        let name = &words[j..end];
        if name.is_empty() || name.len() > 4 || name.iter().any(|w| LINK_WORDS.contains(w)) {
            return None;
        }
        return Some((&words[..i], name, end));
    }
    None
}

/// Chrome dans le profil nommé `profile_words`, sur le site `site_words` (vide ou « Chrome » :
/// page de démarrage ; site inconnu : recherche Google dans ce profil). Profil inconnu : refus.
fn profile_command(site_words: &[&str], profile_words: &[&str], original: &str, r: &Resolver) -> QuickCommand {
    let spoken = profile_words.join(" ");
    let Some(p) = r.kb.and_then(|i| i.resolve_profile(&spoken)) else {
        return QuickCommand::Refused { message: format!("Profil Chrome « {spoken} » inconnu") };
    };
    let site = site_words.join(" ");
    let (name, url) = if site_words.is_empty() || BROWSER_NAMES.contains(&site.as_str()) {
        ("Chrome".to_string(), None)
    } else {
        match resolve_named(site_words, original, true, r) {
            Some(QuickCommand::Url { name, url }) | Some(QuickCommand::Chrome { name, url: Some(url), .. }) => (name, Some(url)),
            // Recherche dans ce profil : `learn_key` ne l'apprend jamais.
            _ => (site.clone(), Some(google_url(&site))),
        }
    };
    QuickCommand::Chrome { name, profile: p.dir.clone(), label: p.label().to_string(), url, exe: r.kb.and_then(|i| i.chrome_exe.clone()) }
}

/// « Ouvre X et / puis … » avec X connu (alias, table, adresse, base) et une suite :
/// l'ouverture de X, que Sooavoice fait lui-même avant de passer la phrase à Freefall. Sinon
/// Freefall ouvrirait X par Win, le nom, Entrée, et Entrée dans la recherche Windows est toujours
/// demandée à la voix. X inconnu : None, la phrase part telle quelle. Sans base de connaissance.
#[cfg(test)]
pub fn open_prefix(text: &str) -> Option<QuickCommand> {
    open_prefix_with(text, &Resolver::default()).map(|p| p.cmd)
}

/// `open_prefix` avec la base : aussi « ouvre Chrome avec le profil X et connecte-toi sur Y »
/// (Y ouvert dans ce profil) et « ouvre Y et connecte-toi » (`login`).
pub fn open_prefix_with(text: &str, r: &Resolver) -> Option<Prefix> {
    let norm = normalize(text);
    let mut words: Vec<&str> = norm.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() || !OPEN_VERBS.contains(&words[0]) {
        return None;
    }
    words.remove(0);
    while words.first().is_some_and(|w| OPEN_FILLERS.contains(w)) {
        words.remove(0);
    }
    // « Ouvre Chrome avec le profil X et connecte-toi sur Y » / « Ouvre Y avec le profil X et … ».
    if let Some((site, profile, end)) = split_profile(&words) {
        if end + 1 >= words.len() || !CHAIN_WORDS.contains(&words[end]) {
            return None;
        }
        let rest = &words[end + 1..];
        let login = login_rest(rest);
        let site_name = site.join(" ");
        let target: &[&str] = match login {
            Some(z) if (site.is_empty() || BROWSER_NAMES.contains(&site_name.as_str())) && !z.is_empty() => z,
            _ => site,
        };
        let cmd = profile_command(target, profile, text, r);
        if matches!(cmd, QuickCommand::Refused { .. }) {
            return None;
        }
        return Some(Prefix { cmd, login: login.is_some() });
    }
    // Nom le plus long d'abord (« google drive » avant « google »), suivi d'un mot d'enchaînement
    // et d'au moins un mot de suite.
    for n in (1..=words.len().min(4)).rev() {
        if words.len() < n + 2 || !CHAIN_WORDS.contains(&words[n]) {
            continue;
        }
        if let Some(cmd) = resolve_named(&words[..n], text, false, r) {
            let login = login_rest(&words[n + 1..]).is_some();
            return Some(Prefix { cmd, login });
        }
    }
    None
}

/// « ouvre X » : X connu (alias, application, dossier, site, adresse, base), profil Chrome
/// nommé, ou court et sans mot de liaison (recherche Google ou menu Démarrer).
fn match_open(norm: &str, original: &str, r: &Resolver) -> Option<QuickCommand> {
    let mut words: Vec<&str> = norm.split(' ').collect();
    // « Affiche ChatGPT » : seulement si X est connu (« affiche les mails de Paul » est une tâche).
    let known_only = SHOW_VERBS.contains(&words[0]);
    if !known_only && !OPEN_VERBS.contains(&words[0]) {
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
    // « Ouvre Chrome avec le profil Dexyu », « ouvre Supabase avec le profil Travail » : seulement si
    // la base connaît des profils Chrome. Sans base (ou avant son premier chargement), la phrase suit
    // l'ancien chemin : Freefall (« avec » est un mot de liaison).
    if r.kb.is_some_and(|i| !i.profiles.is_empty())
        && let Some((site, profile, end)) = split_profile(&words)
    {
        if end != words.len() {
            return None;
        }
        return Some(match profile_command(site, profile, original, r) {
            // Nom du profil tel que dit (accents, majuscules) : derniers mots de la phrase.
            QuickCommand::Refused { .. } => {
                QuickCommand::Refused { message: format!("Profil Chrome « {} » inconnu", spoken_name(original, profile.len(), &profile.join(" "))) }
            }
            c => c,
        });
    }
    let name = words.join(" ");
    if let Some(c) = resolve_named(&words, original, said_site, r) {
        return Some(c);
    }
    if known_only {
        return None;
    }
    let short = words.len() <= 3 && name.chars().count() <= 30 && !words.iter().any(|w| LINK_WORDS.contains(w));
    if said_site {
        // « site X » inconnu : recherche Google (le site cherché est presque toujours le premier résultat).
        if words.len() <= 4 && !words.iter().any(|w| LINK_WORDS.contains(w)) {
            let query = name.clone();
            return Some(search_command(name, &query, r));
        }
        return None;
    }
    if !short {
        return None;
    }
    if r.start_menu_fallback {
        // Recherche du menu Démarrer avec les mots tels qu'ils ont été dits (accents, majuscules).
        return Some(QuickCommand::StartSearch { name: spoken_name(original, words.len(), &name) });
    }
    Some(search_command(spoken_name(original, words.len(), &name), &name, r))
}

/// Cible d'un alias appris (« Retiens : mon CRM, c'est app.exemple.fr ») : Y (`value`, tel que
/// dit) résolu comme « ouvre Y » sans repli (alias, table, adresse, base), ou « le profil Z »,
/// « le dossier Z ». Renvoie (cible, libellé de la bulle) ; None : introuvable, rien n'est appris
/// (jamais d'une recherche Google). Un site est retenu par son hôte seul.
pub fn learn_target(value: &str, r: &Resolver) -> Option<(AliasTarget, String)> {
    let norm = normalize(value);
    let mut words: Vec<&str> = norm.split(' ').filter(|w| !w.is_empty()).collect();
    while words.len() > 1 && matches!(words[0], "le" | "la" | "l" | "les" | "mon" | "ma" | "mes" | "un" | "une") {
        words.remove(0);
    }
    let first = *words.first()?;
    let rest = words[1..].join(" ");
    if PROFILE_WORDS.contains(&first) {
        let p = r.kb?.resolve_profile(&rest)?;
        return Some((AliasTarget::Profile(p.dir.clone()), format!("profil {}", p.label())));
    }
    if matches!(first, "dossier" | "repertoire") && words.len() > 1 {
        let e = r.kb?.resolve_folder(&rest, r.threshold)?;
        return Some((AliasTarget::Shell(e.target.clone()), e.name.clone()));
    }
    let said_site = first == "site" && words.len() > 1;
    let skip = said_site || (matches!(first, "appli" | "application" | "logiciel" | "programme") && words.len() > 1);
    let named = if skip { &words[1..] } else { &words[..] };
    match resolve_named(named, value, said_site, r)? {
        QuickCommand::Open { name, target } => Some((AliasTarget::Shell(target), name)),
        QuickCommand::Url { url, .. } | QuickCommand::Chrome { url: Some(url), .. } => {
            let host = kb::privacy::host_of(&url)?;
            Some((AliasTarget::Site(format!("https://{host}/")), host))
        }
        QuickCommand::Chrome { profile, label, url: None, .. } => Some((AliasTarget::Profile(profile), format!("profil {label}"))),
        _ => None,
    }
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
    if let QuickCommand::Refused { message } = cmd {
        return Err(message.clone());
    }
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
        // Cible de la base (raccourci, chemin, adresse de protocole) : jamais de menu Démarrer en
        // repli, il pourrait lancer autre chose.
        QuickCommand::Open { target, .. } if target.contains(['\\', '/']) => win::shell_open(target),
        QuickCommand::Open { target, .. } => win::shell_open(target).or_else(|e| {
            // Application de la table absente de « App Paths » : le menu Démarrer la trouve souvent.
            tracing::debug!("ShellExecute {target} : {e} ; recherche du menu Démarrer");
            let name = target.trim_end_matches(".exe").trim_end_matches(':');
            win::start_search(name)
        }),
        QuickCommand::Search { url, profile: Some(p), exe, .. } => open_chrome(p, Some(url), exe.as_deref()),
        QuickCommand::Url { url, .. } | QuickCommand::Search { url, .. } => win::shell_open(url),
        QuickCommand::Chrome { profile, url, exe, .. } => open_chrome(profile, url.as_deref(), exe.as_deref()),
        QuickCommand::StartSearch { name } => win::start_search(name),
        QuickCommand::Refused { message } => Err(message.clone()),
        QuickCommand::CloseWindow { name } => win::close_foreground(name.as_deref()),
    }
}

/// Chrome dans le profil `profile` (`chrome.exe --profile-directory=…`), par `ShellExecute` (aucun
/// shell : arguments validés puis mis entre guillemets). chrome.exe introuvable : l'adresse dans
/// le navigateur par défaut.
fn open_chrome(profile: &str, url: Option<&str>, exe: Option<&str>) -> Result<(), String> {
    let args = kb::chrome::chrome_args(profile, url)?;
    let exe = exe.map(std::path::PathBuf::from).filter(|p| p.is_file()).or_else(kb::chrome::find_chrome_exe);
    match (exe, url) {
        (Some(e), _) => win::shell_exec(&e.display().to_string(), &kb::chrome::command_params(&args)),
        (None, Some(u)) => win::shell_open(u),
        (None, None) => Err("chrome.exe introuvable".into()),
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

    /// `ShellExecuteW(open)` d'un programme avec ses paramètres (ligne déjà protégée).
    pub fn shell_exec(file: &str, params: &str) -> Result<(), String> {
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows::core::{HSTRING, PCWSTR, w};
        // SAFETY : chaînes valides le temps de l'appel.
        let h = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(file), &HSTRING::from(params), PCWSTR::null(), SW_SHOWNORMAL) };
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

/// Raccourci clavier (délégation à ChatGPT : nouvelle conversation). L'appelant tient
/// `INPUT_LOCK` et a vérifié la fenêtre au premier plan.
pub fn chord(keys: &[Key]) -> Result<(), String> {
    win::chord(keys)
}

/// `ShellExecute(open)` d'une cible (application du Store `shell:AppsFolder\…`).
pub fn shell_open(target: &str) -> Result<(), String> {
    win::shell_open(target)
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
        // Inconnu, court : recherche Google (plus jamais le menu Démarrer par défaut).
        assert_eq!(
            match_quick("Ouvre Spotify."),
            Some(QuickCommand::Search { name: "Spotify".into(), url: "https://www.google.com/search?q=spotify".into(), profile: None, exe: None })
        );
        // Réglage `repli_menu_demarrer` : recherche du menu Démarrer avec les mots dits.
        let start = Resolver { start_menu_fallback: true, ..Default::default() };
        let menu = |t: &str| match_quick_with(t, &start);
        assert_eq!(menu("Ouvre Spotify."), Some(QuickCommand::StartSearch { name: "Spotify".into() }));
        assert_eq!(menu("Lance l'application Adobe Acrobat."), Some(QuickCommand::StartSearch { name: "Adobe Acrobat".into() }));
        // Trait d'union et apostrophe : le verbe et l'article ne partent pas dans la recherche.
        assert_eq!(menu("Ouvre Visual-Studio."), Some(QuickCommand::StartSearch { name: "Visual-Studio".into() }));
        assert_eq!(menu("Lance l'Audacity !"), Some(QuickCommand::StartSearch { name: "Audacity".into() }));
        assert_eq!(menu("Ouvre l'appli Notion-Calendar"), Some(QuickCommand::StartSearch { name: "Notion-Calendar".into() }));
        assert_eq!(menu("Ouvre la calculatrice"), Some(QuickCommand::Open { name: "calculatrice".into(), target: "calc.exe".into() }));
    }

    #[test]
    fn ouvre_un_site() {
        let url = |t: &str| match match_quick(t) {
            Some(QuickCommand::Url { url, .. } | QuickCommand::Search { url, .. }) => url,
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
        // Sans « site » ni adresse : recherche Google.
        assert!(matches!(match_quick("Ouvre Spotify"), Some(QuickCommand::Search { .. })));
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

    // ------------------------------------------------------------ base de connaissance

    use crate::pilot::kb::tests::sample;
    use crate::pilot::kb::{Alias, Entry};

    fn with<'a>(i: &'a Index) -> Resolver<'a> {
        Resolver { kb: Some(i), ..Default::default() }
    }

    fn chrome(profile: &str, url: Option<&str>) -> impl Fn(&QuickCommand) -> bool {
        let (p, u) = (profile.to_string(), url.map(String::from));
        move |c| matches!(c, QuickCommand::Chrome { profile, url, .. } if *profile == p && *url == u)
    }

    /// Ordre : alias appris, table intégrée, adresse, base floue, Google.
    #[test]
    fn ordre_de_resolution() {
        let mut i = sample();
        let q = |i: &Index, t: &str| match_quick_with(t, &with(i));
        // Table intégrée, avec le profil Chrome où le site est le plus visité.
        assert!(chrome("Profile 5", Some("https://www.malt.fr/"))(&q(&i, "Ouvre Malte.").unwrap()));
        assert_eq!(q(&i, "Ouvre la calculatrice"), Some(QuickCommand::Open { name: "calculatrice".into(), target: "calc.exe".into() }));
        // Base : application (nom affiché), site (profil le plus visité), dossier.
        assert_eq!(
            q(&i, "Ouvre Affinity."),
            Some(QuickCommand::Open { name: "Affinity Photo 2".into(), target: r"C:\Menu\Affinity Photo 2.lnk".into() })
        );
        assert!(chrome("Default", Some("https://www.vinted.fr/"))(&q(&i, "Lance Vinted").unwrap()));
        assert_eq!(q(&i, "Ouvre le dossier Factures"), Some(QuickCommand::Open { name: "Factures".into(), target: r"D:\Compta\Factures".into() }));
        assert_eq!(q(&i, "Ouvre Spotify"), Some(QuickCommand::Open { name: "Spotify".into(), target: r"shell:AppsFolder\SpotifyAB.Spotify".into() }));
        // Adresse : site de la base sans profil (plus visité dans Edge) → navigateur par défaut.
        assert_eq!(q(&i, "Ouvre outil.dev"), Some(QuickCommand::Url { name: "outil.dev".into(), url: "https://outil.dev/".into() }));
        // « le site X » : jamais une application.
        assert!(matches!(q(&i, "Ouvre le site Affinity"), Some(QuickCommand::Search { .. })));
        // Jamais une autre application que celle dite : dans le doute, Google.
        for t in ["Ouvre Star.", "Lance Outlaws", "Ouvre Steam", "Ouvre Photoshop", "Ouvre Outil Alpha"] {
            assert!(matches!(q(&i, t), Some(QuickCommand::Search { .. })), "{t} : {:?}", q(&i, t));
        }
        // Alias appris : avant la table intégrée.
        i.set_alias(Alias { key: "calculatrice".into(), name: "calculatrice".into(), target: AliasTarget::Shell(r"C:\Menu\Calc Pro.lnk".into()), label: "Calc Pro".into() });
        i.set_alias(Alias { key: "crm".into(), name: "mon CRM".into(), target: AliasTarget::Site("https://app.sooatek.com/".into()), label: "app.sooatek.com".into() });
        assert_eq!(q(&i, "Ouvre la calculatrice"), Some(QuickCommand::Open { name: "calculatrice".into(), target: r"C:\Menu\Calc Pro.lnk".into() }));
        assert!(chrome("Profile 5", Some("https://app.sooatek.com/"))(&q(&i, "Ouvre mon CRM").unwrap()));
        // Alias de profil : Chrome sur sa page de démarrage.
        assert!(chrome("Profile 5", None)(&q(&i, "Ouvre développeur").unwrap()));
        // Repli menu Démarrer réactivé.
        let r = Resolver { kb: Some(&i), threshold: 0.8, start_menu_fallback: true };
        assert_eq!(match_quick_with("Ouvre Steam", &r), Some(QuickCommand::StartSearch { name: "Steam".into() }));
        // Seuil plus strict : le flou n'ouvre plus rien.
        let strict = Resolver { kb: Some(&i), threshold: 0.99, start_menu_fallback: false };
        assert!(matches!(match_quick_with("Ouvre Affinity", &strict), Some(QuickCommand::Search { .. })));
        // Inconnu : recherche Google dans le profil Chrome par défaut (la base connaît Chrome).
        assert_eq!(
            q(&i, "Ouvre Steam"),
            Some(QuickCommand::Search {
                name: "Steam".into(),
                url: google_url("steam"),
                profile: Some("Default".into()),
                exe: Some(r"C:\Chrome\chrome.exe".into())
            })
        );
        assert_eq!(q(&i, "Ouvre Steam").unwrap().describe(), "recherche Google « Steam » (Chrome, profil Default)");
        // Base sans Chrome : navigateur par défaut.
        let sans_chrome = Index::new(sample().entries().cloned().collect(), vec![], vec![], Default::default(), None);
        assert!(matches!(q(&sans_chrome, "Ouvre Steam"), Some(QuickCommand::Search { profile: None, .. })));
    }

    /// Base avant adresse : une application installée dont le nom finit par une extension.
    #[test]
    fn base_avant_adresse() {
        let mut e: Vec<Entry> = sample().entries().cloned().collect();
        e.push(crate::pilot::kb::tests::app("Paint.NET", r"C:\Menu\Paint.NET.lnk"));
        let i = Index::new(e, vec![], vec![], Default::default(), None);
        assert_eq!(
            match_quick_with("Ouvre Paint.net.", &with(&i)),
            Some(QuickCommand::Open { name: "Paint.NET".into(), target: r"C:\Menu\Paint.NET.lnk".into() })
        );
        // Sans l'application : l'adresse.
        assert_eq!(
            match_quick_with("Ouvre Paint.net.", &with(&sample())),
            Some(QuickCommand::Url { name: "paint.net".into(), url: "https://paint.net/".into() })
        );
    }

    /// Consigne de connexion : détectée dans la phrase, ouverture faite ou non.
    #[test]
    fn demande_de_connexion() {
        for t in [
            "Ouvre Bidulesite et connecte-toi",
            "Connecte-toi sur Supabase.",
            "Va sur Supabase puis identifie-toi",
            "Ouvre Chrome avec le profil Inconnu et connecte-toi sur Vinted",
            "Me connecter à mon compte",
        ] {
            assert!(wants_login(t), "{t}");
        }
        for t in ["Ouvre Malt et cherche un graphiste", "Ouvre la connexion réseau", "", "Déconnecte-toi"] {
            assert!(!wants_login(t), "{t}");
        }
    }

    fn q_opt(i: &Index, t: &str) -> Option<QuickCommand> {
        match_quick_with(t, &with(i))
    }

    /// « Ouvre Chrome avec le profil X », « ouvre Y avec le profil X » ; doublons, alias.
    #[test]
    fn profils_a_la_voix() {
        let i = sample();
        let q = |t: &str| match_quick_with(t, &with(&i)).unwrap();
        let c = q("Ouvre Chrome avec le profil Dexyu.");
        assert!(chrome("Profile 5", None)(&c), "{c:?}");
        assert_eq!(c.describe(), "ouvre Chrome, profil Travail");
        assert!(chrome("Profile 5", None)(&q("Lance Google Chrome dans le profil Travail")));
        assert!(chrome("Profile 5", None)(&q("Ouvre Chrome avec le profil développeur")));
        assert!(chrome("Profile 5", None)(&q("Ouvre Chrome, avec le profil de Travail.")));
        // Doublon de nom : le profil le plus utilisé.
        assert!(chrome("Profile 8", Some("https://www.malt.fr/"))(&q("Ouvre Malt avec le profil Sooatek")));
        // Site inconnu : recherche Google dans ce profil.
        assert!(chrome("Profile 5", Some("https://www.google.com/search?q=supabase"))(&q("Ouvre Supabase avec le profil Travail")));
        assert_eq!(q("Ouvre Chrome avec le profil Inconnu."), QuickCommand::Refused { message: "Profil Chrome « Inconnu » inconnu".into() });
        // Sans base (désactivée, ou pas encore chargée : aucun profil) : la phrase part à Freefall
        // comme avant (« avec » est un mot de liaison), jamais un refus.
        assert_eq!(match_quick("Ouvre Chrome avec le profil Travail"), None);
        let vide = Index::default();
        assert_eq!(match_quick_with("Ouvre Chrome avec le profil Travail", &with(&vide)), None);
        // « sur le profil de Paul » : pas un nom de profil, Freefall.
        assert_eq!(q_opt(&i, "Ouvre LinkedIn sur le profil de Paul"), None);
        // Une suite : tâche (Freefall), Chrome ouvert d'abord.
        assert_eq!(match_quick_with("Ouvre Chrome avec le profil Travail et va sur Malt", &with(&i)), None);
    }

    /// « … et connecte-toi sur Y » : Y ouvert dans le bon profil, consigne de connexion.
    #[test]
    fn connexion_deleguee() {
        let i = sample();
        let p = |t: &str| open_prefix_with(t, &with(&i));
        let x = p("Ouvre Chrome avec le profil Dexyu et connecte-toi sur Vinted.").unwrap();
        assert!(x.login);
        assert!(chrome("Profile 5", Some("https://www.vinted.fr/"))(&x.cmd), "{x:?}");
        let x = p("Ouvre Vinted avec le profil Sooatek et connecte-toi").unwrap();
        assert!(x.login && chrome("Profile 8", Some("https://www.vinted.fr/"))(&x.cmd), "{x:?}");
        let x = p("Ouvre Vinted et connecte-toi.").unwrap();
        assert!(x.login && chrome("Default", Some("https://www.vinted.fr/"))(&x.cmd), "{x:?}");
        let x = p("Ouvre Malt et cherche un graphiste").unwrap();
        assert!(!x.login);
        let x = p("Ouvre Chrome avec le profil Travail et va sur Malt").unwrap();
        assert!(!x.login && chrome("Profile 5", None)(&x.cmd), "{x:?}");
        assert_eq!(p("Ouvre Chrome avec le profil Inconnu et connecte-toi sur Vinted"), None);
        assert_eq!(p("Ouvre Steam et lance un jeu"), None);
        assert_eq!(login_rest(&["connecte", "toi", "sur", "supabase"]), Some(&["supabase"][..]));
        assert_eq!(login_rest(&["me", "connecter", "a", "mon", "compte"]), Some(&["compte"][..]));
        assert_eq!(login_rest(&["cherche", "un", "graphiste"]), None);
    }

    #[test]
    fn cle_de_succes() {
        assert_eq!(QuickCommand::Open { name: "x".into(), target: "calc.exe".into() }.learn_key().as_deref(), Some("calc.exe"));
        assert_eq!(QuickCommand::Url { name: "malt".into(), url: "https://www.malt.fr/".into() }.learn_key().as_deref(), Some("malt.fr"));
        let c = QuickCommand::Chrome { name: "x".into(), profile: "Default".into(), label: "x".into(), url: Some("https://app.exemple.fr/".into()), exe: None };
        assert_eq!(c.learn_key().as_deref(), Some("app.exemple.fr"));
        assert_eq!(QuickCommand::Search { name: "x".into(), url: google_url("x"), profile: None, exe: None }.learn_key(), None);
        // Recherche Google dans un profil (« ouvre Inconnu avec le profil Travail ») : rien.
        let g = QuickCommand::Chrome { name: "x".into(), profile: "Profile 5".into(), label: "x".into(), url: Some(google_url("supabase")), exe: None };
        assert_eq!(g.learn_key(), None);
        // Google lui-même (« ouvre Google ») reste un site.
        assert_eq!(QuickCommand::Url { name: "google".into(), url: "https://www.google.com/".into() }.learn_key().as_deref(), Some("google.com"));
        assert_eq!(QuickCommand::StartSearch { name: "x".into() }.learn_key(), None);
        assert_eq!(google_url("prix café"), "https://www.google.com/search?q=prix+caf%C3%A9");
    }

    /// Cible d'un alias : adresse (hôte seul), profil, dossier, application, site ; rien sinon.
    #[test]
    fn cibles_d_alias() {
        let i = sample();
        let r = with(&i);
        let t = |v: &str| learn_target(v, &r);
        assert_eq!(t("app.exemple.fr"), Some((AliasTarget::Site("https://app.exemple.fr/".into()), "app.exemple.fr".into())));
        assert_eq!(t("le profil Dexyu"), Some((AliasTarget::Profile("Profile 5".into()), "profil Travail".into())));
        assert_eq!(t("le dossier Factures"), Some((AliasTarget::Shell(r"D:\Compta\Factures".into()), "Factures".into())));
        assert_eq!(t("Affinity"), Some((AliasTarget::Shell(r"C:\Menu\Affinity Photo 2.lnk".into()), "Affinity Photo 2".into())));
        assert_eq!(t("la calculatrice"), Some((AliasTarget::Shell("calc.exe".into()), "calculatrice".into())));
        assert_eq!(t("Malte"), Some((AliasTarget::Site("https://www.malt.fr/".into()), "www.malt.fr".into())));
        assert_eq!(t("le site Vinted"), Some((AliasTarget::Site("https://www.vinted.fr/".into()), "www.vinted.fr".into())));
        // Introuvable : rien (jamais d'une recherche Google).
        assert_eq!(t("Bidule inconnu"), None);
        assert_eq!(t("le profil Inconnu"), None);
        assert_eq!(t("Star"), None);
        assert_eq!(learn_target("le profil Dexyu", &Resolver::default()), None);
    }

    /// Résolution rapide (< 20 ms) sur une grosse base : index en mémoire, aucune requête SQLite.
    #[test]
    fn resolution_rapide() {
        let mut entries: Vec<Entry> = (0..3000)
            .map(|n| Entry { kind: Kind::App, name: format!("Application exemple {n}"), target: format!(r"C:\Menu\App{n}.lnk"), source: "demarrer".into(), visits: 0, profile: None })
            .collect();
        entries.extend((0..1000).map(|n| crate::pilot::kb::tests::site(&format!("site{n}.exemple.fr"), None, 5 + n, Some("Default"))));
        entries.push(crate::pilot::kb::tests::app("Affinity Photo 2", r"C:\Menu\Affinity.lnk"));
        let i = Index::new(entries, vec![], vec![], Default::default(), None);
        let r = with(&i);
        let t0 = std::time::Instant::now();
        for _ in 0..20 {
            assert!(matches!(match_quick_with("Ouvre Affinity photo.", &r), Some(QuickCommand::Open { .. })));
            assert!(matches!(match_quick_with("Ouvre Truc inconnu", &r), Some(QuickCommand::Search { .. })));
        }
        let each = t0.elapsed() / 40;
        assert!(each < std::time::Duration::from_millis(20), "{each:?} par résolution");
    }
}

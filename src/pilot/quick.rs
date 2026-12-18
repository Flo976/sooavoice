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
//! 5. inconnu, court et sans mot de liaison : avec `cerveau = "claude"`, rien n'est ouvert (la
//!    phrase part à Claude, qui a PC.md ; `pilote-ordre` rend le code 2) ; avec Freefall, recherche
//!    Google dans le profil Chrome par défaut (« Default ») si la base connaît Chrome, sinon dans
//!    le navigateur par défaut (ou, si `[pilot] repli_menu_demarrer`, recherche du menu Démarrer :
//!    Win, X, Entrée). « Cherche X sur Google » : toujours la recherche Google.
//!
//! Une ouverture n'est annoncée faite que si son EFFET est constaté (`execute`) : une fenêtre
//! nouvelle, ou dont le titre a changé, du programme attendu, au premier plan. Une fenêtre venue
//! devant sans être reconnue (ni le programme ni le titre attendus) : « non vérifié », dit. Le
//! profil Chrome d'une fenêtre ne se lit pas : il n'est jamais annoncé vérifié.
//!
//! « Peux-tu », « tu peux », « est-ce que tu peux » ne sont retirés que devant une ouverture ou
//! une recherche : « tu peux annuler », « peux-tu fermer la fenêtre ? » restent des phrases pour
//! Claude (jamais Ctrl+Z ni Alt+F4). « Va sur X » n'ouvre qu'un site connu ou une adresse dite avec
//! « point » ou écrite (« va sur tout ça » n'est pas « tout.ca »).
//!
//! Un site de la base s'ouvre dans le profil Chrome où il est le plus visité ; « ouvre X avec le
//! profil Y » le choisit à la voix. Une phrase plus riche (« ouvre Gmail et écris un brouillon »)
//! part à Freefall, X ouvert d'abord par Sooavoice (`open_prefix_with`).
//!
//! « ferme la fenêtre » / « ferme cette fenêtre » : Alt+F4 sur la fenêtre au premier plan (les
//! applications proposent d'enregistrer). « ferme X » : Alt+F4 seulement si le programme ou le
//! titre de la fenêtre au premier plan contient X (sinon bulle « Fenêtre X pas au premier plan ») ;
//! jamais de processus tué, jamais d'Alt+F4 sur le bureau (il ouvrirait « Arrêter Windows »).

use super::arrange::WinInfo;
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
    /// « ouvre X » avec X inconnu, sans recherche Google (`Resolver::search_unknown` faux) : rien
    /// n'est fait ; la phrase part à Claude, `pilote-ordre` rend le code 2.
    Unknown { name: String },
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
            QuickCommand::Unknown { name } => format!("nom inconnu « {name} »"),
            QuickCommand::CloseWindow { name: None } => "Alt+F4 (ferme la fenêtre au premier plan)".to_string(),
            QuickCommand::CloseWindow { name: Some(n) } => format!("Alt+F4 (ferme {n})"),
        }
    }
}

impl QuickCommand {
    /// Type de l'ordre, pour le journal : jamais la cible (une adresse peut venir de l'historique
    /// de navigation) ni le nom dit.
    pub fn kind(&self) -> &'static str {
        match self {
            QuickCommand::Keys { .. } => "touches",
            QuickCommand::Scroll { .. } => "molette",
            QuickCommand::Open { .. } => "ouverture",
            QuickCommand::Url { .. } => "site",
            QuickCommand::Chrome { url: Some(_), .. } => "site dans un profil Chrome",
            QuickCommand::Chrome { url: None, .. } => "profil Chrome",
            QuickCommand::Search { .. } => "recherche Google",
            QuickCommand::StartSearch { .. } => "menu Démarrer",
            QuickCommand::Refused { .. } => "refus",
            QuickCommand::Unknown { .. } => "nom inconnu",
            QuickCommand::CloseWindow { .. } => "fermeture",
        }
    }

    /// Nom dit de ce qui est ouvert (bulle, compte rendu).
    pub fn name(&self) -> Option<&str> {
        match self {
            QuickCommand::Open { name, .. }
            | QuickCommand::Url { name, .. }
            | QuickCommand::Chrome { name, .. }
            | QuickCommand::Search { name, .. }
            | QuickCommand::StartSearch { name }
            | QuickCommand::Unknown { name } => Some(name),
            _ => None,
        }
    }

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
    /// « ouvre X » inconnu → recherche Google. Faux avec `cerveau = "claude"` et pour
    /// `pilote-ordre` : `QuickCommand::Unknown` (une recherche n'est pas l'ouverture demandée).
    pub search_unknown: bool,
}

impl Default for Resolver<'_> {
    fn default() -> Self {
        Self { kb: None, threshold: kb::DEFAULT_THRESHOLD, start_menu_fallback: false, search_unknown: true }
    }
}

impl<'a> Resolver<'a> {
    pub fn new(kb: Option<&'a Index>, s: &crate::types::PilotSettings) -> Self {
        Self {
            kb,
            threshold: s.seuil_correspondance,
            start_menu_fallback: s.repli_menu_demarrer,
            search_unknown: s.cerveau != crate::types::PilotBrain::Claude,
        }
    }

    /// Le même, sans recherche Google pour un nom inconnu (`pilote-ordre`).
    pub fn without_search(self) -> Self {
        Self { search_unknown: false, ..self }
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
const SHOW_VERBS: &[&str] = &["affiche", "affichez", "afficher", "montre", "montrez", "montrer"];

/// « va sur X » : seulement devant un SITE connu (« va sur le site et télécharge… » est une tâche,
/// « va sur l'onglet X » un ordre de rangement, « va sur le bureau » un raccourci).
const GO_PREFIXES: &[&[&str]] = &[
    &["va", "sur"],
    &["vas", "sur"],
    &["va", "a"],
    &["va", "au"],
    &["aller", "sur"],
    &["rends", "toi", "sur"],
    &["emmene", "moi", "sur"],
];

/// Politesses en tête de phrase (mots normalisés), retirées avant l'analyse.
const POLITE_HEADS: &[&[&str]] = &[
    &["est", "ce", "que", "tu", "peux"],
    &["est", "ce", "que", "tu", "pourrais"],
    &["est", "ce", "que", "vous", "pouvez"],
    &["peux", "tu"],
    &["tu", "peux"],
    &["pourrais", "tu"],
    &["tu", "pourrais"],
    &["pouvez", "vous"],
    &["vous", "pouvez"],
    &["s", "il", "te", "plait"],
    &["s", "il", "vous", "plait"],
    &["stp"],
    &["svp"],
];

/// Politesses en fin de phrase.
const POLITE_TAILS: &[&[&str]] = &[
    &["s", "il", "te", "plait"],
    &["s", "il", "vous", "plait"],
    &["merci", "beaucoup"],
    &["merci", "d", "avance"],
    &["merci"],
    &["stp"],
    &["svp"],
    &["please"],
];

/// Bornes `(début, fin)` de la phrase sans ses politesses (« peux-tu … », « … s'il te plaît,
/// merci ») ; les virgules gardées par l'appelant (« , ») sont sautées aux deux bouts. Phrase faite
/// seulement de politesses : inchangée.
pub fn sans_politesse(words: &[&str]) -> (usize, usize) {
    sans_politesse_avec(words, true)
}

/// `sans_politesse` ; `questions` faux : les tournures « peux-tu », « tu peux », « est-ce que tu
/// peux » restent en place (seuls « s'il te plaît », « merci »… sont retirés). Devant un raccourci
/// clavier, « tu peux annuler » est le plus souvent une réponse à Claude, pas l'ordre Ctrl+Z.
fn sans_politesse_avec(words: &[&str], questions: bool) -> (usize, usize) {
    let (mut a, mut b) = (0, words.len());
    let simple = |h: &[&str]| h.last().is_some_and(|w| matches!(*w, "plait" | "stp" | "svp"));
    loop {
        while a < b && words[a] == "," {
            a += 1;
        }
        let Some(h) = POLITE_HEADS.iter().find(|h| (questions || simple(h)) && words[a..b].starts_with(h)) else { break };
        a += h.len();
        // « peux-tu m'ouvrir », « tu peux nous afficher ».
        if h.len() > 1 && a < b && matches!(words[a], "m" | "me" | "nous") && h.last().is_some_and(|w| *w != "plait") {
            a += 1;
        }
    }
    loop {
        while b > a && words[b - 1] == "," {
            b -= 1;
        }
        let Some(t) = POLITE_TAILS.iter().find(|t| words[a..b].ends_with(t)) else { break };
        b -= t.len();
    }
    if a >= b { (0, words.len()) } else { (a, b) }
}

/// Phrase normalisée et phrase d'origine sans leurs politesses. L'origine est coupée aux mêmes
/// mots (accents et majuscules gardés pour le nom dit) ; découpage différent de `normalize`
/// (caractère rare) : la phrase normalisée sert aussi d'origine. `questions` : retirer aussi
/// « peux-tu », « tu peux »… (ouvertures et recherches seulement).
fn core_phrase(text: &str, questions: bool) -> (String, String) {
    let norm = normalize(text);
    let words: Vec<&str> = norm.split(' ').filter(|w| !w.is_empty()).collect();
    let (a, b) = sans_politesse_avec(&words, questions);
    if (a, b) == (0, words.len()) {
        return (norm.clone(), text.to_string());
    }
    let core = words[a..b].join(" ");
    let runs = alnum_runs(text);
    if runs.len() != words.len() {
        return (core.clone(), core);
    }
    (core, text[runs[a].0..runs[b - 1].1].to_string())
}

/// Suites de lettres et de chiffres de `text` (octets de début et de fin), découpées comme
/// `normalize`.
fn alnum_runs(text: &str) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in text.char_indices() {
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
        runs.push((s, text.len()));
    }
    runs
}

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

/// Vrai si `norm` (normalisé) est un nom de la table intégrée : application, dossier ou site.
pub fn nom_integre(norm: &str) -> bool {
    known_app(norm).is_some() || known_site(norm).is_some()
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
    resolve_named_src(words, original, said_site, r).map(|(c, _)| c)
}

/// `resolve_named`, avec la façon dont X a été résolu (journal) : « alias », « table », « base »
/// ou « adresse ».
fn resolve_named_src(words: &[&str], original: &str, said_site: bool, r: &Resolver) -> Option<(QuickCommand, &'static str)> {
    resolve_named_opts(words, original, said_site, said_site, r)
}

/// `resolve_named_src` ; `said_site` (sites seulement) séparé de `site_word` : le mot « site » a
/// été DIT, ce qui seul permet une adresse sans « point » (« le site exemple fr »). « Va sur X »
/// limite aux sites sans cette permission : « va sur tout ça » n'est pas l'adresse « tout.ca ».
fn resolve_named_opts(words: &[&str], original: &str, said_site: bool, site_word: bool, r: &Resolver) -> Option<(QuickCommand, &'static str)> {
    if words.is_empty() {
        return None;
    }
    let name = words.join(" ");
    // 1. Alias appris.
    if let Some(a) = r.kb.and_then(|i| i.alias(&name)) {
        match &a.target {
            AliasTarget::Site(url) => return Some((site_command(a.name.clone(), url.clone(), r), "alias")),
            AliasTarget::Shell(t) if !said_site => return Some((QuickCommand::Open { name: a.name.clone(), target: t.clone() }, "alias")),
            AliasTarget::Profile(dir) if !said_site => {
                let idx = r.kb?;
                let label = idx.profiles.iter().find(|p| &p.dir == dir).map(|p| p.label().to_string()).unwrap_or_else(|| dir.clone());
                return Some((QuickCommand::Chrome { name: a.name.clone(), profile: dir.clone(), label, url: None, exe: idx.chrome_exe.clone() }, "alias"));
            }
            _ => {}
        }
    }
    // 2. Table intégrée.
    if !said_site && let Some(target) = known_app(&name) {
        return Some((QuickCommand::Open { name, target: target.to_string() }, "table"));
    }
    if let Some(url) = known_site(&name) {
        return Some((site_command(name, url, r), "table"));
    }
    // 3. Base de connaissance, correspondance floue stricte (avant l'adresse : « Paint.net » est
    //    l'application installée Paint.NET, pas le site).
    if let Some(idx) = r.kb {
        let kinds: &[Kind] = if said_site { &[Kind::Site] } else { &[] };
        if let Some(e) = idx.resolve(&name, kinds, r.threshold) {
            let cmd = match e.kind {
                Kind::Site => site_command(e.name.clone(), format!("https://{}/", e.target), r),
                _ => QuickCommand::Open { name: e.name.clone(), target: e.target.clone() },
            };
            return Some((cmd, "base"));
        }
    }
    // 4. Adresse explicite (le site de la base a la priorité pour son profil).
    let (host, url) = address(words, original, site_word)?;
    Some((site_command(host, url, r), "adresse"))
}

/// L'ordre simple, si la phrase ENTIÈRE en est un ; None : la phrase part à Freefall. Sans base
/// de connaissance (contexte par défaut).
#[cfg(test)]
pub fn match_quick(text: &str) -> Option<QuickCommand> {
    match_quick_with(text, &Resolver::default())
}

/// `match_quick` avec la base de connaissance et les réglages.
pub fn match_quick_with(text: &str, r: &Resolver) -> Option<QuickCommand> {
    match_quick_src(text, r).map(|(c, _)| c)
}

/// Façon dont l'ordre simple de cette phrase a été résolu, pour le journal : « alias », « table »,
/// « base », « adresse », « profil », « recherche », « repli » (nom inconnu : Google ou menu
/// Démarrer), « inconnu » ; « - » pour un raccourci ou une phrase qui n'est pas un ordre simple.
pub fn resolution(text: &str, r: &Resolver) -> &'static str {
    match_quick_src(text, r).map_or("-", |(_, s)| s)
}

fn match_quick_src(text: &str, r: &Resolver) -> Option<(QuickCommand, &'static str)> {
    // Raccourcis, molette, fermeture : seules les politesses simples sont retirées (« actualise
    // s'il te plaît »). « Tu peux annuler », « peux-tu fermer la fenêtre ? » restent des phrases
    // pour Claude : jamais Ctrl+Z ni Alt+F4 sur une tournure de réponse.
    let (court, court_original) = core_phrase(text, false);
    if court.is_empty() {
        return None;
    }
    let n = court.as_str();
    if SCROLL_DOWN.contains(&n) {
        return Some((QuickCommand::Scroll { notches: -SCROLL_NOTCHES }, "-"));
    }
    if SCROLL_UP.contains(&n) {
        return Some((QuickCommand::Scroll { notches: SCROLL_NOTCHES }, "-"));
    }
    for (phrases, label, keys) in key_table() {
        if phrases.contains(&n) {
            return Some((QuickCommand::Keys { label, keys: keys.to_vec() }, "-"));
        }
    }
    // « Peux-tu ouvrir X », « ouvre X s'il te plaît » : toutes les politesses retirées.
    let (norm, original) = core_phrase(text, true);
    match_search(&norm, r)
        .map(|c| (c, "recherche"))
        .or_else(|| match_open(&norm, &original, r))
        .or_else(|| match_close(n, &court_original).map(|c| (c, "-")))
}

/// Verbes d'une recherche explicite.
const SEARCH_VERBS: &[&str] = &["cherche", "cherches", "chercher", "recherche", "rechercher"];
/// Fins qui en font une recherche sur le web (sans elles, « cherche mes factures » est une tâche).
const SEARCH_ENDS: &[&[&str]] = &[&["sur", "google"], &["dans", "google"], &["sur", "internet"], &["sur", "le", "web"], &["sur", "le", "net"]];
/// Mots au plus d'une recherche dite.
const MAX_SEARCH_WORDS: usize = 8;

/// « Cherche X sur Google » : la seule recherche Google que Sooavoice ouvre de lui-même quand
/// Claude est le cerveau.
fn match_search(norm: &str, r: &Resolver) -> Option<QuickCommand> {
    let words: Vec<&str> = norm.split(' ').collect();
    if !SEARCH_VERBS.contains(&words[0]) {
        return None;
    }
    let end = SEARCH_ENDS.iter().find(|e| words[1..].ends_with(e))?;
    let mut q = &words[1..words.len() - end.len()];
    while q.first() == Some(&"moi") {
        q = &q[1..];
    }
    if q.is_empty() || q.len() > MAX_SEARCH_WORDS || q.iter().any(|w| CHAIN_WORDS.contains(w)) {
        return None;
    }
    let query = q.join(" ");
    Some(search_command(query.clone(), &query, r))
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

/// Mots qui annoncent un compte (« avec le compte X ») : un profil, s'il se résout sans ambiguïté.
const ACCOUNT_WORDS: &[&str] = &["compte"];
/// Articles entre la préposition et « profil ».
const PROFILE_ARTICLES: &[&str] = &["le", "la", "l", "mon", "ma", "un"];

/// « X avec le profil Y » dans `words`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProfileSplit<'w> {
    /// X (vide : Chrome).
    site: &'w [&'w str],
    /// Y, tel que dit.
    name: &'w [&'w str],
    /// Position après Y.
    end: usize,
    /// Forme moins explicite que « avec le profil Y » : Y doit désigner UN profil sans ambiguïté
    /// (jamais le plus visité de deux profils du même nom).
    strict: bool,
}

/// Nom de profil à partir de `j`, jusqu'au prochain enchaînement : 1 à 4 mots sans mot de liaison.
fn profile_name<'w>(words: &'w [&'w str], j: usize) -> Option<(&'w [&'w str], usize)> {
    let j = j.min(words.len());
    let end = words[j..].iter().position(|w| CHAIN_WORDS.contains(w)).map_or(words.len(), |p| j + p);
    let name = &words[j..end];
    (!name.is_empty() && name.len() <= 4 && !name.iter().any(|w| LINK_WORDS.contains(w))).then_some((name, end))
}

/// Profil Chrome désigné sans ambiguïté par `spoken` : un alias de profil, ou un seul profil dont
/// un nom lui ressemble.
fn unambiguous_profile<'a>(idx: &'a Index, spoken: &str) -> Option<&'a kb::Profile> {
    let p = idx.resolve_profile(spoken)?;
    if matches!(idx.alias(spoken), Some(kb::Alias { target: AliasTarget::Profile(_), .. })) {
        return Some(p);
    }
    let q = normalize(spoken);
    let alike = |p: &kb::Profile| p.names.iter().chain(std::iter::once(&p.dir)).any(|n| kb::fuzzy::score(&q, &normalize(n)) >= 0.85);
    (idx.profiles.iter().filter(|p| alike(p)).count() == 1).then_some(p)
}

/// « X avec le profil Y », « X avec le compte Y », « X profil Y », « X en Y » dans `words`.
/// Les deux dernières formes, sans X ou sans le mot « profil », ne valent que si Y est un profil
/// connu (« ouvre le profil d'un collègue », « ouvre Word en plein écran » sont autre chose).
fn split_profile<'w>(words: &'w [&'w str], r: &Resolver) -> Option<ProfileSplit<'w>> {
    for i in 0..words.len() {
        if !PROFILE_PREPS.contains(&words[i]) {
            continue;
        }
        let mut j = i + 1;
        while words.get(j).is_some_and(|w| PROFILE_ARTICLES.contains(w)) {
            j += 1;
        }
        let Some(kw) = words.get(j) else { continue };
        let account = ACCOUNT_WORDS.contains(kw);
        if !account && !PROFILE_WORDS.contains(kw) {
            continue;
        }
        j += 1;
        // « avec le profil de Florent » (« sur le profil de Paul » : une page LinkedIn).
        if words[i] == "avec" && words.len() > j + 1 && matches!(words[j], "de" | "d") {
            j += 1;
        }
        let (name, end) = profile_name(words, j)?;
        return Some(ProfileSplit { site: &words[..i], name, end, strict: account });
    }
    let known = |name: &[&str]| r.kb.is_some_and(|i| unambiguous_profile(i, &name.join(" ")).is_some());
    // « Chrome profil perso », « le profil perso ».
    for i in 0..words.len() {
        if !PROFILE_WORDS.contains(&words[i]) {
            continue;
        }
        let Some((name, end)) = profile_name(words, i + 1) else { continue };
        let mut site = &words[..i];
        while site.last().is_some_and(|w| PROFILE_ARTICLES.contains(w)) {
            site = &site[..site.len() - 1];
        }
        if site.iter().any(|w| LINK_WORDS.contains(w)) || (site.is_empty() && !known(name)) {
            continue;
        }
        return Some(ProfileSplit { site, name, end, strict: true });
    }
    // « Chrome en perso ».
    for i in 1..words.len() {
        if words[i] != "en" || words[..i].iter().any(|w| LINK_WORDS.contains(w)) {
            continue;
        }
        if let Some((name, end)) = profile_name(words, i + 1)
            && name.len() <= 3
            && known(name)
        {
            return Some(ProfileSplit { site: &words[..i], name, end, strict: true });
        }
    }
    None
}

/// Chrome dans le profil nommé `profile_words` (`shown` : tel que dit, pour la bulle), sur le site
/// `site_words` (vide ou « Chrome » : page de démarrage ; site inconnu : recherche Google dans ce
/// profil, ou `Unknown` sans recherche). Profil inconnu, ou ambigu si `strict` : refus.
fn profile_command(site_words: &[&str], profile_words: &[&str], shown: &str, original: &str, r: &Resolver, strict: bool) -> QuickCommand {
    let spoken = profile_words.join(" ");
    let found = r.kb.and_then(|i| if strict { unambiguous_profile(i, &spoken) } else { i.resolve_profile(&spoken) });
    let Some(p) = found else {
        let several = strict && r.kb.is_some_and(|i| i.resolve_profile(&spoken).is_some());
        let message = if several { format!("Plusieurs profils Chrome « {shown} » : précisez lequel") } else { format!("Profil Chrome « {shown} » inconnu") };
        return QuickCommand::Refused { message };
    };
    let site = site_words.join(" ");
    let (name, url) = if site_words.is_empty() || BROWSER_NAMES.contains(&site.as_str()) {
        ("Chrome".to_string(), None)
    } else {
        // Sites seulement ; adresse : « point » dit ou écrit exigé (le mot « site » n'a pas été dit).
        match resolve_named_opts(site_words, original, true, false, r).map(|(c, _)| c) {
            Some(QuickCommand::Url { name, url }) | Some(QuickCommand::Chrome { name, url: Some(url), .. }) => (name, Some(url)),
            _ if !r.search_unknown => return QuickCommand::Unknown { name: site },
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
    let (norm, text) = core_phrase(text, true);
    let text = text.as_str();
    let mut words: Vec<&str> = norm.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() || !OPEN_VERBS.contains(&words[0]) {
        return None;
    }
    words.remove(0);
    while words.first().is_some_and(|w| OPEN_FILLERS.contains(w)) {
        words.remove(0);
    }
    // « Ouvre Chrome avec le profil X et connecte-toi sur Y » / « Ouvre Y avec le profil X et … ».
    if let Some(sp) = split_profile(&words, r) {
        if sp.end + 1 >= words.len() || !CHAIN_WORDS.contains(&words[sp.end]) {
            return None;
        }
        let rest = &words[sp.end + 1..];
        let login = login_rest(rest);
        let site_name = sp.site.join(" ");
        let browser = sp.site.is_empty() || BROWSER_NAMES.contains(&site_name.as_str());
        let target: &[&str] = match login {
            Some(z) if browser && !z.is_empty() => z,
            _ => sp.site,
        };
        let shown = sp.name.join(" ");
        let mut cmd = profile_command(target, sp.name, &shown, text, r, sp.strict);
        // Site de connexion inconnu, sans recherche Google : Chrome dans le profil, la suite ira
        // sur le site.
        if browser && matches!(cmd, QuickCommand::Unknown { .. }) {
            cmd = profile_command(&[], sp.name, &shown, text, r, sp.strict);
        }
        if matches!(cmd, QuickCommand::Refused { .. } | QuickCommand::Unknown { .. }) {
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
fn match_open(norm: &str, original: &str, r: &Resolver) -> Option<(QuickCommand, &'static str)> {
    let all: Vec<&str> = norm.split(' ').collect();
    // « Va sur Malt » : seulement un site connu.
    let go = GO_PREFIXES.iter().find(|p| all.starts_with(p));
    // « Affiche ChatGPT » : seulement si X est connu (« affiche les mails de Paul » est une tâche).
    let known_only = go.is_some() || SHOW_VERBS.contains(&all[0]);
    if !known_only && !OPEN_VERBS.contains(&all[0]) {
        return None;
    }
    let mut words: Vec<&str> = all[go.map_or(1, |p| p.len())..].to_vec();
    // `said_site` : le mot « site » a été dit (« ouvre le site X ») ; « va sur X » limite aussi
    // aux sites, mais sans permettre une adresse sans « point » (« va sur tout ça » ≠ tout.ca).
    let mut said_site = false;
    while words.first().is_some_and(|w| OPEN_FILLERS.contains(w) || (*w == "de" && (said_site || go.is_some()))) {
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
        && let Some(sp) = split_profile(&words, r)
    {
        if sp.end != words.len() {
            return None;
        }
        // Nom du profil tel que dit (accents, majuscules) : derniers mots de la phrase.
        let shown = spoken_name(original, sp.name.len(), &sp.name.join(" "));
        return Some((profile_command(sp.site, sp.name, &shown, original, r, sp.strict), "profil"));
    }
    let name = words.join(" ");
    if let Some(c) = resolve_named_opts(&words, original, said_site || go.is_some(), said_site, r) {
        return Some(c);
    }
    if known_only {
        return None;
    }
    let short = words.len() <= 3 && name.chars().count() <= 30 && !words.iter().any(|w| LINK_WORDS.contains(w));
    if said_site {
        if words.len() > 4 || words.iter().any(|w| LINK_WORDS.contains(w)) {
            return None;
        }
        if !r.search_unknown {
            return Some((QuickCommand::Unknown { name: spoken_name(original, words.len(), &name) }, "inconnu"));
        }
        // « site X » inconnu : recherche Google (le site cherché est presque toujours le premier résultat).
        let query = name.clone();
        return Some((search_command(name, &query, r), "repli"));
    }
    if !short {
        return None;
    }
    if r.start_menu_fallback {
        // Recherche du menu Démarrer avec les mots tels qu'ils ont été dits (accents, majuscules).
        return Some((QuickCommand::StartSearch { name: spoken_name(original, words.len(), &name) }, "repli"));
    }
    if !r.search_unknown {
        // Une recherche Google n'est pas l'ouverture demandée : Claude (qui a PC.md) reprend.
        return Some((QuickCommand::Unknown { name: spoken_name(original, words.len(), &name) }, "inconnu"));
    }
    Some((search_command(spoken_name(original, words.len(), &name), &name, r), "repli"))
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
    let runs = alnum_runs(original);
    let total = normalize(original).split(' ').filter(|w| !w.is_empty()).count();
    if n == 0 || runs.len() != total || n > runs.len() {
        return norm_name.to_string();
    }
    original[runs[runs.len() - n].0..runs[runs.len() - 1].1].to_string()
}

// ------------------------------------------------------------------ effet attendu (pur)

/// Effet d'un ordre simple exécuté.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effet {
    /// Effet constaté à l'écran : fenêtre du programme attendu apparue (ou changée), au premier
    /// plan. Faux : exécuté sans vérification possible (raccourci, molette, menu Démarrer).
    pub verifie: bool,
    /// Ce qui reste non vérifiable malgré la fenêtre constatée (« profil non vérifiable »).
    pub note: Option<String>,
    /// Durée de l'exécution (ShellExecute, touches).
    pub execution_ms: u64,
    /// Attente de la fenêtre.
    pub fenetre_ms: u64,
}

impl Effet {
    /// Compte rendu court : « fenêtre constatée », « fenêtre constatée, profil non vérifiable »,
    /// « non vérifié ».
    pub fn compte_rendu(&self) -> String {
        match (self.verifie, &self.note) {
            (true, Some(n)) => format!("fenêtre constatée, {n}"),
            (true, None) => "fenêtre constatée".into(),
            (false, Some(n)) => format!("non vérifié, {n}"),
            (false, None) => "non vérifié".into(),
        }
    }
}

/// Note d'une ouverture dans un profil Chrome : le profil d'une fenêtre ne se lit pas.
pub const PROFILE_UNVERIFIABLE: &str = "profil non vérifiable";

/// Navigateurs reconnus quand une adresse s'ouvre dans le navigateur par défaut.
const BROWSER_EXES: &[&str] =
    &["chrome.exe", "msedge.exe", "firefox.exe", "brave.exe", "opera.exe", "vivaldi.exe", "arc.exe", "chromium.exe", "librewolf.exe", "zen.exe"];

/// Fenêtre qu'une ouverture doit faire apparaître.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attendu {
    /// Fenêtre d'un de ces navigateurs, nouvelle ou dont le titre a changé (un nouvel onglet change
    /// le titre de sa fenêtre). `noms` : noms du site (normalisés) attendus dans le titre.
    /// `defaut` : navigateur par défaut, quand l'adresse s'y ouvre et qu'il est connu (le titre
    /// changé de la fenêtre la plus haute ne compte alors que pour lui).
    Navigateur { exes: Vec<String>, noms: Vec<String>, defaut: Option<String> },
    /// Fenêtre du programme : nom dit (normalisé), noms tirés de la cible et autres noms de la
    /// table intégrée pour la même cible (« réglages » → « parametres », titre de la fenêtre).
    Programme { nom: String, noms: Vec<String> },
}

/// Ce qu'un ordre doit faire apparaître ; `None` : rien de vérifiable (raccourci, molette, menu
/// Démarrer, fermeture). `default_browser` : exécutable du navigateur par défaut, s'il est connu.
pub fn attendu(cmd: &QuickCommand, default_browser: Option<&str>) -> Option<Attendu> {
    let site_names = |name: &str, url: &str| {
        let mut v = vec![normalize(name)];
        if let Some(h) = kb::privacy::host_of(url) {
            v.push(normalize(kb::privacy::site_key(&h).split('.').next().unwrap_or("")));
        }
        v.retain(|n| n.chars().count() >= 3);
        v.dedup();
        v
    };
    let any_browser = || {
        let mut v: Vec<String> = BROWSER_EXES.iter().map(|e| e.to_string()).collect();
        if let Some(d) = default_browser.filter(|d| !v.iter().any(|e| e.eq_ignore_ascii_case(d))) {
            v.push(d.to_string());
        }
        v
    };
    let chrome = || vec!["chrome.exe".to_string()];
    let defaut = || default_browser.map(str::to_string);
    match cmd {
        QuickCommand::Open { name, target } => {
            let nom = normalize(name);
            let stem = super::arrange::file_stem(target);
            let mut noms: Vec<String> = if stem.chars().count() >= 2 { vec![stem] } else { Vec::new() };
            // Autres noms de la même cible : la fenêtre de « réglages » s'intitule « Paramètres ».
            for (names, t) in app_table() {
                if t.eq_ignore_ascii_case(target) {
                    for n in names.iter().map(|n| n.to_string()) {
                        if n != nom && !noms.contains(&n) {
                            noms.push(n);
                        }
                    }
                }
            }
            Some(Attendu::Programme { nom, noms })
        }
        QuickCommand::Url { name, url } => Some(Attendu::Navigateur { exes: any_browser(), noms: site_names(name, url), defaut: defaut() }),
        QuickCommand::Chrome { name, url, .. } => {
            Some(Attendu::Navigateur { exes: chrome(), noms: url.as_deref().map(|u| site_names(name, u)).unwrap_or_default(), defaut: None })
        }
        QuickCommand::Search { name, profile: Some(_), .. } => Some(Attendu::Navigateur { exes: chrome(), noms: vec![normalize(name)], defaut: None }),
        QuickCommand::Search { name, .. } => Some(Attendu::Navigateur { exes: any_browser(), noms: vec![normalize(name)], defaut: defaut() }),
        _ => None,
    }
}

/// Fenêtre constatée après une ouverture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vue {
    pub hwnd: isize,
    /// Absente de la liste d'avant.
    pub nouvelle: bool,
    /// Déjà au premier plan.
    pub devant: bool,
    /// Fenêtre du programme attendu. Faux : une fenêtre est passée au premier plan, mais ni son
    /// programme ni son titre ne sont ceux attendus (dialogue de Windows, autre application…) :
    /// l'ouverture n'est alors PAS annoncée vérifiée.
    pub reconnue: bool,
}

/// Fenêtre que l'ouverture a fait apparaître, d'après les fenêtres d'avant et d'après (listes de
/// `arrange::win::list`, dans l'ordre Z) et la fenêtre au premier plan avant (`devant_avant`) et
/// après (`devant`) ; `None` : rien encore.
/// - Navigateur : fenêtre nouvelle, ou dont le titre a changé ; un titre changé ne compte que pour
///   la fenêtre au premier plan, la plus haute du navigateur par défaut (de chaque navigateur s'il
///   est inconnu), ou si le titre porte le nom du site (le titre d'une autre fenêtre peut changer
///   tout seul : compteur de messages…). `tard` : aussi la fenêtre au premier plan dont le titre,
///   inchangé, porte le nom du site (site rouvert alors qu'il était déjà affiché devant).
/// - Programme : fenêtre du programme (`arrange::window_score`) nouvelle, changée ou au premier
///   plan. `tard` (après un temps sans rien de neuf) : la fenêtre du programme déjà ouverte, même
///   derrière (l'appelant l'active).
/// - Programme, fenêtre reconnue par son titre seul (pas par son exécutable : un document, un
///   dossier ou un terminal qui porte le nom) : elle ne prouve l'ouverture que nouvelle, ou venue
///   au premier plan après l'ordre. Déjà ouverte et restée où elle était (devant ou derrière,
///   titre changé ou non) : rien d'abord, puis (`tard`) `Vue::reconnue` faux, sans activation.
/// - Programme, à défaut : une fenêtre NON reconnue venue au premier plan (nouvelle, ou, `tard`,
///   autre que celle d'avant) : `Vue::reconnue` faux, l'appelant ne l'annonce pas vérifiée.
#[allow(clippy::too_many_arguments)]
pub fn constate(
    att: &Attendu,
    avant: &[WinInfo],
    apres: &[WinInfo],
    devant_avant: Option<isize>,
    devant: Option<isize>,
    own_pid: u32,
    seuil: f64,
    tard: bool,
) -> Option<Vue> {
    let old = |w: &WinInfo| avant.iter().find(|o| o.hwnd == w.hwnd);
    let cands = || apres.iter().filter(|w| super::arrange::useful(w, own_pid, true));
    let mut best: Option<(u8, Vue)> = None;
    let mut keep = |rank: u8, w: &WinInfo, nouvelle: bool, reconnue: bool| {
        if best.is_none_or(|(r, _)| rank > r) {
            best = Some((rank, Vue { hwnd: w.hwnd, nouvelle, devant: devant == Some(w.hwnd), reconnue }));
        }
    };
    match att {
        Attendu::Navigateur { exes, noms, defaut } => {
            let mut seen: Vec<String> = Vec::new();
            for w in cands().filter(|w| exes.iter().any(|e| w.exe.eq_ignore_ascii_case(e))) {
                let exe = w.exe.to_ascii_lowercase();
                // La plus haute de son navigateur ; navigateur par défaut connu : la sienne seule.
                let top = !seen.contains(&exe) && defaut.as_ref().is_none_or(|d| d.eq_ignore_ascii_case(&exe));
                if !seen.contains(&exe) {
                    seen.push(exe);
                }
                let before = old(w);
                let nouvelle = before.is_none();
                let front = devant == Some(w.hwnd);
                let title = normalize(&w.title);
                let named = noms.iter().any(|n| super::arrange::has_words(&title, n));
                if !nouvelle && before.is_some_and(|o| o.title == w.title) {
                    // Site déjà affiché devant, rouvert : le titre final est le même.
                    if tard && front && named {
                        keep(1, w, false, true);
                    }
                    continue;
                }
                if nouvelle || front || named || top {
                    keep(if front { 4 } else if nouvelle { 3 } else if named { 2 } else { 0 }, w, nouvelle, true);
                }
            }
        }
        Attendu::Programme { nom, noms } => {
            for w in cands() {
                let before = old(w);
                let nouvelle = before.is_none();
                let changed = nouvelle || before.is_some_and(|o| o.title != w.title);
                let front = devant == Some(w.hwnd);
                let ours = super::arrange::window_score(nom, noms, w, false) >= seuil;
                // Reconnue sans son titre : par son exécutable.
                let par_programme = || super::arrange::window_score(nom, noms, &WinInfo { title: String::new(), ..w.clone() }, false) >= seuil;
                // Reconnue par son titre seul : elle ne prouve l'ouverture que si elle est nouvelle
                // ou vient de passer devant. Un titre qui change tout seul (terminal animé,
                // compteur) ou une fenêtre restée derrière ne prouvent rien.
                let prouvee = !ours || par_programme() || nouvelle || (front && devant_avant != Some(w.hwnd));
                match (ours, changed, front) {
                    (true, _, _) if !prouvee => {
                        if tard {
                            keep(1, w, false, false);
                        }
                    }
                    (true, _, true) => keep(4, w, nouvelle, true),
                    (true, true, false) => keep(3, w, nouvelle, true),
                    (true, false, false) if tard => keep(2, w, false, true),
                    (false, _, true) if nouvelle || (tard && devant_avant != Some(w.hwnd)) => keep(1, w, nouvelle, false),
                    _ => {}
                }
            }
        }
    }
    best.map(|(_, v)| v)
}

/// Note d'une ouverture dont la fenêtre n'a pas été reconnue.
pub const WINDOW_UNRECOGNISED: &str = "une fenêtre est passée au premier plan, programme non reconnu";
/// Note d'une ouverture après laquelle rien n'est apparu, la fenêtre déjà devant portant le nom
/// dans son titre sans être celle du programme.
pub const WINDOW_ALREADY_NAMED: &str = "rien de nouveau n'est apparu ; la fenêtre déjà au premier plan porte ce nom dans son titre, programme non reconnu";

/// Note d'une ouverture après laquelle rien n'est apparu, une fenêtre restée derrière portant le
/// nom dans son titre sans être celle du programme : elle n'est pas mise au premier plan.
pub const WINDOW_BEHIND_NAMED: &str = "rien de nouveau n'est apparu ; une fenêtre déjà ouverte, restée derrière, porte ce nom dans son titre, programme non reconnu";

/// Note d'une ouverture dont la fenêtre vue n'est pas reconnue : seule une fenêtre venue devant
/// après l'ordre est dite « passée au premier plan ».
pub fn note_non_reconnue(vue: &Vue, devant_avant: Option<isize>) -> &'static str {
    if devant_avant == Some(vue.hwnd) {
        WINDOW_ALREADY_NAMED
    } else if vue.devant {
        WINDOW_UNRECOGNISED
    } else {
        WINDOW_BEHIND_NAMED
    }
}

/// Règle de connexion ajoutée à la note quand la suite de la demande est une connexion.
const LOGIN_RULE: &str =
    " Connexion : seulement si la session est déjà ouverte ou si Chrome remplit lui-même les identifiants ; ne tape jamais de mot de passe.";

/// Note en tête de la phrase envoyée à Claude quand Sooavoice a déjà fait l'ouverture de « ouvre X
/// et … » : ce qui est constaté, ce qui ne l'est pas, et la règle de connexion si la suite en est
/// une. Entre crochets : un fait rapporté par Sooavoice, pas la demande de l'utilisateur.
pub fn note_prefixe(cmd: &QuickCommand, effet: &Effet, login: bool) -> String {
    let quoi = match cmd {
        QuickCommand::Chrome { name, label, url: Some(_), .. } => format!("Chrome, profil {label}, sur {name}"),
        QuickCommand::Chrome { label, .. } => format!("Chrome, profil {label}"),
        QuickCommand::Url { name, .. } => format!("{name} dans le navigateur"),
        other => other.name().unwrap_or("la fenêtre demandée").to_string(),
    };
    let regle = if login { LOGIN_RULE } else { "" };
    if !effet.verifie {
        // Rien de constaté : Claude regarde avant de rouvrir (jamais « déjà ouvert » sur parole).
        return format!("[Sooavoice a lancé l'ouverture de {quoi} : {}. Regarde l'écran avant de rouvrir ; finis la demande.{regle}]", effet.compte_rendu());
    }
    format!("[Sooavoice a déjà ouvert {quoi} : {}. Ne rouvre pas ; finis la demande.{regle}]", effet.compte_rendu())
}

/// Note en tête de la phrase envoyée à Claude quand l'ouverture de « ouvre X et … » a rendu une
/// erreur : l'ouverture a pu être lancée sans être constatée (fenêtre apparue trop tard, restée
/// derrière) ; Claude doit regarder l'écran avant de rouvrir (sinon : fenêtre en double).
pub fn note_prefixe_echec(cmd: &QuickCommand, motif: &str, login: bool) -> String {
    let quoi = cmd.name().unwrap_or("la fenêtre demandée");
    let regle = if login { LOGIN_RULE } else { "" };
    format!("[Sooavoice a tenté d'ouvrir {quoi}, sans le constater : {motif}. Regarde l'écran avant de rouvrir ; finis la demande.{regle}]")
}

/// Programme que Sooavoice sait lancer pour un nom dit (rangement : « mets X et Y côte à côte »
/// avec X pas encore ouvert).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lancement {
    pub cmd: QuickCommand,
    /// Nom de la table intégrée ou synonyme de terminal : un programme, jamais un onglet de
    /// navigateur du même nom.
    pub jamais_onglet: bool,
}

/// Programme désigné par `name` (normalisé) : synonyme de terminal, alias d'application,
/// application de la table intégrée, application de la base. `None` : pas un programme connu
/// (site, dossier, inconnu).
pub fn programme_connu(name: &str, r: &Resolver) -> Option<Lancement> {
    if super::arrange::is_terminal_name(name) {
        return Some(Lancement { cmd: QuickCommand::Open { name: name.to_string(), target: "wt.exe".into() }, jamais_onglet: true });
    }
    if let Some(a) = r.kb.and_then(|i| i.alias(name))
        && let AliasTarget::Shell(t) = &a.target
    {
        return Some(Lancement { cmd: QuickCommand::Open { name: a.name.clone(), target: t.clone() }, jamais_onglet: false });
    }
    if let Some(t) = known_app(name).filter(|t| !t.starts_with("shell:")) {
        return Some(Lancement { cmd: QuickCommand::Open { name: name.to_string(), target: t.to_string() }, jamais_onglet: true });
    }
    let e = r.kb?.resolve(name, &[Kind::App], r.threshold)?;
    Some(Lancement { cmd: QuickCommand::Open { name: e.name.clone(), target: e.target.clone() }, jamais_onglet: false })
}

// ------------------------------------------------------------------ exécution (Win32)

/// Attente au plus de la fenêtre d'une ouverture.
const WINDOW_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
const WINDOW_POLL: std::time::Duration = std::time::Duration::from_millis(100);
/// Sans fenêtre nouvelle après ce délai : la fenêtre déjà ouverte du programme est mise au premier
/// plan (application à instance unique restée derrière).
const WINDOW_LATE: std::time::Duration = std::time::Duration::from_millis(1500);
/// Une fenêtre non reconnue venue au premier plan n'est retenue (ouverture « non vérifiée »)
/// qu'après ce délai : la fenêtre du programme attendu peut encore apparaître.
const UNRECOGNISED_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
/// Temps laissé à Windows pour changer de fenêtre au premier plan après une activation.
const ACTIVATE_SETTLE: std::time::Duration = std::time::Duration::from_millis(150);

/// Exécute l'ordre simple sur CE PC, puis CONSTATE son effet pour une ouverture (application,
/// site, profil Chrome, recherche) : une fenêtre du programme attendu, nouvelle ou dont le titre a
/// changé, mise au premier plan si elle ne l'est pas. Aucune fenêtre : Err (rien n'est annoncé
/// fait). Une fenêtre venue devant mais NON reconnue (ni le programme ni le titre attendus) : Ok
/// « non vérifié », avec la note de `note_non_reconnue`. Garde-fous : bureau sécurisé (écran verrouillé, UAC) et modificateurs encore tenus.
pub fn execute(cmd: &QuickCommand) -> Result<Effet, String> {
    use super::arrange::win as awin;
    let ms = |t: std::time::Instant| t.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let t0 = std::time::Instant::now();
    let att = attendu(cmd, default_browser().as_deref());
    // Fenêtres d'avant : relevées avant d'agir.
    let _dpi = att.as_ref().map(|_| awin::DpiGuard::per_monitor());
    let avant = att.as_ref().map(|_| awin::list());
    let devant_avant = awin::foreground_hwnd();
    run(cmd)?;
    let execution_ms = ms(t0);
    let (Some(att), Some(avant)) = (att, avant) else {
        return Ok(Effet { verifie: false, note: None, execution_ms, fenetre_ms: 0 });
    };
    let t1 = std::time::Instant::now();
    let name = cmd.name().unwrap_or("la fenêtre");
    let own_pid = std::process::id();
    let vue = loop {
        std::thread::sleep(WINDOW_POLL);
        let apres = awin::list();
        let late = t1.elapsed() >= WINDOW_LATE;
        match constate(&att, &avant, &apres, devant_avant, awin::foreground_hwnd(), own_pid, kb::DEFAULT_THRESHOLD, late) {
            Some(v) if v.reconnue || t1.elapsed() >= UNRECOGNISED_WAIT => break v,
            _ => {}
        }
        if t1.elapsed() >= WINDOW_WAIT {
            return Err(format!("rien ne s'est ouvert pour {name} (aucune fenêtre en {} s)", WINDOW_WAIT.as_secs()));
        }
    };
    if !vue.reconnue {
        // Rien ne dit que c'est la bonne fenêtre : dit, jamais « vérifié », et jamais activée.
        let note = note_non_reconnue(&vue, devant_avant);
        return Ok(Effet { verifie: false, note: Some(note.to_string()), execution_ms, fenetre_ms: ms(t1) });
    }
    if !vue.devant {
        // Ouverte derrière (Windows refuse parfois le premier plan à un programme lancé par un autre).
        awin::activate(vue.hwnd);
        std::thread::sleep(ACTIVATE_SETTLE);
        if awin::foreground_hwnd() != Some(vue.hwnd) {
            return Err(format!("{name} est ouvert, mais sa fenêtre n'a pas pu passer au premier plan"));
        }
    }
    let note = matches!(cmd, QuickCommand::Chrome { .. } | QuickCommand::Search { profile: Some(_), .. }).then(|| PROFILE_UNVERIFIABLE.to_string());
    Ok(Effet { verifie: true, note, execution_ms, fenetre_ms: ms(t1) })
}

/// Lance un programme sans attendre sa fenêtre (rangement : l'appelant l'attend et la place).
pub fn launch(cmd: &QuickCommand) -> Result<(), String> {
    run(cmd)
}

/// L'ordre lui-même, sans constat. Plus aucun repli sur la recherche du menu Démarrer quand
/// `ShellExecute` échoue (elle pouvait lancer autre chose) : Err, Claude reprend.
fn run(cmd: &QuickCommand) -> Result<(), String> {
    use crate::win::foreground;
    match cmd {
        QuickCommand::Refused { message } => return Err(message.clone()),
        QuickCommand::Unknown { name } => return Err(format!("« {name} » : nom inconnu, rien n'est ouvert")),
        _ => {}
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
        QuickCommand::Open { target, .. } => win::shell_open(target),
        QuickCommand::Search { url, profile: Some(p), exe, .. } => open_chrome(p, Some(url), exe.as_deref()),
        QuickCommand::Url { url, .. } | QuickCommand::Search { url, .. } => win::shell_open(url),
        QuickCommand::Chrome { profile, url, exe, .. } => open_chrome(profile, url.as_deref(), exe.as_deref()),
        QuickCommand::StartSearch { name } => win::start_search(name),
        QuickCommand::Refused { message } => Err(message.clone()),
        QuickCommand::Unknown { name } => Err(format!("« {name} » : nom inconnu, rien n'est ouvert")),
        QuickCommand::CloseWindow { name } => win::close_foreground(name.as_deref()),
    }
}

/// Chrome dans le profil `profile` (`chrome.exe --profile-directory=…`), par `ShellExecute` (aucun
/// shell : arguments validés puis mis entre guillemets). chrome.exe introuvable : Err (ouvrir
/// l'adresse dans le navigateur par défaut ne serait pas « dans ce profil »).
fn open_chrome(profile: &str, url: Option<&str>, exe: Option<&str>) -> Result<(), String> {
    let args = kb::chrome::chrome_args(profile, url)?;
    let exe = exe.map(std::path::PathBuf::from).filter(|p| p.is_file()).or_else(kb::chrome::find_chrome_exe);
    match exe {
        Some(e) => win::shell_exec(&e.display().to_string(), &kb::chrome::command_params(&args)),
        None => Err("chrome.exe introuvable : rien n'est ouvert".into()),
    }
}

/// Exécutable du navigateur par défaut (« chrome.exe ») d'après le choix de l'utilisateur pour
/// https ; `None` s'il est illisible.
fn default_browser() -> Option<String> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER};
    let choice = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice")
        .ok()?;
    let prog_id: String = choice.get_value("ProgId").ok()?;
    let command: String = RegKey::predef(HKEY_CLASSES_ROOT).open_subkey(format!(r"{prog_id}\shell\open\command")).ok()?.get_value("").ok()?;
    exe_of_command(&command)
}

/// Nom de l'exécutable d'une ligne de commande du registre (`"C:\…\chrome.exe" --single-argument %1`).
fn exe_of_command(command: &str) -> Option<String> {
    let c = command.trim();
    let path = match c.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => {
            let lower = c.to_ascii_lowercase();
            let end = lower.find(".exe").map(|i| i + 4)?;
            c.get(..end)?
        }
    };
    let name = crate::win::foreground::exe_file_name(path).trim();
    name.to_ascii_lowercase().ends_with(".exe").then(|| name.to_string())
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
        let r = Resolver { kb: Some(&i), threshold: 0.8, start_menu_fallback: true, search_unknown: true };
        assert_eq!(match_quick_with("Ouvre Steam", &r), Some(QuickCommand::StartSearch { name: "Steam".into() }));
        // Seuil plus strict : le flou n'ouvre plus rien.
        let strict = Resolver { kb: Some(&i), threshold: 0.99, start_menu_fallback: false, search_unknown: true };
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

    // ------------------------------------------------------------ formulations, inconnus, effet

    fn sans_recherche() -> Resolver<'static> {
        Resolver::default().without_search()
    }

    #[test]
    fn politesses_retirees() {
        let cut = |t: &str| {
            let n = normalize(t);
            let w: Vec<&str> = n.split(' ').filter(|w| !w.is_empty()).collect();
            let (a, b) = sans_politesse(&w);
            w[a..b].join(" ")
        };
        assert_eq!(cut("Peux-tu ouvrir Gmail ?"), "ouvrir gmail");
        assert_eq!(cut("Est-ce que tu peux m'ouvrir Gmail s'il te plaît"), "ouvrir gmail");
        assert_eq!(cut("Tu peux ouvrir Gmail, merci"), "ouvrir gmail");
        assert_eq!(cut("S'il te plaît ouvre Gmail s'il te plaît merci"), "ouvre gmail");
        assert_eq!(cut("Ouvre Gmail"), "ouvre gmail");
        // Rien que des politesses : phrase inchangée (ce n'est pas un ordre vide).
        assert_eq!(cut("Merci"), "merci");
        assert_eq!(cut("S'il te plaît"), "s il te plait");
        let gmail = Some(QuickCommand::Url { name: "gmail".into(), url: "https://mail.google.com/".into() });
        for t in [
            "Ouvre Gmail s'il te plaît",
            "Ouvre Gmail, s'il te plaît.",
            "Ouvre-moi Gmail",
            "Peux-tu ouvrir Gmail ?",
            "Tu peux ouvrir Gmail",
            "Est-ce que tu peux ouvrir Gmail, merci",
            "Peux-tu m'ouvrir Gmail s'il te plaît ?",
            "Va sur Gmail",
            "Va sur Gmail s'il te plaît",
            "Lance Gmail",
            "Démarre Gmail",
            "Affiche-moi Gmail",
        ] {
            assert_eq!(match_quick(t), gmail, "{t}");
        }
        let calc = Some(QuickCommand::Open { name: "calculatrice".into(), target: "calc.exe".into() });
        for t in ["Démarre la calculatrice", "Lance la calculatrice s'il te plaît", "Peux-tu lancer la calculatrice ?", "Affiche-moi la calculatrice"] {
            assert_eq!(match_quick(t), calc, "{t}");
        }
        // Raccourcis : politesses simples retirées aussi.
        assert_eq!(keys("Actualise s'il te plaît"), Some("F5"));
        assert_eq!(keys("S'il te plaît, actualise"), Some("F5"));
        assert_eq!(match_quick("Défile, merci"), Some(QuickCommand::Scroll { notches: -5 }));
        assert_eq!(match_quick("Ferme la fenêtre s'il te plaît"), Some(QuickCommand::CloseWindow { name: None }));
    }

    /// « Tu peux annuler », « peux-tu fermer la fenêtre ? » : réponses ou questions pour Claude,
    /// jamais Ctrl+Z, Ctrl+V ni Alt+F4 sur la fenêtre au premier plan.
    #[test]
    fn tournures_de_question_jamais_un_raccourci() {
        for r in [Resolver::default(), sans_recherche()] {
            for t in [
                "Tu peux annuler",
                "Peux-tu annuler ?",
                "Tu peux coller",
                "Est-ce que tu peux copier ?",
                "Tu peux fermer la fenêtre",
                "Peux-tu fermer Chrome ?",
                "Tu peux valider",
                "Tu peux défiler",
                "Pourrais-tu actualiser s'il te plaît",
                "Tu peux zoomer",
            ] {
                assert_eq!(match_quick_with(t, &r), None, "« {t} »");
            }
        }
        // Les mêmes sans la tournure : toujours des ordres.
        assert_eq!(keys("Annule"), Some("Ctrl+Z"));
        assert_eq!(keys("Colle, merci"), Some("Ctrl+V"));
        assert_eq!(match_quick("Ferme la fenêtre"), Some(QuickCommand::CloseWindow { name: None }));
        // Ouvertures et recherches : la tournure reste acceptée.
        assert!(matches!(match_quick("Tu peux ouvrir Gmail"), Some(QuickCommand::Url { .. })));
        assert!(matches!(match_quick("Peux-tu chercher Spotify sur Google ?"), Some(QuickCommand::Search { .. })));
    }

    /// Les verbes ajoutés ne volent pas les phrases de Claude : seulement si X est connu.
    #[test]
    fn verbes_ajoutes_seulement_si_x_est_connu() {
        for r in [Resolver::default(), sans_recherche()] {
            for t in [
                "Va sur le site et télécharge le fichier",
                "Va sur Spotify",
                "Va sur la page des réglages",
                // Dernier mot = extension connue, sans « point » dit ni écrit : pas une adresse.
                "Va sur tout ça",
                "Va au-dessus de ça",
                "Va sur la page info",
                "Va à la ligne en dessous de ça",
                "Va sur mon app",
                "Va chercher le courrier",
                "Affiche-moi les mails de la semaine",
                "Affiche Spotify",
                "Peux-tu me dire l'heure ?",
                "Est-ce que tu peux regarder ça s'il te plaît",
                "Merci",
                "S'il te plaît",
            ] {
                assert_eq!(match_quick_with(t, &r), None, "« {t} »");
            }
        }
        // Adresse dite avec « point », écrite, ou annoncée par le mot « site » : toujours ouverte.
        for (t, u) in [
            ("Va sur lemonde.fr", "https://lemonde.fr/"),
            ("Va sur exemple point fr", "https://exemple.fr/"),
            ("Va sur le site exemple fr", "https://exemple.fr/"),
            ("Ouvre le site exemple fr", "https://exemple.fr/"),
        ] {
            match match_quick(t) {
                Some(QuickCommand::Url { url, .. }) => assert_eq!(url, u, "{t}"),
                o => panic!("{t} : {o:?}"),
            }
        }
        // « lance la recherche de … » : jamais une ouverture ni une recherche Google.
        for r in [Resolver::default(), sans_recherche()] {
            for t in ["Lance la recherche de factures dans le dossier", "Lance la recherche des factures impayées de ce mois"] {
                assert_eq!(match_quick_with(t, &r), None, "« {t} »");
            }
        }
    }

    /// Nom inconnu : recherche Google avec Freefall, `Unknown` avec Claude et `pilote-ordre`.
    #[test]
    fn nom_inconnu_sans_recherche() {
        let r = sans_recherche();
        assert_eq!(match_quick_with("Ouvre Spotify.", &r), Some(QuickCommand::Unknown { name: "Spotify".into() }));
        assert_eq!(match_quick_with("Ouvre Spotify s'il te plaît", &r), Some(QuickCommand::Unknown { name: "Spotify".into() }));
        assert_eq!(match_quick_with("Ouvre le site de la SNCF", &r), Some(QuickCommand::Unknown { name: "SNCF".into() }));
        assert!(matches!(match_quick("Ouvre Spotify."), Some(QuickCommand::Search { .. })));
        // Connu : inchangé.
        assert!(matches!(match_quick_with("Ouvre Gmail", &r), Some(QuickCommand::Url { .. })));
        assert!(matches!(match_quick_with("Ouvre lemonde.fr", &r), Some(QuickCommand::Url { .. })));
        // Le menu Démarrer, s'il est demandé par le réglage, reste le repli.
        let start = Resolver { start_menu_fallback: true, search_unknown: false, ..Default::default() };
        assert!(matches!(match_quick_with("Ouvre Spotify", &start), Some(QuickCommand::StartSearch { .. })));
        let u = QuickCommand::Unknown { name: "Spotify".into() };
        assert_eq!((u.kind(), u.name(), u.learn_key()), ("nom inconnu", Some("Spotify"), None));
        assert_eq!(u.describe(), "nom inconnu « Spotify »");
        // « ouvre X et … » avec X inconnu : rien à ouvrir d'abord.
        assert_eq!(open_prefix_with("Ouvre Spotify et mets de la musique", &r), None);
        // Réglages : Claude ne cherche pas, Freefall cherche.
        let mut s = crate::types::PilotSettings::default();
        s.cerveau = crate::types::PilotBrain::Claude;
        assert!(!Resolver::new(None, &s).search_unknown);
        s.cerveau = crate::types::PilotBrain::Freefall;
        assert!(Resolver::new(None, &s).search_unknown);
    }

    #[test]
    fn recherche_explicite() {
        for r in [Resolver::default(), sans_recherche()] {
            for (t, q) in [
                ("Cherche la météo à Paris sur Google", "la meteo a paris"),
                ("Recherche-moi une souris sans fil sur internet.", "une souris sans fil"),
                ("Peux-tu chercher Spotify sur le web ?", "spotify"),
            ] {
                match match_quick_with(t, &r) {
                    Some(QuickCommand::Search { url, .. }) => assert_eq!(url, google_url(q), "{t}"),
                    o => panic!("{t} : {o:?}"),
                }
                assert_eq!(resolution(t, &r), "recherche", "{t}");
            }
            // Sans « sur Google », avec une suite, trop long : une tâche.
            for t in [
                "Cherche mes factures",
                "Cherche la météo sur Google et lis-la moi",
                "Cherche sur Google",
                "Cherche un deux trois quatre cinq six sept huit neuf sur Google",
            ] {
                assert_eq!(match_quick_with(t, &r), None, "« {t} »");
            }
        }
    }

    #[test]
    fn source_de_la_resolution() {
        let mut i = sample();
        i.set_alias(Alias { key: "crm".into(), name: "mon CRM".into(), target: AliasTarget::Site("https://app.exemple.fr/".into()), label: "app.exemple.fr".into() });
        let r = with(&i);
        assert_eq!(resolution("Ouvre mon CRM", &r), "alias");
        assert_eq!(resolution("Ouvre la calculatrice", &r), "table");
        assert_eq!(resolution("Ouvre Affinity", &r), "base");
        assert_eq!(resolution("Ouvre lemonde.fr", &Resolver::default()), "adresse");
        assert_eq!(resolution("Ouvre Chrome avec le profil Travail", &r), "profil");
        assert_eq!(resolution("Ouvre Zorglub", &r), "repli");
        assert_eq!(resolution("Ouvre Zorglub", &r.without_search()), "inconnu");
        for t in ["Défile", "Copie", "Ferme Chrome", "Raconte-moi une histoire", ""] {
            assert_eq!(resolution(t, &r), "-", "{t}");
        }
    }

    /// « Chrome profil X », « en X », « avec le compte X » : seulement si UN profil est désigné.
    #[test]
    fn profils_formes_courtes() {
        let i = sample();
        let q = |t: &str| match_quick_with(t, &with(&i));
        for t in ["Ouvre Chrome profil Travail", "Ouvre Chrome en Travail", "Ouvre Chrome avec le compte Travail", "Ouvre le profil Travail", "Lance Chrome profil travail s'il te plaît"] {
            assert!(chrome("Profile 5", None)(&q(t).unwrap_or_else(|| panic!("{t}"))), "{t} : {:?}", q(t));
        }
        for t in ["Ouvre Gmail profil Travail", "Ouvre Gmail en Travail", "Ouvre Gmail avec le compte Travail"] {
            assert!(chrome("Profile 5", Some("https://mail.google.com/"))(&q(t).unwrap_or_else(|| panic!("{t}"))), "{t} : {:?}", q(t));
        }
        // Deux profils du même nom : refus, jamais le plus visité des deux.
        for t in ["Ouvre Chrome profil Sooatek", "Ouvre Chrome avec le compte Sooatek"] {
            match q(t) {
                Some(QuickCommand::Refused { message }) => assert!(message.starts_with("Plusieurs profils Chrome"), "{t} : {message}"),
                o => panic!("{t} : {o:?}"),
            }
        }
        // Compte inconnu : refus dit.
        match q("Ouvre Gmail avec le compte Zorglub") {
            Some(QuickCommand::Refused { message }) => assert_eq!(message, "Profil Chrome « Zorglub » inconnu"),
            o => panic!("{o:?}"),
        }
        // « en X », « profil X » sans profil connu : autre chose qu'un profil.
        for t in ["Ouvre Word en plein écran", "Ouvre le profil d'un collègue"] {
            assert!(!matches!(q(t), Some(QuickCommand::Chrome { .. } | QuickCommand::Refused { .. })), "{t} : {:?}", q(t));
        }
        // Sans base : aucune de ces formes n'est un profil.
        assert!(!matches!(match_quick("Ouvre Chrome en Travail"), Some(QuickCommand::Chrome { .. } | QuickCommand::Refused { .. })));
    }

    fn fen(hwnd: isize, exe: &str, title: &str) -> WinInfo {
        let r = crate::pilot::arrange::Rect::new(100, 100, 1100, 800);
        WinInfo { hwnd, pid: hwnd as u32 + 1000, exe: exe.into(), title: title.into(), class: "AppWindow".into(), visible: true, rect: r, frame: r, normal: r, monitor: 1, ..Default::default() }
    }

    #[test]
    fn fenetre_attendue() {
        let calc = QuickCommand::Open { name: "calculatrice".into(), target: "calc.exe".into() };
        assert_eq!(attendu(&calc, None), Some(Attendu::Programme { nom: "calculatrice".into(), noms: vec!["calc".into(), "calculette".into()] }));
        // Autres noms de la même cible : la fenêtre de « réglages » s'intitule « Paramètres ».
        let reglages = QuickCommand::Open { name: "reglages".into(), target: "ms-settings:".into() };
        match attendu(&reglages, None) {
            Some(Attendu::Programme { nom, noms }) => assert!(nom == "reglages" && noms.contains(&"parametres".to_string()) && !noms.contains(&nom), "{noms:?}"),
            o => panic!("{o:?}"),
        }
        let gmail = QuickCommand::Url { name: "gmail".into(), url: "https://mail.google.com/".into() };
        match attendu(&gmail, Some("monnavigateur.exe")) {
            Some(Attendu::Navigateur { exes, noms, defaut }) => {
                assert_eq!(defaut.as_deref(), Some("monnavigateur.exe"));
                assert!(exes.contains(&"chrome.exe".to_string()) && exes.contains(&"msedge.exe".to_string()) && exes.contains(&"monnavigateur.exe".to_string()));
                assert!(noms.contains(&"gmail".to_string()), "{noms:?}");
            }
            o => panic!("{o:?}"),
        }
        // Profil Chrome : Chrome seulement, jamais « n'importe quel navigateur ».
        let profil = QuickCommand::Chrome { name: "Chrome".into(), profile: "Profile 5".into(), label: "Travail".into(), url: None, exe: None };
        assert_eq!(attendu(&profil, Some("firefox.exe")), Some(Attendu::Navigateur { exes: vec!["chrome.exe".into()], noms: vec![], defaut: None }));
        let cherche = QuickCommand::Search { name: "Spotify".into(), url: google_url("spotify"), profile: Some("Default".into()), exe: None };
        assert!(matches!(attendu(&cherche, None), Some(Attendu::Navigateur { exes, .. }) if exes == vec!["chrome.exe".to_string()]));
        // Rien à constater : raccourci, molette, menu Démarrer, fermeture, refus.
        for c in [
            QuickCommand::Scroll { notches: 5 },
            QuickCommand::StartSearch { name: "x".into() },
            QuickCommand::CloseWindow { name: None },
            QuickCommand::Refused { message: "non".into() },
            QuickCommand::Unknown { name: "x".into() },
            match_quick("Copie").unwrap(),
        ] {
            assert_eq!(attendu(&c, None), None, "{c:?}");
        }
    }

    #[test]
    fn fenetre_constatee_navigateur() {
        let att = Attendu::Navigateur { exes: vec!["chrome.exe".into(), "msedge.exe".into()], noms: vec!["gmail".into()], defaut: None };
        let see = |avant: &[WinInfo], apres: &[WinInfo], devant: Option<isize>| constate(&att, avant, apres, None, devant, 42, 0.8, false);
        let a = fen(1, "chrome.exe", "Nouvel onglet - Google Chrome");
        let b = fen(2, "chrome.exe", "Actualités - Google Chrome");
        let pad = fen(3, "Notepad.exe", "Sans titre - Bloc-notes");
        let avant = vec![pad.clone(), a.clone(), b.clone()];
        // Rien n'a changé : rien n'est constaté (jamais « ouvert » parce que Chrome existe déjà).
        assert_eq!(see(&avant, &avant, Some(3)), None);
        assert_eq!(see(&avant, &avant, Some(1)), None, "Chrome devant mais titre inchangé");
        // Nouvel onglet dans la fenêtre existante : son titre change, elle passe devant.
        let a2 = fen(1, "chrome.exe", "Boîte de réception - Gmail - Google Chrome");
        assert_eq!(see(&avant, &[a2.clone(), pad.clone(), b.clone()], Some(1)), Some(Vue { hwnd: 1, nouvelle: false, devant: true, reconnue: true }));
        // Titre changé, restée derrière : constatée, à mettre devant.
        assert_eq!(see(&avant, &[pad.clone(), a2.clone(), b.clone()], Some(3)), Some(Vue { hwnd: 1, nouvelle: false, devant: false, reconnue: true }));
        // Nouvelle fenêtre.
        let n = fen(9, "chrome.exe", "Sans titre - Google Chrome");
        assert_eq!(see(&avant, &[n.clone(), pad.clone(), a.clone(), b.clone()], Some(9)), Some(Vue { hwnd: 9, nouvelle: true, devant: true, reconnue: true }));
        assert_eq!(see(&avant, &[pad.clone(), a.clone(), b.clone(), n.clone()], Some(3)), Some(Vue { hwnd: 9, nouvelle: true, devant: false, reconnue: true }));
        // Le titre d'une AUTRE fenêtre du navigateur (ni la plus haute, ni devant, sans le nom du
        // site) change tout seul : ce n'est pas l'ouverture.
        let b2 = fen(2, "chrome.exe", "(3) Actualités - Google Chrome");
        assert_eq!(see(&avant, &[pad.clone(), a.clone(), b2], Some(3)), None);
        // … mais avec le nom du site dans le titre, oui.
        let b3 = fen(2, "chrome.exe", "Gmail - Google Chrome");
        assert_eq!(see(&avant, &[pad.clone(), a.clone(), b3], Some(3)).map(|v| v.hwnd), Some(2));
        // Fenêtre nouvelle d'un programme qui n'est pas un navigateur, fenêtre de Sooavoice : non.
        assert_eq!(see(&avant, &[fen(8, "Notepad.exe", "Gmail.txt - Bloc-notes"), pad.clone(), a.clone(), b.clone()], Some(8)), None);
        assert_eq!(see(&avant, &[WinInfo { pid: 42, ..n.clone() }, pad.clone(), a.clone(), b.clone()], Some(9)), None);
        // Navigateur par défaut connu : le titre de la fenêtre la plus haute d'un AUTRE navigateur
        // qui change tout seul (minuteur, compteur) n'est pas l'ouverture ; celui du navigateur par
        // défaut, oui.
        let edge = fen(4, "msedge.exe", "Réunion 12:01 - Edge");
        let edge2 = fen(4, "msedge.exe", "Réunion 12:02 - Edge");
        let avant2 = vec![pad.clone(), edge.clone(), a.clone()];
        let apres2 = vec![pad.clone(), edge2, a.clone()];
        let par = |d: Option<&str>| Attendu::Navigateur { exes: vec!["chrome.exe".into(), "msedge.exe".into()], noms: vec!["gmail".into()], defaut: d.map(str::to_string) };
        assert_eq!(constate(&par(Some("chrome.exe")), &avant2, &apres2, Some(3), Some(3), 42, 0.8, false), None);
        assert_eq!(constate(&par(Some("MSEdge.exe")), &avant2, &apres2, Some(3), Some(3), 42, 0.8, false).map(|v| v.hwnd), Some(4));
        assert_eq!(constate(&par(None), &avant2, &apres2, Some(3), Some(3), 42, 0.8, false).map(|v| v.hwnd), Some(4));
        // Site déjà affiché devant et rouvert (titre final identique) : constaté seulement « tard »,
        // et seulement si le titre porte le nom du site et que la fenêtre est devant.
        let g = fen(1, "chrome.exe", "Boîte de réception - Gmail - Google Chrome");
        let deja = vec![g.clone(), pad.clone()];
        assert_eq!(constate(&att, &deja, &deja, Some(1), Some(1), 42, 0.8, false), None);
        assert_eq!(constate(&att, &deja, &deja, Some(1), Some(1), 42, 0.8, true), Some(Vue { hwnd: 1, nouvelle: false, devant: true, reconnue: true }));
        let derriere = vec![pad.clone(), g];
        assert_eq!(constate(&att, &derriere, &derriere, Some(3), Some(3), 42, 0.8, true), None);
        let autre = vec![a, pad];
        assert_eq!(constate(&att, &autre, &autre, Some(1), Some(1), 42, 0.8, true), None, "titre sans le nom du site");
    }

    #[test]
    fn fenetre_constatee_programme() {
        let att = Attendu::Programme { nom: "bloc notes".into(), noms: vec!["notepad".into()] };
        let see = |avant: &[WinInfo], apres: &[WinInfo], devant: Option<isize>, tard: bool| constate(&att, avant, apres, Some(1), devant, 42, 0.8, tard);
        let chrome = fen(1, "chrome.exe", "Page - Google Chrome");
        let avant = vec![chrome.clone()];
        let pad = fen(5, "Notepad.exe", "Sans titre - Bloc-notes");
        // Rien encore.
        assert_eq!(see(&avant, &avant, Some(1), false), None);
        assert_eq!(see(&avant, &avant, Some(1), true), None);
        // Fenêtre du programme apparue, devant ou derrière.
        assert_eq!(see(&avant, &[pad.clone(), chrome.clone()], Some(5), false), Some(Vue { hwnd: 5, nouvelle: true, devant: true, reconnue: true }));
        assert_eq!(see(&avant, &[chrome.clone(), pad.clone()], Some(1), false), Some(Vue { hwnd: 5, nouvelle: true, devant: false, reconnue: true }));
        // Programme à instance unique déjà ouvert derrière : d'abord rien, puis (tard) sa fenêtre à
        // mettre devant.
        let deja = vec![chrome.clone(), pad.clone()];
        assert_eq!(see(&deja, &deja, Some(1), false), None);
        assert_eq!(see(&deja, &deja, Some(1), true), Some(Vue { hwnd: 5, nouvelle: false, devant: false, reconnue: true }));
        // Déjà ouvert et passé devant.
        assert_eq!(see(&deja, &[pad.clone(), chrome.clone()], Some(5), false), Some(Vue { hwnd: 5, nouvelle: false, devant: true, reconnue: true }));
        // Fenêtre nouvelle d'un autre nom venue devant (dialogue de Windows, autre application) :
        // vue, mais NON reconnue (l'ouverture ne sera pas dite vérifiée) ; nouvelle mais derrière : non.
        let autre = fen(7, "editeur.exe", "Éditeur");
        assert_eq!(see(&avant, &[autre.clone(), chrome.clone()], Some(7), false), Some(Vue { hwnd: 7, nouvelle: true, devant: true, reconnue: false }));
        assert_eq!(see(&avant, &[chrome.clone(), autre.clone()], Some(1), false), None);
        // Fenêtre déjà ouverte, d'un autre nom, passée devant : rien d'abord, puis (tard) vue, non
        // reconnue ; restée devant depuis le début : jamais.
        let ouverte = vec![chrome.clone(), autre.clone()];
        let passee = [autre.clone(), chrome.clone()];
        assert_eq!(see(&ouverte, &passee, Some(7), false), None);
        assert_eq!(see(&ouverte, &passee, Some(7), true), Some(Vue { hwnd: 7, nouvelle: false, devant: true, reconnue: false }));
        assert_eq!(constate(&att, &passee, &passee, Some(7), Some(7), 42, 0.8, true), None, "déjà devant avant l'ordre");
        // Fenêtre d'un autre programme, déjà devant avant l'ordre, dont le titre porte le nom :
        // pas une preuve de l'ouverture. Rien d'abord, puis (tard) vue, NON reconnue.
        let doc = fen(8, "editeur.exe", "Bloc notes de réunion - Éditeur");
        let titre = vec![doc.clone(), chrome.clone()];
        assert_eq!(constate(&att, &titre, &titre, Some(8), Some(8), 42, 0.8, false), None);
        assert_eq!(constate(&att, &titre, &titre, Some(8), Some(8), 42, 0.8, true), Some(Vue { hwnd: 8, nouvelle: false, devant: true, reconnue: false }));
        assert_eq!(note_non_reconnue(&Vue { hwnd: 8, nouvelle: false, devant: true, reconnue: false }, Some(8)), WINDOW_ALREADY_NAMED);
        // La même dont le titre change tout seul pendant l'attente (terminal animé) : pareil,
        // devant comme derrière ; jamais reconnue, jamais dite « passée au premier plan ».
        let doc2 = fen(8, "editeur.exe", "* Bloc notes de réunion - Éditeur");
        let anime = [doc2.clone(), chrome.clone()];
        assert_eq!(constate(&att, &titre, &anime, Some(8), Some(8), 42, 0.8, false), None);
        assert_eq!(constate(&att, &titre, &anime, Some(8), Some(8), 42, 0.8, true), Some(Vue { hwnd: 8, nouvelle: false, devant: true, reconnue: false }));
        let dessous = vec![chrome.clone(), doc.clone()];
        let dessous_anime = [chrome.clone(), doc2.clone()];
        assert_eq!(see(&dessous, &dessous_anime, Some(1), false), None);
        let vue = see(&dessous, &dessous_anime, Some(1), true);
        assert_eq!(vue, Some(Vue { hwnd: 8, nouvelle: false, devant: false, reconnue: false }));
        assert_eq!(note_non_reconnue(&vue.unwrap(), Some(1)), WINDOW_BEHIND_NAMED);
        // Restée derrière et immobile, le programme ne démarrant pas : non reconnue (pas activée).
        assert_eq!(see(&dessous, &dessous, Some(1), false), None);
        assert_eq!(see(&dessous, &dessous, Some(1), true), Some(Vue { hwnd: 8, nouvelle: false, devant: false, reconnue: false }));
        // Fenêtre au titre seul, nouvelle, ou déjà ouverte et venue devant après l'ordre : reconnue.
        assert_eq!(see(&avant, &[chrome.clone(), doc.clone()], Some(1), false), Some(Vue { hwnd: 8, nouvelle: true, devant: false, reconnue: true }));
        assert_eq!(see(&dessous, &[doc.clone(), chrome.clone()], Some(8), false), Some(Vue { hwnd: 8, nouvelle: false, devant: true, reconnue: true }));
        // Une fenêtre non reconnue venue devant garde sa note.
        assert_eq!(note_non_reconnue(&Vue { hwnd: 7, nouvelle: true, devant: true, reconnue: false }, Some(1)), WINDOW_UNRECOGNISED);
        // Le programme, apparu derrière elle, l'emporte.
        let avec = [doc.clone(), pad.clone(), chrome.clone()];
        assert_eq!(constate(&att, &titre, &avec, Some(8), Some(8), 42, 0.8, true), Some(Vue { hwnd: 5, nouvelle: true, devant: false, reconnue: true }));
        // Le programme lui-même, déjà devant avant l'ordre : reconnu par son exécutable.
        let devant = vec![pad.clone(), chrome.clone()];
        assert_eq!(constate(&att, &devant, &devant, Some(5), Some(5), 42, 0.8, false), Some(Vue { hwnd: 5, nouvelle: false, devant: true, reconnue: true }));
        // La fenêtre du programme l'emporte sur une autre fenêtre nouvelle.
        let both = [fen(7, "x.exe", "Autre"), pad, chrome.clone()];
        assert_eq!(see(&avant, &both, Some(5), false).map(|v| v.hwnd), Some(5));
        // « Réglages » : la fenêtre s'intitule « Paramètres » (autre nom de la même cible).
        let att = attendu(&QuickCommand::Open { name: "reglages".into(), target: "ms-settings:".into() }, None).unwrap();
        let param = fen(6, "ApplicationFrameHost.exe", "Paramètres");
        let v = constate(&att, &[chrome.clone(), param.clone()], &[param, chrome], Some(1), Some(6), 42, 0.8, false);
        assert_eq!(v, Some(Vue { hwnd: 6, nouvelle: false, devant: true, reconnue: true }));
    }

    #[test]
    fn compte_rendu_et_note_pour_claude() {
        let vu = Effet { verifie: true, ..Default::default() };
        assert_eq!(vu.compte_rendu(), "fenêtre constatée");
        assert_eq!(Effet::default().compte_rendu(), "non vérifié");
        let profil = Effet { verifie: true, note: Some(PROFILE_UNVERIFIABLE.into()), ..Default::default() };
        assert_eq!(profil.compte_rendu(), "fenêtre constatée, profil non vérifiable");
        let cmd = QuickCommand::Chrome { name: "gmail".into(), profile: "Profile 5".into(), label: "Travail".into(), url: Some("https://mail.google.com/".into()), exe: None };
        assert_eq!(
            note_prefixe(&cmd, &profil, false),
            "[Sooavoice a déjà ouvert Chrome, profil Travail, sur gmail : fenêtre constatée, profil non vérifiable. Ne rouvre pas ; finis la demande.]"
        );
        let calc = QuickCommand::Open { name: "calculatrice".into(), target: "calc.exe".into() };
        assert_eq!(note_prefixe(&calc, &vu, false), "[Sooavoice a déjà ouvert calculatrice : fenêtre constatée. Ne rouvre pas ; finis la demande.]");
        // Jamais l'adresse dans la note ; « non vérifié » dit quand rien n'a été constaté.
        let site = QuickCommand::Url { name: "gmail".into(), url: "https://mail.google.com/".into() };
        let n = note_prefixe(&site, &Effet::default(), true);
        assert!(n.starts_with("[Sooavoice a lancé l'ouverture de gmail dans le navigateur : non vérifié. Regarde l'écran avant de rouvrir") && n.ends_with(']'), "{n}");
        assert!(!n.contains("a déjà ouvert") && !n.contains("Ne rouvre pas"), "{n}");
        assert!(!n.contains("http"), "{n}");
        // Suite de connexion : la règle du mot de passe.
        assert!(n.contains("ne tape jamais de mot de passe") && n.contains("session est déjà ouverte"), "{n}");
        assert!(!note_prefixe(&site, &vu, false).contains("mot de passe"));
        // Ouverture en erreur : tentée, non constatée, avec le motif ; jamais « déjà ouvert ».
        let e = note_prefixe_echec(&site, "rien ne s'est ouvert pour gmail (aucune fenêtre en 5 s)", false);
        assert_eq!(e, "[Sooavoice a tenté d'ouvrir gmail, sans le constater : rien ne s'est ouvert pour gmail (aucune fenêtre en 5 s). Regarde l'écran avant de rouvrir ; finis la demande.]");
        assert!(!e.contains("http") && note_prefixe_echec(&site, "x", true).contains("ne tape jamais de mot de passe"));
    }

    #[test]
    fn executable_du_navigateur_par_defaut() {
        assert_eq!(exe_of_command(r#""C:\Program Files\Nav\Application\chrome.exe" --single-argument %1"#), Some("chrome.exe".into()));
        assert_eq!(exe_of_command(r#"C:\Program Files\Autre Nav\firefox.exe -osint -url "%1""#), Some("firefox.exe".into()));
        assert_eq!(exe_of_command(r#""C:\Nav\msedge.exe""#), Some("msedge.exe".into()));
        assert_eq!(exe_of_command(""), None);
        assert_eq!(exe_of_command("rundll32 url.dll,FileProtocolHandler %1"), None);
        // Lecture du registre de CE PC (lecture seule, rien d'affiché) : un nom de programme ou rien.
        if let Some(b) = default_browser() {
            assert!(b.to_ascii_lowercase().ends_with(".exe") && !b.contains(['\\', '/', '"']), "forme inattendue");
        }
    }

    /// Sur le vrai bureau (jamais lancé par la suite ordinaire) : la calculatrice s'ouvre, sa
    /// fenêtre est constatée au premier plan.
    #[test]
    #[ignore = "vrai bureau : ouvre la calculatrice"]
    fn ouverture_constatee_en_vrai() {
        let e = execute(&match_quick("Ouvre la calculatrice").unwrap()).expect("ouverture");
        assert!(e.verifie && e.note.is_none(), "{e:?}");
    }

    /// Sur le vrai bureau : « ouvre les réglages » avec Paramètres déjà ouvert derrière une autre
    /// fenêtre doit rendre un effet constaté (fenêtre « Paramètres » reconnue par l'autre nom de la
    /// table), pas « rien ne s'est ouvert ».
    #[test]
    #[ignore = "vrai bureau : ouvre les paramètres de Windows"]
    fn reglages_constates_en_vrai() {
        let e = execute(&match_quick("Ouvre les réglages").unwrap()).expect("ouverture");
        assert!(e.verifie, "{e:?}");
    }

    /// Sur le vrai bureau : un site de la table dans le navigateur par défaut ; la fenêtre du
    /// navigateur (nouvelle ou au titre changé) est constatée au premier plan.
    #[test]
    #[ignore = "vrai bureau : ouvre un site dans le navigateur"]
    fn site_constate_en_vrai() {
        let cmd = QuickCommand::Url { name: "wikipedia".into(), url: "https://fr.wikipedia.org/".into() };
        let e = execute(&cmd).expect("ouverture");
        assert!(e.verifie, "{e:?}");
    }
}

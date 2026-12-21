//! Rangement des fenêtres et des onglets à la voix
//! (docs/superpowers/specs/2026-12-18-pilote-rangement-fenetres-design.md).
//!
//! Ordres rapides, sans modèle ni Freefall, reconnus sur la phrase entière :
//! - « range l'écran », « organise les fenêtres », « mosaïque » : disposition « principale + pile »
//!   sur l'écran de la fenêtre active (la fenêtre active à gauche sur 60 % de la largeur, les
//!   3 suivantes dans l'ordre Z empilées à droite, les autres fenêtres utiles réduites) ;
//! - « mets X et Y côte à côte », « X, Y et Z en colonnes », « mets X à gauche et Y à droite » :
//!   seules les fenêtres nommées sont placées (colonnes égales), les autres utiles sont réduites ;
//!   X est un programme, un titre ou un onglet de Chrome / Edge (un onglet est d'abord DÉTACHÉ dans
//!   sa propre fenêtre par le menu de l'onglet : jamais fermé puis rouvert) ;
//!   X pas encore ouvert mais connu comme programme (table des ordres simples, base) est lancé
//!   d'abord ; « le terminal », « la console », « PowerShell » désignent une fenêtre de terminal,
//!   de préférence une autre que celle de la conversation Claude du pilote ;
//! - « va sur l'onglet X » : l'onglet est sélectionné (UI Automation) et sa fenêtre affichée ;
//! - « annule le rangement », « remets comme avant » : position, taille et état de chaque fenêtre
//!   touchée par le dernier rangement (un seul niveau), relus après coup.
//!
//! Après un rangement appliqué, les fenêtres sont RELUES : chaque fenêtre nommée doit être
//! visible, à sa place, sur le bon écran et non recouverte ; sinon l'ordre rend une erreur qui dit
//! laquelle n'y est pas (jamais « fait » sur la foi du plan).
//!
//! Ce fichier est PUR (analyse des phrases, filtre des fenêtres utiles, rectangles, choix des
//! fenêtres et des onglets, plan, constat) : testé sans fenêtre. `win` (Win32) et `tabs` (UI Automation)
//! agissent ; `execute` les enchaîne.

pub mod tabs;
pub mod win;

use std::time::{Duration, Instant};

use super::kb::{self, Index, Kind};
use crate::voicecmd::normalize;

// ------------------------------------------------------------------ ordres

/// Disposition d'une liste de fenêtres nommées.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// « côte à côte », « en colonnes » : colonnes égales, dans l'ordre dit.
    Columns,
    /// « X à gauche et Y à droite » : deux colonnes égales.
    LeftRight,
}

/// Fenêtre ou onglet désigné à la voix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Nom normalisé (sans article : « la fenêtre de Word » → « word »).
    pub name: String,
    /// Nom pour la bulle (« Word »).
    pub spoken: String,
    /// « l'onglet X » : seulement un onglet de navigateur.
    pub tab: bool,
}

/// Ordre de rangement reconnu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrangeOrder {
    /// Mosaïque « principale + pile ».
    Tile,
    /// Disposition nommée.
    Named { targets: Vec<Target>, layout: Layout },
    /// « Va sur l'onglet X ».
    GoTab { target: Target },
    /// Annule le dernier rangement.
    Undo,
}

impl ArrangeOrder {
    /// Type de l'ordre, pour le journal (jamais les noms dits).
    pub fn kind(&self) -> &'static str {
        match self {
            ArrangeOrder::Tile => "mosaïque",
            ArrangeOrder::Named { layout: Layout::Columns, .. } => "colonnes",
            ArrangeOrder::Named { layout: Layout::LeftRight, .. } => "gauche et droite",
            ArrangeOrder::GoTab { .. } => "onglet",
            ArrangeOrder::Undo => "annulation",
        }
    }

    /// Nombre de fenêtres ou d'onglets nommés.
    pub fn target_count(&self) -> usize {
        match self {
            ArrangeOrder::Named { targets, .. } => targets.len(),
            ArrangeOrder::GoTab { .. } => 1,
            _ => 0,
        }
    }

    /// Description pour l'historique et l'essai (noms dits, jamais de titre de fenêtre).
    pub fn describe(&self) -> String {
        match self {
            ArrangeOrder::Tile => "mosaïque des fenêtres".into(),
            ArrangeOrder::Named { targets, layout } => {
                let names: Vec<&str> = targets.iter().map(|t| t.spoken.as_str()).collect();
                match layout {
                    Layout::Columns => format!("colonnes : {}", names.join(" | ")),
                    Layout::LeftRight => format!("gauche / droite : {}", names.join(" | ")),
                }
            }
            ArrangeOrder::GoTab { target } => format!("onglet {}", target.spoken),
            ArrangeOrder::Undo => "annule le rangement".into(),
        }
    }
}

/// Phrases de la mosaïque (normalisées, phrase entière).
const TILE_PHRASES: &[&str] = &[
    "range l ecran",
    "range mon ecran",
    "range ecran",
    "range le bureau",
    "range les fenetres",
    "range mes fenetres",
    "range moi l ecran",
    "range moi les fenetres",
    "organise les fenetres",
    "organise mes fenetres",
    "organise l ecran",
    "organise mon ecran",
    "reorganise les fenetres",
    "reorganise mes fenetres",
    "reorganise l ecran",
    "reorganise mon ecran",
    "mosaique",
    "en mosaique",
    "fenetres en mosaique",
    "mosaique des fenetres",
    "mets les fenetres en mosaique",
    "dispose les fenetres en mosaique",
    "affiche les fenetres en mosaique",
];

/// Phrases d'annulation (normalisées, phrase entière).
const UNDO_PHRASES: &[&str] = &[
    "annule le rangement",
    "annuler le rangement",
    "annule la mosaique",
    "annule la disposition",
    "remets comme avant",
    "remet comme avant",
    "remets les fenetres comme avant",
    "remets mes fenetres comme avant",
    "remets tout comme avant",
    "reviens comme avant",
];

/// Débuts de « va sur l'onglet X ».
const TAB_PREFIXES: &[&str] = &[
    "va sur l onglet",
    "va a l onglet",
    "va dans l onglet",
    "vas sur l onglet",
    "passe sur l onglet",
    "passe a l onglet",
    "bascule sur l onglet",
    "affiche l onglet",
    "montre l onglet",
    "montre moi l onglet",
    "ouvre l onglet",
    "retourne sur l onglet",
    "reviens sur l onglet",
];

/// Verbes en tête d'une disposition nommée (facultatifs : « Word et Excel côte à côte »).
const NAMED_VERBS: &[&str] = &[
    "mets", "met", "mettre", "mettez", "place", "places", "placer", "placez", "dispose", "disposer", "affiche", "afficher", "range", "ranger",
    "organise", "organiser",
];

/// Verbes exigés pour « X à gauche et Y à droite ».
const PLACE_VERBS: &[&str] = &["mets", "met", "mettre", "mettez", "place", "places", "placer", "placez", "dispose", "disposer"];

/// Marques d'une disposition en colonnes, en fin de phrase ou juste après le verbe. Les plus
/// longues d'abord (« en côte à côte » avant « côte à côte »).
const COLUMN_ENDS: &[&str] = &[
    "l un a cote de l autre",
    "l une a cote de l autre",
    "en cote a cote",
    "en cotes a cotes",
    "cote a cote",
    "cotes a cotes",
    "cote a cotes",
    "cotes a cote",
    "cote cote",
    "en colonnes",
    "en colonne",
    "en deux colonnes",
    "en trois colonnes",
    "en quatre colonnes",
    "en 2 colonnes",
    "en 3 colonnes",
    "en 4 colonnes",
];

/// Articles retirés en tête d'un nom.
const NAME_FILLERS: &[&str] = &["le", "la", "les", "l", "mon", "ma", "mes", "ce", "cet", "cette", "un", "une"];

/// Dernier mot impossible pour un nom : mot de liaison ou article (« mets Word et côte à côte »,
/// phrase coupée). Dans le doute, la phrase n'est pas un ordre de rangement (elle part à Claude).
const NAME_ENDS_REFUSED: &[&str] = &[
    "et", "ou", "de", "du", "des", "d", "a", "au", "aux", "en", "sur", "dans", "avec", "pour", "par", "puis", "ensuite", "que", "qui",
    "sans", "chez", "vers", "le", "la", "les", "l", "un", "une", "mon", "ma", "mes", "ce", "cet", "cette", "est", "sont",
];

/// Mots qui enchaînent une autre demande : jamais dans un nom.
const NAME_CHAIN_WORDS: &[&str] = &["puis", "ensuite"];

/// Noms qui désignent une fenêtre de terminal (normalisés), quel que soit le programme : Windows
/// Terminal, console classique, PowerShell… (« terminale » : transcription fréquente).
const TERMINAL_NAMES: &[&str] = &[
    "terminal",
    "terminale",
    "terminal windows",
    "terminal de windows",
    "windows terminal",
    "console",
    "invite de commandes",
    "invite de commande",
    "ligne de commande",
    "lignes de commande",
    "powershell",
    "power shell",
    "cmd",
];

/// Vrai si le nom dit (normalisé) désigne un terminal.
pub fn is_terminal_name(q: &str) -> bool {
    TERMINAL_NAMES.contains(&q)
}

/// Noms refusés pour un onglet (ordres Ctrl+Tab de la table des ordres simples).
const TAB_REFUSED: &[&str] = &["suivant", "precedent", "d avant", "d apres", "actif", "courant"];

/// Mots au plus d'un nom (au-delà : phrase pour Freefall).
const MAX_NAME_WORDS: usize = 6;
/// Fenêtres nommées au plus dans une disposition en colonnes.
pub const MAX_COLUMNS: usize = 4;

/// Normalisation qui garde les virgules (séparateurs de liste) : « Word, Excel et Chrome » →
/// « word , excel et chrome ».
fn norm_keep_commas(text: &str) -> String {
    text.split([',', ';'])
        .map(normalize)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" , ")
}

/// Première lettre en capitale (nom dit, message de bulle).
pub fn capitalize(name: &str) -> String {
    let mut c = name.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Nom (mots normalisés) → cible, articles et « fenêtre de » / « onglet » retirés. `None` si vide
/// ou trop long.
fn target_of(words: &[&str], tab: bool) -> Option<Target> {
    let mut w: Vec<&str> = words.iter().copied().filter(|x| !x.is_empty()).collect();
    let mut tab = tab;
    let strip = |w: &mut Vec<&str>| {
        while w.len() > 1 && NAME_FILLERS.contains(&w[0]) {
            w.remove(0);
        }
    };
    strip(&mut w);
    if w.first().is_some_and(|x| matches!(*x, "fenetre" | "onglet" | "appli" | "application")) && w.len() > 1 {
        if w[0] == "onglet" {
            tab = true;
        }
        w.remove(0);
        if w.len() > 1 && matches!(w[0], "de" | "du" | "d" | "des") {
            w.remove(0);
        }
        strip(&mut w);
    }
    if w.is_empty() || w.len() > MAX_NAME_WORDS {
        return None;
    }
    if w.last().is_some_and(|l| NAME_ENDS_REFUSED.contains(l)) || w.iter().any(|x| NAME_CHAIN_WORDS.contains(x)) {
        return None;
    }
    let name = w.join(" ");
    Some(Target { spoken: capitalize(&name), name, tab })
}

/// Analyse une phrase : ordre de rangement ou `None` (autres ordres, Claude ou Freefall). Les
/// politesses en tête et en fin (« peux-tu », « s'il te plaît », « merci ») sont retirées.
pub fn parse(text: &str) -> Option<ArrangeOrder> {
    let kept = norm_keep_commas(text);
    let all: Vec<&str> = kept.split(' ').filter(|w| !w.is_empty()).collect();
    if all.is_empty() {
        return None;
    }
    let (a, b) = super::quick::sans_politesse(&all);
    let words = &all[a..b];
    let norm = words.iter().copied().filter(|w| *w != ",").collect::<Vec<_>>().join(" ");
    let n = norm.as_str();
    if TILE_PHRASES.contains(&n) {
        return Some(ArrangeOrder::Tile);
    }
    if UNDO_PHRASES.contains(&n) {
        return Some(ArrangeOrder::Undo);
    }
    if let Some(t) = parse_go_tab(n) {
        return Some(t);
    }
    parse_named(words)
}

/// « va sur l'onglet X ».
fn parse_go_tab(n: &str) -> Option<ArrangeOrder> {
    let rest = TAB_PREFIXES.iter().find_map(|p| n.strip_prefix(p).and_then(|r| r.strip_prefix(' ')))?;
    let mut words: Vec<&str> = rest.split(' ').collect();
    if words.len() > 1 && matches!(words[0], "de" | "du" | "d" | "des") {
        words.remove(0);
    }
    let target = target_of(&words, true)?;
    if TAB_REFUSED.contains(&target.name.as_str()) {
        return None;
    }
    Some(ArrangeOrder::GoTab { target: Target { tab: true, ..target } })
}

/// Découpe « a , b et c » en noms ; `None` si un nom est vide.
fn list_names(words: &[&str]) -> Option<Vec<Target>> {
    let mut out = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    for w in words {
        if *w == "," || *w == "et" {
            if cur.is_empty() {
                // « , et » : séparateurs doublés.
                continue;
            }
            out.push(target_of(&cur, false)?);
            cur.clear();
        } else {
            cur.push(w);
        }
    }
    if cur.is_empty() {
        return None;
    }
    out.push(target_of(&cur, false)?);
    Some(out)
}

/// Retire le verbe en tête (« mets », « mets moi ») s'il y en a un.
fn strip_verb<'a>(words: &'a [&'a str]) -> &'a [&'a str] {
    let mut w = words;
    if w.first().is_some_and(|x| NAMED_VERBS.contains(x)) {
        w = &w[1..];
        if w.first() == Some(&"moi") {
            w = &w[1..];
        }
    }
    w
}

/// Liste de noms d'une disposition en colonnes (virgules perdues aux deux bouts retirées).
fn columns_of(body: &[&str]) -> Option<ArrangeOrder> {
    let mut body = body;
    while body.last() == Some(&",") {
        body = &body[..body.len() - 1];
    }
    while body.first() == Some(&",") {
        body = &body[1..];
    }
    let targets = list_names(body)?;
    (2..=MAX_COLUMNS).contains(&targets.len()).then_some(ArrangeOrder::Named { targets, layout: Layout::Columns })
}

/// « X à côté de Y », « X à côté du Y » (après le verbe) : deux colonnes, X à gauche.
fn beside(body: &[&str]) -> Option<ArrangeOrder> {
    let at = |w: &[&str]| w[0] == "a" && w[1] == "cote" && matches!(w[2], "de" | "du" | "d" | "des");
    let p = body.windows(3).position(at)?;
    let (left, right) = (&body[..p], &body[p + 3..]);
    let listed = |s: &[&str]| s.iter().any(|w| matches!(*w, "," | "et"));
    if left.is_empty() || right.is_empty() || listed(left) || listed(right) || right.windows(2).any(|w| w[0] == "a" && w[1] == "cote") {
        return None;
    }
    Some(ArrangeOrder::Named { targets: vec![target_of(left, false)?, target_of(right, false)?], layout: Layout::Columns })
}

/// Mots au plus de « X à côté de Y » dit sans verbe.
const BESIDE_MAX_WORDS: usize = 8;

/// « X à côté de Y » sans verbe (« Chrome à côté du terminal ») : seulement si la phrase est courte
/// et que X, le PREMIER nom, est un programme ou un site de la table intégrée, ou un terminal.
/// « Regarde à côté de la porte », « c'est à côté de la gare », « clique à côté de Chrome » ne sont
/// pas des rangements : dans le doute, `None` (la phrase part à Claude).
fn beside_without_verb(words: &[&str]) -> Option<ArrangeOrder> {
    if words.len() > BESIDE_MAX_WORDS {
        return None;
    }
    let order = beside(words)?;
    let ArrangeOrder::Named { targets, .. } = &order else { return None };
    let known = |t: &Target| !t.tab && (is_terminal_name(&t.name) || super::quick::nom_integre(&t.name));
    targets.first().is_some_and(known).then_some(order)
}

/// « mets X et Y côte à côte », « mets côte à côte X et Y », « mets X à côté de Y », « X, Y et Z en
/// colonnes », « mets X à gauche et Y à droite ». `words` : mots normalisés, virgules gardées.
fn parse_named(words: &[&str]) -> Option<ArrangeOrder> {
    let words: Vec<&str> = words.iter().copied().filter(|w| !w.is_empty()).collect();
    // Colonnes, marque en fin de phrase.
    for end in COLUMN_ENDS {
        let ew: Vec<&str> = end.split(' ').collect();
        if words.len() > ew.len() && words.ends_with(&ew) {
            return columns_of(strip_verb(&words[..words.len() - ew.len()]));
        }
    }
    let after_verb = strip_verb(&words);
    if after_verb.len() < words.len() {
        // Marque juste après le verbe : « mets côte à côte X et Y ».
        for end in COLUMN_ENDS {
            let ew: Vec<&str> = end.split(' ').collect();
            if after_verb.len() > ew.len() && after_verb.starts_with(&ew) {
                return columns_of(&after_verb[ew.len()..]);
            }
        }
        if let Some(o) = beside(after_verb) {
            return Some(o);
        }
    } else if let Some(o) = beside_without_verb(&words) {
        return Some(o);
    }
    // Gauche / droite : verbe de placement obligatoire (« clique à gauche et tape X à droite » est
    // une tâche pour Freefall).
    if !words.first().is_some_and(|w| PLACE_VERBS.contains(w)) {
        return None;
    }
    let body = after_verb;
    let pos = |side: &str| body.windows(2).position(|p| p[0] == "a" && p[1] == side);
    let (g, d) = (pos("gauche")?, pos("droite")?);
    let (first_side, second_side, left_first) = if g < d { (g, d, true) } else { (d, g, false) };
    // A à <côté> (et|,) B à <autre côté>, rien après.
    if second_side + 2 != body.len() {
        return None;
    }
    let a = &body[..first_side];
    let mut mid = &body[first_side + 2..second_side];
    while mid.first().is_some_and(|w| *w == "," || *w == "et") {
        mid = &mid[1..];
    }
    if body[first_side + 2..second_side].len() == mid.len() {
        // Ni « et » ni virgule entre les deux : pas une liste.
        return None;
    }
    let (ta, tb) = (target_of(a, false)?, target_of(mid, false)?);
    let targets = if left_first { vec![ta, tb] } else { vec![tb, ta] };
    Some(ArrangeOrder::Named { targets, layout: Layout::LeftRight })
}

// ------------------------------------------------------------------ fenêtres

/// Rectangle en pixels physiques (gauche, haut inclus ; droite, bas exclus).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
    pub fn is_empty(&self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }
    /// Égal à `tol` pixels près sur chaque bord.
    pub fn near(&self, o: &Rect, tol: i32) -> bool {
        (self.left - o.left).abs() <= tol
            && (self.top - o.top).abs() <= tol
            && (self.right - o.right).abs() <= tol
            && (self.bottom - o.bottom).abs() <= tol
    }
}

/// Description d'une fenêtre de premier niveau (lue par `win::list`, fictive dans les tests).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WinInfo {
    pub hwnd: isize,
    pub pid: u32,
    /// Nom de l'exécutable (« chrome.exe ») ; vide s'il est illisible.
    pub exe: String,
    pub title: String,
    pub class: String,
    pub visible: bool,
    /// DWMWA_CLOAKED : autre bureau virtuel, appli UWP suspendue, menu Démarrer fermé.
    pub cloaked: bool,
    /// A une fenêtre propriétaire (dialogue, palette).
    pub owned: bool,
    /// WS_EX_TOOLWINDOW.
    pub tool: bool,
    pub minimized: bool,
    pub maximized: bool,
    /// Ne répond plus (IsHungAppWindow) : un déplacement bloquerait le pilote.
    pub hung: bool,
    /// Processus élevé (administrateur) ; `None` : inconnu.
    pub elevated: Option<bool>,
    /// GetWindowRect (bordures invisibles comprises).
    pub rect: Rect,
    /// DWMWA_EXTENDED_FRAME_BOUNDS : partie visible (vide si illisible).
    pub frame: Rect,
    /// Taille « normale » (GetWindowPlacement) : celle d'une fenêtre réduite une fois restaurée.
    pub normal: Rect,
    /// Écran (HMONITOR) de la fenêtre.
    pub monitor: isize,
    /// Fenêtre qui héberge (peut-être) la conversation Claude du pilote (`pilot_session_windows`) :
    /// « le terminal » en désigne une autre s'il y en a une.
    pub pilot_session: bool,
}

impl WinInfo {
    /// Libellé pour `pilote-essai --sans-action` (jamais dans le journal : le titre peut être privé).
    pub fn label(&self) -> String {
        let t: String = self.title.chars().take(60).collect();
        let more = if self.title.chars().count() > 60 { "…" } else { "" };
        format!("{} « {t}{more} »", if self.exe.is_empty() { "?" } else { &self.exe })
    }

    /// Partie visible : le cadre DWM, sinon le rectangle de la fenêtre.
    pub fn visible_rect(&self) -> Rect {
        if self.frame.is_empty() { self.rect } else { self.frame }
    }

    pub fn is_browser(&self) -> bool {
        is_tab_browser(&self.exe)
    }
}

/// Navigateurs dont les onglets sont lus (UI Automation).
pub fn is_tab_browser(exe: &str) -> bool {
    ["chrome.exe", "msedge.exe"].iter().any(|b| exe.eq_ignore_ascii_case(b))
}

/// Taille minimale d'une fenêtre utile.
pub const MIN_WIDTH: i32 = 200;
pub const MIN_HEIGHT: i32 = 150;

/// Programmes du menu Démarrer, de la recherche et du shell (jamais rangés).
const SHELL_EXES: &[&str] = &[
    "StartMenuExperienceHost.exe",
    "SearchHost.exe",
    "SearchApp.exe",
    "ShellExperienceHost.exe",
    "ShellHost.exe",
    "TextInputHost.exe",
    "LockApp.exe",
];

/// Classes jamais rangées en plus de celles du shell (`foreground::is_shell_class`) : la fenêtre
/// intérieure des applis UWP (la fenêtre utile est son cadre, ApplicationFrameWindow).
const EXCLUDED_CLASSES: &[&str] = &["Windows.UI.Core.CoreWindow", "XamlExplorerHostIslandWindow"];

/// Fenêtre « utile » (voir la conception) : visible, non cloakée, de premier niveau sans
/// propriétaire, sans WS_EX_TOOLWINDOW, avec un titre, au moins 200×150 ; ni le shell, ni le menu
/// Démarrer, ni Sooavoice (`own_pid`). Une fenêtre réduite n'est retenue que si
/// `with_minimized` (disposition nommée, qui la restaure).
pub fn useful(w: &WinInfo, own_pid: u32, with_minimized: bool) -> bool {
    if !w.visible || w.cloaked || w.owned || w.tool || w.title.trim().is_empty() || w.hung {
        return false;
    }
    if w.pid == own_pid
        || crate::win::foreground::is_shell_class(&w.class)
        || EXCLUDED_CLASSES.iter().any(|c| w.class.eq_ignore_ascii_case(c))
        || SHELL_EXES.iter().any(|e| w.exe.eq_ignore_ascii_case(e))
    {
        return false;
    }
    if w.minimized && !with_minimized {
        return false;
    }
    let size = if w.minimized { w.normal } else { w.visible_rect() };
    size.width() >= MIN_WIDTH && size.height() >= MIN_HEIGHT
}

/// Fenêtre élevée qu'un Sooavoice non élevé ne peut pas déplacer (UIPI).
pub fn blocked_by_uipi(w: &WinInfo, self_elevated: bool) -> bool {
    !self_elevated && w.elevated == Some(true)
}

// ------------------------------------------------------------------ rectangles

/// Part de la largeur de la fenêtre principale.
pub const MAIN_SHARE: f64 = 0.6;
/// Fenêtres empilées à droite au plus.
pub const STACK_MAX: usize = 3;

/// Bornes entières d'un partage de `len` en `n` parts égales à partir de `start` (sans trou).
fn cuts(start: i32, len: i32, n: usize) -> Vec<i32> {
    let n = n.max(1) as i64;
    (0..=n).map(|i| start + ((len as i64 * i) / n) as i32).collect()
}

/// Mosaïque « principale + pile » de `n` fenêtres dans `work` : la principale à gauche (60 %),
/// jusqu'à 3 fenêtres empilées à droite. Rend `min(n, 4)` rectangles (le premier : la
/// principale) ; avec 1 fenêtre, la zone entière (la fenêtre est agrandie).
pub fn tile_rects(work: Rect, n: usize) -> Vec<Rect> {
    match n {
        0 => Vec::new(),
        1 => vec![work],
        _ => {
            let split = work.left + (work.width() as f64 * MAIN_SHARE).round() as i32;
            let mut v = vec![Rect::new(work.left, work.top, split, work.bottom)];
            let k = (n - 1).min(STACK_MAX);
            let ys = cuts(work.top, work.height(), k);
            for i in 0..k {
                v.push(Rect::new(split, ys[i], work.right, ys[i + 1]));
            }
            v
        }
    }
}

/// `n` colonnes égales dans `work`, de gauche à droite.
pub fn column_rects(work: Rect, n: usize) -> Vec<Rect> {
    if n == 0 {
        return Vec::new();
    }
    let xs = cuts(work.left, work.width(), n);
    (0..n).map(|i| Rect::new(xs[i], work.top, xs[i + 1], work.bottom)).collect()
}

/// Bordure invisible maximale admise de chaque côté (au-delà : valeur aberrante, ignorée).
const MAX_BORDER: i32 = 40;

/// Rectangle à passer à SetWindowPos pour que la partie VISIBLE de la fenêtre (`frame`) occupe
/// exactement `target` : Windows 10/11 ajoute des bordures invisibles (GetWindowRect plus grand
/// que DWMWA_EXTENDED_FRAME_BOUNDS), sinon des marges apparaîtraient entre les fenêtres.
pub fn outer_rect(target: Rect, rect: Rect, frame: Rect) -> Rect {
    if frame.is_empty() || rect.is_empty() {
        return target;
    }
    let b = |v: i32| if (0..=MAX_BORDER).contains(&v) { v } else { 0 };
    Rect::new(
        target.left - b(frame.left - rect.left),
        target.top - b(frame.top - rect.top),
        target.right + b(rect.right - frame.right),
        target.bottom + b(rect.bottom - frame.bottom),
    )
}

// ------------------------------------------------------------------ plan

/// Ce qui arrive à une fenêtre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Partie visible placée dans ce rectangle (restaurée d'abord si agrandie ou réduite).
    Place(Rect),
    Maximize,
    Minimize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub hwnd: isize,
    /// Libellé (essai seulement).
    pub label: String,
    pub action: Action,
}

/// Plan d'un rangement : fenêtre → action, fenêtre activée à la fin.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub activate: Option<isize>,
    /// Fenêtres administrateur laissées telles quelles (libellés).
    pub skipped_admin: Vec<String>,
    pub work: Rect,
}

impl Plan {
    /// Lignes « fenêtre → rectangle » (`pilote-essai --sans-action`).
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![format!(
            "zone de travail : {},{} {}×{} (pixels physiques)",
            self.work.left,
            self.work.top,
            self.work.width(),
            self.work.height()
        )];
        for s in &self.steps {
            let what = match s.action {
                Action::Place(r) => format!("{},{} {}×{}", r.left, r.top, r.width(), r.height()),
                Action::Maximize => "agrandie".into(),
                Action::Minimize => "réduite".into(),
            };
            let main = if Some(s.hwnd) == self.activate { " (activée)" } else { "" };
            out.push(format!("{} → {what}{main}", s.label));
        }
        for a in &self.skipped_admin {
            out.push(format!("{a} → ignorée (fenêtre administrateur)"));
        }
        out
    }

    pub fn placed(&self) -> usize {
        self.steps.iter().filter(|s| !matches!(s.action, Action::Minimize)).count()
    }

    pub fn minimized(&self) -> usize {
        self.steps.iter().filter(|s| matches!(s.action, Action::Minimize)).count()
    }
}

/// Mosaïque : fenêtres utiles non réduites de l'écran `monitor`, dans l'ordre Z (`wins`, de la
/// plus haute à la plus basse). La principale est `fg` si elle est utile, sinon la plus haute.
pub fn tile_plan(wins: &[WinInfo], fg: Option<isize>, monitor: isize, work: Rect, own_pid: u32, self_elevated: bool) -> Plan {
    let cands: Vec<&WinInfo> = wins.iter().filter(|w| useful(w, own_pid, false) && w.monitor == monitor).collect();
    let (admin, mut movable): (Vec<&WinInfo>, Vec<&WinInfo>) = cands.into_iter().partition(|w| blocked_by_uipi(w, self_elevated));
    if let Some(i) = fg.and_then(|f| movable.iter().position(|w| w.hwnd == f)) {
        let main = movable.remove(i);
        movable.insert(0, main);
    }
    let rects = tile_rects(work, movable.len());
    let steps = movable
        .iter()
        .enumerate()
        .map(|(i, w)| Step {
            hwnd: w.hwnd,
            label: w.label(),
            action: match (movable.len(), rects.get(i)) {
                (1, _) => Action::Maximize,
                (_, Some(r)) => Action::Place(*r),
                (_, None) => Action::Minimize,
            },
        })
        .collect();
    Plan { steps, activate: movable.first().map(|w| w.hwnd), skipped_admin: admin.iter().map(|w| w.label()).collect(), work }
}

/// Disposition nommée : `slots` dans l'ordre dit (de gauche à droite), en colonnes égales ; les
/// autres fenêtres utiles non réduites de l'écran sont réduites. La première est activée.
pub fn named_plan(slots: &[WinInfo], wins: &[WinInfo], monitor: isize, work: Rect, own_pid: u32, self_elevated: bool) -> Plan {
    let (admin, placed): (Vec<&WinInfo>, Vec<&WinInfo>) = slots.iter().partition(|w| blocked_by_uipi(w, self_elevated));
    let rects = column_rects(work, placed.len());
    let mut steps: Vec<Step> =
        placed.iter().zip(rects).map(|(w, r)| Step { hwnd: w.hwnd, label: w.label(), action: Action::Place(r) }).collect();
    for w in wins {
        if w.monitor == monitor
            && useful(w, own_pid, false)
            && !slots.iter().any(|s| s.hwnd == w.hwnd)
            && !blocked_by_uipi(w, self_elevated)
        {
            steps.push(Step { hwnd: w.hwnd, label: w.label(), action: Action::Minimize });
        }
    }
    Plan { steps, activate: placed.first().map(|w| w.hwnd), skipped_admin: admin.iter().map(|w| w.label()).collect(), work }
}

// ------------------------------------------------------------------ correspondance des noms

/// Onglet d'un navigateur (lu par UI Automation, fictif dans les tests).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TabInfo {
    /// Fenêtre du navigateur.
    pub window: isize,
    pub title: String,
    pub selected: bool,
}

/// Forme compacte (sans espaces) d'un nom normalisé.
fn compact(s: &str) -> String {
    s.chars().filter(|c| *c != ' ').collect()
}

/// `needle` (normalisé) présent en mots entiers dans `hay` (normalisé).
pub(crate) fn has_words(hay: &str, needle: &str) -> bool {
    !needle.is_empty() && format!(" {hay} ").contains(&format!(" {needle} "))
}

/// Morceaux d'un titre (« Document - Word », « Gmail | Boîte »), normalisés.
fn title_parts(title: &str) -> Vec<String> {
    title
        .split([' ', '\u{a0}'])
        .collect::<Vec<_>>()
        .join(" ")
        .split(" - ")
        .flat_map(|p| p.split(" — "))
        .flat_map(|p| p.split(" – "))
        .flat_map(|p| p.split(" | "))
        .map(normalize)
        .filter(|p| !p.is_empty())
        .collect()
}

/// Score flou d'un nom contre un titre (morceaux du titre) : plafonné sous une correspondance
/// par mots entiers.
fn fuzzy_title(q: &str, title: &str) -> f64 {
    title_parts(title).iter().map(|p| kb::fuzzy::score(q, p)).fold(0.0, f64::max).min(0.84)
}

/// Exécutable sans « .exe », normalisé.
fn exe_stem(exe: &str) -> String {
    let e = exe.trim();
    let stem = if e.len() > 4 && e.is_char_boundary(e.len() - 4) && e[e.len() - 4..].eq_ignore_ascii_case(".exe") { &e[..e.len() - 4] } else { e };
    normalize(stem)
}

/// Longueur minimale d'un nom cherché DANS un nom de programme (« ça » ne désigne pas
/// CalculatorApp.exe).
const EXE_PART_MIN: usize = 4;

/// Ressemblance entre le nom dit `q` (normalisé) et une fenêtre : programme (« chrome »,
/// « bloc notes » → notepad.exe, noms de la base `kb_names`), puis titre — sauf pour les fenêtres
/// de Chrome / Edge quand `browser_titles` est faux (leur titre est celui de l'onglet actif :
/// l'onglet est cherché à part, puis détaché).
pub fn window_score(q: &str, kb_names: &[String], w: &WinInfo, browser_titles: bool) -> f64 {
    let qc = compact(q);
    if qc.chars().count() < 2 {
        return 0.0;
    }
    // « le terminal », « la console », « PowerShell » : une fenêtre de terminal, par son programme
    // ou sa classe, et rien d'autre (jamais un document dont le titre contient « terminal »).
    if is_terminal_name(q) {
        return if crate::win::foreground::is_terminal(&w.exe, &w.class) { 1.0 } else { 0.0 };
    }
    let stem = exe_stem(&w.exe);
    let ec = compact(&stem);
    let mut best: f64 = 0.0;
    if !ec.is_empty() {
        if ec == qc || super::quick::table_exe(q).is_some_and(|t| compact(&normalize(t)) == ec) {
            return 1.0;
        }
        if kb_names.iter().any(|k| compact(k) == ec) {
            best = best.max(0.95);
        }
        if qc.chars().count() >= EXE_PART_MIN && ec.contains(&qc) {
            best = best.max(0.9);
        }
    }
    if w.is_browser() && !browser_titles {
        return best;
    }
    let t = normalize(&w.title);
    if has_words(&t, q) {
        best = best.max(0.85);
    }
    if kb_names.iter().any(|k| k.chars().count() >= 3 && has_words(&t, k)) {
        best = best.max(0.82);
    }
    best.max(fuzzy_title(q, &w.title))
}

/// Fenêtre désignée par `q` parmi `wins` (dans l'ordre Z) : meilleur score au-dessus du seuil ;
/// à égalité, une fenêtre qui n'héberge pas la conversation Claude du pilote, puis la plus haute
/// (la plus récente). `taken` : fenêtres déjà choisies.
pub fn find_window<'a>(q: &str, kb_names: &[String], wins: &'a [WinInfo], browser_titles: bool, threshold: f64, taken: &[isize]) -> Option<&'a WinInfo> {
    let mut best: Option<(f64, &WinInfo)> = None;
    for w in wins.iter().filter(|w| !taken.contains(&w.hwnd)) {
        let s = window_score(q, kb_names, w, browser_titles);
        if s >= threshold && best.is_none_or(|(b, bw)| s > b || (s == b && bw.pilot_session && !w.pilot_session)) {
            best = Some((s, w));
        }
    }
    best.map(|(_, w)| w)
}

/// Ressemblance entre le nom dit et le titre d'un onglet.
pub fn tab_score(q: &str, kb_names: &[String], title: &str) -> f64 {
    let t = normalize(title);
    if t.is_empty() || compact(q).chars().count() < 2 {
        return 0.0;
    }
    if t == q {
        return 1.0;
    }
    let mut best: f64 = 0.0;
    if has_words(&t, q) {
        best = best.max(0.9);
    }
    if kb_names.iter().any(|k| k.chars().count() >= 3 && has_words(&t, k)) {
        best = best.max(0.85);
    }
    best.max(fuzzy_title(q, title))
}

/// Onglet désigné par `q` : meilleur score au-dessus du seuil ; à égalité, l'onglet déjà
/// sélectionné, puis le premier (fenêtre la plus haute dans l'ordre Z).
pub fn find_tab(q: &str, kb_names: &[String], tabs: &[TabInfo], threshold: f64) -> Option<usize> {
    let mut best: Option<(f64, bool, usize)> = None;
    for (i, t) in tabs.iter().enumerate() {
        let s = tab_score(q, kb_names, &t.title);
        if s < threshold {
            continue;
        }
        let better = match best {
            None => true,
            Some((b, sel, _)) => s > b || (s == b && t.selected && !sel),
        };
        if better {
            best = Some((s, t.selected, i));
        }
    }
    best.map(|(_, _, i)| i)
}

/// Fenêtre ou onglet trouvé pour un nom (indice dans la liste des onglets).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Window(isize),
    Tab(usize),
}

/// Ce qui est placé pour un nom : une fenêtre existante, ou l'onglet détaché d'abord.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placing {
    Window(isize),
    Detach(usize),
}

/// Onglets à détacher : un onglet resté seul dans sa fenêtre (dès le départ, ou après le
/// détachement des autres onglets nommés de cette fenêtre) est placé avec sa fenêtre. Err(k) : le
/// nom n° k désigne une fenêtre déjà placée pour un autre nom.
pub fn resolve_tabs(picks: &[Pick], tabs: &[TabInfo]) -> Result<Vec<Placing>, usize> {
    let mut left: std::collections::HashMap<isize, usize> = std::collections::HashMap::new();
    for t in tabs {
        *left.entry(t.window).or_insert(0) += 1;
    }
    let named_windows: Vec<isize> = picks.iter().filter_map(|p| if let Pick::Window(w) = p { Some(*w) } else { None }).collect();
    let mut used: Vec<isize> = Vec::new();
    let mut out = Vec::with_capacity(picks.len());
    for (k, p) in picks.iter().enumerate() {
        match *p {
            Pick::Window(w) => {
                if used.contains(&w) {
                    return Err(k);
                }
                used.push(w);
                out.push(Placing::Window(w));
            }
            Pick::Tab(i) => {
                let w = tabs.get(i).map(|t| t.window).ok_or(k)?;
                let n = left.get(&w).copied().unwrap_or(0);
                if n <= 1 {
                    if used.contains(&w) || named_windows.contains(&w) {
                        return Err(k);
                    }
                    used.push(w);
                    out.push(Placing::Window(w));
                } else {
                    left.insert(w, n - 1);
                    out.push(Placing::Detach(i));
                }
            }
        }
    }
    Ok(out)
}

/// Noms supplémentaires (normalisés) que la base de connaissance donne à `spoken` : nom affiché et
/// programme d'une application, nom et domaine d'un site, cible d'un alias.
pub fn kb_names(spoken: &str, kb: Option<&Index>, threshold: f64) -> Vec<String> {
    let Some(i) = kb else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: String| {
        if s.chars().count() >= 2 && !out.contains(&s) {
            out.push(s);
        }
    };
    let host_label = |host: &str| {
        let h = kb::privacy::site_key(&host.to_ascii_lowercase()).to_string();
        normalize(h.split('.').next().unwrap_or(""))
    };
    if let Some(a) = i.alias(spoken) {
        match &a.target {
            kb::AliasTarget::Shell(t) => push(file_stem(t)),
            kb::AliasTarget::Site(u) => {
                if let Some(h) = kb::privacy::host_of(u) {
                    if let Some(e) = i.site(&h) {
                        push(normalize(&e.name));
                    }
                    push(host_label(&h));
                }
            }
            kb::AliasTarget::Profile(_) => {}
        }
    }
    if let Some(e) = i.resolve(spoken, &[Kind::App, Kind::Site], threshold) {
        push(normalize(&e.name));
        match e.kind {
            Kind::Site => push(host_label(&e.target)),
            _ => push(file_stem(&e.target)),
        }
    }
    out
}

/// Nom de fichier sans extension d'une cible (`C:\…\Code.lnk` → « code ») ; vide pour une appli
/// du Store (`shell:AppsFolder\…`) ou une adresse.
pub(crate) fn file_stem(target: &str) -> String {
    if target.contains(':') && !target.get(1..2).is_some_and(|c| c == ":") {
        return String::new();
    }
    let last = target.rsplit(['\\', '/']).next().unwrap_or(target);
    let stem = last.rsplit_once('.').map(|(s, _)| s).unwrap_or(last);
    normalize(stem)
}

// ------------------------------------------------------------------ menu de l'onglet

/// Élément du menu de l'onglet à choisir pour le détacher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuPick {
    /// « Déplacer l'onglet vers une nouvelle fenêtre » (une seule fenêtre de Chrome).
    Direct(usize),
    /// « Déplacer l'onglet vers une autre fenêtre » : sous-menu, puis « Nouvelle fenêtre ».
    Submenu(usize),
}

/// Choix dans le menu contextuel d'un onglet (noms des éléments, en français ou en anglais).
/// Jamais « Fermer » : seul le déplacement vers une nouvelle fenêtre garde l'état de la page.
pub fn pick_move_item(items: &[String]) -> Option<MenuPick> {
    let n: Vec<String> = items.iter().map(|s| normalize(s)).collect();
    let moving = |s: &str| s.starts_with("deplacer") || s.starts_with("move");
    if let Some(i) = n.iter().position(|s| moving(s) && (s.contains("nouvelle fenetre") || s.contains("new window"))) {
        return Some(MenuPick::Direct(i));
    }
    n.iter()
        .position(|s| moving(s) && (s.contains("autre fenetre") || s.contains("another window")))
        .map(MenuPick::Submenu)
}

/// « Nouvelle fenêtre » dans le sous-menu « Déplacer l'onglet vers une autre fenêtre ».
pub fn pick_new_window_item(items: &[String]) -> Option<usize> {
    items.iter().map(|s| normalize(s)).position(|s| s == "nouvelle fenetre" || s == "new window")
}

// ------------------------------------------------------------------ constat (pur)

/// Écart admis entre la place prévue et la place constatée d'une fenêtre (pixels, chaque bord).
pub const PLACE_TOLERANCE: i32 = 8;
/// Part de sa place qu'une autre fenêtre doit couvrir pour qu'une fenêtre soit dite recouverte.
const COVER_SHARE: f64 = 0.2;

/// État constaté d'une fenêtre placée, à la relecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotState {
    /// Visible, à sa place, sur le bon écran, non recouverte.
    Ok,
    /// À sa place (coin haut gauche), mais plus grande : sa taille minimale dépasse sa colonne.
    Larger,
    /// Disparue ou cachée.
    Gone,
    Minimized,
    /// Même rectangle qu'avant.
    Unmoved,
    /// Déplacée, mais pas où il fallait.
    Misplaced,
    OtherMonitor,
    /// Une autre fenêtre utile est par-dessus.
    Covered,
}

impl SlotState {
    pub fn placed(self) -> bool {
        matches!(self, SlotState::Ok | SlotState::Larger)
    }

    /// « Chrome est placé », « Terminal n'a pas bougé ».
    fn sentence(self, name: &str) -> String {
        match self {
            SlotState::Ok => format!("{name} est placé"),
            SlotState::Larger => format!("{name} est placé (plus large que sa colonne : taille minimale)"),
            SlotState::Gone => format!("{name} a disparu"),
            SlotState::Minimized => format!("{name} est resté réduit"),
            SlotState::Unmoved => format!("{name} n'a pas bougé"),
            SlotState::Misplaced => format!("{name} n'est pas à sa place"),
            SlotState::OtherMonitor => format!("{name} est sur un autre écran"),
            SlotState::Covered => format!("{name} est recouvert par une autre fenêtre"),
        }
    }

    /// « 1 n'a pas bougé », « 2 sont recouvertes » (mosaïque : comptes par état).
    fn count_sentence(self, n: usize) -> String {
        let (one, many) = match self {
            SlotState::Ok | SlotState::Larger => ("est en place", "sont en place"),
            SlotState::Gone => ("a disparu", "ont disparu"),
            SlotState::Minimized => ("est restée réduite", "sont restées réduites"),
            SlotState::Unmoved => ("n'a pas bougé", "n'ont pas bougé"),
            SlotState::Misplaced => ("n'est pas à sa place", "ne sont pas à leur place"),
            SlotState::OtherMonitor => ("est sur un autre écran", "sont sur un autre écran"),
            SlotState::Covered => ("est recouverte", "sont recouvertes"),
        };
        format!("{n} {}", if n > 1 { many } else { one })
    }
}

fn intersection(a: &Rect, b: &Rect) -> Rect {
    Rect::new(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom))
}

fn area(r: &Rect) -> i64 {
    if r.is_empty() { 0 } else { r.width() as i64 * r.height() as i64 }
}

/// État de la fenêtre `hwnd` qui devait occuper `target`, d'après la liste relue `after` (ordre Z,
/// de la plus haute à la plus basse). `before` : sa partie visible avant le rangement ; `slots` :
/// les fenêtres placées par le même plan (elles ne se recouvrent pas entre elles).
pub fn slot_state(hwnd: isize, target: Rect, before: Option<Rect>, monitor: isize, after: &[WinInfo], own_pid: u32, slots: &[isize]) -> SlotState {
    let Some(i) = after.iter().position(|w| w.hwnd == hwnd) else { return SlotState::Gone };
    let w = &after[i];
    if !w.visible || w.cloaked {
        return SlotState::Gone;
    }
    if w.minimized {
        return SlotState::Minimized;
    }
    let r = w.visible_rect();
    let tol = PLACE_TOLERANCE;
    let exact = r.near(&target, tol);
    let larger = !exact
        && (r.left - target.left).abs() <= tol
        && (r.top - target.top).abs() <= tol
        && r.right >= target.right - tol
        && r.bottom >= target.bottom - tol;
    if !exact && !larger {
        return if before == Some(r) { SlotState::Unmoved } else { SlotState::Misplaced };
    }
    if w.monitor != monitor {
        return SlotState::OtherMonitor;
    }
    let need = (area(&target) as f64 * COVER_SHARE) as i64;
    let covered = after[..i]
        .iter()
        .any(|o| !slots.contains(&o.hwnd) && useful(o, own_pid, false) && area(&intersection(&o.visible_rect(), &target)) > need.max(0));
    if covered {
        return SlotState::Covered;
    }
    if larger { SlotState::Larger } else { SlotState::Ok }
}

/// Effet constaté d'un plan appliqué.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Effect {
    /// État de chaque fenêtre à placer ou à agrandir, dans l'ordre du plan.
    pub states: Vec<(isize, SlotState)>,
    /// Fenêtres à réduire qui le sont (ou ont disparu).
    pub minimized: usize,
    /// Fenêtres à réduire restées affichées.
    pub not_minimized: usize,
}

impl Effect {
    pub fn placed(&self) -> usize {
        self.states.iter().filter(|(_, s)| s.placed()).count()
    }

    pub fn all_placed(&self) -> bool {
        self.states.iter().all(|(_, s)| s.placed())
    }

    pub fn state_of(&self, hwnd: isize) -> Option<SlotState> {
        self.states.iter().find(|(h, _)| *h == hwnd).map(|(_, s)| *s)
    }
}

/// Compare le plan aux fenêtres relues : `before`, la liste d'avant le rangement ; `after`, celle
/// d'après (ordre Z).
pub fn plan_effect(plan: &Plan, before: &[WinInfo], after: &[WinInfo], monitor: isize, own_pid: u32) -> Effect {
    let slots: Vec<isize> = plan.steps.iter().filter(|s| !matches!(s.action, Action::Minimize)).map(|s| s.hwnd).collect();
    let mut e = Effect::default();
    for s in &plan.steps {
        let now = after.iter().find(|w| w.hwnd == s.hwnd);
        match s.action {
            Action::Place(r) => {
                let was = before.iter().find(|w| w.hwnd == s.hwnd).filter(|w| !w.minimized).map(|w| w.visible_rect());
                e.states.push((s.hwnd, slot_state(s.hwnd, r, was, monitor, after, own_pid, &slots)));
            }
            Action::Maximize => {
                let st = match now {
                    None => SlotState::Gone,
                    Some(w) if w.minimized => SlotState::Minimized,
                    Some(w) if w.maximized => SlotState::Ok,
                    Some(_) => SlotState::Misplaced,
                };
                e.states.push((s.hwnd, st));
            }
            Action::Minimize => {
                if now.is_none_or(|w| w.minimized || !w.visible) {
                    e.minimized += 1;
                } else {
                    e.not_minimized += 1;
                }
            }
        }
    }
    e
}

fn plural(n: usize) -> &'static str {
    if n > 1 { "s" } else { "" }
}

/// Fin de la bulle : ce qui a été réduit, ce qui ne l'a pas été, les fenêtres administrateur
/// laissées. Des comptes CONSTATÉS, pas ceux du plan.
fn effect_suffix(effect: &Effect, skipped_admin: usize) -> String {
    let mut m = String::new();
    if effect.minimized > 0 {
        m.push_str(&format!(", {} réduite{}", effect.minimized, plural(effect.minimized)));
    }
    if effect.not_minimized > 0 {
        let n = effect.not_minimized;
        m.push_str(&format!(" ({n} fenêtre{} non réduite{})", plural(n), plural(n)));
    }
    if skipped_admin > 0 {
        m.push_str(&format!(" ({skipped_admin} fenêtre{} administrateur ignorée{})", plural(skipped_admin), plural(skipped_admin)));
    }
    m
}

/// Bulle d'une disposition nommée d'après l'effet constaté : Ok si chaque fenêtre nommée est à sa
/// place, sinon l'erreur qui dit laquelle n'y est pas (« Chrome est placé, Terminal n'a pas bougé »).
/// `names` et `hwnds` : noms dits et fenêtres, dans l'ordre dit.
pub fn named_message(names: &[&str], hwnds: &[isize], effect: &Effect, skipped_admin: usize) -> Result<String, String> {
    let states: Vec<SlotState> = hwnds.iter().map(|h| effect.state_of(*h).unwrap_or(SlotState::Gone)).collect();
    if states.len() == names.len() && states.iter().all(|s| s.placed()) {
        let mut m = format!("Disposition : {}", names.join(" | "));
        m.push_str(&effect_suffix(effect, skipped_admin));
        for (n, s) in names.iter().zip(&states) {
            if *s == SlotState::Larger {
                m.push_str(&format!(" ; {n} garde sa taille minimale, plus large que sa colonne"));
            }
        }
        return Ok(m);
    }
    Err(names.iter().zip(&states).map(|(n, s)| s.sentence(n)).collect::<Vec<_>>().join(", "))
}

/// Bulle de la mosaïque d'après l'effet constaté : Ok si toutes les fenêtres du plan sont à leur
/// place, sinon l'erreur avec les comptes par état.
pub fn tile_message(effect: &Effect, skipped_admin: usize) -> Result<String, String> {
    let (n, total) = (effect.placed(), effect.states.len());
    if n == total {
        let larger = effect.states.iter().filter(|(_, s)| *s == SlotState::Larger).count();
        let mut m = format!("Écran rangé : {n} fenêtre{}", plural(n));
        m.push_str(&effect_suffix(effect, skipped_admin));
        if larger > 0 {
            m.push_str(&format!(" ; {larger} à sa taille minimale, plus grande que sa case"));
        }
        return Ok(m);
    }
    let mut parts: Vec<String> = Vec::new();
    for st in [SlotState::Unmoved, SlotState::Misplaced, SlotState::Covered, SlotState::Minimized, SlotState::Gone, SlotState::OtherMonitor] {
        let k = effect.states.iter().filter(|(_, s)| *s == st).count();
        if k > 0 {
            parts.push(st.count_sentence(k));
        }
    }
    Err(format!("{n} fenêtre{} en place sur {total} : {}", plural(n), parts.join(", ")))
}

/// Bulle de l'annulation d'après ce qui est relu : `total` fenêtres encore ouvertes à remettre,
/// `back` revenues à leur état d'avant. Toutes : Ok ; sinon l'erreur qui donne les comptes.
/// `ajouts` : ce que le rangement avait ouvert (onglet détaché, programme lancé) ; l'annulation
/// ne le défait pas, et le message le dit au lieu de laisser croire que tout est comme avant.
pub fn undo_message(total: usize, back: usize, ajouts: win::Ajouts) -> Result<String, String> {
    if total == 0 {
        return Err("les fenêtres du dernier rangement sont fermées : rien à remettre".into());
    }
    let mut reste = String::new();
    for (k, quoi, fait, defait) in [(ajouts.onglets, "onglet", "détaché", "rattaché"), (ajouts.programmes, "programme", "lancé", "refermé")] {
        if k > 0 {
            let (p, verbe) = (plural(k), if k > 1 { "ne sont" } else { "n'est" });
            reste.push_str(&format!(" ; {k} {quoi}{p} {fait}{p} par le rangement {verbe} pas {defait}{p}"));
        }
    }
    if back >= total {
        return Ok(format!("Rangement annulé : {total} fenêtre{} remise{} comme avant{reste}", plural(total), plural(total)));
    }
    Err(format!("annulation incomplète : {back} fenêtre{} sur {total} remise{} comme avant{reste}", plural(back), plural(back)))
}

/// Fenêtres qui hébergent (peut-être) la conversation Claude du pilote, dont le processus
/// `claude.exe` est `claude_pid` : terminaux dont le processus est un ancêtre de celui-ci. Windows
/// Terminal tient toutes ses fenêtres dans UN processus : s'il en a plusieurs, celles dont le titre
/// est celui de Claude Code ; aucune ne l'a : toutes (critère incertain : aucune n'est alors
/// préférée aux autres fenêtres de ce processus).
pub fn pilot_session_windows(wins: &[WinInfo], procs: &[super::delegate::Proc], claude_pid: u32) -> Vec<isize> {
    let mut chain = vec![claude_pid];
    let mut cur = claude_pid;
    for _ in 0..64 {
        let Some(p) = procs.iter().find(|p| p.pid == cur) else { break };
        if p.parent == 0 || chain.contains(&p.parent) {
            break;
        }
        chain.push(p.parent);
        cur = p.parent;
    }
    let cands: Vec<&WinInfo> =
        wins.iter().filter(|w| chain.contains(&w.pid) && crate::win::foreground::is_terminal(&w.exe, &w.class)).collect();
    let titled: Vec<isize> = cands.iter().filter(|w| super::delegate::claude_title(&w.title)).map(|w| w.hwnd).collect();
    if cands.len() <= 1 || titled.is_empty() { cands.iter().map(|w| w.hwnd).collect() } else { titled }
}

/// Fenêtres marquées « conversation du pilote ». `console` : fenêtre de premier niveau qui affiche
/// la console de son `claude.exe`, lue par le processus auxiliaire (`win::console_window`) : si
/// elle est dans la liste, c'est elle et elle seule (critère sûr, même quand Windows Terminal tient
/// plusieurs fenêtres dans un processus, avec ou sans titre de Claude Code). Sinon, le critère
/// incertain de `pilot_session_windows`.
pub fn session_marks(wins: &[WinInfo], console: Option<isize>, procs: &[super::delegate::Proc], claude_pid: u32) -> Vec<isize> {
    if let Some(h) = console.filter(|h| wins.iter().any(|w| w.hwnd == *h)) {
        return vec![h];
    }
    pilot_session_windows(wins, procs, claude_pid)
}

/// Fenêtre d'une application qu'on vient de lancer pour `q` : la fenêtre utile NOUVELLE (absente de
/// `before`) qui lui ressemble le plus, au-dessus du seuil.
pub fn launched_window<'a>(q: &str, kb_names: &[String], before: &[isize], wins: &'a [WinInfo], threshold: f64, own_pid: u32) -> Option<&'a WinInfo> {
    let fresh: Vec<WinInfo> = wins.iter().filter(|w| !before.contains(&w.hwnd) && useful(w, own_pid, true)).cloned().collect();
    let h = find_window(q, kb_names, &fresh, true, threshold, &[])?.hwnd;
    wins.iter().find(|w| w.hwnd == h)
}

// ------------------------------------------------------------------ exécution

/// Poignée Win32 d'une fenêtre lue par `win::list`.
pub(crate) fn win_handle(hwnd: isize) -> windows::Win32::Foundation::HWND {
    windows::Win32::Foundation::HWND(hwnd as *mut core::ffi::c_void)
}

/// Contexte d'un rangement : base de connaissance et seuil de correspondance.
pub struct Ctx<'a> {
    pub kb: Option<&'a Index>,
    pub threshold: f64,
}

/// Agir (`Apply`) ou seulement calculer le plan (`Dry` : `pilote-essai --sans-action`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    Apply,
    Dry,
}

/// Résultat : bulle, et plan lisible (essai).
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub message: String,
    pub lines: Vec<String>,
    /// L'effet a été relu et constaté (fenêtres à leur place, onglet sélectionné). Faux : essai sans
    /// action, ou effet non vérifiable (la bulle le dit).
    pub verified: bool,
}

/// Durées des étapes d'un rangement (journal).
#[derive(Debug, Clone, Copy, Default)]
struct Timing {
    liste_ms: u64,
    onglets_ms: u64,
    application_ms: u64,
    verification_ms: u64,
}

fn ms(t: Instant) -> u64 {
    t.elapsed().as_millis().min(u64::MAX as u128) as u64
}

/// Attente au plus de la fenêtre d'une application lancée pour un rangement.
const LAUNCH_WAIT: Duration = Duration::from_secs(8);
const LAUNCH_POLL: Duration = Duration::from_millis(150);
/// Fenêtre tout juste apparue : elle finit de se dessiner et de prendre sa taille.
const LAUNCH_SETTLE: Duration = Duration::from_millis(400);
/// Relecture des fenêtres après un plan appliqué : jusqu'à ce que tout soit en place, ou ce délai.
const VERIFY_WAIT: Duration = Duration::from_millis(800);
const VERIFY_POLL: Duration = Duration::from_millis(100);
/// Relecture de l'onglet sélectionné.
const TAB_SELECT_WAIT: Duration = Duration::from_secs(1);

/// Exécute l'ordre sur CE PC (ou décrit le plan). Une panique est rattrapée (Err) : le fil du
/// pilote continue.
pub fn execute(order: &ArrangeOrder, ctx: &Ctx, run: Run) -> Result<Outcome, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute_inner(order, ctx, run))) {
        Ok(r) => r,
        Err(_) => {
            tracing::error!("pilote : panique pendant le rangement (rattrapée)");
            Err("erreur interne pendant le rangement (voir le journal)".into())
        }
    }
}

/// Exécute, puis écrit la ligne de journal du rangement — aussi pour un refus précoce (écran
/// verrouillé, fenêtre introuvable). Jamais de nom dit ni de titre : type d'ordre, comptes, durées.
fn execute_inner(order: &ArrangeOrder, ctx: &Ctx, run: Run) -> Result<Outcome, String> {
    let started = Instant::now();
    let mut tm = Timing::default();
    let r = run_order(order, ctx, run, &mut tm);
    tracing::info!(
        ordre = order.kind(),
        cibles = order.target_count(),
        essai = run == Run::Dry,
        ms = ms(started),
        liste_ms = tm.liste_ms,
        onglets_ms = tm.onglets_ms,
        application_ms = tm.application_ms,
        verification_ms = tm.verification_ms,
        ok = r.is_ok(),
        verifie = r.as_ref().is_ok_and(|o| o.verified),
        "pilote : rangement"
    );
    r
}

fn run_order(order: &ArrangeOrder, ctx: &Ctx, run: Run, tm: &mut Timing) -> Result<Outcome, String> {
    if run == Run::Apply && !crate::win::foreground::input_desktop_is_default() {
        return Err("écran verrouillé ou fenêtre de sécurité (UAC)".into());
    }
    // Pixels physiques partout (Sooavoice est « per-monitor DPI aware » par son manifeste ; sinon
    // ce fil le devient le temps du rangement).
    let _dpi = win::DpiGuard::per_monitor();
    let own_pid = std::process::id();
    let self_elevated = crate::win::foreground::current_process_elevated();
    win::oublier_ajouts();
    match order {
        ArrangeOrder::Undo => match run {
            Run::Dry => {
                let n = win::saved_count();
                Ok(Outcome {
                    message: format!("{n} fenêtre(s) seraient remises comme avant"),
                    lines: vec![format!("annulation : {n} fenêtre(s) mémorisée(s) (non exécutée : --sans-action)")],
                    verified: false,
                })
            }
            // `win::undo` relit chaque fenêtre remise (état et rectangle d'avant).
            Run::Apply => {
                let t = Instant::now();
                let r = win::undo();
                tm.verification_ms += ms(t);
                let (total, back, ajouts) = r?;
                undo_message(total, back, ajouts).map(|message| Outcome { message, lines: Vec::new(), verified: true })
            }
        },
        ArrangeOrder::Tile => {
            let t = Instant::now();
            let wins = win::list();
            tm.liste_ms += ms(t);
            let fg = win::foreground_hwnd();
            let monitor = win::monitor_of(fg);
            let work = win::work_area(monitor).ok_or("zone de travail de l'écran illisible")?;
            let plan = tile_plan(&wins, fg, monitor, work, own_pid, self_elevated);
            if plan.steps.is_empty() {
                return Err(if plan.skipped_admin.is_empty() { "aucune fenêtre à ranger".into() } else { "seules des fenêtres administrateur sont ouvertes : rien rangé".into() });
            }
            if run == Run::Dry {
                let n = plan.placed();
                return Ok(Outcome { message: format!("Écran rangé : {n} fenêtre{} (non exécuté : --sans-action)", plural(n)), lines: plan.lines(), verified: false });
            }
            let effect = apply_and_check(&plan, &wins, monitor, own_pid, tm);
            tile_message(&effect, plan.skipped_admin.len()).map(|message| Outcome { message, lines: plan.lines(), verified: true })
        }
        ArrangeOrder::Named { targets, .. } => named(targets, ctx, run, own_pid, self_elevated, tm),
        ArrangeOrder::GoTab { target } => go_tab(target, ctx, run, own_pid, tm),
    }
}

/// Applique un plan (état des fenêtres touchées mémorisé d'abord, pour l'annulation), puis RELIT
/// les fenêtres jusqu'à ce que tout soit en place ou que `VERIFY_WAIT` soit passé. Une fenêtre
/// recouverte est remontée une fois en haut de la pile, puis relue. Rend l'effet constaté.
fn apply_and_check(plan: &Plan, wins: &[WinInfo], monitor: isize, own_pid: u32, tm: &mut Timing) -> Effect {
    let fg = win::foreground_hwnd();
    let mut touched: Vec<isize> = plan.steps.iter().map(|s| s.hwnd).collect();
    touched.extend(fg);
    win::save(&touched, fg);
    let report = win::apply(plan, wins);
    let t = Instant::now();
    let mut effect;
    loop {
        effect = plan_effect(plan, wins, &win::list(), monitor, own_pid);
        if (effect.all_placed() && effect.not_minimized == 0) || t.elapsed() >= VERIFY_WAIT {
            break;
        }
        std::thread::sleep(VERIFY_POLL);
    }
    let covered: Vec<isize> = effect.states.iter().filter(|(_, s)| *s == SlotState::Covered).map(|(h, _)| *h).collect();
    if !covered.is_empty() {
        for h in covered.iter().rev() {
            win::raise(*h);
        }
        if let Some(m) = plan.activate {
            win::activate(m);
        }
        std::thread::sleep(VERIFY_POLL);
        effect = plan_effect(plan, wins, &win::list(), monitor, own_pid);
    }
    tm.verification_ms += ms(t);
    tracing::info!(
        prevues = plan.placed(),
        placees = effect.placed(),
        a_reduire = plan.minimized(),
        reduites = effect.minimized,
        refusees = report.denied,
        echecs = report.failed,
        approchees = report.inexact,
        remontees = covered.len(),
        "pilote : plan appliqué"
    );
    effect
}

/// Ce qui est trouvé pour un nom, avant les lancements et les détachements.
enum Found {
    Window(isize),
    Tab(usize),
    /// Programme connu, pas encore ouvert : à lancer.
    Launch(super::quick::QuickCommand),
}

/// Lance l'application de `target` et attend sa fenêtre (`LAUNCH_WAIT` au plus).
fn launch_and_wait(target: &Target, cmd: &super::quick::QuickCommand, names: &[String], ctx: &Ctx, own_pid: u32) -> Result<isize, String> {
    let before: Vec<isize> = win::list().iter().map(|w| w.hwnd).collect();
    super::quick::launch(cmd).map_err(|e| format!("{} n'est pas ouvert et n'a pas pu être lancé ({e}) ; rien n'est placé", target.spoken))?;
    let deadline = Instant::now() + LAUNCH_WAIT;
    loop {
        std::thread::sleep(LAUNCH_POLL);
        let wins = win::list();
        if let Some(w) = launched_window(&target.name, names, &before, &wins, ctx.threshold, own_pid) {
            std::thread::sleep(LAUNCH_SETTLE);
            win::noter_programme_lance();
            return Ok(w.hwnd);
        }
        if Instant::now() >= deadline {
            return Err(format!("{} a été lancé, mais sa fenêtre n'est pas apparue en {} s ; rien n'est placé", target.spoken, LAUNCH_WAIT.as_secs()));
        }
    }
}

fn admin_error(spoken: &str) -> String {
    format!("{spoken} est une fenêtre administrateur : je ne peux pas la déplacer ; rien n'est placé")
}

/// Disposition nommée : chaque nom trouvé (programme, titre, onglet), programmes connus pas encore
/// ouverts lancés, onglets détachés, colonnes, puis relecture. Un nom introuvable ou une fenêtre
/// administrateur : rien n'est placé (ni lancé, ni détaché, ni réduit).
fn named(targets: &[Target], ctx: &Ctx, run: Run, own_pid: u32, self_elevated: bool, tm: &mut Timing) -> Result<Outcome, String> {
    let t = Instant::now();
    let mut wins = win::list();
    win::mark_pilot_session(&mut wins);
    tm.liste_ms += ms(t);
    let cands: Vec<WinInfo> = wins.iter().filter(|w| useful(w, own_pid, true)).cloned().collect();
    let resolver = super::quick::Resolver { kb: ctx.kb, threshold: ctx.threshold, start_menu_fallback: false, search_unknown: false };
    let mut tab_reader: Option<Result<(tabs::Uia, Vec<tabs::LiveTab>), String>> = None;
    let mut found: Vec<Found> = Vec::new();
    let mut all_names: Vec<Vec<String>> = Vec::new();
    let mut taken: Vec<isize> = Vec::new();
    let mut taken_tabs: Vec<usize> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for t in targets {
        let names = kb_names(&t.name, ctx.kb, ctx.threshold);
        all_names.push(names.clone());
        if !t.tab
            && let Some(w) = find_window(&t.name, &names, &cands, false, ctx.threshold, &taken)
        {
            taken.push(w.hwnd);
            found.push(Found::Window(w.hwnd));
            continue;
        }
        let program = if t.tab { None } else { super::quick::programme_connu(&t.name, &resolver) };
        // Programme de la table ou terminal : jamais un onglet de navigateur du même nom.
        if let Some(p) = program.as_ref().filter(|p| p.jamais_onglet) {
            found.push(Found::Launch(p.cmd.clone()));
            continue;
        }
        let first_read = tab_reader.is_none();
        let t_tabs = Instant::now();
        let reader = tab_reader.get_or_insert_with(|| tabs::Uia::open().map(|u| {
            let live = u.tabs(&cands);
            (u, live)
        }));
        if first_read {
            tm.onglets_ms += ms(t_tabs);
        }
        let pick = match reader {
            Ok((_, live)) if !live.is_empty() => {
                let free: Vec<TabInfo> = live
                    .iter()
                    .enumerate()
                    .map(|(i, x)| if taken_tabs.contains(&i) { TabInfo::default() } else { x.info.clone() })
                    .collect();
                find_tab(&t.name, &names, &free, ctx.threshold).map(|i| {
                    taken_tabs.push(i);
                    Found::Tab(i)
                })
            }
            // Onglets illisibles : titre de la fenêtre du navigateur (onglet actif), fenêtre entière.
            _ => find_window(&t.name, &names, &cands, true, ctx.threshold, &taken).map(|w| w.hwnd).map(|h| {
                taken.push(h);
                Found::Window(h)
            }),
        };
        match (pick, program) {
            (Some(f), _) => found.push(f),
            (None, Some(p)) => found.push(Found::Launch(p.cmd)),
            (None, None) => missing.push(t.spoken.clone()),
        }
    }
    if !missing.is_empty() {
        return Err(format!("{} introuvable{} : rien n'est placé", missing.join(", "), if missing.len() > 1 { "s" } else { "" }));
    }
    let live: &[tabs::LiveTab] = match &tab_reader {
        Some(Ok((_, l))) => l,
        _ => &[],
    };
    let infos: Vec<TabInfo> = live.iter().map(|l| l.info.clone()).collect();
    let by_hwnd = |h: isize, list: &[WinInfo]| list.iter().find(|w| w.hwnd == h).cloned();
    // Fenêtre administrateur nommée : refus AVANT tout lancement, détachement ou réduction.
    for (k, f) in found.iter().enumerate() {
        let h = match f {
            Found::Window(h) => Some(*h),
            Found::Tab(i) => infos.get(*i).map(|t| t.window),
            Found::Launch(_) => None,
        };
        if h.and_then(|h| by_hwnd(h, &wins)).is_some_and(|w| blocked_by_uipi(&w, self_elevated)) {
            return Err(admin_error(&targets[k].spoken));
        }
    }
    let fg = win::foreground_hwnd();
    let monitor = win::monitor_of(fg);
    let work = win::work_area(monitor).ok_or("zone de travail de l'écran illisible")?;
    let same_window = |k: usize| format!("{} : même fenêtre qu'un autre nom, rien n'est placé", targets[k].spoken);
    // Deux noms pour une même fenêtre : refus AVANT tout lancement (la fenêtre d'un programme
    // lancé est toujours nouvelle : elle ne change rien à ce contrôle).
    let prelim: Vec<Pick> = found
        .iter()
        .enumerate()
        .map(|(k, f)| match f {
            Found::Window(h) => Pick::Window(*h),
            Found::Tab(i) => Pick::Tab(*i),
            Found::Launch(_) => Pick::Window(isize::MIN + k as isize),
        })
        .collect();
    resolve_tabs(&prelim, &infos).map_err(same_window)?;
    // Programmes pas encore ouverts : lancés, fenêtre attendue.
    let mut picks: Vec<Pick> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut fakes: Vec<WinInfo> = Vec::new();
    for (k, f) in found.iter().enumerate() {
        match f {
            Found::Window(h) => picks.push(Pick::Window(*h)),
            Found::Tab(i) => picks.push(Pick::Tab(*i)),
            Found::Launch(cmd) if run == Run::Dry => {
                let h = -1000 - k as isize;
                lines.push(format!("{} : pas ouvert, serait lancé ({}), sa fenêtre attendue puis placée", targets[k].spoken, cmd.describe()));
                fakes.push(WinInfo { hwnd: h, exe: "(application lancée)".into(), title: targets[k].spoken.clone(), ..Default::default() });
                picks.push(Pick::Window(h));
            }
            Found::Launch(cmd) => {
                let t_app = Instant::now();
                let r = launch_and_wait(&targets[k], cmd, &all_names[k], ctx, own_pid);
                tm.application_ms += ms(t_app);
                picks.push(Pick::Window(r?));
            }
        }
    }
    let resolved = resolve_tabs(&picks, &infos).map_err(same_window)?;
    if run == Run::Dry {
        let mut fake: Vec<WinInfo> = Vec::new();
        for (k, s) in resolved.iter().enumerate() {
            match s {
                Placing::Window(h) => fake.extend(by_hwnd(*h, &wins).or_else(|| by_hwnd(*h, &fakes))),
                Placing::Detach(i) => {
                    let parent = by_hwnd(infos[*i].window, &wins).map(|w| w.label()).unwrap_or_default();
                    lines.push(format!("onglet « {} » de {parent} : détaché dans une nouvelle fenêtre (menu de l'onglet)", infos[*i].title));
                    fake.push(WinInfo {
                        hwnd: -(k as isize) - 1,
                        exe: "(nouvelle fenêtre)".into(),
                        title: infos[*i].title.clone(),
                        ..Default::default()
                    });
                }
            }
        }
        let plan = named_plan(&fake, &wins, monitor, work, own_pid, self_elevated);
        lines.extend(plan.lines());
        return Ok(Outcome { message: format!("Disposition : {} fenêtres (non exécutée : --sans-action)", fake.len()), lines, verified: false });
    }
    // Détachements d'abord (jamais de fermeture : « Déplacer l'onglet vers une nouvelle fenêtre »).
    let mut hwnds: Vec<isize> = Vec::new();
    for (k, s) in resolved.iter().enumerate() {
        match s {
            Placing::Window(h) => hwnds.push(*h),
            Placing::Detach(i) => {
                let Some(Ok((uia, _))) = &tab_reader else { return Err("onglets illisibles".into()) };
                let tab = &live[*i];
                let spoken = targets.get(k).map(|t| t.spoken.as_str()).unwrap_or("?");
                let t_tabs = Instant::now();
                let r = uia.detach(tab);
                tm.onglets_ms += ms(t_tabs);
                hwnds.push(r.map_err(|e| detach_error(spoken, &e))?);
                win::noter_onglet_detache();
            }
        }
    }
    let t = Instant::now();
    let wins = win::list();
    tm.liste_ms += ms(t);
    let mut slot_wins: Vec<WinInfo> = Vec::new();
    for (k, h) in hwnds.iter().enumerate() {
        let w = by_hwnd(*h, &wins).ok_or("une fenêtre a disparu pendant le rangement")?;
        // Fenêtre lancée ou détachée entre-temps : même règle.
        if blocked_by_uipi(&w, self_elevated) {
            return Err(admin_error(targets.get(k).map(|t| t.spoken.as_str()).unwrap_or("?")));
        }
        slot_wins.push(w);
    }
    let plan = named_plan(&slot_wins, &wins, monitor, work, own_pid, self_elevated);
    let effect = apply_and_check(&plan, &wins, monitor, own_pid, tm);
    let names: Vec<&str> = targets.iter().map(|t| t.spoken.as_str()).collect();
    named_message(&names, &hwnds, &effect, plan.skipped_admin.len()).map(|message| Outcome { message, lines: plan.lines(), verified: true })
}

/// Erreur d'un onglet non détaché : le nom DIT, jamais le titre de l'onglet (lu par UI
/// Automation, il peut être privé : objet d'un courriel, navigation privée), car l'erreur part
/// dans l'historique du pilote et à Claude.
fn detach_error(spoken: &str, e: &str) -> String {
    format!("onglet {spoken} non détaché : {e} ; rien n'est placé")
}

/// Bulle (ou erreur) de « va sur l'onglet X » d'après ce qui est relu : l'onglet est-il sélectionné
/// (`None` : illisible), sa fenêtre est-elle au premier plan. Rend (bulle, vérifié).
pub fn tab_message(spoken: &str, selected: Option<bool>, front: bool) -> Result<(String, bool), String> {
    match (selected, front) {
        (Some(false), _) => Err(format!("l'onglet {spoken} n'a pas été sélectionné")),
        (Some(true), false) => Err(format!("l'onglet {spoken} est sélectionné, mais sa fenêtre n'a pas pu passer au premier plan")),
        (None, false) => Err(format!("onglet {spoken} : sélection non vérifiée, et sa fenêtre n'a pas pu passer au premier plan")),
        (Some(true), true) => Ok((format!("Onglet affiché : {spoken}"), true)),
        (None, true) => Ok((format!("Onglet {spoken} demandé : sélection non vérifiée"), false)),
    }
}

/// « Va sur l'onglet X » : UI Automation, sélection relue ; sinon la recherche d'onglets de Chrome
/// (frappes : non vérifié).
fn go_tab(target: &Target, ctx: &Ctx, run: Run, own_pid: u32, tm: &mut Timing) -> Result<Outcome, String> {
    let t = Instant::now();
    let wins = win::list();
    tm.liste_ms += ms(t);
    let cands: Vec<WinInfo> = wins.iter().filter(|w| useful(w, own_pid, true)).cloned().collect();
    let names = kb_names(&target.name, ctx.kb, ctx.threshold);
    let t = Instant::now();
    let uia = tabs::Uia::open();
    let live = uia.as_ref().map(|u| u.tabs(&cands)).unwrap_or_default();
    tm.onglets_ms += ms(t);
    if !live.is_empty() {
        let infos: Vec<TabInfo> = live.iter().map(|l| l.info.clone()).collect();
        let i = find_tab(&target.name, &names, &infos, ctx.threshold).ok_or_else(|| format!("Onglet {} introuvable", target.spoken))?;
        let tab = &live[i];
        if run == Run::Dry {
            let parent = cands.iter().find(|w| w.hwnd == tab.info.window).map(|w| w.label()).unwrap_or_default();
            return Ok(Outcome {
                message: format!("Onglet {} (non affiché : --sans-action)", target.spoken),
                lines: vec![format!("onglet « {} » sélectionné dans {parent}, fenêtre mise au premier plan", tab.info.title)],
                verified: false,
            });
        }
        let Ok(u) = &uia else { return Err("UI Automation indisponible".into()) };
        u.select(tab)?;
        // Relu : l'onglet est-il vraiment sélectionné ?
        let t = Instant::now();
        let selected = loop {
            match u.is_selected(tab) {
                Some(true) => break Some(true),
                s if t.elapsed() >= TAB_SELECT_WAIT => break s,
                _ => std::thread::sleep(VERIFY_POLL),
            }
        };
        let front = win::activate(tab.info.window);
        tm.verification_ms += ms(t);
        return tab_message(&target.spoken, selected, front).map(|(message, verified)| Outcome { message, lines: Vec::new(), verified });
    }
    // Onglets illisibles : recherche d'onglets de Chrome (Ctrl+Maj+A, nom, Entrée).
    let chrome = cands.iter().find(|w| w.exe.eq_ignore_ascii_case("chrome.exe")).ok_or_else(|| format!("Onglet {} introuvable (aucune fenêtre de Chrome)", target.spoken))?;
    if run == Run::Dry {
        return Ok(Outcome {
            message: format!("Onglet {} : recherche d'onglets de Chrome (non exécutée : --sans-action)", target.spoken),
            lines: vec![format!("onglets illisibles : {} au premier plan, Ctrl+Maj+A, « {} », Entrée", chrome.label(), target.name)],
            verified: false,
        });
    }
    tabs::tab_search(chrome, &target.name)?;
    // Frappes envoyées à Chrome : rien ne dit que l'onglet existe ni qu'il est affiché.
    Ok(Outcome { message: format!("Onglet {} cherché dans Chrome par frappes : non vérifié", target.spoken), lines: Vec::new(), verified: false })
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests;

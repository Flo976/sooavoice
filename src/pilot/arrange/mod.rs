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
//! - « va sur l'onglet X » : l'onglet est sélectionné (UI Automation) et sa fenêtre affichée ;
//! - « annule le rangement », « remets comme avant » : position, taille et état de chaque fenêtre
//!   touchée par le dernier rangement (un seul niveau).
//!
//! Ce fichier est PUR (analyse des phrases, filtre des fenêtres utiles, rectangles, choix des
//! fenêtres et des onglets, plan) : testé sans fenêtre. `win` (Win32) et `tabs` (UI Automation)
//! agissent ; `execute` les enchaîne.

pub mod tabs;
pub mod win;

use std::time::Instant;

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
    /// Description pour le journal et l'historique (noms dits, jamais de titre de fenêtre).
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
const NAMED_VERBS: &[&str] = &["mets", "met", "mettre", "place", "places", "placer", "dispose", "affiche", "range", "organise"];

/// Verbes exigés pour « X à gauche et Y à droite ».
const PLACE_VERBS: &[&str] = &["mets", "met", "mettre", "place", "places", "placer", "dispose"];

/// Fins d'une disposition en colonnes.
const COLUMN_ENDS: &[&str] = &[
    "cote a cote",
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
    let name = w.join(" ");
    Some(Target { spoken: capitalize(&name), name, tab })
}

/// Analyse une phrase : ordre de rangement ou `None` (autres ordres, Freefall).
pub fn parse(text: &str) -> Option<ArrangeOrder> {
    let norm = normalize(text);
    if norm.is_empty() {
        return None;
    }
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
    parse_named(&norm_keep_commas(text))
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

/// « mets X et Y côte à côte », « X, Y et Z en colonnes », « mets X à gauche et Y à droite ».
fn parse_named(n: &str) -> Option<ArrangeOrder> {
    let words: Vec<&str> = n.split(' ').filter(|w| !w.is_empty()).collect();
    // Colonnes.
    for end in COLUMN_ENDS {
        let ew: Vec<&str> = end.split(' ').collect();
        if words.len() > ew.len() && words[words.len() - ew.len()..] == ew[..] {
            let body = strip_verb(&words[..words.len() - ew.len()]);
            let mut body = body.to_vec();
            // « mets X et Y , côte à côte ».
            while body.last().is_some_and(|w| *w == ",") {
                body.pop();
            }
            let targets = list_names(&body)?;
            if !(2..=MAX_COLUMNS).contains(&targets.len()) {
                return None;
            }
            return Some(ArrangeOrder::Named { targets, layout: Layout::Columns });
        }
    }
    // Gauche / droite : verbe de placement obligatoire (« clique à gauche et tape X à droite » est
    // une tâche pour Freefall).
    if !words.first().is_some_and(|w| PLACE_VERBS.contains(w)) {
        return None;
    }
    let body = strip_verb(&words);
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
fn has_words(hay: &str, needle: &str) -> bool {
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
/// à égalité, la plus haute (la plus récente). `taken` : fenêtres déjà choisies.
pub fn find_window<'a>(q: &str, kb_names: &[String], wins: &'a [WinInfo], browser_titles: bool, threshold: f64, taken: &[isize]) -> Option<&'a WinInfo> {
    let mut best: Option<(f64, &WinInfo)> = None;
    for w in wins.iter().filter(|w| !taken.contains(&w.hwnd)) {
        let s = window_score(q, kb_names, w, browser_titles);
        if s >= threshold && best.is_none_or(|(b, _)| s > b) {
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
fn file_stem(target: &str) -> String {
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
}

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

/// Bulle d'un rangement appliqué.
fn report_message(head: &str, plan: &Plan, report: &win::Report) -> String {
    let mut m = head.to_string();
    if plan.minimized() > 0 {
        m.push_str(&format!(", {} réduite{}", plan.minimized(), if plan.minimized() > 1 { "s" } else { "" }));
    }
    let admin = plan.skipped_admin.len() + report.denied;
    if admin > 0 {
        m.push_str(&format!(" ({admin} fenêtre{} administrateur ignorée{})", plural(admin), plural(admin)));
    }
    if report.failed > 0 {
        m.push_str(&format!(" ({} fenêtre{} non déplacée{})", report.failed, plural(report.failed), plural(report.failed)));
    }
    m
}

fn plural(n: usize) -> &'static str {
    if n > 1 { "s" } else { "" }
}

fn execute_inner(order: &ArrangeOrder, ctx: &Ctx, run: Run) -> Result<Outcome, String> {
    let started = Instant::now();
    if run == Run::Apply && !crate::win::foreground::input_desktop_is_default() {
        return Err("écran verrouillé ou fenêtre de sécurité (UAC)".into());
    }
    // Pixels physiques partout (Sooavoice est « per-monitor DPI aware » par son manifeste ; sinon
    // ce fil le devient le temps du rangement).
    let _dpi = win::DpiGuard::per_monitor();
    let own_pid = std::process::id();
    let self_elevated = crate::win::foreground::current_process_elevated();
    let r = match order {
        ArrangeOrder::Undo => match run {
            Run::Dry => {
                let n = win::saved_count();
                Ok(Outcome {
                    message: format!("{n} fenêtre(s) seraient remises comme avant"),
                    lines: vec![format!("annulation : {n} fenêtre(s) mémorisée(s) (non exécutée : --sans-action)")],
                })
            }
            Run::Apply => win::undo().map(|n| Outcome { message: format!("Rangement annulé : {n} fenêtre{} remise{} comme avant", plural(n), plural(n)), lines: Vec::new() }),
        },
        ArrangeOrder::Tile => {
            let wins = win::list();
            let fg = win::foreground_hwnd();
            let monitor = win::monitor_of(fg);
            let work = win::work_area(monitor).ok_or("zone de travail de l'écran illisible")?;
            let plan = tile_plan(&wins, fg, monitor, work, own_pid, self_elevated);
            if plan.steps.is_empty() {
                return Err(if plan.skipped_admin.is_empty() { "aucune fenêtre à ranger".into() } else { "seules des fenêtres administrateur sont ouvertes : rien rangé".into() });
            }
            apply_plan(&plan, &wins, run, &format!("Écran rangé : {} fenêtre{}", plan.placed(), plural(plan.placed())))
        }
        ArrangeOrder::Named { targets, .. } => named(targets, ctx, run, own_pid, self_elevated),
        ArrangeOrder::GoTab { target } => go_tab(target, ctx, run, own_pid),
    };
    tracing::info!(ordre = %order.describe(), ms = started.elapsed().as_millis() as u64, ok = r.is_ok(), "pilote : rangement");
    r
}

/// Applique (ou décrit) un plan, après avoir mémorisé l'état des fenêtres touchées (annulation).
fn apply_plan(plan: &Plan, wins: &[WinInfo], run: Run, head: &str) -> Result<Outcome, String> {
    let lines = plan.lines();
    if run == Run::Dry {
        return Ok(Outcome { message: format!("{head} (non exécuté : --sans-action)"), lines });
    }
    let fg = win::foreground_hwnd();
    let mut touched: Vec<isize> = plan.steps.iter().map(|s| s.hwnd).collect();
    touched.extend(fg);
    win::save(&touched, fg);
    let report = win::apply(plan, wins);
    tracing::info!(placees = plan.placed(), reduites = plan.minimized(), refusees = report.denied, echecs = report.failed, "pilote : plan appliqué");
    Ok(Outcome { message: report_message(head, plan, &report), lines })
}

/// Disposition nommée : chaque nom trouvé (programme, titre, onglet), onglets détachés, puis
/// colonnes. Un nom introuvable : rien n'est placé.
fn named(targets: &[Target], ctx: &Ctx, run: Run, own_pid: u32, self_elevated: bool) -> Result<Outcome, String> {
    let wins = win::list();
    let cands: Vec<WinInfo> = wins.iter().filter(|w| useful(w, own_pid, true)).cloned().collect();
    let mut tab_reader: Option<Result<(tabs::Uia, Vec<tabs::LiveTab>), String>> = None;
    let mut slots: Vec<Pick> = Vec::new();
    let mut taken: Vec<isize> = Vec::new();
    let mut taken_tabs: Vec<usize> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for t in targets {
        let names = kb_names(&t.name, ctx.kb, ctx.threshold);
        if !t.tab
            && let Some(w) = find_window(&t.name, &names, &cands, false, ctx.threshold, &taken)
        {
            taken.push(w.hwnd);
            slots.push(Pick::Window(w.hwnd));
            continue;
        }
        let reader = tab_reader.get_or_insert_with(|| tabs::Uia::open().map(|u| {
            let live = u.tabs(&cands);
            (u, live)
        }));
        match reader {
            Ok((_, live)) if !live.is_empty() => {
                let infos: Vec<TabInfo> = live.iter().map(|l| l.info.clone()).collect();
                let free: Vec<TabInfo> = infos
                    .iter()
                    .enumerate()
                    .map(|(i, x)| if taken_tabs.contains(&i) { TabInfo::default() } else { x.clone() })
                    .collect();
                match find_tab(&t.name, &names, &free, ctx.threshold) {
                    Some(i) => {
                        taken_tabs.push(i);
                        slots.push(Pick::Tab(i));
                    }
                    None => missing.push(t.spoken.clone()),
                }
            }
            _ => {
                // Onglets illisibles : titre de la fenêtre du navigateur (onglet actif), fenêtre entière.
                match find_window(&t.name, &names, &cands, true, ctx.threshold, &taken) {
                    Some(w) => {
                        taken.push(w.hwnd);
                        slots.push(Pick::Window(w.hwnd));
                    }
                    None => missing.push(t.spoken.clone()),
                }
            }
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
    let resolved = resolve_tabs(&slots, &infos).map_err(|k| format!("{} : même fenêtre qu'un autre nom, rien n'est placé", targets[k].spoken))?;
    let fg = win::foreground_hwnd();
    let monitor = win::monitor_of(fg);
    let work = win::work_area(monitor).ok_or("zone de travail de l'écran illisible")?;
    let by_hwnd = |h: isize, list: &[WinInfo]| list.iter().find(|w| w.hwnd == h).cloned();
    if run == Run::Dry {
        let mut lines = Vec::new();
        let mut fake: Vec<WinInfo> = Vec::new();
        for (k, s) in resolved.iter().enumerate() {
            match s {
                Placing::Window(h) => fake.extend(by_hwnd(*h, &wins)),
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
        return Ok(Outcome { message: format!("Disposition : {} fenêtres (non exécutée : --sans-action)", fake.len()), lines });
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
                let h = uia.detach(tab).map_err(|e| detach_error(spoken, &e))?;
                hwnds.push(h);
            }
        }
    }
    let wins = win::list();
    let mut slot_wins: Vec<WinInfo> = Vec::new();
    for h in &hwnds {
        slot_wins.push(by_hwnd(*h, &wins).ok_or("une fenêtre a disparu pendant le rangement")?);
    }
    let plan = named_plan(&slot_wins, &wins, monitor, work, own_pid, self_elevated);
    let names: Vec<&str> = targets.iter().map(|t| t.spoken.as_str()).collect();
    apply_plan(&plan, &wins, run, &format!("Disposition : {}", names.join(" | ")))
}

/// Erreur d'un onglet non détaché : le nom DIT, jamais le titre de l'onglet (lu par UI
/// Automation, il peut être privé : objet d'un courriel, navigation privée), car l'erreur part
/// dans le journal et l'historique du pilote.
fn detach_error(spoken: &str, e: &str) -> String {
    format!("onglet {spoken} non détaché : {e} ; rien n'est placé")
}

/// « Va sur l'onglet X » : UI Automation ; sinon la recherche d'onglets de Chrome.
fn go_tab(target: &Target, ctx: &Ctx, run: Run, own_pid: u32) -> Result<Outcome, String> {
    let wins = win::list();
    let cands: Vec<WinInfo> = wins.iter().filter(|w| useful(w, own_pid, true)).cloned().collect();
    let names = kb_names(&target.name, ctx.kb, ctx.threshold);
    let uia = tabs::Uia::open();
    let live = uia.as_ref().map(|u| u.tabs(&cands)).unwrap_or_default();
    if !live.is_empty() {
        let infos: Vec<TabInfo> = live.iter().map(|l| l.info.clone()).collect();
        let i = find_tab(&target.name, &names, &infos, ctx.threshold).ok_or_else(|| format!("Onglet {} introuvable", target.spoken))?;
        let tab = &live[i];
        if run == Run::Dry {
            let parent = cands.iter().find(|w| w.hwnd == tab.info.window).map(|w| w.label()).unwrap_or_default();
            return Ok(Outcome {
                message: format!("Onglet {} (non affiché : --sans-action)", target.spoken),
                lines: vec![format!("onglet « {} » sélectionné dans {parent}, fenêtre mise au premier plan", tab.info.title)],
            });
        }
        let Ok(u) = &uia else { return Err("UI Automation indisponible".into()) };
        u.select(tab)?;
        win::activate(tab.info.window);
        return Ok(Outcome { message: format!("Onglet affiché : {}", target.spoken), lines: Vec::new() });
    }
    // Onglets illisibles : recherche d'onglets de Chrome (Ctrl+Maj+A, nom, Entrée).
    let chrome = cands.iter().find(|w| w.exe.eq_ignore_ascii_case("chrome.exe")).ok_or_else(|| format!("Onglet {} introuvable (aucune fenêtre de Chrome)", target.spoken))?;
    if run == Run::Dry {
        return Ok(Outcome {
            message: format!("Onglet {} : recherche d'onglets de Chrome (non exécutée : --sans-action)", target.spoken),
            lines: vec![format!("onglets illisibles : {} au premier plan, Ctrl+Maj+A, « {} », Entrée", chrome.label(), target.name)],
        });
    }
    tabs::tab_search(chrome, &target.name)?;
    Ok(Outcome { message: format!("Onglet cherché : {}", target.spoken), lines: Vec::new() })
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests;

//! Icônes dessinées en code (pas de fichier image), dérivées du logo Sooatek : tuile carrée aux
//! coins arrondis, couleur selon l'état, et le « s » du logo (glyphe extrait du wordmark) en blanc ;
//! barre oblique quand l'écoute est coupée, cadre ambre en mode « CPU de secours ».
//!
//! Couleurs : nuit Sooatek (dégradé) = coupé, ardoise = chargement, vert = écoute,
//! bleu marque = transcription, rouge = erreur (`theme`).
//! Mode pilote : violet (#7c3aed, palette `SPEAKERS`), violet clair pendant la transcription ;
//! point ambre = tâche Freefall en cours, cadre ambre + point = confirmation demandée,
//! point ardoise = modèle non prêt.
//! Priorité : erreur > transcription > écoute > coupé (cf. `types::UiStatus`).
//! Bouton flottant seulement : petit carré bleu (`accent_text` du thème clair) cerné de blanc dans
//! le coin bas-droit quand le mode « correction auto » est allumé ; absent quand il est éteint (pas
//! de contour vide : illisible à 48 px sur la tuile nuit). Le liseré blanc le détache de toutes les
//! couleurs de tuile, et du bureau clair comme sombre. Un clic dans ce coin bascule le mode
//! (`dans_coin_correction`).
//! Bouton flottant seulement : point rouge cerné de blanc, coin haut-droit, pendant une réunion
//! (sans lui, une réunion enregistrée ressemble à un micro coupé).

use crate::types::{BackendState, ListenState, PilotPhase, UiStatus};
use crate::ui::theme;

/// Couleur RGB.
pub type Rgb = (u8, u8, u8);

const fn rgb(c: theme::Rgb) -> Rgb {
    (c.0, c.1, c.2)
}

/// Coupé : dégradé nuit de la charte (haut → bas).
pub const COLOR_OFF: Rgb = rgb(theme::brand::NIGHT_1);
pub const COLOR_OFF_BOTTOM: Rgb = rgb(theme::brand::NIGHT_2);
/// Écoute : vert de la charte (`ok` du thème clair, éclairci pour la petite taille).
pub const COLOR_LISTENING: Rgb = (0x17, 0x8a, 0x5b);
/// Transcription : bleu de la marque (`--brand`).
pub const COLOR_TRANSCRIBING: Rgb = rgb(theme::brand::BRAND);
/// Erreur : `danger` de la charte (thème clair).
pub const COLOR_ERROR: Rgb = rgb(theme::LIGHT.danger);
/// Cadre « CPU de secours » : ambre (avertissement).
pub const COLOR_CPU_RING: Rgb = (0xF5, 0x9E, 0x0B);
/// Chargement du modèle : ardoise (`line_strong` du thème clair).
pub const COLOR_LOADING: Rgb = rgb(theme::LIGHT.line_strong);
/// Mode pilote : violet de la palette des intervenants (`theme::SPEAKERS`).
pub const COLOR_PILOT: Rgb = rgb(theme::SPEAKERS[1].0);
/// Mode pilote, transcription en cours : violet clair.
pub const COLOR_PILOT_TRANSCRIBING: Rgb = rgb(theme::SPEAKERS[1].1);
/// Point « tâche en cours » / « confirmation » du pilote : ambre.
pub const COLOR_PILOT_TASK: Rgb = COLOR_CPU_RING;
/// Point « réunion en cours » du bouton flottant : rouge plus vif que la tuile d'erreur.
pub const COLOR_MEETING: Rgb = (0xD9, 0x2D, 0x20);
/// Point « modèle non prêt » du pilote : ardoise claire.
pub const COLOR_PILOT_NOT_READY: Rgb = (0xCB, 0xD5, 0xE1);
/// Carré « correction auto » (bouton flottant) : bleu d'accent du thème clair, cerné de blanc.
pub const COLOR_CORRECTION_AUTO: Rgb = rgb(theme::LIGHT.accent_text);

/// Carré « correction auto », en fraction du côté du bouton : centre et demi-côté (côté = 25 %).
const COIN_CX: f32 = 0.80;
const COIN_CY: f32 = 0.77;
const COIN_H: f32 = 0.125;
/// Zone de clic du coin (fraction du côté) : un peu plus large que le carré, jusqu'au bord.
const COIN_CLIC_X: f32 = 0.62;
const COIN_CLIC_Y: f32 = 0.60;

/// Vrai si le point (`x`, `y`, pixels du bouton depuis son coin haut-gauche) tombe dans le coin
/// bas-droit du bouton de côté `size` : la zone du carré « correction auto ».
pub fn dans_coin_correction(x: i32, y: i32, size: i32) -> bool {
    if size <= 0 || x < 0 || y < 0 || x >= size || y >= size {
        return false;
    }
    let s = size as f32;
    (x as f32 + 0.5) / s >= COIN_CLIC_X && (y as f32 + 0.5) / s >= COIN_CLIC_Y
}

/// Le clic en (`x`, `y`) vise-t-il le carré « correction auto » ? Seulement s'il est dessiné
/// (mode allumé, un clic l'éteint) : mode éteint, rien n'est dessiné dans le coin et tout le bouton
/// bascule l'écoute (un clic pour couper le micro n'allume jamais un mode non demandé) ; l'allumage
/// se fait par le menu.
pub fn clic_sur_le_carre(x: i32, y: i32, size: i32, status: &UiStatus) -> bool {
    status.correction_auto && dans_coin_correction(x, y, size)
}

/// Ce qui est réellement affiché, déduit de `UiStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visual {
    Off,
    Listening,
    Transcribing,
    Error,
    /// Mode pilote, à l'écoute.
    Pilot,
    /// Mode pilote, transcription en cours.
    PilotTranscribing,
}

/// Résout la priorité d'affichage.
pub fn visual(status: &UiStatus) -> Visual {
    if status.error.is_some() || matches!(status.backend, BackendState::Unavailable { .. }) {
        return Visual::Error;
    }
    match (status.listen, status.pilot.is_some()) {
        (ListenState::Transcribing, true) => Visual::PilotTranscribing,
        (_, true) => Visual::Pilot,
        (ListenState::Transcribing, false) => Visual::Transcribing,
        (ListenState::Listening, false) => Visual::Listening,
        (ListenState::Off, false) => Visual::Off,
    }
}

/// Repère du mode pilote dessiné sur la tuile : (couleur du point, cadre ambre).
pub fn pilot_mark(status: &UiStatus) -> (Option<Rgb>, bool) {
    if visual(status) == Visual::Error {
        return (None, false);
    }
    match status.pilot {
        Some(PilotPhase::Task) => (Some(COLOR_PILOT_TASK), false),
        Some(PilotPhase::Confirm) => (Some(COLOR_PILOT_TASK), true),
        Some(PilotPhase::NotReady) => (Some(COLOR_PILOT_NOT_READY), false),
        Some(PilotPhase::Ready) | None => (None, false),
    }
}

/// Vrai si le cadre « CPU de secours » doit être dessiné.
pub fn cpu_fallback(status: &UiStatus) -> bool {
    matches!(status.backend, BackendState::CpuFallback { .. })
}

/// Remplissage de la tuile : uni, ou dégradé vertical (haut, bas).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fill {
    Solid(Rgb),
    Vertical(Rgb, Rgb),
}

impl Fill {
    fn at(self, y: f32) -> Rgb {
        match self {
            Fill::Solid(c) => c,
            Fill::Vertical(a, b) => {
                let t = y.clamp(0.0, 1.0);
                let m = |p: u8, q: u8| (p as f32 + (q as f32 - p as f32) * t).round() as u8;
                (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
            }
        }
    }
}

fn base_fill(status: &UiStatus) -> Fill {
    match visual(status) {
        Visual::Error => Fill::Solid(COLOR_ERROR),
        Visual::Transcribing => Fill::Solid(COLOR_TRANSCRIBING),
        Visual::Listening => Fill::Solid(COLOR_LISTENING),
        Visual::Pilot => Fill::Solid(COLOR_PILOT),
        Visual::PilotTranscribing => Fill::Solid(COLOR_PILOT_TRANSCRIBING),
        Visual::Off if matches!(status.backend, BackendState::Loading) => Fill::Solid(COLOR_LOADING),
        Visual::Off => Fill::Vertical(COLOR_OFF, COLOR_OFF_BOTTOM),
    }
}

/// Taille des petites icônes de Windows (zone de notification) au DPI système : 16 à 100 %,
/// 20 à 125 %, 24 à 150 %, 32 à 200 %. L'icône est dessinée à cette taille exacte (net).
#[cfg(windows)]
pub fn tray_size() -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
    let s = unsafe { GetSystemMetrics(SM_CXSMICON) };
    if s <= 0 { 16 } else { (s as u32).clamp(16, 64) }
}

/// Ailleurs, le système met l'icône à sa taille : on la lui donne assez grande pour un écran dense.
#[cfg(not(windows))]
pub fn tray_size() -> u32 {
    64
}

/// RGBA pour tray_icon::Icon::from_rgba, à la taille des petites icônes de Windows.
pub fn tray_rgba(status: &UiStatus) -> (Vec<u8>, u32, u32) {
    tray_rgba_sized(status, tray_size())
}

/// RGBA `size`×`size` (non prémultiplié) de l'icône de notification.
pub fn tray_rgba_sized(status: &UiStatus, size: u32) -> (Vec<u8>, u32, u32) {
    let size = size.max(1);
    let px = render(status, size, Style::Tray);
    let mut out = Vec::with_capacity(px.len() * 4);
    for p in px {
        out.extend_from_slice(&[p.r, p.g, p.b, p.a]);
    }
    (out, size, size)
}

/// BGRA prémultiplié size×size pour UpdateLayeredWindow ; `pressed` = retour visuel au clic,
/// `meeting` = réunion en cours (point rouge, à la place du point éventuel du pilote).
/// Tuile un peu en retrait, avec une ombre douce (le bouton flotte au-dessus des fenêtres).
pub fn float_bgra(status: &UiStatus, size: u32, pressed: bool, meeting: bool) -> Vec<u8> {
    let px = render(status, size.max(1), Style::Float { pressed, meeting });
    let mut out = Vec::with_capacity(px.len() * 4);
    for p in px {
        let a = p.a as u32;
        let pm = |c: u8| ((c as u32 * a + 127) / 255) as u8;
        out.extend_from_slice(&[pm(p.b), pm(p.g), pm(p.r), p.a]);
    }
    out
}

/// Icône d'application (exe / fenêtres) : tuile nuit et « s » du logo, sans barre ni cadre.
pub fn app_rgba(size: u32) -> Vec<u8> {
    let status =
        UiStatus {
        listen: ListenState::Off,
        backend: BackendState::Gpu { device_name: String::new() },
        error: None,
        pilot: None,
        correction_auto: false,
        reunion: None,
    };
    render(&status, size.max(1), Style::App)
        .into_iter()
        .flat_map(|p| [p.r, p.g, p.b, p.a])
        .collect()
}

/// Infobulle : « Sooavoice — écoute (carte graphique) », « Sooavoice — coupé (processeur : …) »,
/// « Sooavoice — réunion en cours (carte graphique) »… Tronquée à 120 caractères (limite Windows : 127).
pub fn tooltip(status: &UiStatus) -> String {
    let pilot;
    let listen = match (status.pilot, status.listen) {
        // La dictée est suspendue : ce qui compte est que le son est enregistré, ou ne l'est plus.
        _ if status.reunion == Some(false) => "réunion en cours",
        _ if status.reunion == Some(true) => "réunion en pause",
        (Some(p), ListenState::Transcribing) if p == PilotPhase::Ready => "pilote : transcription",
        (Some(p), _) => {
            pilot = format!("pilote : {}", p.label());
            pilot.as_str()
        }
        (None, ListenState::Off) => "coupé",
        (None, ListenState::Listening) => "écoute",
        (None, ListenState::Transcribing) => "transcription",
    };
    let backend = match &status.backend {
        BackendState::Loading => "chargement du modèle".to_string(),
        BackendState::Gpu { .. } => "carte graphique".to_string(),
        BackendState::CpuFallback { .. } => format!("processeur : {}", status.backend.motif()),
        BackendState::Distant { nom } => format!("transcription par {nom}"),
        BackendState::Unavailable { .. } => "transcription impossible".to_string(),
    };
    let s = match &status.error {
        Some(err) => format!("Sooavoice — erreur : {} ({listen}, {backend})", err.trim()),
        None => format!("Sooavoice — {listen} ({backend})"),
    };
    truncate_chars(&s, 120)
}

/// Coupe à `max` caractères en ajoutant « … » si nécessaire.
pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

// ------------------------------------------------------------------ rendu

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Px {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

/// Pixel RGBA flottant non prémultiplié pour la composition.
#[derive(Clone, Copy, Default)]
struct Acc {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

impl Acc {
    /// Composition « over » d'une couleur unie d'opacité `cov` (0..1).
    fn over(&mut self, c: Rgb, cov: f32) {
        if cov <= 0.0 {
            return;
        }
        let sa = cov.min(1.0);
        let da = self.a;
        let oa = sa + da * (1.0 - sa);
        if oa <= 0.0 {
            return;
        }
        let mix = |s: u8, d: f32| (s as f32 * sa + d * da * (1.0 - sa)) / oa;
        self.r = mix(c.0, self.r);
        self.g = mix(c.1, self.g);
        self.b = mix(c.2, self.b);
        self.a = oa;
    }
}

/// « s » du logo Sooatek : couverture (0-255) extraite du wordmark (`assets/ui/wordmark-40.rgba`,
/// premier glyphe isolé par composante connexe), 24 × 31 px.
const S_W: usize = 24;
const S_H: usize = 31;
const S_MASK: [&str; S_H] = [
    "0000000000000f619fc0d5f1f1e0b77f3300000000000000",
    "000000000e89f4ffffffffffffffffffffcf5a0100000000",
    "00000034ddffffffffffffffffffffffffffffc52b000000",
    "000047f7ffffffffffffffffffffffffffffffffef300000",
    "001cecffffffffffffffffffffffffffffffffffffdc0800",
    "00a2ffffffffffffffffffffffffffffffffffffffff6c00",
    "18faffffffffffffffffffffffffffffffffffffffffbf00",
    "5effffffffffffffffffe87f74dfffffffffffe0ad783600",
    "7effffffffffffffffff6000001fc4b17e4a150000000000",
    "78ffffffffffffffffff9800000000000000000000000000",
    "4effffffffffffffffffffa1160000000000000000000000",
    "0af1fffffffffffffffffffff39733000000000000000000",
    "007dffffffffffffffffffffffffffcb6109000000000000",
    "0005bbffffffffffffffffffffffffffffe9680400000000",
    "000010b4ffffffffffffffffffffffffffffffd22b000000",
    "0000000064f2fffffffffffffffffffffffffffff13b0000",
    "0000000000198ff6ffffffffffffffffffffffffffeb1d00",
    "00000000000000188ef5ffffffffffffffffffffffffab00",
    "000000000000000000157eebfffffffffffffffffffffe1e",
    "000000000000000000000013a9ffffffffffffffffffff64",
    "00000000000000000000000000b8ffffffffffffffffff81",
    "000000000b3f74a7c02000000095ffffffffffffffffff77",
    "246297cefbffffffffeb7c5481f6ffffffffffffffffff4d",
    "e6fffffffffffffffffffffffffffffffffffffffffff613",
    "82ffffffffffffffffffffffffffffffffffffffffff9a00",
    "06d3ffffffffffffffffffffffffffffffffffffffea1600",
    "0033f5fffffffffffffffffffffffffffffffffff8470000",
    "000044ebfffffffffffffffffffffffffffffff049000000",
    "00000018a9fcfffffffffffffffffffffffcad1d00000000",
    "00000000002076baeffffffffffff8c1791e000000000000",
    "0000000000000000002f4442332003000000000000000000",
];

fn s_alpha(x: usize, y: usize) -> f32 {
    let row = S_MASK[y].as_bytes();
    let hex = |c: u8| match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        _ => 0,
    };
    (hex(row[2 * x]) * 16 + hex(row[2 * x + 1])) as f32 / 255.0
}

/// Intérieur du « s » : couverture lissée par B-spline cubique, seuil à 50 %.
/// Agrandi (icône 256 px de l'exe) le contour reste lisse, sans les facettes d'une interpolation
/// bilinéaire du masque 24 × 31 ; réduit, il reste net (même rendu à 16-32 px). L'anti-crénelage vient du
/// sur-échantillonnage.
fn in_glyph(u: f32, v: f32) -> bool {
    // (u, v) en pixels de la source ; centres des pixels en k + 0,5.
    let (fx, fy) = (u - 0.5, v - 0.5);
    if fx < -1.0 || fy < -1.0 || fx > S_W as f32 || fy > S_H as f32 {
        return false;
    }
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let at = |x: f32, y: f32| {
        if x < 0.0 || y < 0.0 || x >= S_W as f32 || y >= S_H as f32 { 0.0 } else { s_alpha(x as usize, y as usize) }
    };
    // Poids de la B-spline cubique pour les échantillons -1, 0, 1, 2 (lissante : gomme les bosses
    // du masque rastérisé, sans déplacer le contour de plus d'une fraction de pixel source).
    let w = |t: f32| {
        let (t2, t3) = (t * t, t * t * t);
        let u = 1.0 - t;
        [u * u * u / 6.0, (3.0 * t3 - 6.0 * t2 + 4.0) / 6.0, (-3.0 * t3 + 3.0 * t2 + 3.0 * t + 1.0) / 6.0, t3 / 6.0]
    };
    let (wx, wy) = (w(tx), w(ty));
    let mut acc = 0.0;
    for (j, wyj) in wy.iter().enumerate() {
        let mut row = 0.0;
        for (i, wxi) in wx.iter().enumerate() {
            row += wxi * at(x0 + i as f32 - 1.0, y0 + j as f32 - 1.0);
        }
        acc += wyj * row;
    }
    acc >= 0.5
}

// Fonctions de distance signée en coordonnées normalisées (0..1), négatif = à l'intérieur.

/// Carré arrondi centré en (cx, cy), demi-côté `h`, rayon `r`.
fn sd_round_box(x: f32, y: f32, cx: f32, cy: f32, h: f32, r: f32) -> f32 {
    let qx = (x - cx).abs() - (h - r);
    let qy = (y - cy).abs() - (h - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

fn sd_segment(x: f32, y: f32, ax: f32, ay: f32, bx: f32, by: f32, r: f32) -> f32 {
    let (px, py, vx, vy) = (x - ax, y - ay, bx - ax, by - ay);
    let h = ((px * vx + py * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
    ((px - vx * h).powi(2) + (py - vy * h).powi(2)).sqrt() - r
}

/// Couverture par sur-échantillonnage 4×4 (anti-crénelage simple et robuste).
fn coverage(size: u32, px: u32, py: u32, f: &dyn Fn(f32, f32) -> bool) -> f32 {
    const N: u32 = 4;
    let s = size as f32;
    let mut inside = 0;
    for j in 0..N {
        for i in 0..N {
            let x = (px as f32 + (i as f32 + 0.5) / N as f32) / s;
            let y = (py as f32 + (j as f32 + 0.5) / N as f32) / s;
            if f(x, y) {
                inside += 1;
            }
        }
    }
    inside as f32 / (N * N) as f32
}

fn darken(c: Rgb, k: f32) -> Rgb {
    let f = |v: u8| (v as f32 * k).round().clamp(0.0, 255.0) as u8;
    (f(c.0), f(c.1), f(c.2))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Tray,
    App,
    Float { pressed: bool, meeting: bool },
}

const WHITE: Rgb = (0xFF, 0xFF, 0xFF);
const SHADOW: Rgb = (0x0a, 0x1b, 0x3d);

fn render(status: &UiStatus, size: u32, style: Style) -> Vec<Px> {
    let mut fill = base_fill(status);
    let float = matches!(style, Style::Float { .. });
    if let Style::Float { pressed: true, .. } = style {
        fill = match fill {
            Fill::Solid(c) => Fill::Solid(darken(c, 0.8)),
            Fill::Vertical(a, b) => Fill::Vertical(darken(a, 0.8), darken(b, 0.8)),
        };
    }
    let (mut dot, confirm_ring) = if style == Style::App { (None, false) } else { pilot_mark(status) };
    if let Style::Float { meeting: true, .. } = style {
        dot = Some(COLOR_MEETING);
    }
    let ring = style != Style::App && (cpu_fallback(status) || confirm_ring);
    let slash = style != Style::App && visual(status) == Visual::Off;
    let s = size as f32;
    // Demi-côté de la tuile : pleine taille (moins ½ px) pour l'icône ; en retrait pour le bouton
    // flottant (place de l'ombre) ; plus petite quand le cadre ambre l'entoure.
    let outer = if float { 0.43 } else { 0.5 - 0.5 / s };
    let (cx, cy) = (0.5, if float { 0.47 } else { 0.5 });
    let ring_w = (1.6 / s).max(0.085);
    let tile = if ring { outer - ring_w - (0.8 / s).max(0.03) } else { outer };
    let radius = |h: f32| h * 0.42;
    // Glyphe : hauteur ≈ 62 % de la tuile, centré (léger décalage vers le haut, optique).
    let gh = tile * 2.0 * 0.62;
    let gw = gh * S_W as f32 / S_H as f32;
    let (gx0, gy0) = (cx - gw / 2.0, cy - gh / 2.0 - 0.01);
    // Barre oblique (coupé) : du coin haut-droit au coin bas-gauche de la tuile, en travers de la
    // diagonale du « s » (parallèle, elle se confondrait avec le trait central du glyphe).
    let k = tile * 0.62;
    let (ax, ay, bx, by) = (cx + k, cy - k, cx - k, cy + k);
    let bar_r = (0.8 / s).max(0.045) * (tile / 0.5);
    let edge_r = bar_r + (0.9 / s).max(0.035);

    let mut out = Vec::with_capacity((size * size) as usize);
    for py in 0..size {
        for px in 0..size {
            let mut acc = Acc::default();
            if float {
                // Ombre douce sous la tuile (décalée vers le bas), pas d'anti-crénelage nécessaire.
                let x = (px as f32 + 0.5) / s;
                let y = (py as f32 + 0.5) / s;
                let d = sd_round_box(x, y, cx, cy + 0.025, outer, radius(outer));
                let t = (1.0 - (d / 0.06).clamp(0.0, 1.0)).powi(2);
                acc.over(SHADOW, 0.30 * t);
            }
            if ring {
                let c = coverage(size, px, py, &|x, y| {
                    let d = sd_round_box(x, y, cx, cy, outer, radius(outer));
                    d <= 0.0 && d > -ring_w
                });
                acc.over(COLOR_CPU_RING, c);
            }
            let c = coverage(size, px, py, &|x, y| sd_round_box(x, y, cx, cy, tile, radius(tile)) <= 0.0);
            let yy = ((py as f32 + 0.5) / s - (cy - tile)) / (2.0 * tile);
            let base = fill.at(yy);
            acc.over(base, c);
            if float {
                // Liseré clair à l'intérieur de la tuile : reste visible sur un bureau sombre.
                let rim = (1.0 / s).max(0.02);
                let c = coverage(size, px, py, &|x, y| {
                    let d = sd_round_box(x, y, cx, cy, tile, radius(tile));
                    d <= 0.0 && d > -rim
                });
                acc.over(WHITE, 0.22 * c);
            }
            let glyph = move |x: f32, y: f32| in_glyph((x - gx0) / gw * S_W as f32, (y - gy0) / gh * S_H as f32);
            acc.over(WHITE, coverage(size, px, py, &glyph));
            if slash {
                // Barre blanche bordée de la couleur de la tuile, pour rester lisible sur le « s ».
                let edge = move |x: f32, y: f32| sd_segment(x, y, ax, ay, bx, by, edge_r) <= 0.0;
                let bar = move |x: f32, y: f32| sd_segment(x, y, ax, ay, bx, by, bar_r) <= 0.0;
                let tile_in = move |x: f32, y: f32| sd_round_box(x, y, cx, cy, tile, radius(tile)) <= 0.0;
                acc.over(base, coverage(size, px, py, &|x, y| edge(x, y) && tile_in(x, y)));
                acc.over(WHITE, coverage(size, px, py, &|x, y| bar(x, y) && tile_in(x, y)));
            }
            if let Some(dc) = dot {
                // Point du pilote ou de la réunion, coin haut-droit, cerné de blanc (lisible sur la tuile).
                let (dx, dy) = (cx + tile * 0.58, cy - tile * 0.58);
                let r = (tile * 0.36).max(2.2 / s);
                let rim = (0.9 / s).max(0.035);
                let disc = move |rr: f32| move |x: f32, y: f32| ((x - dx).powi(2) + (y - dy).powi(2)).sqrt() <= rr;
                acc.over(WHITE, coverage(size, px, py, &disc(r + rim)));
                acc.over(dc, coverage(size, px, py, &disc(r)));
            }
            if float && status.correction_auto {
                // Carré « correction auto », coin bas-droit, cerné de blanc (au-dessus de la barre).
                let rim = (1.0 / s).max(0.035);
                let carre = move |h: f32| move |x: f32, y: f32| sd_round_box(x, y, COIN_CX, COIN_CY, h, h * 0.3) <= 0.0;
                acc.over(WHITE, coverage(size, px, py, &carre(COIN_H + rim)));
                acc.over(COLOR_CORRECTION_AUTO, coverage(size, px, py, &carre(COIN_H)));
            }
            out.push(Px {
                r: acc.r.round().clamp(0.0, 255.0) as u8,
                g: acc.g.round().clamp(0.0, 255.0) as u8,
                b: acc.b.round().clamp(0.0, 255.0) as u8,
                a: (acc.a * 255.0).round().clamp(0.0, 255.0) as u8,
            });
        }
    }
    out
}

/// Tailles de `res/sooavoice.ico` (icône de l'exe : Explorateur, barre des tâches, épingle) :
/// 100 % à 250 % d'échelle pour la barre des tâches (16-40), grandes icônes (48-64), 256.
#[cfg(test)]
pub const EXE_ICON_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

/// Contenu de `res/sooavoice.ico` : la tuile de l'appli, rendue nette à chaque taille.
#[cfg(test)]
pub fn exe_ico() -> Vec<u8> {
    encode_ico(&EXE_ICON_SIZES.iter().map(|&s| (s, app_rgba(s))).collect::<Vec<_>>())
}

/// Encode des images RGBA carrées en fichier .ico (PNG non compressé n'étant pas trivial sans
/// dépendance, on écrit des entrées BMP 32 bits, acceptées par Windows pour toutes les tailles ≤ 256).
#[allow(dead_code)] // API publique non utilisée par l'appli (tests, démo, usages futurs)
pub fn encode_ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // réservé
    out.extend_from_slice(&1u16.to_le_bytes()); // type icône
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut blobs = Vec::new();
    for (size, rgba) in images {
        let s = *size;
        let mut b = Vec::new();
        // BITMAPINFOHEADER : hauteur doublée (couleur + masque)
        b.extend_from_slice(&40u32.to_le_bytes());
        b.extend_from_slice(&(s as i32).to_le_bytes());
        b.extend_from_slice(&((s * 2) as i32).to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&32u16.to_le_bytes());
        b.extend_from_slice(&[0u8; 24]);
        // Pixels BGRA de bas en haut
        for y in (0..s).rev() {
            for x in 0..s {
                let i = ((y * s + x) * 4) as usize;
                b.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
            }
        }
        // Masque AND (1 bit/pixel, lignes alignées sur 32 bits) : tout à 0, l'alpha fait foi.
        let row = s.div_ceil(32) * 4;
        b.extend(std::iter::repeat_n(0u8, (row * s) as usize));
        blobs.push((s, b));
    }
    let mut offset = 6 + 16 * blobs.len() as u32;
    for (s, b) in &blobs {
        let dim = if *s >= 256 { 0 } else { *s as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += b.len() as u32;
    }
    for (_, b) in blobs {
        out.extend_from_slice(&b);
    }
    out
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn st(listen: ListenState, backend: BackendState, error: Option<&str>) -> UiStatus {
        UiStatus { listen, backend, error: error.map(String::from), pilot: None, correction_auto: false, reunion: None }
    }
    fn pilote(listen: ListenState, phase: PilotPhase) -> UiStatus {
        UiStatus { pilot: Some(phase), ..st(listen, gpu(), None) }
    }
    fn gpu() -> BackendState {
        BackendState::Gpu { device_name: "RTX 5070 Ti".into() }
    }

    #[test]
    fn tooltips() {
        assert_eq!(tooltip(&st(ListenState::Listening, gpu(), None)), "Sooavoice — écoute (carte graphique)");
        assert_eq!(
            tooltip(&st(ListenState::Off, BackendState::CpuFallback { reason: "VRAM insuffisante".into() }, None)),
            "Sooavoice — coupé (processeur : la carte graphique n'a pas assez de mémoire libre)"
        );
        assert_eq!(
            tooltip(&st(ListenState::Transcribing, BackendState::Loading, None)),
            "Sooavoice — transcription (chargement du modèle)"
        );
        assert_eq!(
            tooltip(&st(ListenState::Listening, gpu(), Some("micro débranché"))),
            "Sooavoice — erreur : micro débranché (écoute, carte graphique)"
        );
        assert_eq!(tooltip(&pilote(ListenState::Listening, PilotPhase::Ready)), "Sooavoice — pilote : prêt (carte graphique)");
        assert_eq!(
            tooltip(&pilote(ListenState::Transcribing, PilotPhase::Ready)),
            "Sooavoice — pilote : transcription (carte graphique)"
        );
        assert_eq!(tooltip(&pilote(ListenState::Listening, PilotPhase::Task)), "Sooavoice — pilote : tâche en cours (carte graphique)");
        assert_eq!(
            tooltip(&pilote(ListenState::Listening, PilotPhase::Confirm)),
            "Sooavoice — pilote : confirmation demandée, Eny / Tsia (carte graphique)"
        );
        assert_eq!(tooltip(&pilote(ListenState::Listening, PilotPhase::NotReady)), "Sooavoice — pilote : modèle non prêt (carte graphique)");
        let reunion = |pause| tooltip(&UiStatus { reunion: Some(pause), ..st(ListenState::Off, gpu(), None) });
        assert_eq!(reunion(false), "Sooavoice — réunion en cours (carte graphique)");
        assert_eq!(reunion(true), "Sooavoice — réunion en pause (carte graphique)");
        let long = tooltip(&st(ListenState::Off, gpu(), Some(&"é".repeat(300))));
        assert_eq!(long.chars().count(), 120);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn visual_priority() {
        assert_eq!(visual(&st(ListenState::Transcribing, gpu(), Some("x"))), Visual::Error);
        assert_eq!(
            visual(&st(ListenState::Listening, BackendState::Unavailable { reason: "x".into() }, None)),
            Visual::Error
        );
        assert_eq!(visual(&st(ListenState::Transcribing, gpu(), None)), Visual::Transcribing);
        assert_eq!(visual(&st(ListenState::Listening, gpu(), None)), Visual::Listening);
        assert_eq!(visual(&st(ListenState::Off, gpu(), None)), Visual::Off);
        assert!(cpu_fallback(&st(ListenState::Off, BackendState::CpuFallback { reason: String::new() }, None)));
        assert_eq!(visual(&pilote(ListenState::Listening, PilotPhase::Ready)), Visual::Pilot);
        assert_eq!(visual(&pilote(ListenState::Transcribing, PilotPhase::Task)), Visual::PilotTranscribing);
        let mut e = pilote(ListenState::Listening, PilotPhase::Task);
        e.error = Some("micro".into());
        assert_eq!(visual(&e), Visual::Error);
        assert_eq!(pilot_mark(&e), (None, false));
        assert_eq!(pilot_mark(&pilote(ListenState::Listening, PilotPhase::Task)), (Some(COLOR_PILOT_TASK), false));
        assert_eq!(pilot_mark(&pilote(ListenState::Listening, PilotPhase::Confirm)), (Some(COLOR_PILOT_TASK), true));
        assert!(!cpu_fallback(&st(ListenState::Off, gpu(), None)));
    }

    fn px(buf: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    fn tray_icon_buffer_and_colors() {
        let (buf, w, h) = tray_rgba_sized(&st(ListenState::Listening, gpu(), None), 32);
        assert_eq!((w, h), (32, 32));
        assert_eq!(buf.len(), 32 * 32 * 4);
        // Coin : transparent (tuile aux coins arrondis). Bord gauche de la tuile : vert opaque.
        assert_eq!(buf[3], 0);
        let [r, g, b, a] = px(&buf, 32, 2, 16);
        assert_eq!([r, g, b, a], [COLOR_LISTENING.0, COLOR_LISTENING.1, COLOR_LISTENING.2, 255]);
        // Le « s » : du blanc au centre de l'icône (barre médiane du glyphe).
        assert!((10..22).any(|x| px(&buf, 32, x, 16)[..3] == [255, 255, 255]));
        // Cadre ambre en CPU de secours.
        let (buf, _, _) = tray_rgba_sized(&st(ListenState::Listening, BackendState::CpuFallback { reason: "x".into() }, None), 32);
        let c = px(&buf, 32, 1, 16);
        assert_eq!(&c[..3], &[COLOR_CPU_RING.0, COLOR_CPU_RING.1, COLOR_CPU_RING.2]);
        // Taille native 16 px : tuile pleine et glyphe présent.
        let (buf, w, _) = tray_rgba_sized(&st(ListenState::Transcribing, gpu(), None), 16);
        assert_eq!(w, 16);
        assert_eq!(px(&buf, 16, 1, 8), [COLOR_TRANSCRIBING.0, COLOR_TRANSCRIBING.1, COLOR_TRANSCRIBING.2, 255]);
        assert!(buf.chunks_exact(4).filter(|p| p[..3] == [255, 255, 255]).count() >= 12);
    }

    #[test]
    fn etats_distincts() {
        let states = [
            st(ListenState::Off, gpu(), None),
            st(ListenState::Off, BackendState::Loading, None),
            st(ListenState::Listening, gpu(), None),
            st(ListenState::Transcribing, gpu(), None),
            st(ListenState::Listening, gpu(), Some("x")),
            st(ListenState::Listening, BackendState::CpuFallback { reason: String::new() }, None),
            pilote(ListenState::Listening, PilotPhase::Ready),
            pilote(ListenState::Transcribing, PilotPhase::Ready),
            pilote(ListenState::Listening, PilotPhase::Task),
            pilote(ListenState::Listening, PilotPhase::Confirm),
            pilote(ListenState::Listening, PilotPhase::NotReady),
            UiStatus { backend: BackendState::CpuFallback { reason: String::new() }, ..pilote(ListenState::Listening, PilotPhase::Ready) },
        ];
        for size in [16, 32] {
            let imgs: Vec<Vec<u8>> = states.iter().map(|s| tray_rgba_sized(s, size).0).collect();
            for i in 0..imgs.len() {
                for j in i + 1..imgs.len() {
                    assert_ne!(imgs[i], imgs[j], "états {i} et {j} identiques ({size} px)");
                }
            }
        }
    }

    /// Mode pilote : tuile violette ; point ambre dans le coin haut-droit pendant une tâche.
    #[test]
    fn couleurs_du_pilote() {
        let (buf, _, _) = tray_rgba_sized(&pilote(ListenState::Listening, PilotPhase::Ready), 32);
        assert_eq!(px(&buf, 32, 2, 16), [COLOR_PILOT.0, COLOR_PILOT.1, COLOR_PILOT.2, 255]);
        let (buf, _, _) = tray_rgba_sized(&pilote(ListenState::Transcribing, PilotPhase::Ready), 32);
        assert_eq!(&px(&buf, 32, 2, 16)[..3], &[COLOR_PILOT_TRANSCRIBING.0, COLOR_PILOT_TRANSCRIBING.1, COLOR_PILOT_TRANSCRIBING.2]);
        let (buf, _, _) = tray_rgba_sized(&pilote(ListenState::Listening, PilotPhase::Task), 32);
        let amber = (20..32).flat_map(|x| (0..12).map(move |y| (x, y))).filter(|&(x, y)| px(&buf, 32, x, y)[..3] == [COLOR_PILOT_TASK.0, COLOR_PILOT_TASK.1, COLOR_PILOT_TASK.2]).count();
        assert!(amber >= 10, "point ambre : {amber} px");
        // Le bouton flottant suit.
        let f = float_bgra(&pilote(ListenState::Listening, PilotPhase::Ready), 48, false, false);
        let i = ((22 * 48 + 6) * 4) as usize;
        assert_eq!(&f[i..i + 4], &[COLOR_PILOT.2, COLOR_PILOT.1, COLOR_PILOT.0, 255]);
    }

    #[test]
    fn float_buffer_is_premultiplied() {
        let size = 48;
        let buf = float_bgra(&st(ListenState::Transcribing, gpu(), None), size, false, false);
        assert_eq!(buf.len(), (size * size * 4) as usize);
        for p in buf.chunks_exact(4) {
            assert!(p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3], "non prémultiplié : {p:?}");
        }
        let i = ((22 * size + 6) * 4) as usize;
        assert_eq!(&buf[i..i + 4], &[COLOR_TRANSCRIBING.2, COLOR_TRANSCRIBING.1, COLOR_TRANSCRIBING.0, 255]);
        // Ombre : sous la tuile, semi-transparente.
        let j = ((45 * size + 24) * 4) as usize;
        assert!(buf[j + 3] > 0 && buf[j + 3] < 120, "ombre : {:?}", &buf[j..j + 4]);
        let pressed = float_bgra(&st(ListenState::Transcribing, gpu(), None), size, true, false);
        assert!(pressed[i + 2] < buf[i + 2] || pressed[i] < buf[i]);
    }

    /// Carré « correction auto » : seulement sur le bouton flottant et si le mode est allumé ;
    /// zone de clic du coin bas-droit.
    #[test]
    fn carre_correction_auto() {
        let size = 48u32;
        let eteint = st(ListenState::Listening, gpu(), None);
        let allume = UiStatus { correction_auto: true, ..eteint.clone() };
        let (cx, cy) = ((COIN_CX * size as f32) as u32, (COIN_CY * size as f32) as u32);
        let i = ((cy * size + cx) * 4) as usize;
        let on = float_bgra(&allume, size, false, false);
        let off = float_bgra(&eteint, size, false, false);
        assert_eq!(&on[i..i + 4], &[COLOR_CORRECTION_AUTO.2, COLOR_CORRECTION_AUTO.1, COLOR_CORRECTION_AUTO.0, 255]);
        assert_ne!(&off[i..i + 4], &on[i..i + 4]);
        // Le reste de la tuile ne change pas ; l'icône de notification non plus.
        let j = ((22 * size + 6) * 4) as usize;
        assert_eq!(&on[j..j + 4], &off[j..j + 4]);
        assert_eq!(tray_rgba_sized(&allume, 16), tray_rgba_sized(&eteint, 16));
        // Zone de clic : le carré y est entier, le centre et les autres coins n'y sont pas.
        let s = size as i32;
        let (x0, y0) = (((COIN_CX - COIN_H) * s as f32) as i32, ((COIN_CY - COIN_H) * s as f32) as i32);
        let (x1, y1) = (((COIN_CX + COIN_H) * s as f32) as i32, ((COIN_CY + COIN_H) * s as f32) as i32);
        for (x, y) in [(x0 + 1, y0 + 1), (x1 - 1, y1 - 1), (cx as i32, cy as i32), (s - 1, s - 1)] {
            assert!(dans_coin_correction(x, y, s), "({x}, {y})");
        }
        for (x, y) in [(s / 2, s / 2), (s - 2, 2), (2, s - 2), (2, 2), (s, s), (-1, 40)] {
            assert!(!dans_coin_correction(x, y, s), "({x}, {y})");
        }
        assert!(!dans_coin_correction(0, 0, 0));
        // Même proportion à 150 %.
        assert!(dans_coin_correction(60, 58, 72) && !dans_coin_correction(40, 58, 72));
    }

    /// Point rouge de réunion : bouton flottant seulement, coin haut-droit, le reste ne change pas.
    #[test]
    fn point_rouge_de_reunion() {
        let size = 48u32;
        let coupe = st(ListenState::Off, gpu(), None);
        let sans = float_bgra(&coupe, size, false, false);
        let avec = float_bgra(&coupe, size, false, true);
        let rouge = |b: &[u8]| b.chunks_exact(4).filter(|p| p[..3] == [COLOR_MEETING.2, COLOR_MEETING.1, COLOR_MEETING.0]).count();
        assert_eq!(rouge(&sans), 0);
        assert!(rouge(&avec) >= 60, "{} px", rouge(&avec));
        for (i, (a, b)) in sans.chunks_exact(4).zip(avec.chunks_exact(4)).enumerate() {
            let (x, y) = (i as u32 % size, i as u32 / size);
            assert!(a == b || (x > size / 2 && y < size / 2), "({x}, {y}) a changé");
        }
        // La barre oblique passe dessous : le centre du point est rouge.
        let c = |v: f32| (v * size as f32) as usize;
        let i = (c(0.47 - 0.43 * 0.58) * size as usize + c(0.5 + 0.43 * 0.58)) * 4;
        assert_eq!(avec[i..i + 3], [COLOR_MEETING.2, COLOR_MEETING.1, COLOR_MEETING.0]);
        // Prioritaire sur le point ambre du pilote.
        let tache = float_bgra(&pilote(ListenState::Listening, PilotPhase::Task), size, false, true);
        assert!(rouge(&tache) >= 60);
    }

    /// Planche d'aperçu : chaque état aux tailles natives 16/20/24/32 puis agrandi (×6, ×4), sur
    /// barre des tâches claire et sombre ; bouton flottant (48 et 72 px, normal et enfoncé).
    /// target\\apercus\\icones.png et bouton-flottant.png. Aucune fenêtre.
    #[cfg(windows)]
    #[test]
    #[ignore = "écrit des PNG d'aperçu dans target\\apercus"]
    fn apercu_icones() {
        use crate::ui::meeting_window::tests::apercu_dir;
        use crate::ui::paint::write_png;
        let states: Vec<UiStatus> = vec![
            st(ListenState::Off, gpu(), None),
            st(ListenState::Off, BackendState::Loading, None),
            st(ListenState::Listening, gpu(), None),
            st(ListenState::Transcribing, gpu(), None),
            st(ListenState::Listening, gpu(), Some("micro")),
            st(ListenState::Listening, BackendState::CpuFallback { reason: String::new() }, None),
            st(ListenState::Off, BackendState::CpuFallback { reason: String::new() }, None),
            pilote(ListenState::Listening, PilotPhase::Ready),
            pilote(ListenState::Transcribing, PilotPhase::Ready),
            pilote(ListenState::Listening, PilotPhase::Task),
            pilote(ListenState::Listening, PilotPhase::Confirm),
            pilote(ListenState::Listening, PilotPhase::NotReady),
        ];
        // Bouton flottant seulement : mêmes états, mode « correction auto » allumé.
        let auto: Vec<UiStatus> = [
            st(ListenState::Off, gpu(), None),
            st(ListenState::Listening, gpu(), None),
            st(ListenState::Transcribing, gpu(), None),
            st(ListenState::Listening, gpu(), Some("micro")),
            pilote(ListenState::Listening, PilotPhase::Task),
        ]
        .into_iter()
        .map(|s| UiStatus { correction_auto: true, ..s })
        .collect();
        struct Sheet {
            w: i32,
            h: i32,
            px: Vec<u8>,
        }
        impl Sheet {
            fn new(w: i32, h: i32) -> Self {
                Sheet { w, h, px: vec![255; (w * h * 3) as usize] }
            }
            fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Rgb) {
                for yy in y..(y + h).min(self.h) {
                    for xx in x..(x + w).min(self.w) {
                        let i = ((yy * self.w + xx) * 3) as usize;
                        self.px[i..i + 3].copy_from_slice(&[c.0, c.1, c.2]);
                    }
                }
            }
            /// RGBA non prémultiplié, agrandi `k` fois (plus proche voisin).
            fn blit(&mut self, x: i32, y: i32, size: i32, rgba: &[u8], k: i32, premul_bgra: bool) {
                for yy in 0..size * k {
                    for xx in 0..size * k {
                        let j = (((yy / k) * size + xx / k) * 4) as usize;
                        let (r, g, b, a) = if premul_bgra {
                            (rgba[j + 2] as f32, rgba[j + 1] as f32, rgba[j] as f32, rgba[j + 3] as f32 / 255.0)
                        } else {
                            let a = rgba[j + 3] as f32 / 255.0;
                            (rgba[j] as f32 * a, rgba[j + 1] as f32 * a, rgba[j + 2] as f32 * a, a)
                        };
                        let i = (((y + yy) * self.w + x + xx) * 3) as usize;
                        let d = &mut self.px[i..i + 3];
                        d[0] = (r + d[0] as f32 * (1.0 - a)).round() as u8;
                        d[1] = (g + d[1] as f32 * (1.0 - a)).round() as u8;
                        d[2] = (b + d[2] as f32 * (1.0 - a)).round() as u8;
                    }
                }
            }
        }
        let cells: [(u32, i32); 6] = [(16, 1), (20, 1), (24, 1), (32, 1), (16, 6), (32, 4)];
        let panel_w: i32 = cells.iter().map(|(s, k)| *s as i32 * k + 8).sum::<i32>() + 8;
        let row_h = 128 + 16;
        let rows = states.len() as i32 + 1;
        let mut sh = Sheet::new(panel_w * 2, row_h * rows);
        for (pi, bg) in [(0x0e, 0x0e, 0x0e), (0xee, 0xee, 0xee)].iter().rev().enumerate() {
            sh.rect(pi as i32 * panel_w, 0, panel_w, row_h * rows, *bg);
        }
        for r in 0..rows {
            for pi in 0..2 {
                let mut x = pi * panel_w + 8;
                for (size, k) in cells {
                    let rgba = if (r as usize) < states.len() {
                        tray_rgba_sized(&states[r as usize], size).0
                    } else {
                        app_rgba(size)
                    };
                    let y = r * row_h + 8 + (128 - size as i32 * k) / 2;
                    sh.blit(x, y, size as i32, &rgba, k, false);
                    x += size as i32 * k + 8;
                }
            }
        }
        write_png(&apercu_dir().join("icones.png"), sh.w, sh.h, &sh.px).unwrap();

        // Bouton flottant : 48 px (100 %) et 72 px (150 %), normal puis enfoncé, fond clair et sombre.
        let sizes = [48u32, 72];
        let col_w = 48 + 72 + 3 * 12;
        let mut flottants: Vec<(&UiStatus, bool)> = states.iter().chain(auto.iter()).map(|s| (s, false)).collect();
        // Dernières lignes : réunion en cours, micro coupé, puis carte graphique absente.
        flottants.extend([(&states[0], true), (&states[6], true)]);
        let mut fl = Sheet::new(col_w * 2 * 2, (72 + 24) * flottants.len() as i32);
        fl.rect(0, 0, col_w * 2, fl.h, (0xf3, 0xf5, 0xf9));
        fl.rect(col_w * 2, 0, col_w * 2, fl.h, (0x12, 0x15, 0x1c));
        for (r, (stt, reunion)) in flottants.iter().enumerate() {
            for panel in 0..2 {
                for (pi, pressed) in [false, true].iter().enumerate() {
                    let mut x = panel * col_w * 2 + pi as i32 * col_w + 12;
                    for s in sizes {
                        let buf = float_bgra(stt, s, *pressed, *reunion);
                        let y = r as i32 * (72 + 24) + 12 + (72 - s as i32) / 2;
                        fl.blit(x, y, s as i32, &buf, 1, true);
                        x += s as i32 + 12;
                    }
                }
            }
        }
        write_png(&apercu_dir().join("bouton-flottant.png"), fl.w, fl.h, &fl.px).unwrap();
    }

    fn res_ico() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("res").join("sooavoice.ico")
    }

    /// Régénère res/sooavoice.ico (après un changement du dessin de l'icône) :
    /// scripts\test-interactive.ps1 -Filter genere_icone_exe -IncludeIgnored
    #[test]
    #[ignore = "écrit res/sooavoice.ico"]
    fn genere_icone_exe() {
        std::fs::write(res_ico(), exe_ico()).unwrap();
    }

    /// L'icône intégrée à l'exe est à jour avec le dessin de la charte, et contient toutes les tailles.
    #[test]
    fn icone_exe_a_jour() {
        let ico = std::fs::read(res_ico()).expect("res/sooavoice.ico absent : lancer le test genere_icone_exe");
        assert!(ico == exe_ico(), "res/sooavoice.ico périmé : relancer le test genere_icone_exe");
        let n = u16::from_le_bytes([ico[4], ico[5]]) as usize;
        let dims: Vec<u32> = (0..n).map(|i| match ico[6 + 16 * i] { 0 => 256, d => d as u32 }).collect();
        assert_eq!(dims, EXE_ICON_SIZES.to_vec());
    }

    #[test]
    fn ico_header() {
        let ico = encode_ico(&[(16, app_rgba(16)), (32, app_rgba(32))]);
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 2, 0]);
        assert_eq!(ico[6], 16);
        let size0 = u32::from_le_bytes(ico[14..18].try_into().unwrap());
        let off0 = u32::from_le_bytes(ico[18..22].try_into().unwrap());
        assert_eq!(off0, 6 + 32);
        assert_eq!(size0, 40 + 16 * 16 * 4 + 4 * 16);
        assert_eq!(ico.len() as u32, off0 + size0 + 40 + 32 * 32 * 4 + 4 * 32);
    }
}

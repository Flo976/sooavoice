//! Icônes dessinées en code (pas de fichier image) : disque coloré selon l'état + pictogramme micro,
//! anneau orange en mode « CPU de secours », barre oblique quand l'écoute est coupée.
//!
//! Couleurs : gris = coupé, vert = écoute, bleu = transcription, rouge = erreur.
//! Priorité : erreur > transcription > écoute > coupé (cf. `types::UiStatus`).

use crate::types::{BackendState, ListenState, UiStatus};

/// Couleur RGB.
pub type Rgb = (u8, u8, u8);

pub const COLOR_OFF: Rgb = (0x6B, 0x72, 0x80);
pub const COLOR_LISTENING: Rgb = (0x16, 0xA3, 0x4A);
pub const COLOR_TRANSCRIBING: Rgb = (0x25, 0x63, 0xEB);
pub const COLOR_ERROR: Rgb = (0xDC, 0x26, 0x26);
pub const COLOR_CPU_RING: Rgb = (0xF5, 0x9E, 0x0B);
pub const COLOR_LOADING: Rgb = (0x8B, 0x93, 0xA1);

/// Ce qui est réellement affiché, déduit de `UiStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visual {
    Off,
    Listening,
    Transcribing,
    Error,
}

/// Résout la priorité d'affichage.
pub fn visual(status: &UiStatus) -> Visual {
    if status.error.is_some() || matches!(status.backend, BackendState::Unavailable { .. }) {
        return Visual::Error;
    }
    match status.listen {
        ListenState::Transcribing => Visual::Transcribing,
        ListenState::Listening => Visual::Listening,
        ListenState::Off => Visual::Off,
    }
}

/// Vrai si l'anneau « CPU de secours » doit être dessiné.
pub fn cpu_fallback(status: &UiStatus) -> bool {
    matches!(status.backend, BackendState::CpuFallback { .. })
}

fn base_color(status: &UiStatus) -> Rgb {
    match visual(status) {
        Visual::Error => COLOR_ERROR,
        Visual::Transcribing => COLOR_TRANSCRIBING,
        Visual::Listening => COLOR_LISTENING,
        Visual::Off if matches!(status.backend, BackendState::Loading) => COLOR_LOADING,
        Visual::Off => COLOR_OFF,
    }
}

/// RGBA 32×32 pour tray_icon::Icon::from_rgba.
pub fn tray_rgba(status: &UiStatus) -> (Vec<u8>, u32, u32) {
    let size = 32;
    let px = render(status, size, false);
    let mut out = Vec::with_capacity(px.len() * 4);
    for p in px {
        // Icône : RGBA non prémultiplié.
        out.extend_from_slice(&[p.r, p.g, p.b, p.a]);
    }
    (out, size, size)
}

/// BGRA prémultiplié size×size pour UpdateLayeredWindow ; `pressed` = retour visuel au clic.
pub fn float_bgra(status: &UiStatus, size: u32, pressed: bool) -> Vec<u8> {
    let px = render(status, size.max(1), pressed);
    let mut out = Vec::with_capacity(px.len() * 4);
    for p in px {
        let a = p.a as u32;
        let pm = |c: u8| ((c as u32 * a + 127) / 255) as u8;
        out.extend_from_slice(&[pm(p.b), pm(p.g), pm(p.r), p.a]);
    }
    out
}

/// Icône d'application (exe / fenêtres) : état « écoute », sans anneau.
#[allow(dead_code)] // API publique non utilisée par l'appli (tests, démo, usages futurs)
pub fn app_rgba(size: u32) -> Vec<u8> {
    let status = UiStatus {
        listen: ListenState::Listening,
        backend: BackendState::Gpu { device_name: String::new() },
        error: None,
    };
    render(&status, size.max(1), false)
        .into_iter()
        .flat_map(|p| [p.r, p.g, p.b, p.a])
        .collect()
}

/// Infobulle : « Sooavoice — écoute (GPU) », « Sooavoice — coupé (CPU de secours : …) »…
/// Tronquée à 120 caractères (limite Windows : 127).
pub fn tooltip(status: &UiStatus) -> String {
    let listen = match status.listen {
        ListenState::Off => "coupé",
        ListenState::Listening => "écoute",
        ListenState::Transcribing => "transcription",
    };
    let backend = match &status.backend {
        BackendState::Loading => "chargement du modèle".to_string(),
        BackendState::Gpu { .. } => "GPU".to_string(),
        BackendState::CpuFallback { reason } if reason.trim().is_empty() => "CPU de secours".to_string(),
        BackendState::CpuFallback { reason } => format!("CPU de secours : {}", reason.trim()),
        BackendState::Unavailable { reason } => format!("moteur indisponible : {}", reason.trim()),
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
    /// Composition « over » d'une couleur unie de couverture `cov` (0..1).
    fn over(&mut self, c: Rgb, cov: f32) {
        if cov <= 0.0 {
            return;
        }
        let sa = cov;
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

// Fonctions de distance signée en coordonnées normalisées (0..1), négatif = à l'intérieur.
fn sd_circle(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> f32 {
    ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r
}

fn sd_segment(x: f32, y: f32, ax: f32, ay: f32, bx: f32, by: f32, r: f32) -> f32 {
    let (px, py, vx, vy) = (x - ax, y - ay, bx - ax, by - ay);
    let h = ((px * vx + py * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
    ((px - vx * h).powi(2) + (py - vy * h).powi(2)).sqrt() - r
}

/// Arc inférieur (demi-cercle, ouverture vers le haut) d'épaisseur 2w.
fn sd_lower_arc(x: f32, y: f32, cx: f32, cy: f32, radius: f32, w: f32) -> f32 {
    if y >= cy {
        (sd_circle(x, y, cx, cy, radius)).abs() - w
    } else {
        let d1 = sd_circle(x, y, cx - radius, cy, 0.0);
        let d2 = sd_circle(x, y, cx + radius, cy, 0.0);
        d1.min(d2) - w
    }
}

/// Pictogramme micro (capsule + arc + pied + socle).
fn sd_mic(x: f32, y: f32) -> f32 {
    let capsule = sd_segment(x, y, 0.5, 0.33, 0.5, 0.47, 0.095);
    let arc = sd_lower_arc(x, y, 0.5, 0.47, 0.175, 0.032);
    let stem = sd_segment(x, y, 0.5, 0.645, 0.5, 0.73, 0.032);
    let base = sd_segment(x, y, 0.40, 0.73, 0.60, 0.73, 0.032);
    capsule.min(arc).min(stem).min(base)
}

/// Couverture par sur-échantillonnage 4×4 (anti-crénelage simple et robuste).
fn coverage(size: u32, px: u32, py: u32, f: &dyn Fn(f32, f32) -> f32) -> f32 {
    const N: u32 = 4;
    let s = size as f32;
    let mut inside = 0;
    for j in 0..N {
        for i in 0..N {
            let x = (px as f32 + (i as f32 + 0.5) / N as f32) / s;
            let y = (py as f32 + (j as f32 + 0.5) / N as f32) / s;
            if f(x, y) <= 0.0 {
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

fn render(status: &UiStatus, size: u32, pressed: bool) -> Vec<Px> {
    let mut color = base_color(status);
    if pressed {
        color = darken(color, 0.78);
    }
    let ring = cpu_fallback(status);
    let slash = visual(status) == Visual::Off;
    let white: Rgb = (0xFF, 0xFF, 0xFF);
    // Le disque est un peu plus petit avec anneau, pour que l'anneau reste dans l'icône.
    let disc_r = if ring { 0.40 } else { 0.47 };

    let mut out = Vec::with_capacity((size * size) as usize);
    for py in 0..size {
        for px in 0..size {
            let mut acc = Acc::default();
            if ring {
                let c = coverage(size, px, py, &|x, y| sd_circle(x, y, 0.5, 0.5, 0.485).max(-sd_circle(x, y, 0.5, 0.5, 0.425)));
                acc.over(COLOR_CPU_RING, c);
            }
            acc.over(color, coverage(size, px, py, &|x, y| sd_circle(x, y, 0.5, 0.5, disc_r)));
            // Le pictogramme est mis à l'échelle du disque.
            let k = disc_r / 0.47;
            let mic = move |x: f32, y: f32| sd_mic(0.5 + (x - 0.5) / k, 0.5 + (y - 0.5) / k) * k;
            acc.over(white, coverage(size, px, py, &mic));
            if slash {
                // Barre oblique bordée de la couleur du disque, pour rester lisible sur le micro.
                let edge = move |x: f32, y: f32| sd_segment(x, y, 0.5 - 0.25 * k, 0.5 - 0.25 * k, 0.5 + 0.25 * k, 0.5 + 0.25 * k, 0.065 * k);
                let bar = move |x: f32, y: f32| sd_segment(x, y, 0.5 - 0.25 * k, 0.5 - 0.25 * k, 0.5 + 0.25 * k, 0.5 + 0.25 * k, 0.032 * k);
                acc.over(color, coverage(size, px, py, &edge));
                acc.over(white, coverage(size, px, py, &bar));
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
        UiStatus { listen, backend, error: error.map(String::from) }
    }
    fn gpu() -> BackendState {
        BackendState::Gpu { device_name: "RTX 5070 Ti".into() }
    }

    #[test]
    fn tooltips() {
        assert_eq!(tooltip(&st(ListenState::Listening, gpu(), None)), "Sooavoice — écoute (GPU)");
        assert_eq!(
            tooltip(&st(ListenState::Off, BackendState::CpuFallback { reason: "VRAM insuffisante".into() }, None)),
            "Sooavoice — coupé (CPU de secours : VRAM insuffisante)"
        );
        assert_eq!(
            tooltip(&st(ListenState::Transcribing, BackendState::Loading, None)),
            "Sooavoice — transcription (chargement du modèle)"
        );
        assert_eq!(
            tooltip(&st(ListenState::Listening, gpu(), Some("micro débranché"))),
            "Sooavoice — erreur : micro débranché (écoute, GPU)"
        );
        let long = tooltip(&st(ListenState::Off, BackendState::CpuFallback { reason: "é".repeat(300) }, None));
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
        assert!(!cpu_fallback(&st(ListenState::Off, gpu(), None)));
    }

    #[test]
    fn tray_icon_buffer_and_colors() {
        let (buf, w, h) = tray_rgba(&st(ListenState::Listening, gpu(), None));
        assert_eq!((w, h), (32, 32));
        assert_eq!(buf.len(), 32 * 32 * 4);
        // Coin : transparent. Bord gauche du disque (hors micro) : vert opaque.
        assert_eq!(buf[3], 0);
        let i = ((16 * 32 + 3) * 4) as usize;
        assert_eq!(&buf[i..i + 4], &[COLOR_LISTENING.0, COLOR_LISTENING.1, COLOR_LISTENING.2, 255]);
        // Centre du micro : blanc.
        let c = ((12 * 32 + 16) * 4) as usize;
        assert_eq!(&buf[c..c + 3], &[255, 255, 255]);
        // Anneau orange en CPU de secours.
        let (buf, _, _) = tray_rgba(&st(ListenState::Listening, BackendState::CpuFallback { reason: "x".into() }, None));
        let i = ((16 * 32) * 4 + 4) as usize; // pixel (1, 16)
        assert_eq!(&buf[i..i + 3], &[COLOR_CPU_RING.0, COLOR_CPU_RING.1, COLOR_CPU_RING.2]);
    }

    #[test]
    fn float_buffer_is_premultiplied() {
        let size = 48;
        let buf = float_bgra(&st(ListenState::Transcribing, gpu(), None), size, false);
        assert_eq!(buf.len(), (size * size * 4) as usize);
        for p in buf.chunks_exact(4) {
            assert!(p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3], "non prémultiplié : {p:?}");
        }
        let i = ((24 * size + 3) * 4) as usize;
        assert_eq!(&buf[i..i + 4], &[COLOR_TRANSCRIBING.2, COLOR_TRANSCRIBING.1, COLOR_TRANSCRIBING.0, 255]);
        let pressed = float_bgra(&st(ListenState::Transcribing, gpu(), None), size, true);
        assert!(pressed[i + 2] < buf[i + 2] || pressed[i] < buf[i]);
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

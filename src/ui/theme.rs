//! Charte graphique Sooatek (sooatek.com) : valeurs centralisées pour toute l'interface.
//!
//! Source : `src/styles/tokens.css` du site (couleurs, rayons, espacements, polices). Le thème
//! clair ou sombre suit le réglage Windows « mode des applications » (`AppsUseLightTheme`).
//! Polices : Inter (texte) et JetBrains Mono (horodatages, étiquettes), embarquées et chargées
//! en mémoire (`AddFontMemResourceEx`) ; repli Segoe UI / Consolas.
//!
//! Ce module ne dépend d'aucune fenêtre : les autres éléments de l'interface le réutiliseront.

// Jetons complets de la charte : certains ne servent pas encore (passe de charte à venir sur le
// reste de l'interface).
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Gdi::{
    AddFontMemResourceEx, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, FF_DONTCARE, FONT_CHARSET,
    FW_MEDIUM, FW_NORMAL, FW_SEMIBOLD, HFONT, OUT_TT_PRECIS,
};
use windows::core::PCWSTR;

// ======================================================================= couleurs

/// Couleur RGB (sRGB 8 bits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const fn hex(v: u32) -> Self {
        Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }
    /// COLORREF GDI (0x00BBGGRR).
    pub fn colorref(self) -> COLORREF {
        COLORREF(self.0 as u32 | (self.1 as u32) << 8 | (self.2 as u32) << 16)
    }
    /// Mélange linéaire (t = 0 → self, t = 1 → other).
    pub fn mix(self, other: Rgb, t: f32) -> Rgb {
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)).round() as u8;
        Rgb(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2))
    }
    /// Luminance relative WCAG 2.x.
    pub fn luminance(self) -> f64 {
        let c = |v: u8| {
            let s = v as f64 / 255.0;
            if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * c(self.0) + 0.7152 * c(self.1) + 0.0722 * c(self.2)
    }
}

/// Rapport de contraste WCAG entre deux couleurs (1 à 21).
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (a.luminance(), b.luminance());
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Couleurs de marque, identiques dans les deux thèmes.
pub mod brand {
    use super::Rgb;
    pub const BRAND: Rgb = Rgb::hex(0x3b82f6);
    pub const NIGHT_0: Rgb = Rgb::hex(0x0a1b3d);
    pub const NIGHT_1: Rgb = Rgb::hex(0x13316e);
    pub const NIGHT_2: Rgb = Rgb::hex(0x2a5fcc);
    /// Dégradé « nuit » des en-têtes : 160°, arrêts à 0 %, 55 %, 100 %.
    pub const GRAD_NIGHT_ANGLE_DEG: f32 = 160.0;
    pub const GRAD_NIGHT: [(f32, Rgb); 3] = [(0.0, NIGHT_0), (0.55, NIGHT_1), (1.0, NIGHT_2)];
    /// Texte sur fond nuit.
    pub const ON_NIGHT: Rgb = Rgb::hex(0xffffff);
    pub const ON_NIGHT_2: Rgb = Rgb::hex(0xc3d2ee);
    pub const ON_NIGHT_ACCENT: Rgb = Rgb::hex(0x8fb6ff);
    /// Filet sur fond nuit (blanc à 14 % sur NIGHT_0).
    pub const ON_NIGHT_LINE: Rgb = Rgb(0x2f, 0x3d, 0x5a);
}

/// Jeu de couleurs d'un thème.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub bg: Rgb,
    pub bg_subtle: Rgb,
    pub surface: Rgb,
    pub line: Rgb,
    pub line_strong: Rgb,
    pub text: Rgb,
    pub text_2: Rgb,
    pub text_3: Rgb,
    pub accent_text: Rgb,
    pub accent_soft: Rgb,
    pub btn: Rgb,
    pub btn_hover: Rgb,
    pub btn_text: Rgb,
    pub ok: Rgb,
    pub ok_bg: Rgb,
    pub danger: Rgb,
    pub focus: Rgb,
}

pub const LIGHT: Palette = Palette {
    dark: false,
    bg: Rgb::hex(0xffffff),
    bg_subtle: Rgb::hex(0xf3f5f9),
    surface: Rgb::hex(0xffffff),
    line: Rgb::hex(0xe3e8f0),
    line_strong: Rgb::hex(0x8491aa),
    text: Rgb::hex(0x0a1b3d),
    text_2: Rgb::hex(0x334262),
    text_3: Rgb::hex(0x5a6680),
    accent_text: Rgb::hex(0x1f56c4),
    accent_soft: Rgb::hex(0xeaf1fe),
    btn: Rgb::hex(0x2a5fcc),
    btn_hover: Rgb::hex(0x1f4fb5),
    btn_text: Rgb::hex(0xffffff),
    ok: Rgb::hex(0x14774f),
    ok_bg: Rgb::hex(0xe8f6ef),
    danger: Rgb::hex(0xb42318),
    focus: Rgb::hex(0x3b82f6),
};

pub const DARK: Palette = Palette {
    dark: true,
    bg: Rgb::hex(0x07122b),
    bg_subtle: Rgb::hex(0x0b1a3a),
    surface: Rgb::hex(0x10234b),
    line: Rgb::hex(0x1a3263),
    line_strong: Rgb::hex(0x5f7298),
    text: Rgb::hex(0xeaf0fa),
    text_2: Rgb::hex(0xb3c0d8),
    text_3: Rgb::hex(0x8c9ab6),
    accent_text: Rgb::hex(0x7eaaff),
    accent_soft: Rgb::hex(0x13295a),
    btn: Rgb::hex(0x2a5fcc),
    btn_hover: Rgb::hex(0x3570e0),
    btn_text: Rgb::hex(0xffffff),
    ok: Rgb::hex(0x4fd39b),
    ok_bg: Rgb::hex(0x0d2a24),
    danger: Rgb::hex(0xff8a7a),
    focus: Rgb::hex(0x7eaaff),
};

/// Vrai si Windows est réglé en mode sombre pour les applications.
pub fn windows_prefers_dark() -> bool {
    let key = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    key.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .map(|v| v == 0)
        .unwrap_or(false)
}

thread_local! {
    /// Thème imposé (aperçus) ; None = celui de Windows.
    static FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Réglage `[ui] apparence` : 0 clair, 1 sombre, 2 comme Windows.
static APPARENCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Applique `[ui] apparence` (démarrage et changement du réglage).
pub fn set_apparence(a: crate::types::Apparence) {
    APPARENCE.store(a as u8, std::sync::atomic::Ordering::Relaxed);
}

/// Vrai si l'interface doit être sombre maintenant.
pub fn sombre() -> bool {
    FORCED.with(|f| f.get()).unwrap_or_else(|| match APPARENCE.load(std::sync::atomic::Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => windows_prefers_dark(),
    })
}

/// Impose le thème sombre / clair (aperçus et essais) ; None = suivre `[ui] apparence`.
pub fn force_dark(v: Option<bool>) {
    FORCED.with(|f| f.set(v));
}

/// Palette du thème courant (relue à chaque appel : suit un changement de réglage ou de Windows).
pub fn current() -> &'static Palette {
    if sombre() { &DARK } else { &LIGHT }
}

// ======================================================================= intervenants

/// Couleur de « Moi » : la marque. Comme texte courant, `--brand` n'a pas le contraste AA sur
/// fond clair (3,68) : l'étiquette utilise alors `accent_text`, la pastille garde la marque.
pub const SELF_CHIP: Rgb = brand::BRAND;

/// Palette des autres intervenants (clair, sombre) : contraste AA (≥ 4,5) sur `bg`, `bg_subtle`
/// et `surface` de chaque thème (vérifié par test). Ordre choisi pour que deux intervenants
/// voisins se distinguent bien.
pub const SPEAKERS: [(Rgb, Rgb); 8] = [
    (Rgb::hex(0x0f766e), Rgb::hex(0x2dd4bf)), // sarcelle
    (Rgb::hex(0x7c3aed), Rgb::hex(0xb79cff)), // violet
    (Rgb::hex(0xa3480b), Rgb::hex(0xf5b25a)), // ambre
    (Rgb::hex(0xbe185d), Rgb::hex(0xf58bbd)), // framboise
    (Rgb::hex(0x15803d), Rgb::hex(0x5fd38a)), // vert
    (Rgb::hex(0x0e7490), Rgb::hex(0x5cc8e0)), // cyan
    (Rgb::hex(0x9d174d), Rgb::hex(0xff9fb0)), // grenat
    (Rgb::hex(0x475569), Rgb::hex(0xaab4c3)), // ardoise
];

/// Couleur de l'intervenant n° `index` (1, 2, 3…), selon le thème.
pub fn speaker_color(index: usize, p: &Palette) -> Rgb {
    let (l, d) = SPEAKERS[(index.max(1) - 1) % SPEAKERS.len()];
    if p.dark { d } else { l }
}

/// Couleur de texte de l'étiquette « Moi ».
pub fn self_label_color(p: &Palette) -> Rgb {
    p.accent_text
}

// ======================================================================= géométrie

/// Rayons (px logiques) : `--r-xs`, `--r-sm`, `--r-md`, `--r-lg`.
pub mod radius {
    pub const XS: i32 = 4;
    pub const SM: i32 = 8;
    pub const MD: i32 = 12;
    pub const LG: i32 = 18;
}

/// Espacements (base 4, px logiques) : `--s-1` à `--s-6`.
pub mod space {
    pub const S1: i32 = 4;
    pub const S2: i32 = 8;
    pub const S3: i32 = 12;
    pub const S4: i32 = 16;
    pub const S5: i32 = 24;
    pub const S6: i32 = 32;
}

/// Tailles de texte (px logiques) adaptées à une interface de bureau.
pub mod size {
    pub const LABEL: i32 = 12; // --fs-label (0,8125 rem) ramené à l'échelle d'une appli
    pub const SMALL: i32 = 13;
    pub const BODY: i32 = 14;
    pub const TITLE: i32 = 16;
    pub const HEADING: i32 = 19;
}

/// Mise à l'échelle DPI d'une valeur logique.
pub fn px(v: i32, dpi: u32) -> i32 {
    ((v as i64 * dpi.max(96) as i64 + 48) / 96) as i32
}

// ======================================================================= polices

static INTER_REGULAR: &[u8] = include_bytes!("../../assets/fonts/inter-regular.ttf");
static INTER_SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/inter-semibold.ttf");
static JBMONO: &[u8] = include_bytes!("../../assets/fonts/jbmono-500.ttf");

/// Familles des polices embarquées (noms internes des fichiers TTF).
const INTER_FAMILY: &str = "Sooa Inter";
const MONO_FAMILY: &str = "JetBrains Mono Medium";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontKind {
    /// Inter 400.
    Text,
    /// Inter 600.
    Strong,
    /// JetBrains Mono 500 (horodatages, étiquettes).
    Mono,
}

thread_local! {
    static FONTS: RefCell<Option<bool>> = const { RefCell::new(None) };
    static CACHE: RefCell<HashMap<(FontKind, i32), isize>> = RefCell::new(HashMap::new());
}

/// Charge les polices embarquées pour ce processus (une fois). Faux si GDI les refuse.
pub fn load_fonts() -> bool {
    FONTS.with(|f| {
        if let Some(ok) = *f.borrow() {
            return ok;
        }
        let mut ok = true;
        for data in [INTER_REGULAR, INTER_SEMIBOLD, JBMONO] {
            let mut n = 0u32;
            // SAFETY : données statiques ; GDI en garde une copie privée au processus.
            let h = unsafe { AddFontMemResourceEx(data.as_ptr() as *const core::ffi::c_void, data.len() as u32, None, &mut n) };
            if h.is_invalid() || n == 0 {
                ok = false;
            }
        }
        if !ok {
            tracing::warn!("polices de la charte non chargées : repli Segoe UI / Consolas");
        }
        *f.borrow_mut() = Some(ok);
        ok
    })
}

/// Police GDI (créée une fois par genre et taille physique, gardée pour la durée du processus).
/// `size_px` = hauteur du caractère en pixels physiques.
pub fn font(kind: FontKind, size_px: i32) -> HFONT {
    let embedded = load_fonts();
    CACHE.with(|c| {
        if let Some(h) = c.borrow().get(&(kind, size_px)) {
            return HFONT(*h as *mut core::ffi::c_void);
        }
        let (face, weight) = match (kind, embedded) {
            (FontKind::Text, true) => (INTER_FAMILY, FW_NORMAL.0),
            (FontKind::Strong, true) => (INTER_FAMILY, FW_SEMIBOLD.0),
            (FontKind::Mono, true) => (MONO_FAMILY, FW_MEDIUM.0),
            (FontKind::Text, false) => ("Segoe UI", FW_NORMAL.0),
            (FontKind::Strong, false) => ("Segoe UI Semibold", FW_SEMIBOLD.0),
            (FontKind::Mono, false) => ("Consolas", FW_NORMAL.0),
        };
        let w: Vec<u16> = face.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY : nom de police terminé par zéro, valide pendant l'appel.
        let h = unsafe {
            CreateFontW(
                -size_px.max(6),
                0,
                0,
                0,
                weight as i32,
                0,
                0,
                0,
                FONT_CHARSET(DEFAULT_CHARSET.0),
                OUT_TT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                FF_DONTCARE.0 as u32,
                PCWSTR(w.as_ptr()),
            )
        };
        c.borrow_mut().insert((kind, size_px), h.0 as isize);
        h
    })
}

// ======================================================================= logo

static WORDMARK: [(u32, &[u8]); 6] = [
    (16, include_bytes!("../../assets/ui/wordmark-16.rgba")),
    (20, include_bytes!("../../assets/ui/wordmark-20.rgba")),
    (24, include_bytes!("../../assets/ui/wordmark-24.rgba")),
    (28, include_bytes!("../../assets/ui/wordmark-28.rgba")),
    (32, include_bytes!("../../assets/ui/wordmark-32.rgba")),
    (40, include_bytes!("../../assets/ui/wordmark-40.rgba")),
];

/// Logo « sooatek » (wordmark) BLANC pour les fonds nuit, rastérisé à la hauteur disponible la
/// plus proche (≤ `height_px` si possible) : (largeur, hauteur, pixels BGRA prémultipliés).
pub fn wordmark_white(height_px: i32) -> (i32, i32, Vec<u8>) {
    let pick = WORDMARK.iter().rev().find(|(h, _)| *h as i32 <= height_px).unwrap_or(&WORDMARK[0]);
    let data = pick.1;
    let w = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as i32;
    let h = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as i32;
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for px in data[8..].chunks_exact(4) {
        let a = px[3] as u32;
        let pm = |c: u8| ((c as u32 * a + 127) / 255) as u8;
        out.extend_from_slice(&[pm(px[2]), pm(px[1]), pm(px[0]), px[3]]);
    }
    (w, h, out)
}

// ======================================================================= dégradé

/// Couleur du dégradé nuit (160°) au point (x, y) d'un rectangle w × h (géométrie CSS :
/// longueur du dégradé = |w sin a| + |h cos a|, centré).
pub fn night_gradient_at(x: f32, y: f32, w: f32, h: f32) -> Rgb {
    let a = brand::GRAD_NIGHT_ANGLE_DEG.to_radians();
    let (dx, dy) = (a.sin(), -a.cos()); // 0° = vers le haut, 90° = vers la droite
    let len = (w * dx).abs() + (h * dy).abs();
    let t = (((x - w / 2.0) * dx + (y - h / 2.0) * dy) / len + 0.5).clamp(0.0, 1.0);
    let stops = brand::GRAD_NIGHT;
    for k in 1..stops.len() {
        let (p0, c0) = stops[k - 1];
        let (p1, c1) = stops[k];
        if t <= p1 {
            return c0.mix(c1, (t - p0) / (p1 - p0));
        }
    }
    stops[stops.len() - 1].1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrastes_aa_des_intervenants() {
        for p in [&LIGHT, &DARK] {
            for (i, _) in SPEAKERS.iter().enumerate() {
                let c = speaker_color(i + 1, p);
                for bg in [p.bg, p.bg_subtle, p.surface] {
                    let r = contrast(c, bg);
                    assert!(r >= 4.5, "intervenant {} ({c:?}) sur {bg:?} (sombre : {}) : {r:.2}", i + 1, p.dark);
                }
            }
            for bg in [p.bg, p.bg_subtle, p.surface] {
                assert!(contrast(self_label_color(p), bg) >= 4.5, "« Moi » (sombre : {})", p.dark);
                assert!(contrast(p.text, bg) >= 7.0);
                assert!(contrast(p.text_3, bg) >= 4.5, "text-3 (sombre : {})", p.dark);
            }
            assert!(contrast(p.btn_text, p.btn) >= 4.5);
        }
        // La marque seule n'atteint pas l'AA en texte sur blanc (d'où accent_text pour « Moi »).
        assert!(contrast(SELF_CHIP, LIGHT.bg) < 4.5);
        assert!(contrast(brand::ON_NIGHT_2, brand::NIGHT_1) >= 4.5);
    }

    #[test]
    fn valeurs_de_la_charte() {
        assert_eq!(brand::BRAND, Rgb(0x3b, 0x82, 0xf6));
        assert_eq!(LIGHT.btn.colorref().0, 0x00cc5f2a);
        assert_eq!(radius::MD, 12);
        assert_eq!(space::S5, 24);
        assert_eq!(px(12, 144), 18);
    }

    #[test]
    fn degrade_nuit() {
        // haut-gauche : début ; bas-droite : fin (160° ≈ vers le bas, un peu à droite)
        assert_eq!(night_gradient_at(0.0, 0.0, 400.0, 60.0), brand::NIGHT_0.mix(brand::NIGHT_1, 0.0));
        let end = night_gradient_at(400.0, 60.0, 400.0, 60.0);
        assert_eq!(end, brand::NIGHT_2);
    }

    #[test]
    fn logo_premultiplie() {
        let (w, h, px) = wordmark_white(22);
        assert_eq!(h, 20);
        assert_eq!(px.len(), (w * h * 4) as usize);
        assert!(px.chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]));
        assert!(px.chunks_exact(4).any(|p| p[3] == 255));
    }
}

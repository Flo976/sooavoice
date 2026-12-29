//! Charte graphique Sooatek (sooatek.com) : valeurs centralisées pour toute l'interface.
//!
//! Clair (valeurs du site, par défaut), sombre ardoise ou comme Windows : réglage `[ui] apparence`.
//! Polices : Inter (texte) et JetBrains Mono (heures, chronomètre, raccourcis, commande Linux),
//! embarquées et chargées en mémoire (`AddFontMemResourceEx`) ; repli Segoe UI / Consolas.

// Jetons complets de la charte : certains ne servent pas encore.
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

/// Couleurs de marque, identiques dans les deux thèmes (`NIGHT_*` : tuile de l'icône seulement).
pub mod brand {
    use super::Rgb;
    pub const BRAND: Rgb = Rgb::hex(0x3b82f6);
    pub const NIGHT_1: Rgb = Rgb::hex(0x13316e);
    pub const NIGHT_2: Rgb = Rgb::hex(0x2a5fcc);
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
    pub warn: Rgb,
    pub warn_bg: Rgb,
    pub danger: Rgb,
    pub danger_bg: Rgb,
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
    warn: Rgb::hex(0x8a4b00),
    warn_bg: Rgb::hex(0xfff4e0),
    danger: Rgb::hex(0xb42318),
    danger_bg: Rgb::hex(0xfdecea),
    focus: Rgb::hex(0x3b82f6),
};

/// Sombre ardoise.
pub const DARK: Palette = Palette {
    dark: true,
    bg: Rgb::hex(0x12151c),
    bg_subtle: Rgb::hex(0x181c25),
    surface: Rgb::hex(0x1e232d),
    line: Rgb::hex(0x2c323e),
    line_strong: Rgb::hex(0x6f7a8f),
    text: Rgb::hex(0xeceff5),
    text_2: Rgb::hex(0xbac2d0),
    text_3: Rgb::hex(0x97a1b3),
    accent_text: Rgb::hex(0x7eaaff),
    accent_soft: Rgb::hex(0x22304d),
    btn: Rgb::hex(0x2a5fcc),
    btn_hover: Rgb::hex(0x3570e0),
    btn_text: Rgb::hex(0xffffff),
    ok: Rgb::hex(0x4fd39b),
    ok_bg: Rgb::hex(0x14291f),
    warn: Rgb::hex(0xf5c26b),
    warn_bg: Rgb::hex(0x2b2212),
    danger: Rgb::hex(0xff8a7a),
    danger_bg: Rgb::hex(0x331c1c),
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

/// Applique `[ui] apparence` (démarrage et changement du réglage). Les fenêtres ouvertes se
/// redessinent : à appeler depuis le thread principal.
pub fn set_apparence(a: crate::types::Apparence) {
    if APPARENCE.swap(a as u8, std::sync::atomic::Ordering::Relaxed) != a as u8 {
        crate::ui::paint::prevenir_du_theme();
    }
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

/// Couleur de « Moi » (la marque seule n'a pas le contraste AA sur fond clair : 3,68).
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
    /// Texte d'une réunion.
    pub const TRANSCRIPT: i32 = 15;
    pub const TITLE: i32 = 16;
    pub const HEADING: i32 = 22;

    /// Hauteur de ligne d'une taille de texte (px logiques).
    pub fn line(size: i32) -> i32 {
        match size {
            ..=12 => 18,
            13 => 19,
            14 => 21,
            15 => 23,
            16 => 22,
            _ => size * 28 / 22,
        }
    }
}

/// Mise à l'échelle DPI d'une valeur logique.
pub fn px(v: i32, dpi: u32) -> i32 {
    ((v as i64 * dpi.max(96) as i64 + 48) / 96) as i32
}

/// Valeur logique, arrondie vers le haut, d'une mesure en pixels physiques.
pub fn logical(v: i32, dpi: u32) -> i32 {
    let d = dpi.max(96) as i64;
    ((v as i64 * 96 + d - 1) / d) as i32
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
    /// JetBrains Mono 500 (heures, chronomètre, raccourcis, commandes).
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrastes_aa() {
        for p in [&LIGHT, &DARK] {
            let aa = |quoi: &str, texte: Rgb, fond: Rgb, seuil: f64| {
                let r = contrast(texte, fond);
                assert!(r >= seuil, "{quoi} (sombre : {}) : {texte:?} sur {fond:?} = {r:.2}", p.dark);
            };
            for fond in [p.bg, p.bg_subtle, p.surface] {
                for i in 1..=SPEAKERS.len() {
                    aa(&format!("intervenant {i}"), speaker_color(i, p), fond, 4.5);
                }
                aa("« Moi »", self_label_color(p), fond, 4.5);
                aa("texte", p.text, fond, 7.0);
                aa("texte 2", p.text_2, fond, 4.5);
                aa("texte 3", p.text_3, fond, 4.5);
                aa("lien", p.accent_text, fond, 4.5);
                aa("vert", p.ok, fond, 4.5);
                aa("ambre", p.warn, fond, 4.5);
                aa("rouge", p.danger, fond, 4.5);
                // Contours utiles (champs, boutons, focus) : 3:1.
                aa("contour", p.line_strong, fond, if fond == p.bg_subtle { 2.8 } else { 3.0 });
                aa("focus", p.focus, fond, 3.0);
            }
            for (quoi, texte, fond) in [
                ("bouton", p.btn_text, p.btn),
                ("bouton survolé", p.btn_text, p.btn_hover),
                ("choix actif", p.accent_text, p.accent_soft),
                ("bouton secondaire survolé", p.text, p.accent_soft),
                ("segment survolé", p.text_2, p.accent_soft),
                ("bouton rouge survolé", p.danger, p.accent_soft),
                ("étiquette verte", p.ok, p.ok_bg),
                ("étiquette ambre", p.warn, p.warn_bg),
                ("étiquette rouge", p.danger, p.danger_bg),
                ("bandeau", p.text, p.accent_soft),
                ("bandeau vert", p.text, p.ok_bg),
                ("bandeau rouge", p.text, p.danger_bg),
            ] {
                aa(quoi, texte, fond, 4.5);
            }
        }
        // La marque seule n'atteint pas l'AA en texte sur blanc (d'où accent_text pour « Moi »).
        assert!(contrast(brand::BRAND, LIGHT.bg) < 4.5);
    }

    #[test]
    fn valeurs_de_la_charte() {
        assert_eq!(brand::BRAND, Rgb(0x3b, 0x82, 0xf6));
        assert_eq!(LIGHT.btn.colorref().0, 0x00cc5f2a);
        assert_eq!(radius::MD, 12);
        assert_eq!(space::S5, 24);
        assert_eq!(px(12, 144), 18);
        assert_eq!((logical(18, 144), logical(19, 144), logical(19, 96)), (12, 13, 19));
        assert_eq!((size::line(size::BODY), size::line(size::HEADING)), (21, 28));
    }
}

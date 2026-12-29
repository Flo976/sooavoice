//! Primitives de dessin GDI aux couleurs de la charte (`theme`) : double tampon, texte replié à la
//! hauteur de ligne voulue, boutons, choix, cases, petites icônes au trait. Utilisées par toutes les
//! fenêtres natives.
//!
//! GDI ne lisse ni les courbes ni les traits obliques. Coins arrondis, pastilles et icônes sont donc
//! calculés pixel par pixel (distance au contour → opacité) dans une petite image transparente posée
//! par `AlphaBlend` ; les parties droites restent de simples `FillRect`.

use crate::ui::theme::{self, FontKind, Palette, Rgb};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BeginPaint, BitBlt,
    CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateSolidBrush, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint,
    FillRect, GetDC, GetTextExtentExPointW, GetTextExtentPoint32W, HBITMAP, HBRUSH, HDC, InvalidateRect, PAINTSTRUCT, ReleaseDC,
    SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::core::{BOOL, PCWSTR, w};

/// Contexte de dessin : DC mémoire (double tampon), DPI, palette.
pub struct Canvas {
    pub dc: HDC,
    pub dpi: u32,
    pub pal: Palette,
}

/// Icônes au trait (dessins de la maquette, carré de 24).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Stop,
    Pen,
    Pin,
    Check,
    Close,
}

impl Icon {
    /// Lignes brisées, dans un carré de 24.
    fn traits(self) -> &'static [&'static [(f32, f32)]] {
        match self {
            Icon::Play => &[&[(8.0, 5.0), (19.0, 12.0), (8.0, 19.0), (8.0, 5.0)]],
            Icon::Pause => &[&[(8.0, 5.0), (8.0, 19.0)], &[(16.0, 5.0), (16.0, 19.0)]],
            Icon::Stop => &[&[(6.0, 6.0), (18.0, 6.0), (18.0, 18.0), (6.0, 18.0), (6.0, 6.0)]],
            Icon::Pen => &[&[(4.0, 20.0), (5.0, 16.0), (16.0, 5.0), (19.0, 8.0), (8.0, 19.0), (4.0, 20.0)]],
            Icon::Pin => &[
                &[(9.0, 4.0), (15.0, 4.0), (14.0, 10.0), (17.0, 13.0), (7.0, 13.0), (10.0, 10.0), (9.0, 4.0)],
                &[(12.0, 13.0), (12.0, 20.0)],
            ],
            Icon::Check => &[&[(5.0, 12.5), (9.5, 17.0), (19.0, 7.5)]],
            Icon::Close => &[&[(6.0, 6.0), (18.0, 18.0)], &[(18.0, 6.0), (6.0, 18.0)]],
        }
    }
}

/// Distance du point (x, y) au segment [a, b].
fn distance_segment(x: f32, y: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let l2 = vx * vx + vy * vy;
    let t = if l2 > 0.0 { (((x - a.0) * vx + (y - a.1) * vy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    (x - a.0 - t * vx).hypot(y - a.1 - t * vy)
}

/// Coupe un texte UTF-16 en lignes. `tient` : nombre d'unités du morceau qui tiennent sur une ligne.
/// Coupure aux espaces ; un mot plus long que la ligne est coupé (il déborderait).
fn couper_lignes(t: &[u16], tient: impl Fn(&[u16]) -> usize) -> Vec<Range<usize>> {
    const ESPACE: u16 = b' ' as u16;
    let mut lignes = Vec::new();
    let mut debut = 0;
    loop {
        let retour = t[debut..].iter().position(|c| *c == b'\n' as u16).map(|k| debut + k);
        let mut fin = retour.unwrap_or(t.len());
        if fin > debut && t[fin - 1] == b'\r' as u16 {
            fin -= 1;
        }
        let mut i = debut;
        loop {
            let n = tient(&t[i..fin]);
            if i + n >= fin {
                lignes.push(i..fin);
                break;
            }
            // Une espace juste après ce qui tient convient aussi.
            match t[i..=i + n].iter().rposition(|c| *c == ESPACE).filter(|k| *k > 0) {
                Some(k) => {
                    lignes.push(i..i + k);
                    i += k;
                }
                None => {
                    let mut n = n.max(1);
                    if t.get(i + n).is_some_and(|c| (0xDC00..0xE000).contains(c)) {
                        // Jamais au milieu d'un caractère codé sur deux unités.
                        n = if n > 1 { n - 1 } else { n + 1 };
                    }
                    lignes.push(i..i + n);
                    i += n;
                }
            }
            while i < fin && t[i] == ESPACE {
                i += 1;
            }
            if i >= fin {
                break;
            }
        }
        match retour {
            Some(r) => debut = r + 1,
            None => return lignes,
        }
    }
}

impl Canvas {
    pub fn px(&self, v: i32) -> i32 {
        theme::px(v, self.dpi)
    }

    pub fn fill(&self, r: RECT, c: Rgb) {
        // SAFETY : pinceau du cache, valide pour la durée du processus.
        unsafe {
            FillRect(self.dc, &r, brush(c));
        }
    }

    /// Pose une image calculée : couleur et opacité (0 à 1) au centre de chaque pixel de `r`.
    fn forme(&self, r: RECT, pixel: impl Fn(f32, f32) -> (Rgb, f32)) {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w <= 0 || h <= 0 {
            return;
        }
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let (c, a) = pixel(x as f32 + 0.5, y as f32 + 0.5);
                let a = a.clamp(0.0, 1.0);
                let pm = |v: u8| (v as f32 * a).round() as u8;
                px.extend_from_slice(&[pm(c.2), pm(c.1), pm(c.0), (a * 255.0).round() as u8]);
            }
        }
        self.blit_premultiplied(r.left, r.top, w, h, &px);
    }

    /// Rectangle arrondi : fond `fill` (None = transparent), bordure de 1 px `border` (None = aucune).
    pub fn round_rect(&self, r: RECT, radius: i32, fill: Option<Rgb>, border: Option<Rgb>) {
        self.arrondi(r, self.px(radius), self.px(1), fill, border);
    }

    /// Contour arrondi de 2 px autour de l'élément qui a le focus.
    pub fn focus_ring(&self, r: RECT, radius: i32) {
        self.arrondi(r, self.px(radius), self.px(2), None, Some(self.pal.focus));
    }

    /// Rayon et bordure en pixels physiques.
    fn arrondi(&self, r: RECT, rayon: i32, trait_px: i32, fill: Option<Rgb>, border: Option<Rgb>) {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let k = rayon.min(w / 2).min(h / 2).max(0);
        if let Some(c) = fill {
            self.fill(RECT { left: r.left + k, right: r.right - k, ..r }, c);
            self.fill(RECT { right: r.left + k, top: r.top + k, bottom: r.bottom - k, ..r }, c);
            self.fill(RECT { left: r.right - k, top: r.top + k, bottom: r.bottom - k, ..r }, c);
        }
        if let Some(c) = border {
            self.fill(RECT { left: r.left + k, right: r.right - k, bottom: r.top + trait_px, ..r }, c);
            self.fill(RECT { left: r.left + k, right: r.right - k, top: r.bottom - trait_px, ..r }, c);
            self.fill(RECT { right: r.left + trait_px, top: r.top + k, bottom: r.bottom - k, ..r }, c);
            self.fill(RECT { left: r.right - trait_px, top: r.top + k, bottom: r.bottom - k, ..r }, c);
        }
        let Some(bord) = border.or(fill) else { return };
        let epaisseur = if border.is_some() { trait_px as f32 } else { 0.0 };
        let kf = k as f32;
        for (gauche, haut) in [(true, true), (false, true), (true, false), (false, false)] {
            let x0 = if gauche { r.left } else { r.right - k };
            let y0 = if haut { r.top } else { r.bottom - k };
            self.forme(RECT { left: x0, top: y0, right: x0 + k, bottom: y0 + k }, |x, y| {
                let dx = if gauche { kf - x } else { x };
                let dy = if haut { kf - y } else { y };
                let d = dx.hypot(dy) - kf;
                let dehors = (0.5 - d).clamp(0.0, 1.0);
                let dedans = (0.5 - d - epaisseur).clamp(0.0, 1.0);
                match fill {
                    Some(f) if dehors > 0.0 => (bord.mix(f, dedans / dehors), dehors),
                    Some(f) => (f, 0.0),
                    None => (bord, dehors - dedans),
                }
            });
        }
    }

    /// Pastille ronde pleine.
    pub fn dot(&self, r: RECT, c: Rgb) {
        let rayon = (r.right - r.left) as f32 / 2.0;
        self.forme(r, |x, y| (c, 0.5 - ((x - rayon).hypot(y - rayon) - rayon)));
    }

    /// Icône de côté `size` (px logiques), centrée dans `r`.
    pub fn icon(&self, icon: Icon, r: RECT, size: i32, c: Rgb) {
        let s = self.px(size);
        let x0 = (r.left + r.right - s) / 2;
        let y0 = (r.top + r.bottom - s) / 2;
        let k = s as f32 / 24.0;
        // Trait de 1,5 dans le carré de 24, jamais plus fin qu'un pixel.
        let mut trait_px = (1.5 * k).max(1.0);
        // Dessins faits de traits droits : calés sur les pixels, sinon chaque trait s'étale sur deux.
        let droit = matches!(icon, Icon::Pause | Icon::Stop);
        if droit {
            trait_px = trait_px.round();
        }
        let cale = |v: f32| if droit { (v * k).floor() + (trait_px % 2.0) / 2.0 } else { v * k };
        let demi = trait_px / 2.0;
        self.forme(RECT { left: x0, top: y0, right: x0 + s, bottom: y0 + s }, |x, y| {
            let d = icon
                .traits()
                .iter()
                .flat_map(|t| t.windows(2))
                .map(|p| distance_segment(x, y, (cale(p[0].0), cale(p[0].1)), (cale(p[1].0), cale(p[1].1))))
                .fold(f32::MAX, f32::min);
            (c, demi + 0.5 - d)
        });
    }

    /// Dessine par `f` sans jamais déborder de `r` (contenu qui défile sous une partie fixe).
    pub fn clipped(&self, r: RECT, f: impl FnOnce()) {
        use windows::Win32::Graphics::Gdi::{IntersectClipRect, RestoreDC, SaveDC};
        // SAFETY : découpage du contexte mémoire, rendu tel qu'avant.
        unsafe {
            let avant = SaveDC(self.dc);
            IntersectClipRect(self.dc, r.left, r.top, r.right, r.bottom);
            f();
            let _ = RestoreDC(self.dc, avant);
        }
    }

    /// Texte sur une ligne dans `r` (`LINE`, `LINE_CENTER`, `LINE_RIGHT`).
    pub fn text(&self, s: &str, r: RECT, kind: FontKind, size: i32, color: Rgb, flags: DRAW_TEXT_FORMAT) {
        let mut w: Vec<u16> = s.encode_utf16().collect();
        self.ligne(&mut w, r, kind, size, color, flags);
    }

    fn ligne(&self, w: &mut [u16], mut r: RECT, kind: FontKind, size: i32, color: Rgb, flags: DRAW_TEXT_FORMAT) {
        if w.is_empty() {
            return;
        }
        // SAFETY : tampon de l'appelant ; police gérée par le cache du thème.
        unsafe {
            let of = SelectObject(self.dc, theme::font(kind, self.px(size)).into());
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, color.colorref());
            DrawTextW(self.dc, w, &mut r, flags | DT_NOPREFIX);
            SelectObject(self.dc, of);
        }
    }

    fn lignes(&self, w: &[u16], width: i32, kind: FontKind, size: i32) -> Vec<Range<usize>> {
        if w.is_empty() {
            return Vec::new();
        }
        // SAFETY : tampons locaux ; police gérée par le cache du thème.
        unsafe {
            let of = SelectObject(self.dc, theme::font(kind, self.px(size)).into());
            let lignes = couper_lignes(w, |morceau| {
                // Une ligne ne dépasse jamais 1000 unités : inutile de mesurer tout le reste du texte.
                let m = &morceau[..morceau.len().min(1000)];
                let (mut n, mut taille) = (0i32, SIZE::default());
                let ok = GetTextExtentExPointW(self.dc, PCWSTR(m.as_ptr()), m.len() as i32, width.max(1), Some(&mut n), None, &mut taille);
                if ok.as_bool() { n.max(0) as usize } else { m.len() }
            });
            SelectObject(self.dc, of);
            lignes
        }
    }

    /// Texte replié sur la largeur de `r`, à la hauteur de ligne de la charte. Au-delà de `max_lines`,
    /// la dernière ligne finit par des points de suspension.
    pub fn paragraph(&self, s: &str, r: RECT, kind: FontKind, size: i32, color: Rgb, max_lines: Option<usize>) {
        let mut w: Vec<u16> = s.encode_utf16().collect();
        let mut lignes = self.lignes(&w, r.right - r.left, kind, size);
        if let Some(max) = max_lines.filter(|m| *m > 0 && lignes.len() > *m) {
            lignes.truncate(max);
            lignes[max - 1].end = w.len();
            // La fin du texte tient sur une ligne : plus de retour.
            for c in &mut w[lignes[max - 1].start..] {
                if *c < b' ' as u16 {
                    *c = b' ' as u16;
                }
            }
        }
        let lh = self.px(theme::size::line(size));
        for (i, l) in lignes.into_iter().enumerate() {
            let top = r.top + i as i32 * lh;
            self.ligne(&mut w[l], RECT { top, bottom: top + lh, ..r }, kind, size, color, LINE);
        }
    }

    /// Hauteur d'un texte replié sur la largeur `width` (pixels physiques).
    pub fn measure(&self, s: &str, width: i32, kind: FontKind, size: i32) -> i32 {
        let w: Vec<u16> = s.encode_utf16().collect();
        self.lignes(&w, width, kind, size).len() as i32 * self.px(theme::size::line(size))
    }

    /// Largeur d'un texte sur une ligne.
    pub fn text_width(&self, s: &str, kind: FontKind, size: i32) -> i32 {
        let w: Vec<u16> = s.encode_utf16().collect();
        let mut t = SIZE::default();
        // SAFETY : idem `text`.
        unsafe {
            let of = SelectObject(self.dc, theme::font(kind, self.px(size)).into());
            let _ = GetTextExtentPoint32W(self.dc, &w, &mut t);
            SelectObject(self.dc, of);
        }
        t.cx
    }

    /// Copie des pixels BGRA prémultipliés.
    fn blit_premultiplied(&self, x: i32, y: i32, w: i32, h: i32, data: &[u8]) {
        // SAFETY : DIB créé ici, rempli depuis `data` (taille w*h*4 vérifiée), détruit à la fin.
        unsafe {
            if data.len() < (w * h * 4) as usize {
                return;
            }
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let Ok(dib) = CreateDIBSection(Some(self.dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else { return };
            std::ptr::copy_nonoverlapping(data.as_ptr(), bits as *mut u8, (w * h * 4) as usize);
            let mdc = CreateCompatibleDC(Some(self.dc));
            let old = SelectObject(mdc, dib.into());
            let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = AlphaBlend(self.dc, x, y, w, h, mdc, 0, 0, w, h, bf);
            SelectObject(mdc, old);
            let _ = DeleteDC(mdc);
            let _ = DeleteObject(dib.into());
        }
    }

    /// Largeur d'un bouton (pixels physiques) : texte, icône éventuelle et marges `pad` (px logiques).
    pub fn button_width(&self, label: &str, icon: Option<Icon>, pad: i32) -> i32 {
        let ic = if icon.is_some() { self.px(ICON_BTN + 8) } else { 0 };
        self.text_width(label, FontKind::Strong, theme::size::SMALL) + ic + 2 * self.px(pad)
    }

    /// Bouton : principal (fond `btn`), secondaire (filet), rouge (filet, texte rouge), lien (texte seul).
    pub fn button(&self, r: RECT, label: &str, icon: Option<Icon>, style: ButtonStyle, hot: bool) {
        let p = &self.pal;
        let survol = hot.then_some(p.accent_soft);
        let (fill, border, color) = match style {
            ButtonStyle::Primary => (Some(if hot { p.btn_hover } else { p.btn }), None, p.btn_text),
            ButtonStyle::Secondary => (survol, Some(p.line_strong), p.text),
            ButtonStyle::Danger => (survol, Some(p.line_strong), p.danger),
            ButtonStyle::DangerLink => (survol, None, p.danger),
        };
        self.round_rect_opt(r, theme::radius::SM, fill, border);
        let mut tr = r;
        if let Some(ic) = icon {
            // Icône et texte centrés ensemble.
            let gauche = (r.left + r.right - self.button_width(label, icon, 0)) / 2;
            self.icon(ic, RECT { left: gauche, right: gauche + self.px(ICON_BTN), ..r }, ICON_BTN, color);
            tr.left = gauche + self.px(ICON_BTN + 8);
            self.text(label, tr, FontKind::Strong, theme::size::SMALL, color, LINE);
        } else {
            self.text(label, tr, FontKind::Strong, theme::size::SMALL, color, LINE_CENTER);
        }
    }

    fn round_rect_opt(&self, r: RECT, radius: i32, fill: Option<Rgb>, border: Option<Rgb>) {
        if fill.is_some() || border.is_some() {
            self.round_rect(r, radius, fill, border);
        }
    }

    /// Bouton carré sans texte (`on` : enclenché).
    pub fn icon_button(&self, r: RECT, icon: Icon, size: i32, on: bool, hot: bool) {
        let p = &self.pal;
        self.round_rect_opt(r, theme::radius::SM, (on || hot).then_some(if on { p.accent_soft } else { p.bg_subtle }), None);
        self.icon(icon, r, size, if on { p.accent_text } else { p.text_2 });
    }

    /// Une valeur d'un choix en ligne (le cadre commun est dessiné par l'appelant).
    pub fn segment(&self, r: RECT, label: &str, on: bool, hot: bool) {
        let p = &self.pal;
        self.round_rect_opt(r, 6, (on || hot).then_some(if on { p.accent_soft } else { p.bg_subtle }), None);
        let (kind, c) = if on { (FontKind::Strong, p.accent_text) } else { (FontKind::Text, p.text_2) };
        self.text(label, r, kind, theme::size::SMALL, c, LINE_CENTER);
    }

    /// Case à cocher (18 px), libellé à droite et aide dessous.
    pub fn checkbox(&self, r: RECT, label: &str, help: &str, checked: bool, focused: bool) {
        let p = &self.pal;
        let s = self.px(18);
        let top = r.top + self.px(1);
        let bx = RECT { left: r.left, top, right: r.left + s, bottom: top + s };
        if checked {
            self.round_rect(bx, theme::radius::XS, Some(p.btn), None);
            self.icon(Icon::Check, bx, 16, p.btn_text);
        } else {
            self.round_rect(bx, theme::radius::XS, Some(p.bg), Some(p.line_strong));
        }
        if focused {
            self.focus_ring(self.grow(bx, FOCUS_MARGIN), theme::radius::XS + FOCUS_MARGIN);
        }
        let left = r.left + s + self.px(10);
        let milieu = r.top + self.px(theme::size::line(theme::size::BODY));
        self.text(label, RECT { left, bottom: milieu, ..r }, FontKind::Text, theme::size::BODY, p.text, LINE);
        self.text(help, RECT { left, top: milieu, bottom: milieu + self.px(theme::size::line(theme::size::SMALL)), ..r }, FontKind::Text, theme::size::SMALL, p.text_3, LINE);
    }

    /// Rectangle agrandi (ou réduit) de `d` px logiques de chaque côté.
    pub fn grow(&self, r: RECT, d: i32) -> RECT {
        let d = if d < 0 { -self.px(-d) } else { self.px(d) };
        RECT { left: r.left - d, top: r.top - d, right: r.right + d, bottom: r.bottom + d }
    }
}

/// Icône d'un bouton (px logiques).
const ICON_BTN: i32 = 16;
/// Place du contour de focus autour d'un bouton ou d'une case (px logiques).
pub const FOCUS_MARGIN: i32 = 3;

/// Mesure sans fenêtre : contexte de l'écran, au DPI voulu (rien n'est dessiné).
pub fn measuring<R>(dpi: u32, f: impl FnOnce(&Canvas) -> R) -> R {
    // SAFETY : DC d'écran rendu à la fin.
    unsafe {
        let dc = GetDC(None);
        let r = f(&Canvas { dc, dpi, pal: *theme::current() });
        ReleaseDC(None, dc);
        r
    }
}

thread_local! {
    /// Pinceaux unis par couleur (peu nombreux, gardés pour la durée du processus).
    static BRUSHES: RefCell<HashMap<u32, isize>> = RefCell::new(HashMap::new());
}

pub fn brush(c: Rgb) -> HBRUSH {
    let key = c.colorref().0;
    BRUSHES.with(|b| {
        // SAFETY : pinceau créé une fois, jamais détruit.
        let h = *b.borrow_mut().entry(key).or_insert_with(|| unsafe { CreateSolidBrush(c.colorref()) }.0 as isize);
        HBRUSH(h as *mut core::ffi::c_void)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonStyle {
    Primary,
    Secondary,
    Danger,
    DangerLink,
}

/// Peint toute la zone client par `f` dans un tampon mémoire puis la copie (pas de scintillement).
pub fn paint_buffered(hwnd: HWND, dpi: u32, pal: Palette, f: impl FnOnce(&Canvas, RECT)) {
    // SAFETY : BeginPaint/EndPaint appariés.
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        render_to(hwnd, hdc, dpi, pal, f);
        let _ = EndPaint(hwnd, &ps);
    }
}

/// Dessine toute la zone client dans `hdc` via un tampon mémoire (WM_PAINT, WM_PRINTCLIENT).
pub fn render_to(hwnd: HWND, hdc: HDC, dpi: u32, pal: Palette, f: impl FnOnce(&Canvas, RECT)) {
    // SAFETY : objets mémoire créés et détruits ici.
    unsafe {
        let mut rc = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
        let (w, h) = (rc.right.max(1), rc.bottom.max(1));
        let mdc = CreateCompatibleDC(Some(hdc));
        let bmp: HBITMAP = CreateCompatibleBitmap(hdc, w, h);
        let old = SelectObject(mdc, bmp.into());
        let c = Canvas { dc: mdc, dpi, pal };
        c.fill(rc, pal.bg);
        f(&c, rc);
        let _ = BitBlt(hdc, 0, 0, w, h, Some(mdc), 0, 0, SRCCOPY);
        SelectObject(mdc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mdc);
    }
}

/// Barre de titre Windows aux couleurs du fond (Windows 11 ; sans effet ailleurs) et mode sombre.
pub fn style_caption(hwnd: HWND, dark: bool) {
    use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    let pal = if dark { &theme::DARK } else { &theme::LIGHT };
    // SAFETY : valeurs locales de la taille annoncée.
    unsafe {
        let on: u32 = dark as u32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const u32 as *const _, 4);
        let cap = pal.bg.colorref().0;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &cap as *const u32 as *const _, 4);
        let txt = pal.text_2.colorref().0;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_TEXT_COLOR, &txt as *const u32 as *const _, 4);
    }
}

/// Barres de défilement sombres (thème « DarkMode_Explorer », Windows 10 1809+) ou normales.
pub fn dark_scrollbars(h: HWND, dark: bool) {
    use windows::Win32::UI::Controls::SetWindowTheme;
    // SAFETY : chaînes statiques.
    unsafe {
        let _ = if dark { SetWindowTheme(h, w!("DarkMode_Explorer"), PCWSTR::null()) } else { SetWindowTheme(h, PCWSTR::null(), PCWSTR::null()) };
    }
}

/// `[ui] apparence` a changé : les fenêtres ouvertes de ce fil reçoivent `WM_THEMECHANGED`, comme
/// quand Windows change de mode. Messages postés : une fenêtre peut être en train de dessiner.
pub fn prevenir_du_theme() {
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, PostMessageW, WM_THEMECHANGED};
    unsafe extern "system" fn une(h: HWND, _: LPARAM) -> BOOL {
        unsafe {
            let _ = PostMessageW(Some(h), WM_THEMECHANGED, WPARAM(0), LPARAM(0));
        }
        true.into()
    }
    // SAFETY : fonction de rappel sans état.
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(une), LPARAM(0));
    }
}

/// Champ d'une ligne : police, et texte au bord du contrôle (Windows ajoute sinon quelques pixels, et
/// le texte saisi ne tombe pas sous le texte d'aide).
pub fn prepare_edit(edit: HWND, kind: FontKind, size: i32, dpi: u32) {
    use windows::Win32::UI::WindowsAndMessaging::{EC_LEFTMARGIN, EC_RIGHTMARGIN, SendMessageW, WM_SETFONT};
    const EM_SETMARGINS: u32 = 0x00D3;
    // SAFETY : police gardée par `theme` pour la durée du processus.
    unsafe {
        let f = theme::font(kind, theme::px(size, dpi));
        SendMessageW(edit, WM_SETFONT, Some(WPARAM(f.0 as usize)), Some(LPARAM(1)));
        SendMessageW(edit, EM_SETMARGINS, Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)), Some(LPARAM(0)));
    }
}

/// Hauteur d'une ligne telle qu'un champ Windows la dessine (px physiques) : sert à centrer le champ.
pub fn edit_line(kind: FontKind, size: i32, dpi: u32) -> i32 {
    measuring(dpi, |c| {
        let mut t = SIZE::default();
        // SAFETY : idem `Canvas::text`.
        unsafe {
            let of = SelectObject(c.dc, theme::font(kind, c.px(size)).into());
            let _ = GetTextExtentPoint32W(c.dc, &[b'x' as u16], &mut t);
            SelectObject(c.dc, of);
        }
        t.cy
    })
}

/// Texte d'aide d'un champ vide. Celui de Windows (`EM_SETCUEBANNER`) a un gris imposé, illisible en
/// sombre, et demande les contrôles communs v6.
pub fn placeholder(edit: HWND, text: &str, dpi: u32) {
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowTextLengthW, WM_GETTEXTLENGTH, WM_NCDESTROY, WM_PAINT, WM_PRINTCLIENT};
    struct Aide {
        texte: String,
        dpi: u32,
        vide: std::cell::Cell<bool>,
    }
    unsafe extern "system" fn suite(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, data: usize) -> LRESULT {
        // SAFETY : `data` vient de `Box::into_raw`, libéré à WM_NCDESTROY.
        unsafe {
            let r = DefSubclassProc(h, msg, wp, lp);
            if msg == WM_GETTEXTLENGTH {
                // Envoyé par la mesure faite plus bas.
                return r;
            }
            let aide = &*(data as *const Aide);
            if msg == WM_NCDESTROY {
                let _ = RemoveWindowSubclass(h, Some(suite), 1);
                drop(Box::from_raw(data as *mut Aide));
                return r;
            }
            let vide = GetWindowTextLengthW(h) == 0;
            if aide.vide.replace(vide) != vide {
                let _ = InvalidateRect(Some(h), None, true);
            }
            if vide && matches!(msg, WM_PAINT | WM_PRINTCLIENT) {
                let print = msg == WM_PRINTCLIENT;
                let dc = if print { HDC(wp.0 as *mut core::ffi::c_void) } else { GetDC(Some(h)) };
                let mut rc = RECT::default();
                let _ = GetClientRect(h, &mut rc);
                let c = Canvas { dc, dpi: aide.dpi, pal: *theme::current() };
                c.text(&aide.texte, rc, FontKind::Text, theme::size::BODY, c.pal.text_3, LINE);
                if !print {
                    ReleaseDC(Some(h), dc);
                }
            }
            r
        }
    }
    let aide = Box::into_raw(Box::new(Aide { texte: text.into(), dpi, vide: std::cell::Cell::new(true) }));
    // SAFETY : données libérées à la destruction du champ, ou ici si Windows refuse.
    unsafe {
        if !SetWindowSubclass(edit, Some(suite), 1, aide as usize).as_bool() {
            drop(Box::from_raw(aide));
        }
    }
}

/// Icône des fenêtres : la ressource ICON 1 de l'exe (res/sooavoice.ico, celle de l'Explorateur et
/// de la barre des tâches) à la taille demandée, sinon le même dessin rendu à la volée (exemples,
/// tests : pas de ressource).
pub fn exe_hicon(size: u32) -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::Win32::UI::WindowsAndMessaging::{HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW};
    // SAFETY : ressource du module courant ; l'icône (LR_SHARED absent) appartient à l'appelant,
    // gardée pour la durée du processus par la classe de fenêtre.
    let h = unsafe {
        let m = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok()?;
        LoadImageW(Some(m.into()), windows::core::PCWSTR(1 as *const u16), IMAGE_ICON, size as i32, size as i32, LR_DEFAULTCOLOR).ok()
    };
    h.map(|h| HICON(h.0)).or_else(|| app_hicon(size))
}

/// Tailles système des icônes (grande, petite) au DPI du système.
pub fn icon_sizes() -> (u32, u32) {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXICON, SM_CXSMICON};
    // SAFETY : simple lecture de métriques.
    let (big, small) = unsafe { (GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CXSMICON)) };
    (big.max(16) as u32, small.max(16) as u32)
}

/// Icône de l'appli (même dessin que l'icône de notification au repos) rendue à la volée.
pub fn app_hicon(size: u32) -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::Win32::Graphics::Gdi::CreateBitmap;
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};
    let rgba = crate::ui::icons::app_rgba(size);
    let n = (size * size) as usize;
    if rgba.len() < n * 4 {
        return None;
    }
    let mut bgra = Vec::with_capacity(n * 4);
    for p in rgba.chunks_exact(4) {
        bgra.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
    }
    // SAFETY : bitmaps créés ici et détruits après CreateIconIndirect (qui les copie).
    unsafe {
        let screen = GetDC(None);
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok();
        ReleaseDC(None, screen);
        let color = color?;
        std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, n * 4);
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
        let ii = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&ii).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

thread_local! {
    /// Aperçus (essais) : fenêtres créées hors de l'écran.
    pub static OFFSCREEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Position de création : hors écran pendant les aperçus.
pub fn place_x(x: i32) -> i32 {
    if OFFSCREEN.with(|o| o.get()) { -20_000 } else { x }
}

/// Capture d'une fenêtre (même hors écran) en PNG (aperçus de l'interface).
#[cfg(test)]
pub fn capture_png(hwnd: HWND, path: &std::path::Path) -> std::io::Result<()> {
    let (w, h, rgb) = capture_rgb(hwnd);
    write_png(path, w, h, &rgb)
}

/// Capture d'une fenêtre (même hors écran), cadre compris : largeur, hauteur, RGB 8 bits.
#[cfg(test)]
pub fn capture_rgb(hwnd: HWND) -> (i32, i32, Vec<u8>) {
    use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
    use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowLongPtrW, GetWindowRect, WS_CAPTION};
    /// Barre de titre de Windows 11 comprise ; une bulle (sans barre de titre) sortirait noire.
    const PW_RENDERFULLCONTENT: u32 = 2;
    let titre = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32 & WS_CAPTION.0 == WS_CAPTION.0;
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
    }
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let mut px = vec![0u8; (w * h * 4) as usize];
    unsafe {
        let screen = windows::Win32::Graphics::Gdi::GetDC(None);
        let mdc = CreateCompatibleDC(Some(screen));
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let old = SelectObject(mdc, dib.into());
        let _ = PrintWindow(hwnd, mdc, PRINT_WINDOW_FLAGS(if titre { PW_RENDERFULLCONTENT } else { 0 }));
        std::ptr::copy_nonoverlapping(bits as *const u8, px.as_mut_ptr(), px.len());
        SelectObject(mdc, old);
        let _ = DeleteObject(dib.into());
        let _ = DeleteDC(mdc);
        windows::Win32::Graphics::Gdi::ReleaseDC(None, screen);
    }
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for p in px.chunks_exact(4) {
        rgb.extend_from_slice(&[p[2], p[1], p[0]]);
    }
    (w, h, rgb)
}

/// Écrit une image RGB 8 bits (`w`×`h`, lignes de haut en bas) en PNG (aperçus de l'interface).
#[cfg(test)]
pub fn write_png(path: &std::path::Path, w: i32, h: i32, rgb: &[u8]) -> std::io::Result<()> {
    // PNG RGB 8 bits, sans compression (blocs « stored ») : suffisant pour un aperçu.
    let mut raw = Vec::with_capacity(((w * 3 + 1) * h) as usize);
    for y in 0..h {
        raw.push(0u8);
        let i = (y * w * 3) as usize;
        raw.extend_from_slice(&rgb[i..i + (w * 3) as usize]);
    }
    let mut z = vec![0x78, 0x01];
    for (k, chunk) in raw.chunks(65_535).enumerate() {
        let last = (k + 1) * 65_535 >= raw.len();
        z.push(last as u8);
        z.extend_from_slice(&(chunk.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(chunk.len() as u16)).to_le_bytes());
        z.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &v in &raw {
        a = (a + v as u32) % 65_521;
        b = (b + a) % 65_521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    fn crc(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &d in data {
            c ^= d as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |t: &[u8], d: &[u8]| {
        png.extend_from_slice(&(d.len() as u32).to_be_bytes());
        let mut td = t.to_vec();
        td.extend_from_slice(d);
        png.extend_from_slice(&td);
        png.extend_from_slice(&crc(&td).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    std::fs::write(path, png)
}

/// Point dans un rectangle.
pub fn hit(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// Texte sur une ligne : à gauche, centré, à droite.
pub const LINE: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_LEFT.0 | DT_SINGLELINE.0 | DT_VCENTER.0 | DT_END_ELLIPSIS.0);
pub const LINE_CENTER: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_CENTER.0 | DT_SINGLELINE.0 | DT_VCENTER.0 | DT_END_ELLIPSIS.0);
pub const LINE_RIGHT: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_RIGHT.0 | DT_SINGLELINE.0 | DT_VCENTER.0 | DT_END_ELLIPSIS.0);

#[cfg(test)]
mod tests {
    use super::*;

    fn coupe(s: &str, largeur: usize) -> Vec<String> {
        let t: Vec<u16> = s.encode_utf16().collect();
        couper_lignes(&t, |m| m.len().min(largeur)).into_iter().map(|r| String::from_utf16(&t[r]).unwrap()).collect()
    }

    #[test]
    fn lignes_coupees_aux_espaces() {
        assert_eq!(coupe("un deux trois", 7), ["un deux", "trois"]);
        assert_eq!(coupe("un deux trois", 8), ["un deux", "trois"]);
        assert_eq!(coupe("tient", 5), ["tient"]);
        assert_eq!(coupe("a\r\n\nb", 5), ["a", "", "b"]);
        // Espaces de fin et espaces doubles : pas de ligne vide.
        assert_eq!(coupe("un deux  ", 7), ["un deux"]);
        // Mot trop long : coupé, jamais débordant.
        assert_eq!(coupe("C:/un/dossier/long", 7), ["C:/un/d", "ossier/", "long"]);
        // Caractère sur deux unités : entier, même si rien ne tient.
        assert_eq!(coupe("a😀b", 2), ["a", "😀", "b"]);
        assert_eq!(coupe("😀😀", 0), ["😀", "😀"]);
    }

    /// Dessine dans une image mémoire blanche de côté `n` (aucune fenêtre).
    fn image(n: i32, f: impl FnOnce(&Canvas)) -> Vec<[u8; 3]> {
        unsafe {
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: n, biHeight: -n, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let dib = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, dib.into());
            let c = Canvas { dc, dpi: 96, pal: theme::LIGHT };
            c.fill(RECT { left: 0, top: 0, right: n, bottom: n }, Rgb(255, 255, 255));
            f(&c);
            let _ = windows::Win32::Graphics::Gdi::GdiFlush();
            let px = std::slice::from_raw_parts(bits as *const u8, (n * n * 4) as usize).chunks_exact(4).map(|p| [p[2], p[1], p[0]]).collect();
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            let _ = DeleteObject(dib.into());
            px
        }
    }

    /// Pastilles et coins : bord lissé (des gris), symétrique, rien hors du rectangle.
    /// Fenêtre réduite : largeur nulle, rien ne tient. Chaque caractère passe seul, sans lire après la
    /// fin du texte (Sooavoice s'arrêtait net, réunion comprise).
    #[test]
    fn lignes_sans_aucune_place() {
        assert_eq!(coupe("a", 0), ["a"]);
        assert_eq!(coupe("ab c.", 0), ["a", "b", "c", "."]);
        assert_eq!(coupe("a\nb", 0), ["a", "b"]);
        assert_eq!(coupe("a😀", 0), ["a", "😀"]);
    }

    #[test]
    fn formes_lissees() {
        let noir = Rgb(0, 0, 0);
        let r = RECT { left: 4, top: 4, right: 28, bottom: 28 };
        let rond = image(32, |c| c.dot(r, noir));
        let cadre = image(32, |c| c.round_rect(r, 8, Some(Rgb(255, 255, 255)), Some(noir)));
        for (nom, px) in [("pastille", &rond), ("cadre", &cadre)] {
            let at = |x: usize, y: usize| px[y * 32 + x];
            assert!(px.iter().filter(|p| p[0] > 20 && p[0] < 235).count() >= 12, "{nom} crénelé");
            for y in 0..32 {
                for x in 0..32 {
                    assert_eq!(at(x, y), at(31 - x, y), "{nom} asymétrique");
                    assert_eq!(at(x, y), at(y, x), "{nom} asymétrique");
                    if !(4..28).contains(&x) || !(4..28).contains(&y) {
                        assert_eq!(at(x, y), [255; 3], "{nom} déborde");
                    }
                }
            }
        }
        assert_eq!(rond[16 * 32 + 16], [0; 3]);
        assert_eq!((cadre[16 * 32 + 16], cadre[16 * 32 + 4]), ([255; 3], [0; 3]));
    }

    #[test]
    fn texte_replie_mesure_et_limite() {
        measuring(96, |c| {
            let t = "Une phrase assez longue pour tenir sur plusieurs lignes dans une colonne étroite.";
            let lh = theme::size::line(theme::size::BODY);
            let h = c.measure(t, 120, FontKind::Text, theme::size::BODY);
            assert!(h >= 4 * lh && h % lh == 0, "{h}");
            assert_eq!(c.measure(t, 10_000, FontKind::Text, theme::size::BODY), lh);
            assert_eq!(c.measure("", 120, FontKind::Text, theme::size::BODY), 0);
            let w: Vec<u16> = t.encode_utf16().collect();
            for l in c.lignes(&w, 120, FontKind::Text, theme::size::BODY) {
                assert!(c.text_width(&String::from_utf16_lossy(&w[l]), FontKind::Text, theme::size::BODY) <= 120);
            }
        });
    }
}

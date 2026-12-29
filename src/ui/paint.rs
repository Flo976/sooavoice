//! Primitives de dessin GDI aux couleurs de la charte (`theme`) : double tampon, rectangles
//! arrondis, texte, en-tête au dégradé nuit, logo, boutons. Utilisées par la fenêtre réunion et
//! les dialogues du mode réunion.

use crate::ui::theme::{self, FontKind, Palette, Rgb};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BeginPaint, BitBlt,
    CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreatePen, CreateSolidBrush, DIB_RGB_COLORS, DT_CALCRECT,
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, DeleteDC, DeleteObject,
    DRAW_TEXT_FORMAT, DrawTextW, EndPaint, FillRect, GetStockObject, HBITMAP, HDC, HGDIOBJ, NULL_BRUSH, PAINTSTRUCT,
    PS_SOLID, RoundRect, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};

/// Contexte de dessin : DC mémoire (double tampon), DPI, palette.
pub struct Canvas {
    pub dc: HDC,
    pub dpi: u32,
    pub pal: Palette,
}

impl Canvas {
    pub fn px(&self, v: i32) -> i32 {
        theme::px(v, self.dpi)
    }

    pub fn fill(&self, r: RECT, c: Rgb) {
        // SAFETY : pinceau créé et détruit ici.
        unsafe {
            let b = CreateSolidBrush(c.colorref());
            FillRect(self.dc, &r, b);
            let _ = DeleteObject(b.into());
        }
    }

    /// Rectangle arrondi : fond `fill` (None = transparent), bordure `border` (None = aucune).
    pub fn round_rect(&self, r: RECT, radius: i32, fill: Option<Rgb>, border: Option<Rgb>) {
        let d = self.px(radius) * 2;
        // SAFETY : objets GDI créés, sélectionnés puis restaurés et détruits.
        unsafe {
            let brush: HGDIOBJ = match fill {
                Some(c) => CreateSolidBrush(c.colorref()).into(),
                None => GetStockObject(NULL_BRUSH),
            };
            let pen = CreatePen(PS_SOLID, self.px(1).max(1), border.or(fill).unwrap_or(self.pal.line).colorref());
            let ob = SelectObject(self.dc, brush);
            let op = SelectObject(self.dc, pen.into());
            let _ = RoundRect(self.dc, r.left, r.top, r.right, r.bottom, d, d);
            SelectObject(self.dc, ob);
            SelectObject(self.dc, op);
            if fill.is_some() {
                let _ = DeleteObject(brush);
            }
            let _ = DeleteObject(pen.into());
        }
    }

    /// Pastille ronde pleine.
    pub fn dot(&self, r: RECT, c: Rgb) {
        use windows::Win32::Graphics::Gdi::Ellipse;
        // SAFETY : objets GDI créés, sélectionnés puis restaurés et détruits.
        unsafe {
            let b = CreateSolidBrush(c.colorref());
            let p = CreatePen(PS_SOLID, 1, c.colorref());
            let ob = SelectObject(self.dc, b.into());
            let op = SelectObject(self.dc, p.into());
            let _ = Ellipse(self.dc, r.left, r.top, r.right, r.bottom);
            SelectObject(self.dc, ob);
            SelectObject(self.dc, op);
            let _ = DeleteObject(b.into());
            let _ = DeleteObject(p.into());
        }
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

    /// Texte dans `r` ; renvoie la hauteur utilisée.
    pub fn text(&self, s: &str, r: RECT, kind: FontKind, size: i32, color: Rgb, flags: DRAW_TEXT_FORMAT) -> i32 {
        let mut w: Vec<u16> = s.encode_utf16().collect();
        if w.is_empty() {
            return 0;
        }
        let mut rr = r;
        // SAFETY : tampon local ; police gérée par le cache du thème.
        unsafe {
            let of = SelectObject(self.dc, theme::font(kind, self.px(size)).into());
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, color.colorref());
            let h = DrawTextW(self.dc, &mut w, &mut rr, flags | DT_NOPREFIX);
            SelectObject(self.dc, of);
            h
        }
    }

    /// Hauteur d'un texte replié sur la largeur `width`.
    pub fn measure(&self, s: &str, width: i32, kind: FontKind, size: i32) -> i32 {
        let mut w: Vec<u16> = s.encode_utf16().collect();
        if w.is_empty() {
            return 0;
        }
        let mut r = RECT { left: 0, top: 0, right: width.max(1), bottom: 0 };
        // SAFETY : idem `text`.
        unsafe {
            let of = SelectObject(self.dc, theme::font(kind, self.px(size)).into());
            DrawTextW(self.dc, &mut w, &mut r, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX | DT_LEFT);
            SelectObject(self.dc, of);
        }
        r.bottom - r.top
    }

    /// Largeur d'un texte sur une ligne.
    pub fn text_width(&self, s: &str, kind: FontKind, size: i32) -> i32 {
        let mut w: Vec<u16> = s.encode_utf16().collect();
        if w.is_empty() {
            return 0;
        }
        let mut r = RECT { left: 0, top: 0, right: 10_000, bottom: 0 };
        // SAFETY : idem `text`.
        unsafe {
            let of = SelectObject(self.dc, theme::font(kind, self.px(size)).into());
            DrawTextW(self.dc, &mut w, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(self.dc, of);
        }
        r.right - r.left
    }

    /// Bande au dégradé nuit (160°), calculée pixel par pixel (petites surfaces : en-têtes).
    pub fn night_header(&self, r: RECT) {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w <= 0 || h <= 0 {
            return;
        }
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let c = theme::night_gradient_at(x as f32 + 0.5, y as f32 + 0.5, w as f32, h as f32);
                let i = ((y * w + x) * 4) as usize;
                px[i] = c.2;
                px[i + 1] = c.1;
                px[i + 2] = c.0;
                px[i + 3] = 255;
            }
        }
        self.blit_bgra(r.left, r.top, w, h, &px, false);
    }

    /// Logo blanc (fonds nuit), de hauteur ≈ `height` (px logiques), à (x, y) ; renvoie sa largeur.
    pub fn wordmark(&self, x: i32, y: i32, height: i32) -> i32 {
        let (w, h, px) = theme::wordmark_white(self.px(height));
        self.blit_bgra(x, y, w, h, &px, true);
        w
    }

    /// Copie des pixels BGRA (prémultipliés si `alpha`).
    pub fn blit_bgra(&self, x: i32, y: i32, w: i32, h: i32, data: &[u8], alpha: bool) {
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
            if alpha {
                let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                let _ = AlphaBlend(self.dc, x, y, w, h, mdc, 0, 0, w, h, bf);
            } else {
                let _ = BitBlt(self.dc, x, y, w, h, Some(mdc), 0, 0, SRCCOPY);
            }
            SelectObject(mdc, old);
            let _ = DeleteDC(mdc);
            let _ = DeleteObject(dib.into());
        }
    }

    /// Bouton : primaire (fond `btn`), secondaire (surface + filet), discret (texte seul).
    pub fn button(&self, r: RECT, label: &str, style: ButtonStyle, hot: bool) {
        let p = &self.pal;
        let (fill, border, color) = match style {
            ButtonStyle::Primary => (Some(if hot { p.btn_hover } else { p.btn }), None, p.btn_text),
            ButtonStyle::Secondary => (Some(if hot { p.accent_soft } else { p.surface }), Some(p.line_strong), p.text),
            ButtonStyle::Danger => (Some(if hot { p.accent_soft } else { p.surface }), Some(p.danger), p.danger),
            ButtonStyle::Quiet => (hot.then_some(p.accent_soft), None, p.accent_text),
        };
        if fill.is_some() || border.is_some() {
            self.round_rect(r, theme::radius::SM, fill, border);
        }
        self.text(label, r, FontKind::Strong, theme::size::SMALL, color, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }

    /// Case à cocher dessinée (carré arrondi + coche), puis libellé replié à droite.
    pub fn checkbox(&self, r: RECT, label: &str, checked: bool, focused: bool) {
        let p = &self.pal;
        let s = self.px(18);
        let top = r.top + (self.px(20) - s) / 2;
        let bx = RECT { left: r.left, top, right: r.left + s, bottom: top + s };
        if checked {
            self.round_rect(bx, theme::radius::XS, Some(p.btn), Some(p.btn));
            self.text("✓", bx, FontKind::Strong, 13, p.btn_text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        } else {
            self.round_rect(bx, theme::radius::XS, Some(p.surface), Some(p.line_strong));
        }
        if focused {
            let f = RECT { left: bx.left - self.px(3), top: bx.top - self.px(3), right: bx.right + self.px(3), bottom: bx.bottom + self.px(3) };
            self.round_rect(f, theme::radius::SM, None, Some(p.focus));
        }
        let tr = RECT { left: r.left + s + self.px(8), top: r.top, right: r.right, bottom: r.bottom };
        self.text(label, tr, FontKind::Text, theme::size::SMALL, p.text_2, DT_LEFT | DT_WORDBREAK);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonStyle {
    Primary,
    Secondary,
    Danger,
    Quiet,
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

/// Barre de titre Windows aux couleurs nuit (Windows 11 ; sans effet ailleurs) et mode sombre.
pub fn style_caption(hwnd: HWND, dark: bool) {
    use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    // SAFETY : valeurs locales de la taille annoncée.
    unsafe {
        let on: u32 = dark as u32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const u32 as *const _, 4);
        let cap = theme::brand::NIGHT_0.colorref().0;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &cap as *const u32 as *const _, 4);
        let txt = theme::brand::ON_NIGHT.colorref().0;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_TEXT_COLOR, &txt as *const u32 as *const _, 4);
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
    use windows::Win32::Graphics::Gdi::{CreateBitmap, GetDC, ReleaseDC};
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
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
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
        let _ = PrintWindow(hwnd, mdc, PRINT_WINDOW_FLAGS(0));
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

/// Constantes de format reprises par les modules d'interface.
pub const LEFT_WRAP: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_LEFT.0 | DT_WORDBREAK.0);
pub const LINE: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_LEFT.0 | DT_SINGLELINE.0 | DT_VCENTER.0 | DT_END_ELLIPSIS.0);

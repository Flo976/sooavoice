//! Petite bulle de notification maison, aux couleurs de la charte (surface, filet coloré selon le
//! type, libellé JetBrains Mono, texte Inter ; clair ou sombre selon Windows ; coins arrondis sous
//! Windows 11) : fenêtre topmost, non activante, 2,5 s, au-dessus du bouton flottant s'il est
//! visible, sinon en bas à droite de la zone de travail. Une seule à la fois (la
//! nouvelle remplace l'ancienne). Clic = fermeture. Thread principal uniquement.
//!
//! Pas de notifications système : tray-icon ne les gère pas sous Windows et les toasts WinRT
//! exigent un AUMID (raccourci du menu Démarrer), absent puisqu'il n'y a pas d'installeur.

use crate::types::ToastKind;
use crate::ui::float::FLOAT_CLASS;
use crate::ui::paint::{self, LEFT_WRAP};
use crate::ui::theme::{self, FontKind, Palette, Rgb, size, space};
use std::cell::Cell;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetDC, ReleaseDC};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DROPSHADOW, CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowW, GWLP_USERDATA, GetWindowLongPtrW,
    GetWindowRect, IsWindow, IsWindowVisible, MA_NOACTIVATE, RegisterClassExW, SPI_GETWORKAREA, SW_SHOWNOACTIVATE,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetTimer, SetWindowLongPtrW, ShowWindow, SystemParametersInfoW, WM_ERASEBKGND,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_NCDESTROY, WM_PAINT, WM_PRINTCLIENT, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

const TOAST_CLASS: PCWSTR = w!("SooavoiceToast");
/// Durée d'affichage.
pub const TOAST_MS: u32 = 2_500;
const TIMER_ID: usize = 1;
/// Largeur maximale du texte (px logiques).
const TEXT_MAX_W: i32 = 340;
/// Filet coloré à gauche (px logiques).
const BAR_W: i32 = 4;

thread_local! {
    static CURRENT: Cell<isize> = const { Cell::new(0) };
}

struct ToastData {
    text: String,
    kind: ToastKind,
    dpi: u32,
}

/// Avertissement (clair, sombre) : ambre de la charte (contraste AA sur `surface`).
const WARN: (Rgb, Rgb) = (Rgb::hex(0xa3480b), Rgb::hex(0xf5b25a));

/// Couleur du filet et du libellé selon le type de bulle et le thème.
pub fn accent(kind: ToastKind, p: &Palette) -> Rgb {
    match kind {
        ToastKind::Info => p.accent_text,
        ToastKind::Warning => if p.dark { WARN.1 } else { WARN.0 },
        ToastKind::Error => p.danger,
    }
}

/// Libellé court (police à chasse fixe) au-dessus du message.
pub fn label(kind: ToastKind) -> &'static str {
    match kind {
        ToastKind::Info => "SOOAVOICE",
        ToastKind::Warning => "SOOAVOICE · ATTENTION",
        ToastKind::Error => "SOOAVOICE · ERREUR",
    }
}

/// Place une bulle de taille (w, h) au-dessus du bouton `anchor` (gauche, haut, droite, bas) s'il y en a
/// un, sinon en bas à droite de `work`, en restant dans `work`.
pub fn place(work: (i32, i32, i32, i32), anchor: Option<(i32, i32, i32, i32)>, w: i32, h: i32, gap: i32) -> (i32, i32) {
    let (wl, wt, wr, wb) = work;
    let (mut x, mut y) = match anchor {
        Some((_l, t, r, b)) => {
            let y = if t - gap - h >= wt { t - gap - h } else { b + gap };
            (r - w, y)
        }
        None => (wr - w - gap, wb - h - gap),
    };
    x = x.clamp(wl, (wr - w).max(wl));
    y = y.clamp(wt, (wb - h).max(wt));
    (x, y)
}

/// Géométrie (px physiques) : (largeur, hauteur) de la bulle pour un texte de hauteur `text_h`
/// et de largeur `text_w`.
fn toast_size(dpi: u32, text_w: i32, text_h: i32) -> (i32, i32) {
    let p = |v: i32| theme::px(v, dpi);
    let w = p(BAR_W) + p(space::S4) + text_w + p(space::S4);
    let h = p(space::S3) + p(size::LABEL + 6) + p(space::S1) + text_h + p(space::S3) + p(2);
    (w, h)
}

/// Petite bulle non activante, topmost, près du bouton flottant (ou en bas à droite), 2,5 s.
/// Une seule à la fois (la nouvelle remplace l'ancienne). Thread principal uniquement.
pub fn show(text: &str, kind: ToastKind) {
    close();
    theme::load_fonts();
    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(toast_wndproc),
            hInstance: hinst.into(),
            lpszClassName: TOAST_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let dpi = GetDpiForSystem().max(96);
        let p = |v: i32| theme::px(v, dpi);
        // Mesure du texte (repli à la ligne) : largeur réelle si une ligne suffit.
        let (tw, th) = {
            let dc = GetDC(None);
            let c = paint::Canvas { dc, dpi, pal: *theme::current() };
            let one = c.text_width(text, FontKind::Text, size::BODY);
            let tw = one.min(p(TEXT_MAX_W)).max(p(120));
            let th = c.measure(text, tw, FontKind::Text, size::BODY);
            ReleaseDC(None, dc);
            (tw, th)
        };
        let (w, h) = toast_size(dpi, tw, th);

        let anchor = {
            let f = FindWindowW(FLOAT_CLASS, PCWSTR::null()).ok().filter(|h| !h.is_invalid());
            f.filter(|h| IsWindowVisible(*h).as_bool()).map(|h| {
                let mut r = RECT::default();
                let _ = GetWindowRect(h, &mut r);
                (r.left, r.top, r.right, r.bottom)
            })
        };
        let (x, y) = place(work_area(), anchor, w, h, p(8));

        let data = Box::into_raw(Box::new(ToastData { text: text.to_string(), kind, dpi }));
        let hwnd = match CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            TOAST_CLASS,
            w!("Sooavoice"),
            WS_POPUP,
            paint::place_x(x),
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            None,
        ) {
            Ok(h) if !h.is_invalid() => h,
            _ => {
                drop(Box::from_raw(data));
                return;
            }
        };
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, data as isize);
        round_corners(hwnd);
        CURRENT.with(|c| c.set(hwnd.0 as isize));
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), TIMER_ID, TOAST_MS, None);
    }
}

/// Coins arrondis (Windows 11 ; sans effet ailleurs) et bordure DWM au filet de la charte.
fn round_corners(hwnd: HWND) {
    use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL, DwmSetWindowAttribute};
    // SAFETY : valeurs locales de la taille annoncée.
    unsafe {
        let pref = DWMWCP_ROUNDSMALL.0;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &pref as *const i32 as *const _, 4);
        let border = border_color(theme::current()).colorref().0;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const u32 as *const _, 4);
    }
}

fn border_color(p: &Palette) -> Rgb {
    if p.dark { p.line_strong.mix(p.surface, 0.4) } else { p.line_strong.mix(p.surface, 0.35) }
}

/// Dessin de la bulle : surface, filet coloré à gauche, libellé (chasse fixe), message.
fn paint_toast(c: &paint::Canvas, rc: RECT, d: &ToastData) {
    let pal = c.pal;
    let p = |v: i32| c.px(v);
    c.fill(rc, pal.surface);
    // Bordure 1 px (la bordure DWM la recouvre sous Windows 11).
    c.round_rect(rc, 0, None, Some(border_color(&pal)));
    let col = accent(d.kind, &pal);
    c.fill(RECT { left: rc.left + 1, top: rc.top + 1, right: rc.left + 1 + p(BAR_W), bottom: rc.bottom - 1 }, col);
    let left = rc.left + p(BAR_W) + p(space::S4);
    let right = rc.right - p(space::S4);
    let mut y = rc.top + p(space::S3);
    let lh = p(size::LABEL + 6);
    c.text(label(d.kind), RECT { left, top: y, right, bottom: y + lh }, FontKind::Mono, size::LABEL, col, paint::LINE);
    y += lh + p(space::S1);
    c.text(&d.text, RECT { left, top: y, right, bottom: rc.bottom - p(space::S3) }, FontKind::Text, size::BODY, pal.text, LEFT_WRAP);
}

/// Ferme la bulle affichée, s'il y en a une.
pub fn close() {
    let cur = CURRENT.with(|c| c.replace(0));
    if cur != 0 {
        let h = HWND(cur as *mut core::ffi::c_void);
        unsafe {
            if IsWindow(Some(h)).as_bool() {
                let _ = DestroyWindow(h);
            }
        }
    }
}

fn work_area() -> (i32, i32, i32, i32) {
    let mut r = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut r as *mut RECT as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() { (r.left, r.top, r.right, r.bottom) } else { (0, 0, 1280, 720) }
}

unsafe extern "system" fn toast_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut ToastData;
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER | WM_LBUTTONUP | WM_RBUTTONUP => {
            if CURRENT.with(|c| c.get()) == hwnd.0 as isize {
                CURRENT.with(|c| c.set(0));
            }
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT if !ptr.is_null() => {
            let d = unsafe { &*ptr };
            paint::paint_buffered(hwnd, d.dpi, *theme::current(), |c, rc| paint_toast(c, rc, d));
            LRESULT(0)
        }
        WM_PRINTCLIENT if !ptr.is_null() => {
            let d = unsafe { &*ptr };
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut core::ffi::c_void);
            paint::render_to(hwnd, hdc, d.dpi, *theme::current(), |c, rc| paint_toast(c, rc, d));
            LRESULT(0)
        }
        WM_NCDESTROY => {
            if !ptr.is_null() {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(ptr));
                }
            }
            if CURRENT.with(|c| c.get()) == hwnd.0 as isize {
                CURRENT.with(|c| c.set(0));
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement() {
        let work = (0, 0, 1920, 1040);
        // Sans bouton : bas droite avec marge.
        assert_eq!(place(work, None, 300, 50, 8), (1612, 982));
        // Au-dessus du bouton, aligné à droite.
        assert_eq!(place(work, Some((1848, 968, 1896, 1016)), 300, 50, 8), (1596, 910));
        // Bouton collé en haut : en dessous.
        assert_eq!(place(work, Some((100, 0, 148, 48)), 300, 50, 8), (0, 56));
        // Bulle plus large que l'écran : collée à gauche.
        assert_eq!(place((0, 0, 200, 200), None, 400, 50, 8).0, 0);
    }

    #[test]
    fn couleurs_distinctes_et_lisibles() {
        for p in [&theme::LIGHT, &theme::DARK] {
            let (a, b, c) = (accent(ToastKind::Info, p), accent(ToastKind::Warning, p), accent(ToastKind::Error, p));
            assert!(a != b && b != c && a != c);
            for col in [a, b, c] {
                assert!(theme::contrast(col, p.surface) >= 4.5, "{col:?} sur {:?}", p.surface);
            }
            assert!(theme::contrast(p.text, p.surface) >= 7.0);
        }
    }

    /// Aperçu des trois bulles (clair et sombre), capturées hors écran dans target\\apercus.
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn apercu_bulles() {
        use crate::ui::meeting_window::tests::{apercu_dir, pump};
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        let cases = [
            ("info", "Écoute activée.", ToastKind::Info),
            ("attention", "Mode CPU de secours : mémoire vidéo insuffisante pour le modèle large-v3-turbo.", ToastKind::Warning),
            ("erreur", "Écoute impossible : micro débranché.", ToastKind::Error),
        ];
        for dark in [false, true] {
            theme::force_dark(Some(dark));
            for (name, text, kind) in cases {
                show(text, kind);
                pump(200);
                let h = HWND(CURRENT.with(|c| c.get()) as *mut core::ffi::c_void);
                paint::capture_png(h, &apercu_dir().join(format!("bulle-{name}-{}.png", if dark { "sombre" } else { "clair" }))).unwrap();
                close();
            }
        }
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
    }
}

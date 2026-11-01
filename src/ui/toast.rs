//! Petite bulle de notification maison : fenêtre topmost, non activante, 2,5 s, au-dessus du bouton
//! flottant s'il est visible, sinon en bas à droite de la zone de travail. Une seule à la fois (la
//! nouvelle remplace l'ancienne). Clic = fermeture. Thread principal uniquement.
//!
//! Pas de notifications système : tray-icon ne les gère pas sous Windows et les toasts WinRT
//! exigent un AUMID (raccourci du menu Démarrer), absent puisqu'il n'y a pas d'installeur.

use crate::types::ToastKind;
use crate::ui::float::FLOAT_CLASS;
use std::cell::Cell;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontIndirectW, CreateSolidBrush, DT_CALCRECT, DT_NOPREFIX, DT_WORDBREAK, DeleteObject,
    DrawTextW, EndPaint, FillRect, GetDC, HFONT, HGDIOBJ, PAINTSTRUCT, ReleaseDC, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowW, GWLP_USERDATA, GetWindowLongPtrW, GetWindowRect,
    IsWindow, IsWindowVisible, MA_NOACTIVATE, NONCLIENTMETRICSW, RegisterClassExW, SPI_GETNONCLIENTMETRICS,
    SPI_GETWORKAREA, SW_SHOWNOACTIVATE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetTimer, SetWindowLongPtrW,
    ShowWindow, SystemParametersInfoW, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_NCDESTROY, WM_PAINT, WM_RBUTTONUP,
    WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

const TOAST_CLASS: PCWSTR = w!("SooavoiceToast");
/// Durée d'affichage.
pub const TOAST_MS: u32 = 2_500;
const TIMER_ID: usize = 1;

thread_local! {
    static CURRENT: Cell<isize> = const { Cell::new(0) };
}

struct ToastData {
    text: Vec<u16>,
    kind: ToastKind,
    font: HFONT,
    pad: i32,
}

/// Couleurs (fond, texte) selon le type, en COLORREF 0x00BBGGRR.
pub fn colors(kind: ToastKind) -> (u32, u32) {
    let rgb = |r: u32, g: u32, b: u32| r | (g << 8) | (b << 16);
    match kind {
        ToastKind::Info => (rgb(0x1F, 0x29, 0x37), rgb(0xFF, 0xFF, 0xFF)),
        ToastKind::Warning => (rgb(0xB4, 0x53, 0x09), rgb(0xFF, 0xFF, 0xFF)),
        ToastKind::Error => (rgb(0x99, 0x1B, 0x1B), rgb(0xFF, 0xFF, 0xFF)),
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

/// Petite bulle non activante, topmost, près du bouton flottant (ou en bas à droite), 2,5 s.
/// Une seule à la fois (la nouvelle remplace l'ancienne). Thread principal uniquement.
pub fn show(text: &str, kind: ToastKind) {
    close();
    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(toast_wndproc),
            hInstance: hinst.into(),
            lpszClassName: TOAST_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let dpi = GetDpiForSystem().max(96) as i32;
        let s = |v: i32| v * dpi / 96;
        let font = message_font();
        let text16: Vec<u16> = text.encode_utf16().collect();

        // Mesure du texte avec retour à la ligne, largeur max 360 px logiques.
        let mut rc = RECT { left: 0, top: 0, right: s(360), bottom: 0 };
        let dc = GetDC(None);
        let old = SelectObject(dc, HGDIOBJ(font.0));
        let mut measure = text16.clone();
        DrawTextW(dc, &mut measure, &mut rc, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
        SelectObject(dc, old);
        ReleaseDC(None, dc);
        let pad = s(12);
        let w = (rc.right - rc.left) + 2 * pad;
        let h = (rc.bottom - rc.top) + 2 * pad;

        let anchor = {
            let f = FindWindowW(FLOAT_CLASS, PCWSTR::null()).ok().filter(|h| !h.is_invalid());
            f.filter(|h| IsWindowVisible(*h).as_bool()).map(|h| {
                let mut r = RECT::default();
                let _ = GetWindowRect(h, &mut r);
                (r.left, r.top, r.right, r.bottom)
            })
        };
        let (x, y) = place(work_area(), anchor, w, h, s(8));

        let data = Box::into_raw(Box::new(ToastData { text: text16, kind, font, pad }));
        let hwnd = match CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            TOAST_CLASS,
            w!("Sooavoice"),
            WS_POPUP,
            x,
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
                let d = Box::from_raw(data);
                let _ = DeleteObject(HGDIOBJ(d.font.0));
                return;
            }
        };
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, data as isize);
        CURRENT.with(|c| c.set(hwnd.0 as isize));
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), TIMER_ID, TOAST_MS, None);
    }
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

/// Police des messages de Windows (Segoe UI 9 pt en général). À libérer par DeleteObject.
pub(crate) fn message_font() -> HFONT {
    unsafe {
        let mut ncm = NONCLIENTMETRICSW { cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32, ..Default::default() };
        let _ = SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            ncm.cbSize,
            Some(&mut ncm as *mut NONCLIENTMETRICSW as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        CreateFontIndirectW(&ncm.lfMessageFont)
    }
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
        WM_PAINT if !ptr.is_null() => {
            let d = unsafe { &*ptr };
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let (bg, fg) = colors(d.kind);
                let mut rc = RECT::default();
                let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
                let brush = CreateSolidBrush(COLORREF(bg));
                FillRect(dc, &rc, brush);
                let _ = DeleteObject(HGDIOBJ(brush.0));
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, COLORREF(fg));
                let old = SelectObject(dc, HGDIOBJ(d.font.0));
                let mut text_rc = RECT {
                    left: rc.left + d.pad,
                    top: rc.top + d.pad,
                    right: rc.right - d.pad,
                    bottom: rc.bottom - d.pad,
                };
                let mut text = d.text.clone();
                DrawTextW(dc, &mut text, &mut text_rc, DT_WORDBREAK | DT_NOPREFIX);
                SelectObject(dc, old);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            if !ptr.is_null() {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    let d = Box::from_raw(ptr);
                    let _ = DeleteObject(HGDIOBJ(d.font.0));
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
    fn colors_are_distinct() {
        let a = colors(ToastKind::Info).0;
        let b = colors(ToastKind::Warning).0;
        let c = colors(ToastKind::Error).0;
        assert!(a != b && b != c && a != c);
    }
}

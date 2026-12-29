//! Bouton flottant : fenêtre Win32 « layered » toujours au-dessus, qui ne prend JAMAIS le focus.
//!
//! - Styles : `WS_POPUP`, `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED`.
//! - Rendu : DIB 32 bits BGRA prémultiplié (`icons::float_bgra` : tuile Sooatek au « s » du logo,
//!   ombre douce, liseré clair) poussé par `UpdateLayeredWindow`.
//! - `WM_MOUSEACTIVATE` → `MA_NOACTIVATE` ; affichage par `SW_SHOWNOACTIVATE` et `SWP_NOACTIVATE` seulement.
//! - Déplacement manuel (capture souris), pas de `HTCAPTION` : en dessous de 4 px c'est un clic
//!   (`FloatEvent::Clicked`), au-delà un glisser (`FloatEvent::Moved` au relâchement).
//! - Clic droit → `FloatEvent::ContextMenu` (l'App affiche le menu du tray à cet endroit).
//! - Clic (pas un glisser) commencé sur le carré « correction auto » quand il est dessiné (mode
//!   allumé, `icons::clic_sur_le_carre`) → `FloatEvent::ToggleCorrectionAuto` (il l'éteint) ;
//!   ailleurs, et partout quand le mode est éteint, `Clicked`.
//! - Point rouge pendant une réunion (`set_meeting`).
//! - DPI : taille = `size` × facteur DPI du moniteur, recalculée sur `WM_DPICHANGED`.

use crate::types::{AppEvent, EventSink, FloatEvent, UiStatus};
use crate::ui::icons;
use anyhow::{Result, bail};
use std::cell::{Cell, RefCell};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HGDIOBJ, MONITOR_DEFAULTTONULL,
    MonitorFromPoint, ReleaseDC, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetCursorPos, GetWindowLongPtrW, GetWindowRect,
    HTCLIENT, HWND_TOPMOST, IDC_HAND, LoadCursorW, MA_NOACTIVATE, RegisterClassExW, SPI_GETWORKAREA,
    SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetCursor, SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW, ULW_ALPHA,
    UpdateLayeredWindow, WM_CAPTURECHANGED, WM_DPICHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_NCDESTROY, WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

/// Classe de la fenêtre du bouton (utilisée aussi par `toast` pour se placer au-dessus).
pub const FLOAT_CLASS: PCWSTR = w!("SooavoiceFloat");
/// Seuil (pixels physiques) entre clic et glisser.
pub const DRAG_THRESHOLD_PX: i32 = 4;
/// Marge par rapport au coin bas-droit de la zone de travail (pixels à 100 %).
const MARGIN_DIP: i32 = 24;

/// Interprète un relâchement : clic si le déplacement total reste sous le seuil.
pub fn classify_release(start: (i32, i32), end: (i32, i32)) -> bool {
    (end.0 - start.0).abs() < DRAG_THRESHOLD_PX && (end.1 - start.1).abs() < DRAG_THRESHOLD_PX
}

/// Position par défaut : coin bas-droit de la zone de travail, avec une marge.
pub fn default_position(work: (i32, i32, i32, i32), size_px: i32, margin_px: i32) -> (i32, i32) {
    let (_l, _t, r, b) = work;
    (r - size_px - margin_px, b - size_px - margin_px)
}

/// Taille physique pour une taille logique et un DPI.
pub fn scaled(size: u32, dpi: u32) -> i32 {
    ((size as u64 * dpi.max(96) as u64 + 48) / 96) as i32
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    cursor_start: (i32, i32),
    window_start: (i32, i32),
    moved: bool,
    /// Appui dans le coin du carré « correction auto ».
    coin: bool,
}

/// Événement d'un relâchement sans glisser, selon l'endroit de l'appui.
pub fn click_event(coin: bool) -> FloatEvent {
    if coin { FloatEvent::ToggleCorrectionAuto } else { FloatEvent::Clicked }
}

/// État partagé avec la procédure de fenêtre (thread principal uniquement).
/// Cellules plutôt que `&mut` : la procédure peut être réentrée pendant un appel Win32.
struct FloatState {
    sink: EventSink,
    status: RefCell<UiStatus>,
    meeting: Cell<bool>,
    logical_size: u32,
    px_size: Cell<i32>,
    pressed: Cell<bool>,
    drag: Cell<Option<Drag>>,
}

pub struct FloatButton {
    hwnd: HWND,
    state: *mut FloatState,
    visible: bool,
}

impl FloatButton {
    /// Fenêtre WS_EX_NOACTIVATE|TOPMOST|TOOLWINDOW|LAYERED ; `pos` None = bas droite de l'écran principal.
    pub fn create(pos: Option<(i32, i32)>, size: u32, status: &UiStatus, sink: EventSink) -> Result<Self> {
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(float_wndproc),
                hInstance: hinst.into(),
                lpszClassName: FLOAT_CLASS,
                hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let px = scaled(size, GetDpiForSystem());
            let (x, y) = initial_position(pos, px);
            let state = Box::into_raw(Box::new(FloatState {
                sink,
                status: RefCell::new(status.clone()),
                meeting: Cell::new(false),
                logical_size: size,
                px_size: Cell::new(px),
                pressed: Cell::new(false),
                drag: Cell::new(None),
            }));
            let hwnd = match CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                FLOAT_CLASS,
                w!("Sooavoice"),
                WS_POPUP,
                x,
                y,
                px,
                px,
                None,
                None,
                Some(hinst.into()),
                None,
            ) {
                Ok(h) if !h.is_invalid() => h,
                Ok(_) => {
                    drop(Box::from_raw(state));
                    bail!("bouton flottant non créé");
                }
                Err(e) => {
                    drop(Box::from_raw(state));
                    return Err(e.into());
                }
            };
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
            // Taille réelle selon le DPI du moniteur où la fenêtre a atterri.
            let dpi = GetDpiForWindow(hwnd);
            if dpi != 0 {
                (*state).px_size.set(scaled(size, dpi));
            }
            render(hwnd, &*state);
            Ok(Self { hwnd, state, visible: false })
        }
    }

    pub fn set_status(&mut self, status: &UiStatus) {
        let st = unsafe { &*self.state };
        if *st.status.borrow() == *status {
            return;
        }
        *st.status.borrow_mut() = status.clone();
        render(self.hwnd, st);
    }

    /// Réunion en cours : point rouge sur le bouton.
    pub fn set_meeting(&mut self, on: bool) {
        let st = unsafe { &*self.state };
        if st.meeting.replace(on) != on {
            render(self.hwnd, st);
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        unsafe {
            if visible {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                // Réaffirme « toujours au-dessus » sans activer.
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE);
            } else {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.visible = visible;
    }

    #[allow(dead_code)] // API publique non utilisée par l'appli (tests, démo, usages futurs)
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn position(&self) -> (i32, i32) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        (r.left, r.top)
    }

    pub fn hwnd(&self) -> isize {
        self.hwnd.0 as isize
    }
}

impl Drop for FloatButton {
    fn drop(&mut self) {
        unsafe {
            // WM_NCDESTROY remet GWLP_USERDATA à zéro ; l'état est libéré après la destruction.
            let _ = DestroyWindow(self.hwnd);
            drop(Box::from_raw(self.state));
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

/// Position enregistrée si elle est encore sur un écran, sinon bas-droite de l'écran principal.
fn initial_position(pos: Option<(i32, i32)>, px: i32) -> (i32, i32) {
    if let Some((x, y)) = pos {
        let center = POINT { x: x + px / 2, y: y + px / 2 };
        if !unsafe { MonitorFromPoint(center, MONITOR_DEFAULTTONULL) }.is_invalid() {
            return (x, y);
        }
    }
    let margin = scaled(MARGIN_DIP as u32, unsafe { GetDpiForSystem() });
    default_position(work_area(), px, margin)
}

fn cursor_pos() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

fn window_pos(hwnd: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
    }
    (r.left, r.top)
}

/// Dessine l'état courant et le pousse dans la fenêtre layered.
fn render(hwnd: HWND, st: &FloatState) {
    let size = st.px_size.get().max(1);
    let pixels = {
        let status = st.status.borrow();
        icons::float_bgra(&status, size as u32, st.pressed.get(), st.meeting.get())
    };
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // de haut en bas
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        if let Ok(dib) = CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            if !bits.is_null() {
                std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
                let old = SelectObject(mem, HGDIOBJ(dib.0));
                let (x, y) = window_pos(hwnd);
                let dst = POINT { x, y };
                let sz = SIZE { cx: size, cy: size };
                let src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let _ = UpdateLayeredWindow(
                    hwnd,
                    Some(screen),
                    Some(&dst),
                    Some(&sz),
                    Some(mem),
                    Some(&src),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
                SelectObject(mem, old);
            }
            let _ = DeleteObject(HGDIOBJ(dib.0));
        }
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
    }
}

fn get_low_word_signed(v: isize) -> i32 {
    (v & 0xFFFF) as u16 as i16 as i32
}

unsafe extern "system" fn float_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const FloatState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY : l'état vit tant que la fenêtre existe (libéré après DestroyWindow dans Drop).
    let st = unsafe { &*ptr };
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => {
            if get_low_word_signed(lparam.0) == HTCLIENT as i32 {
                if let Ok(c) = unsafe { LoadCursorW(None, IDC_HAND) } {
                    unsafe { SetCursor(Some(c)) };
                }
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_LBUTTONDOWN => {
            // Position de l'appui dans la fenêtre (coordonnées client signées, mot bas / mot haut).
            let (x, y) = (get_low_word_signed(lparam.0), get_low_word_signed(lparam.0 >> 16));
            let coin = icons::clic_sur_le_carre(x, y, st.px_size.get(), &st.status.borrow());
            st.drag.set(Some(Drag { cursor_start: cursor_pos(), window_start: window_pos(hwnd), moved: false, coin }));
            st.pressed.set(true);
            unsafe { SetCapture(hwnd) };
            render(hwnd, st);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(mut d) = st.drag.get() {
                let (cx, cy) = cursor_pos();
                if d.moved || !classify_release(d.cursor_start, (cx, cy)) {
                    d.moved = true;
                    st.drag.set(Some(d));
                    let nx = d.window_start.0 + cx - d.cursor_start.0;
                    let ny = d.window_start.1 + cy - d.cursor_start.1;
                    unsafe {
                        let _ = SetWindowPos(hwnd, None, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            // On retire le glisser AVANT ReleaseCapture (qui envoie WM_CAPTURECHANGED).
            let drag = st.drag.take();
            st.pressed.set(false);
            unsafe {
                let _ = ReleaseCapture();
            }
            render(hwnd, st);
            if let Some(d) = drag {
                if d.moved {
                    let (x, y) = window_pos(hwnd);
                    st.sink.send(AppEvent::Float(FloatEvent::Moved { x, y }));
                } else {
                    st.sink.send(AppEvent::Float(click_event(d.coin)));
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            // Capture perdue (Alt+Tab, fenêtre système…) : on annule le glisser en cours.
            if let Some(d) = st.drag.take() {
                st.pressed.set(false);
                render(hwnd, st);
                if d.moved {
                    let (x, y) = window_pos(hwnd);
                    st.sink.send(AppEvent::Float(FloatEvent::Moved { x, y }));
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = cursor_pos();
            st.sink.send(AppEvent::Float(FloatEvent::ContextMenu { x, y }));
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = (wparam.0 & 0xFFFF) as u32;
            st.px_size.set(scaled(st.logical_size, dpi));
            render(hwnd, st);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_vs_drag() {
        assert!(classify_release((100, 100), (100, 100)));
        assert!(classify_release((100, 100), (103, 97)));
        assert!(!classify_release((100, 100), (104, 100)));
        assert!(!classify_release((100, 100), (100, 90)));
    }

    #[test]
    fn clic_du_coin() {
        assert_eq!(click_event(true), FloatEvent::ToggleCorrectionAuto);
        assert_eq!(click_event(false), FloatEvent::Clicked);
        // Coordonnées d'un WM_LBUTTONDOWN : mot bas = x, mot haut = y.
        let lp: isize = (40 << 16) | 44;
        assert_eq!((get_low_word_signed(lp), get_low_word_signed(lp >> 16)), (44, 40));
        assert!(icons::dans_coin_correction(44, 40, 48));
        assert!(!icons::dans_coin_correction(24, 24, 48));
    }

    /// Relecture I3 : mode éteint, rien n'est dessiné dans le coin : un clic y bascule l'écoute,
    /// jamais la correction auto ; mode allumé, le carré dessiné l'éteint.
    #[test]
    fn coin_inactif_quand_le_mode_est_eteint() {
        use crate::types::{BackendState, ListenState};
        let eteint = UiStatus { listen: ListenState::Listening, backend: BackendState::Loading, error: None, pilot: None, correction_auto: false, reunion: None };
        let allume = UiStatus { correction_auto: true, ..eteint.clone() };
        assert_eq!(click_event(icons::clic_sur_le_carre(44, 40, 48, &eteint)), FloatEvent::Clicked);
        assert_eq!(click_event(icons::clic_sur_le_carre(44, 40, 48, &allume)), FloatEvent::ToggleCorrectionAuto);
        assert_eq!(click_event(icons::clic_sur_le_carre(24, 24, 48, &allume)), FloatEvent::Clicked);
    }

    #[test]
    fn default_pos_and_scaling() {
        assert_eq!(default_position((0, 0, 1920, 1040), 48, 24), (1848, 968));
        assert_eq!(scaled(48, 96), 48);
        assert_eq!(scaled(48, 144), 72);
        assert_eq!(scaled(48, 120), 60);
        assert_eq!(scaled(48, 0), 48);
    }
}

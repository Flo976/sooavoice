//! Fenêtre Win32 de l'interface (classe `SooavoiceMain`) : taille, place, DPI, thème, focus. Elle
//! ne contient que le navigateur. Elle n'est pas un dialogue : `msgloop` ne lui applique pas
//! `IsDialogMessageW`, qui volerait Tab et Entrée à la page.

use super::Evenement;
#[cfg(test)]
pub(super) use super::cadre::{MINIMUM, TAILLE};
use super::cadre::{Genre, Place, fond, placer, texte_titre};
use super::etat::Etat;
use super::webview::Navigateur;
use crate::types::EventSink;
use crate::ui::paint;
use crate::ui::theme;
use anyhow::{Result, bail};
use std::cell::{Cell, OnceCell};
use std::path::Path;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, EnumDisplayMonitors, FillRect, GetMonitorInfoW, HDC, HMONITOR, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, w};

const CLASSE_W: PCWSTR = w!("SooavoiceMain");
struct Interne {
    genre: Genre,
    sink: EventSink,
    navigateur: OnceCell<Rc<Navigateur>>,
    sombre: Cell<bool>,
}

pub struct Fenetre {
    hwnd: HWND,
    interne: Rc<Interne>,
}

impl Fenetre {
    /// Ouvre la fenêtre devant les autres ; la page arrive un peu après (création sans attente).
    pub fn ouvrir(genre: Genre, place: Option<Place>, dossier: &Path, sink: EventSink) -> Result<Self> {
        let sombre = theme::sombre();
        let interne = Rc::new(Interne { genre, sink: sink.clone(), navigateur: OnceCell::new(), sombre: Cell::new(sombre) });
        // SAFETY : classe et fenêtre de ce fil ; l'état confié à la fenêtre est repris par WM_NCDESTROY.
        let hwnd = unsafe {
            let hinst = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: hinst.into(),
                lpszClassName: CLASSE_W,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hIcon: paint::exe_hicon(paint::icon_sizes().0).unwrap_or_default(),
                hIconSm: paint::exe_hicon(paint::icon_sizes().1).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let hors_ecran = paint::OFFSCREEN.with(|o| o.get());
            let dpi = dpi_principal();
            let e = |(l, h): (i32, i32)| (theme::px(l, dpi), theme::px(h, dpi));
            let (x, y, l, h) = if hors_ecran { place.unwrap_or((0, 0, genre.taille().0, genre.taille().1)) } else { placer(place, &zones(), e(genre.taille()), e(genre.minimum())) };
            let donnees = Rc::into_raw(interne.clone());
            let ex = if hors_ecran { WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE } else { WS_EX_APPWINDOW };
            let r = CreateWindowExW(
                ex,
                CLASSE_W,
                if genre == Genre::Fin { w!("Fin de réunion") } else { w!("Sooavoice") },
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                paint::place_x(x),
                y,
                l,
                h,
                None,
                None,
                Some(hinst.into()),
                Some(donnees as *const core::ffi::c_void),
            );
            match r {
                Ok(h) if !h.is_invalid() => h,
                _ => {
                    // WM_NCCREATE n'a pas eu lieu : l'état n'a pas été repris.
                    drop(Rc::from_raw(donnees));
                    bail!("grande fenêtre non créée");
                }
            }
        };
        let f = Self { hwnd, interne };
        barre_de_titre(hwnd, sombre);
        // Échec : `f` est détruite ici, la fenêtre n'a jamais été montrée.
        let _ = f.interne.navigateur.set(Navigateur::creer(genre, hwnd, dossier, sombre, sink)?);
        f.devant();
        Ok(f)
    }

    /// Amène la fenêtre au premier plan (rétablie si elle est réduite).
    pub fn devant(&self) {
        // SAFETY : fenêtre vivante de ce fil.
        unsafe {
            if paint::OFFSCREEN.with(|o| o.get()) {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                return;
            }
            let _ = ShowWindow(self.hwnd, if IsIconic(self.hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
            if !SetForegroundWindow(self.hwnd).as_bool() {
                // Windows garde le clavier à l'application en cours : au moins, montrer la fenêtre.
                for apres in [HWND_TOPMOST, HWND_NOTOPMOST] {
                    let _ = SetWindowPos(self.hwnd, Some(apres), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
        }
    }

    /// Place à retenir (hors agrandissement ou réduction).
    pub fn place(&self) -> Place {
        let mut r = RECT::default();
        // SAFETY : fenêtre vivante ; structures locales de la taille annoncée.
        unsafe {
            if IsZoomed(self.hwnd).as_bool() || IsIconic(self.hwnd).as_bool() {
                let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(self.hwnd, &mut p);
                r = p.rcNormalPosition;
                // Cette place est donnée dans la zone de travail, pas dans l'écran.
                let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                if GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut m).as_bool() {
                    let (dx, dy) = (m.rcWork.left - m.rcMonitor.left, m.rcWork.top - m.rcMonitor.top);
                    r = RECT { left: r.left + dx, top: r.top + dy, right: r.right + dx, bottom: r.bottom + dy };
                }
            } else {
                let _ = GetWindowRect(self.hwnd, &mut r);
            }
        }
        (r.left, r.top, r.right - r.left, r.bottom - r.top)
    }

    /// Montre l'état réel (envoyé seulement s'il a changé) et suit le thème.
    pub fn montrer(&self, e: &Etat) {
        if self.interne.sombre.replace(e.sombre) != e.sombre {
            barre_de_titre(self.hwnd, e.sombre);
            self.navigateur().theme(e.sombre);
            // SAFETY : fenêtre vivante.
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, true);
            }
        }
        self.navigateur().montrer(e);
    }

    pub fn repondre(&self, id: u64, ok: bool, texte: &str) {
        self.navigateur().repondre(id, ok, texte);
    }

    /// Envoie une liste à la page (`pont::donnees`).
    pub fn donner(&self, message: &str) {
        self.navigateur().donner(message);
    }

    /// Fenêtre propriétaire d'un dialogue du système.
    pub fn id(&self) -> isize {
        self.hwnd.0 as isize
    }

    fn navigateur(&self) -> &Navigateur {
        self.interne.navigateur.get().expect("navigateur créé avec la fenêtre")
    }

    #[cfg(test)]
    pub fn essai(&self) -> (HWND, &Navigateur) {
        (self.hwnd, self.navigateur())
    }
}

impl Drop for Fenetre {
    fn drop(&mut self) {
        if let Some(n) = self.interne.navigateur.get() {
            n.fermer();
        }
        // SAFETY : fenêtre de ce fil, détruite une seule fois.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn dpi_principal() -> u32 {
    let (mut x, mut y) = (96, 96);
    // SAFETY : pointeurs de sortie locaux.
    unsafe {
        let _ = GetDpiForMonitor(MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY), MDT_EFFECTIVE_DPI, &mut x, &mut y);
    }
    x
}

/// Zones de travail des écrans, la principale d'abord.
fn zones() -> Vec<Place> {
    unsafe extern "system" fn une(m: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> BOOL {
        // SAFETY : `l` pointe sur le vecteur de `zones`, vivant pendant l'énumération.
        unsafe {
            let v = &mut *(l.0 as *mut Vec<(bool, Place)>);
            let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(m, &mut i).as_bool() {
                let w = i.rcWork;
                v.push((i.dwFlags & MONITORINFOF_PRIMARY != 0, (w.left, w.top, w.right - w.left, w.bottom - w.top)));
            }
        }
        true.into()
    }
    let mut v: Vec<(bool, Place)> = Vec::new();
    // SAFETY : énumération synchrone.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(une), LPARAM(&mut v as *mut _ as isize));
    }
    v.sort_by_key(|(principale, _)| !principale);
    v.into_iter().map(|(_, z)| z).collect()
}

/// Barre de titre de la couleur de la page (Windows 11 ; clair ou sombre seulement avant).
fn barre_de_titre(hwnd: HWND, sombre: bool) {
    let mettre = |a, v: u32| {
        // SAFETY : valeur locale de la taille annoncée.
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd, a, &v as *const u32 as *const _, 4);
        }
    };
    mettre(DWMWA_USE_IMMERSIVE_DARK_MODE, sombre as u32);
    mettre(DWMWA_CAPTION_COLOR, fond(sombre).colorref().0);
    mettre(DWMWA_TEXT_COLOR, texte_titre(sombre).colorref().0);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY : l'état est posé par WM_NCCREATE et repris par WM_NCDESTROY, sur ce fil.
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Interne;
        if p.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Rc::from_raw(p));
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let i = &*p;
        let nav = i.navigateur.get();
        match msg {
            WM_SIZE => {
                if let Some(n) = nav {
                    // Réduite : la page cesse de se dessiner.
                    let reduite = wp.0 as u32 == SIZE_MINIMIZED;
                    n.visible(!reduite);
                    if !reduite {
                        n.ajuster();
                    }
                }
                LRESULT(0)
            }
            WM_MOVE | WM_MOVING => {
                if let Some(n) = nav {
                    n.deplacee();
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_SETFOCUS => {
                if let Some(n) = nav {
                    n.focus();
                }
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let dpi = GetDpiForWindow(hwnd);
                let m = &mut *(lp.0 as *mut MINMAXINFO);
                m.ptMinTrackSize = POINT { x: theme::px(i.genre.minimum().0, dpi), y: theme::px(i.genre.minimum().1, dpi) };
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                LRESULT(0)
            }
            WM_ERASEBKGND => {
                let mut r = RECT::default();
                let _ = GetClientRect(hwnd, &mut r);
                let b = CreateSolidBrush(fond(i.sombre.get()).colorref());
                FillRect(HDC(wp.0 as *mut core::ffi::c_void), &r, b);
                let _ = DeleteObject(b.into());
                LRESULT(1)
            }
            // Windows passe en clair ou en sombre : l'App relit le thème et renvoie l'état.
            WM_SETTINGCHANGE | WM_THEMECHANGED => {
                i.sink.send(i.genre.evenement(Evenement::ThemeWindows));
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            // L'App retient la place, puis détruit la fenêtre et son navigateur.
            WM_CLOSE => {
                i.sink.send(i.genre.evenement(Evenement::Fermee));
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Réglage du thème changé : les autres fenêtres de Sooavoice se redessinent, comme lorsque Windows
/// change de thème.
pub fn prevenir_du_theme() {
    unsafe extern "system" fn une(h: HWND, _: LPARAM) -> BOOL {
        // SAFETY : fenêtre de ce fil ; message posté, traité plus tard par la boucle.
        unsafe {
            let _ = PostMessageW(Some(h), WM_THEMECHANGED, WPARAM(0), LPARAM(0));
        }
        true.into()
    }
    // SAFETY : énumération synchrone des fenêtres de ce fil.
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(une), LPARAM(0));
    }
}

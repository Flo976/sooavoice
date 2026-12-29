//! Fenêtre Win32 de l'interface (classe `SooavoiceMain`) : taille, place, DPI, thème, focus. Elle
//! ne contient que le navigateur. Elle n'est pas un dialogue : `msgloop` ne lui applique pas
//! `IsDialogMessageW`, qui volerait Tab et Entrée à la page.

use super::Evenement;
use super::etat::Etat;
use super::webview::Navigateur;
use crate::types::{AppEvent, EventSink};
use crate::ui::paint;
use crate::ui::theme::{self, Rgb};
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

pub const CLASSE: &str = "SooavoiceMain";
const CLASSE_W: PCWSTR = w!("SooavoiceMain");
/// Taille à l'ouverture et taille minimale (px à 100 %, bordures comprises).
pub const TAILLE: (i32, i32) = (1160, 760);
pub const MINIMUM: (i32, i32) = (900, 600);

/// Ce que montre la fenêtre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Genre {
    Principale,
    /// Fin de réunion, après l'écran des noms (`ui::forms`), dont elle reprend la taille.
    Fin,
}

impl Genre {
    fn taille(self) -> (i32, i32) {
        if self == Genre::Fin { (760, 700) } else { TAILLE }
    }
    fn minimum(self) -> (i32, i32) {
        if self == Genre::Fin { (600, 480) } else { MINIMUM }
    }
    pub(super) fn evenement(self, e: Evenement) -> AppEvent {
        if self == Genre::Fin { AppEvent::Fin(e) } else { AppEvent::Principale(e) }
    }
}

/// x, y, largeur, hauteur (pixels écran).
pub type Place = (i32, i32, i32, i32);

/// Fond de la page (`--bg` de app.css) : la fenêtre a la même couleur avant qu'elle ne s'affiche.
pub fn fond(sombre: bool) -> Rgb {
    if sombre { Rgb::hex(0x12151c) } else { Rgb::hex(0xffffff) }
}

/// Texte de la barre de titre (`--t2`).
pub fn texte_titre(sombre: bool) -> Rgb {
    if sombre { Rgb::hex(0xbac2d0) } else { Rgb::hex(0x334262) }
}

/// Place à l'ouverture : la place retenue si sa barre de titre est encore sur un écran, ramenée
/// dans cet écran ; sinon centrée sur le premier. `zones` : zones de travail, la principale d'abord.
pub fn placer(retenue: Option<Place>, zones: &[Place], taille: (i32, i32), minimum: (i32, i32)) -> Place {
    let premiere = zones.first().copied().unwrap_or((0, 0, taille.0, taille.1));
    let dans = |v: i32, min: i32, max: i32| v.min(max).max(min.min(max));
    if let Some((x, y, l, h)) = retenue {
        // Le milieu de la barre de titre : c'est par là qu'on rattrape une fenêtre.
        let (px, py) = (x as i64 + l as i64 / 2, y as i64 + 16);
        let zone = zones.iter().find(|z| px >= z.0 as i64 && px < z.0 as i64 + z.2 as i64 && py >= z.1 as i64 && py < z.1 as i64 + z.3 as i64);
        if let Some(z) = zone {
            let (l, h) = (dans(l, minimum.0, z.2), dans(h, minimum.1, z.3));
            return (x.min(z.0 + z.2 - l).max(z.0), y.min(z.1 + z.3 - h).max(z.1), l, h);
        }
    }
    let (l, h) = (taille.0.min(premiere.2), taille.1.min(premiere.3));
    (premiere.0 + (premiere.2 - l) / 2, premiere.1 + (premiere.3 - h) / 2, l, h)
}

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

    /// Fenêtre propriétaire d'un dialogue de Windows.
    pub fn hwnd(&self) -> HWND {
        self.hwnd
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

#[cfg(test)]
mod tests {
    use super::*;

    const ECRANS: [Place; 2] = [(0, 0, 1920, 1040), (1920, 0, 1280, 984)];

    #[test]
    fn premiere_ouverture_centree_et_reduite_au_petit_ecran() {
        assert_eq!(placer(None, &ECRANS, TAILLE, MINIMUM), (380, 140, 1160, 760));
        assert_eq!(placer(None, &[(0, 0, 1024, 700)], TAILLE, MINIMUM), (0, 0, 1024, 700));
        assert_eq!(placer(None, &[], TAILLE, MINIMUM), (0, 0, 1160, 760));
    }

    #[test]
    fn place_retenue_gardee_ou_rattrapee() {
        let p = |r| placer(Some(r), &ECRANS, TAILLE, MINIMUM);
        assert_eq!(p((100, 50, 1000, 700)), (100, 50, 1000, 700));
        assert_eq!(p((2000, 50, 1000, 700)), (2000, 50, 1000, 700), "second écran");
        assert_eq!(p((-500, 50, 1160, 760)), (0, 50, 1160, 760), "dépasse à gauche");
        assert_eq!(p((100, 50, 10, 10)), (100, 50, 900, 600), "trop petite");
        assert_eq!(p((100, 50, 1700, 9000)).3, 1040, "plus haute que l'écran");
        let centre = placer(None, &ECRANS, TAILLE, MINIMUM);
        assert_eq!(p((9000, 50, 1160, 760)), centre, "écran débranché");
        assert_eq!(p((i32::MIN, i32::MAX, i32::MAX, i32::MIN)), centre, "valeurs absurdes de config.toml");
    }

    /// La fenêtre, sa barre de titre et la page ont les mêmes couleurs.
    #[test]
    fn memes_couleurs_que_la_page() {
        let css = include_str!("../../../assets/interface/app.css");
        let (clair, sombre) = css.split_once("[data-theme=sombre]").unwrap();
        for (bloc, d) in [(clair, false), (sombre, true)] {
            for (jeton, c) in [("--bg:", fond(d)), ("--t2:", texte_titre(d))] {
                let v = bloc.split(jeton).nth(1).unwrap().split(';').next().unwrap();
                assert_eq!(v, format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2), "{jeton} sombre={d}");
            }
        }
    }
}

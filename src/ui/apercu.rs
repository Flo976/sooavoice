//! Bulle de l'aperçu en direct : la phrase en cours de dictée, sur deux lignes au plus (la fin
//! toujours visible), dernier mot en gris car il change souvent. Une seule fenêtre, mise à jour sur
//! place ; elle ne prend jamais le focus et laisse passer les clics.
//!
//! Le texte est ce que l'utilisateur est en train de dire : fenêtre exclue des captures et partages
//! d'écran, jamais affichée si Windows refuse cette exclusion. Thread principal uniquement.

use crate::ui::float::FLOAT_CLASS;
use crate::ui::paint;
use crate::ui::theme::{self, FontKind, size, space};
use crate::ui::toast;
use std::cell::{Cell, RefCell};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ReleaseDC,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowW, GetWindowRect, HWND_TOPMOST, IsWindowVisible, LWA_ALPHA,
    MA_NOACTIVATE, RegisterClassExW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetLayeredWindowAttributes, SetTimer,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, WDA_EXCLUDEFROMCAPTURE, WM_ERASEBKGND, WM_MOUSEACTIVATE,
    WM_NCDESTROY, WM_PAINT, WM_PRINTCLIENT, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

const CLASSE: PCWSTR = w!("SooavoiceApercu");
/// Sans nouvelle passe (toux, moteur occupé), la bulle s'efface seule.
const EXTINCTION_MS: u32 = 3_000;
/// Moteur au repos : la phrase est tapée dans l'instant, ou c'était une commande vocale.
const BIENTOT_MS: u32 = 400;
const TIMER_ID: usize = 1;
/// Largeur du texte et hauteur d'une ligne (px logiques).
const TEXTE_W: i32 = 380;
const LIGNE_H: i32 = 22;
const LIGNES_MAX: usize = 2;
const SUITE: &str = "… ";

thread_local! {
    static FENETRE: Cell<isize> = const { Cell::new(0) };
    static LIGNES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Mots du texte ; une ponctuation isolée (« ? », « : ») reste avec le mot qui la précède.
fn mots(texte: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for m in texte.split_whitespace() {
        match v.last_mut() {
            Some(p) if !m.chars().any(char::is_alphanumeric) => {
                p.push('\u{a0}');
                p.push_str(m);
            }
            _ => v.push(m.to_string()),
        }
    }
    v
}

/// Replie le texte depuis son début, pour que les mots déjà affichés ne bougent pas à chaque
/// passe, et garde les dernières lignes. `largeur` : mesure d'un texte sur une ligne.
fn mise_en_lignes(texte: &str, largeur: impl Fn(&str) -> i32, max: i32) -> Vec<String> {
    let max = max - largeur(SUITE);
    let mut lignes: Vec<String> = Vec::new();
    for m in mots(texte) {
        if let Some(l) = lignes.last_mut() {
            let essai = format!("{l} {m}");
            if largeur(&essai) <= max {
                *l = essai;
                continue;
            }
        }
        lignes.push(m);
    }
    if lignes.len() > LIGNES_MAX {
        lignes.drain(..lignes.len() - LIGNES_MAX);
        lignes[0].insert_str(0, SUITE);
    }
    lignes
}

/// Affiche ou met à jour l'aperçu.
pub fn montrer(texte: &str) {
    theme::load_fonts();
    // SAFETY : appels Win32 sur les fenêtres de ce thread ; tampons locaux.
    unsafe {
        let dpi = GetDpiForSystem().max(96);
        let p = |v: i32| theme::px(v, dpi);
        let lignes = {
            let dc = GetDC(None);
            let c = paint::Canvas { dc, dpi, pal: *theme::current() };
            let l = mise_en_lignes(texte, |s| c.text_width(s, FontKind::Text, size::BODY), p(TEXTE_W));
            ReleaseDC(None, dc);
            l
        };
        if lignes.is_empty() {
            return;
        }
        let w = p(TEXTE_W) + 2 * p(space::S4);
        let h = p(LIGNE_H) * lignes.len() as i32 + 2 * p(space::S2);
        let (x, y) = position(w, h, p(8));
        LIGNES.with(|l| *l.borrow_mut() = lignes);

        let mut hwnd = HWND(FENETRE.with(Cell::get) as *mut core::ffi::c_void);
        let neuve = hwnd.is_invalid();
        if neuve {
            let Some(f) = creer() else { return };
            hwnd = f;
        }
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), paint::place_x(x), y, w, h, SWP_NOACTIVATE);
        let _ = InvalidateRect(Some(hwnd), None, false);
        if neuve {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        SetTimer(Some(hwnd), TIMER_ID, EXTINCTION_MS, None);
    }
}

/// Fenêtre encore cachée, exclue des captures ; None si Windows refuse l'une ou l'autre.
unsafe fn creer() -> Option<HWND> {
    // SAFETY : classe et fenêtre de ce processus ; chaînes statiques.
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: CLASSE,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
        let hwnd =
            CreateWindowExW(ex, CLASSE, w!("Sooavoice"), WS_POPUP, 0, 0, 1, 1, None, None, Some(hinst.into()), None).ok()?;
        if let Err(e) = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) {
            static DIT: std::sync::Once = std::sync::Once::new();
            DIT.call_once(|| {
                tracing::warn!("aperçu en direct non affiché : exclusion des captures refusée ({e})");
                toast::show(
                    "Aperçu en direct non affiché : Windows refuse de le masquer dans les partages d'écran.",
                    crate::types::ToastKind::Warning,
                );
            });
            let _ = DestroyWindow(hwnd);
            return None;
        }
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        toast::round_corners(hwnd);
        FENETRE.with(|f| f.set(hwnd.0 as isize));
        Some(hwnd)
    }
}

/// Au-dessus d'une notification affichée, sinon du bouton flottant, sur son écran ; sans eux, en bas
/// à droite de l'écran principal.
fn position(w: i32, h: i32, gap: i32) -> (i32, i32) {
    // SAFETY : lecture de la position de fenêtres de Sooavoice ; structures locales.
    unsafe {
        for classe in [toast::TOAST_CLASS, FLOAT_CLASS] {
            let Ok(f) = FindWindowW(classe, PCWSTR::null()) else { continue };
            let mut r = RECT::default();
            if !IsWindowVisible(f).as_bool() || GetWindowRect(f, &mut r).is_err() {
                continue;
            }
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let work = if GetMonitorInfoW(MonitorFromWindow(f, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
                (mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom)
            } else {
                toast::work_area()
            };
            return toast::place(work, Some((r.left, r.top, r.right, r.bottom)), w, h, gap);
        }
    }
    toast::place(toast::work_area(), None, w, h, gap)
}

/// Retire l'aperçu.
pub fn fermer() {
    let f = FENETRE.with(|f| f.replace(0));
    if f != 0 {
        // SAFETY : fenêtre créée par ce thread, encore vivante (WM_NCDESTROY remet 0).
        unsafe {
            let _ = DestroyWindow(HWND(f as *mut core::ffi::c_void));
        }
    }
    LIGNES.with(|l| l.borrow_mut().clear());
}

/// Retire l'aperçu dans un instant, sauf nouvelle passe d'ici là.
pub fn fermer_bientot() {
    let f = FENETRE.with(Cell::get);
    if f != 0 {
        // SAFETY : fenêtre de ce thread ; même minuterie, donc remplacée.
        unsafe {
            SetTimer(Some(HWND(f as *mut core::ffi::c_void)), TIMER_ID, BIENTOT_MS, None);
        }
    }
}

fn dessiner(c: &paint::Canvas, rc: RECT) {
    let pal = c.pal;
    c.fill(rc, pal.surface);
    c.round_rect(rc, 0, None, Some(toast::border_color(&pal)));
    let left = rc.left + c.px(space::S4);
    let right = rc.right - c.px(space::S4);
    let mut top = rc.top + c.px(space::S2);
    LIGNES.with(|l| {
        let l = l.borrow();
        for (i, ligne) in l.iter().enumerate() {
            let r = RECT { left, top, right, bottom: top + c.px(LIGNE_H) };
            // Dernier mot : encore incertain.
            let coupe = if i + 1 == l.len() { ligne.rfind(' ').map_or(0, |k| k + 1) } else { ligne.len() };
            let (sur, incertain) = ligne.split_at(coupe);
            c.text(sur, r, FontKind::Text, size::BODY, pal.text, paint::LINE);
            let x = left + c.text_width(sur, FontKind::Text, size::BODY);
            c.text(incertain, RECT { left: x, ..r }, FontKind::Text, size::BODY, pal.text_3, paint::LINE);
            top = r.bottom;
        }
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => {
            fermer();
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            // SAFETY : fenêtre de ce thread.
            let dpi = unsafe { GetDpiForSystem() }.max(96);
            paint::paint_buffered(hwnd, dpi, *theme::current(), dessiner);
            LRESULT(0)
        }
        WM_PRINTCLIENT => {
            // SAFETY : idem.
            let dpi = unsafe { GetDpiForSystem() }.max(96);
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut core::ffi::c_void);
            paint::render_to(hwnd, hdc, dpi, *theme::current(), dessiner);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            if FENETRE.with(Cell::get) == hwnd.0 as isize {
                FENETRE.with(|f| f.set(0));
            }
            // SAFETY : traitement par défaut.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // SAFETY : traitement par défaut.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 10 px par caractère.
    fn lignes(t: &str, max: i32) -> Vec<String> {
        mise_en_lignes(t, |s| s.chars().count() as i32 * 10, max)
    }

    #[test]
    fn deux_lignes_au_plus_fin_visible() {
        assert!(lignes("  ", 220).is_empty());
        assert_eq!(lignes("Bonjour à tous", 220), ["Bonjour à tous"]);
        assert_eq!(lignes("Si la météo le permet, nous partirons", 170), ["… permet, nous", "partirons"]);
    }

    #[test]
    fn les_mots_deja_places_ne_bougent_pas() {
        assert_eq!(lignes("un deux trois quatre", 160)[0], lignes("un deux trois quatre cinq", 160)[0]);
    }

    #[test]
    fn mot_plus_large_que_la_bulle() {
        assert_eq!(lignes("anticonstitutionnellement", 100), ["anticonstitutionnellement"]);
        assert_eq!(lignes("oui anticonstitutionnellement non", 100), ["… anticonstitutionnellement", "non"]);
    }

    #[test]
    fn ponctuation_gardee_avec_son_mot() {
        assert_eq!(mots("tu viens ? Oui"), ["tu", "viens\u{a0}?", "Oui"]);
        assert_eq!(mots("? seul"), ["?", "seul"]);
    }

    /// Fenêtre réelle : exclue des captures, sans focus, mise à jour sur place puis retirée ; images
    /// dans target\apercus.
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn fenetre_reelle() {
        use crate::ui::meeting_window::tests::{apercu_dir, pump};
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowDisplayAffinity};
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        let avant = unsafe { GetForegroundWindow() };
        for sombre in [false, true] {
            theme::force_dark(Some(sombre));
            for (nom, t) in [
                ("court", "Si la météo le permet"),
                ("long", "Pour la mise en production de la nouvelle plateforme nous allons d'abord sauvegarder la base de données puis déployer la version sur le serveur de préproduction et vérifier"),
            ] {
                montrer(t);
                let h = FENETRE.with(Cell::get);
                assert_ne!(h, 0);
                let h = HWND(h as *mut core::ffi::c_void);
                let mut aff = 0;
                unsafe { GetWindowDisplayAffinity(h, &mut aff).unwrap() };
                assert_eq!(aff, WDA_EXCLUDEFROMCAPTURE.0);
                pump(100);
                let f = format!("apercu-{nom}-{}.png", if sombre { "sombre" } else { "clair" });
                paint::capture_png(h, &apercu_dir().join(f)).unwrap();
            }
        }
        assert_eq!(avant, unsafe { GetForegroundWindow() });
        fermer_bientot();
        pump(700);
        assert_eq!(FENETRE.with(Cell::get), 0);
        theme::force_dark(None);
    }
}

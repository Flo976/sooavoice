//! Rangement des fenêtres, partie Win32 : lecture des fenêtres (ordre Z), écran et zone de
//! travail, placement exact (bordures DWM), activation, mémoire de l'état pour l'annulation.
//!
//! Tout est en pixels physiques : le fil travaille « per-monitor DPI aware » (`DpiGuard`).
//! Aucune frappe ni clic : uniquement ShowWindow, SetWindowPos, SetWindowPlacement et
//! SetForegroundWindow.

use std::collections::HashMap;
use std::sync::Mutex;

use windows::Win32::Foundation::{E_ACCESSDENIED, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowPlacement,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, SW_MAXIMIZE, SW_RESTORE, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOOWNERZORDER, SWP_NOZORDER, SetForegroundWindow, SetWindowPlacement, SetWindowPos, ShowWindow, WINDOWPLACEMENT, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

use super::{Action, Plan, Rect, WinInfo, outer_rect};

fn h(hwnd: isize) -> HWND {
    HWND(hwnd as *mut core::ffi::c_void)
}

fn rect_of(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

// ------------------------------------------------------------------ DPI

/// Le fil courant travaille en pixels physiques (« per-monitor aware v2 ») le temps de sa vie.
/// Sooavoice l'est déjà par son manifeste : vérifié, et rien n'est changé dans ce cas.
pub struct DpiGuard {
    previous: Option<windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT>,
}

impl DpiGuard {
    pub fn per_monitor() -> Self {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, DPI_AWARENESS_PER_MONITOR_AWARE, GetAwarenessFromDpiAwarenessContext,
            GetThreadDpiAwarenessContext, SetThreadDpiAwarenessContext,
        };
        // SAFETY : lecture et réglage de l'état DPI du fil courant, restauré par Drop.
        unsafe {
            let current = GetThreadDpiAwarenessContext();
            if GetAwarenessFromDpiAwarenessContext(current) == DPI_AWARENESS_PER_MONITOR_AWARE {
                return Self { previous: None };
            }
            tracing::warn!("pilote : le fil n'est pas « per-monitor DPI aware » ; réglé le temps du rangement");
            let old = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            if !Self::is_per_monitor() {
                tracing::warn!("pilote : DPI par écran indisponible : rectangles faux sur un écran mis à l'échelle");
            }
            Self { previous: (!old.is_invalid()).then_some(old) }
        }
    }

    /// Vrai si le fil est maintenant « per-monitor aware ».
    pub fn is_per_monitor() -> bool {
        use windows::Win32::UI::HiDpi::{DPI_AWARENESS_PER_MONITOR_AWARE, GetAwarenessFromDpiAwarenessContext, GetThreadDpiAwarenessContext};
        // SAFETY : lecture de l'état DPI du fil courant.
        unsafe { GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext()) == DPI_AWARENESS_PER_MONITOR_AWARE }
    }
}

impl Drop for DpiGuard {
    fn drop(&mut self) {
        if let Some(old) = self.previous.take() {
            // SAFETY : remet le contexte lu à la création.
            unsafe {
                windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(old);
            }
        }
    }
}

// ------------------------------------------------------------------ lecture

fn window_text(hwnd: HWND) -> String {
    // SAFETY : tampon local de la taille demandée.
    unsafe {
        let n = GetWindowTextLengthW(hwnd);
        if n <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; n as usize + 1];
        let got = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..got.max(0) as usize])
    }
}

fn cloaked(hwnd: HWND) -> bool {
    let mut c = 0u32;
    // SAFETY : sortie de 4 octets dans une variable locale.
    let r = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut c as *mut u32).cast(), size_of::<u32>() as u32) };
    r.is_ok() && c != 0
}

/// GetWindowRect et cadre visible DWM (vide si illisible).
fn rects(hwnd: HWND) -> (Rect, Rect) {
    let mut r = RECT::default();
    let mut f = RECT::default();
    // SAFETY : sorties locales de taille déclarée.
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
        if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&mut f as *mut RECT).cast(), size_of::<RECT>() as u32).is_err() {
            f = RECT::default();
        }
    }
    (rect_of(r), rect_of(f))
}

fn placement(hwnd: HWND) -> Option<WINDOWPLACEMENT> {
    let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    // SAFETY : structure locale de taille déclarée.
    unsafe { GetWindowPlacement(hwnd, &mut wp) }.ok().map(|_| wp)
}

/// Fenêtres de premier niveau VISIBLES, dans l'ordre Z (de la plus haute à la plus basse).
pub fn list() -> Vec<WinInfo> {
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY : `lp` pointe sur le Vec local de `list`, vivant pendant EnumWindows.
        let v = unsafe { &mut *(lp.0 as *mut Vec<isize>) };
        v.push(hwnd.0 as isize);
        BOOL(1)
    }
    let mut all: Vec<isize> = Vec::new();
    // SAFETY : rappel synchrone ; le Vec vit jusqu'au retour.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut all as *mut Vec<isize> as isize)) };
    let mut procs: HashMap<u32, (String, Option<bool>)> = HashMap::new();
    let mut out = Vec::new();
    for hw in all {
        let hwnd = h(hw);
        // SAFETY : interrogations d'une fenêtre (peut disparaître : les appels échouent alors sans effet).
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                continue;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let (exe, elevated) = procs.entry(pid).or_insert_with(|| crate::win::foreground::process_name_and_elevation(pid)).clone();
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let (rect, frame) = rects(hwnd);
            let normal = placement(hwnd).map(|p| rect_of(p.rcNormalPosition)).unwrap_or_default();
            out.push(WinInfo {
                hwnd: hw,
                pid,
                exe,
                title: window_text(hwnd),
                class: crate::win::foreground::class_name(hw),
                visible: true,
                cloaked: cloaked(hwnd),
                owned: GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid()),
                tool: ex & WS_EX_TOOLWINDOW.0 != 0,
                minimized: IsIconic(hwnd).as_bool(),
                maximized: IsZoomed(hwnd).as_bool(),
                hung: IsHungAppWindow(hwnd).as_bool(),
                elevated,
                rect,
                frame,
                normal,
                monitor: MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST).0 as isize,
            });
        }
    }
    out
}

/// Fenêtre au premier plan.
pub fn foreground_hwnd() -> Option<isize> {
    // SAFETY : lecture sans effet de bord.
    let f = unsafe { GetForegroundWindow() };
    (!f.is_invalid()).then_some(f.0 as isize)
}

/// Écran d'une fenêtre (l'écran principal sans fenêtre).
pub fn monitor_of(hwnd: Option<isize>) -> isize {
    // SAFETY : lecture sans effet de bord.
    unsafe {
        match hwnd {
            Some(w) => MonitorFromWindow(h(w), MONITOR_DEFAULTTONEAREST).0 as isize,
            None => MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY).0 as isize,
        }
    }
}

/// Zone de travail (sans la barre des tâches) d'un écran, en pixels physiques.
pub fn work_area(monitor: isize) -> Option<Rect> {
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY : structure locale de taille déclarée.
    let ok = unsafe { GetMonitorInfoW(HMONITOR(monitor as *mut core::ffi::c_void), &mut mi) }.as_bool();
    let r = rect_of(mi.rcWork);
    (ok && !r.is_empty()).then_some(r)
}

// ------------------------------------------------------------------ action

/// Bilan d'un plan appliqué.
#[derive(Debug, Clone, Copy, Default)]
pub struct Report {
    /// Refus de Windows (fenêtre administrateur, UIPI).
    pub denied: usize,
    /// Autres échecs (fenêtre disparue…).
    pub failed: usize,
}

/// Essais de placement au plus (une fenêtre qui change d'écran change de DPI et de bordures).
const PLACE_TRIES: usize = 3;

/// Partie visible de la fenêtre placée exactement dans `target` (restaurée d'abord si agrandie ou
/// réduite). Err(vrai) : refusé par Windows (fenêtre administrateur).
fn place(hwnd: HWND, target: Rect, main: bool) -> Result<(), bool> {
    // SAFETY : appels sur une fenêtre d'un autre processus ; échec sans effet si elle a disparu.
    unsafe {
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            // La principale est restaurée (SW_RESTORE) ; les autres de même, sans être activées.
            let _ = ShowWindow(hwnd, if main { SW_RESTORE } else { SW_SHOWNOACTIVATE });
        }
        for _ in 0..PLACE_TRIES {
            let (rect, frame) = rects(hwnd);
            let o = outer_rect(target, rect, frame);
            if let Err(e) = SetWindowPos(hwnd, None, o.left, o.top, o.width(), o.height(), SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER) {
                return Err(e.code() == E_ACCESSDENIED);
            }
            let (_, f) = rects(hwnd);
            if f.is_empty() || f.near(&target, 1) {
                return Ok(());
            }
        }
    }
    // Taille minimale de l'application, par exemple : placée au mieux.
    Ok(())
}

/// Applique le plan (fenêtres touchées une à une), puis active la fenêtre principale.
pub fn apply(plan: &Plan, wins: &[WinInfo]) -> Report {
    let mut rep = Report::default();
    for s in &plan.steps {
        let hwnd = h(s.hwnd);
        // SAFETY : la fenêtre peut avoir disparu : IsWindow le dit, les appels échouent sans effet.
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            rep.failed += 1;
            continue;
        }
        let main = plan.activate == Some(s.hwnd);
        match s.action {
            Action::Minimize => {
                // SAFETY : voir plus haut.
                let _ = unsafe { ShowWindow(hwnd, SW_SHOWMINNOACTIVE) };
            }
            Action::Maximize => {
                // SAFETY : voir plus haut.
                let _ = unsafe { ShowWindow(hwnd, SW_MAXIMIZE) };
            }
            Action::Place(r) => match place(hwnd, r, main) {
                Ok(()) => {}
                Err(true) => rep.denied += 1,
                Err(false) => {
                    let exe = wins.iter().find(|w| w.hwnd == s.hwnd).map(|w| w.exe.as_str()).unwrap_or("");
                    tracing::warn!(programme = exe, "pilote : fenêtre non déplacée");
                    rep.failed += 1;
                }
            },
        }
    }
    if let Some(m) = plan.activate {
        activate(m);
    }
    rep
}

/// Met la fenêtre au premier plan (restaurée si réduite). SetForegroundWindow, puis, si Windows le
/// refuse (verrou du premier plan), le même appel attaché un instant au fil du premier plan.
pub fn activate(hwnd_i: isize) -> bool {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    let hwnd = h(hwnd_i);
    // SAFETY : appels Win32 sur une fenêtre existante ; l'attachement est toujours défait.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if SetForegroundWindow(hwnd).as_bool() && GetForegroundWindow() == hwnd {
            return true;
        }
        let fg = GetForegroundWindow();
        let fg_tid = GetWindowThreadProcessId(fg, None);
        let me = GetCurrentThreadId();
        let attached = fg_tid != 0 && fg_tid != me && AttachThreadInput(me, fg_tid, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if attached {
            let _ = AttachThreadInput(me, fg_tid, false);
        }
        GetForegroundWindow() == hwnd
    }
}

// ------------------------------------------------------------------ annulation

/// État d'une fenêtre avant le dernier rangement.
struct Saved {
    hwnd: isize,
    placement: WINDOWPLACEMENT,
    /// Rectangle exact (une fenêtre « aimantée » a une position normale différente).
    rect: Rect,
}

struct Snapshot {
    windows: Vec<Saved>,
    foreground: Option<isize>,
}

// SAFETY : seulement des entiers (poignées de fenêtres en isize, structures Win32 sans pointeur).
unsafe impl Send for Snapshot {}

/// Dernier rangement (un seul niveau).
static LAST: Mutex<Option<Snapshot>> = Mutex::new(None);

/// Mémorise l'état (position, taille, agrandie / réduite / normale) des fenêtres `hwnds`.
pub fn save(hwnds: &[isize], foreground: Option<isize>) {
    let mut windows = Vec::new();
    for &hw in hwnds {
        if windows.iter().any(|s: &Saved| s.hwnd == hw) {
            continue;
        }
        if let Some(p) = placement(h(hw)) {
            windows.push(Saved { hwnd: hw, placement: p, rect: rects(h(hw)).0 });
        }
    }
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Snapshot { windows, foreground });
}

/// Fenêtres mémorisées pour l'annulation.
pub fn saved_count() -> usize {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |s| s.windows.len())
}

/// Remet chaque fenêtre du dernier rangement comme avant, puis la fenêtre active d'alors au
/// premier plan. Rend le nombre de fenêtres remises.
pub fn undo() -> Result<usize, String> {
    let snap = LAST.lock().unwrap_or_else(|e| e.into_inner()).take().ok_or("aucun rangement à annuler")?;
    let mut n = 0;
    for s in &snap.windows {
        let hwnd = h(s.hwnd);
        // SAFETY : fenêtre peut-être disparue (IsWindow) ; structures locales.
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() {
                continue;
            }
            let mut p = s.placement;
            let cmd = p.showCmd;
            let minimized = cmd == SW_SHOWMINIMIZED.0 as u32 || cmd == SW_SHOWMINNOACTIVE.0 as u32 || cmd == 6 /* SW_MINIMIZE */;
            let maximized = cmd == SW_SHOWMAXIMIZED.0 as u32;
            p.showCmd = if minimized {
                SW_SHOWMINNOACTIVE.0 as u32
            } else if maximized {
                SW_SHOWMAXIMIZED.0 as u32
            } else {
                SW_SHOWNOACTIVATE.0 as u32
            };
            if SetWindowPlacement(hwnd, &p).is_err() {
                continue;
            }
            if !minimized && !maximized {
                let r = s.rect;
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.width(), r.height(), SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
            }
            n += 1;
        }
    }
    if let Some(f) = snap.foreground {
        activate(f);
    }
    Ok(n)
}

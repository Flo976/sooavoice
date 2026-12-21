//! Rangement des fenêtres, partie Win32 : lecture des fenêtres (ordre Z), écran et zone de
//! travail, placement exact (bordures DWM), activation, mémoire de l'état pour l'annulation.
//!
//! Tout est en pixels physiques : le fil travaille « per-monitor DPI aware » (`DpiGuard`).
//! Aucun clic, et une seule frappe (touche sans affectation, dernier recours d'`activate`) :
//! sinon ShowWindow, SetWindowPos, SetWindowPlacement et SetForegroundWindow. Une fenêtre placée est aussi remontée en haut de la pile (sans être
//! activée) : une colonne ne reste pas sous une autre fenêtre.

use std::collections::HashMap;
use std::sync::Mutex;

use windows::Win32::Foundation::{E_ACCESSDENIED, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowPlacement,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, IsHungAppWindow,
    IsIconic, IsWindow, IsWindowVisible, IsZoomed, SW_MAXIMIZE, SW_RESTORE, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWMINNOACTIVE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowPlacement,
    SetWindowPos, ShowWindow, WINDOWPLACEMENT, WINDOWPLACEMENT_FLAGS, WPF_RESTORETOMAXIMIZED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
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
                pilot_session: false,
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
    /// Fenêtres placées « au mieux » : pas exactement dans leur rectangle après `PLACE_TRIES`
    /// essais (taille minimale de l'application…). Le constat (`plan_effect`) tranche.
    pub inexact: usize,
}

/// Essais de placement au plus (une fenêtre qui change d'écran change de DPI et de bordures).
const PLACE_TRIES: usize = 3;

/// Partie visible de la fenêtre placée dans `target` (restaurée d'abord si agrandie ou réduite),
/// en haut de la pile sans être activée. Ok(vrai) : exactement dans `target` ; Ok(faux) : écart
/// restant après `PLACE_TRIES` essais ; Err(vrai) : refusé par Windows (fenêtre administrateur).
fn place(hwnd: HWND, target: Rect, main: bool) -> Result<bool, bool> {
    // SAFETY : appels sur une fenêtre d'un autre processus ; échec sans effet si elle a disparu.
    unsafe {
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            // La principale est restaurée (SW_RESTORE) ; les autres de même, sans être activées.
            let _ = ShowWindow(hwnd, if main { SW_RESTORE } else { SW_SHOWNOACTIVATE });
        }
        for _ in 0..PLACE_TRIES {
            let (rect, frame) = rects(hwnd);
            let o = outer_rect(target, rect, frame);
            if let Err(e) = SetWindowPos(hwnd, Some(HWND_TOP), o.left, o.top, o.width(), o.height(), SWP_NOACTIVATE | SWP_NOOWNERZORDER) {
                return Err(e.code() == E_ACCESSDENIED);
            }
            let (_, f) = rects(hwnd);
            if f.is_empty() || f.near(&target, 1) {
                return Ok(true);
            }
        }
    }
    // Taille minimale de l'application, par exemple : placée au mieux, et signalé.
    Ok(false)
}

/// Remonte la fenêtre en haut de la pile sans l'activer, quand SetWindowPos(HWND_TOP) n'a pas
/// suffi (Windows le refuse parfois à un processus qui n'est pas au premier plan) : « toujours
/// visible » un instant, puis de nouveau ordinaire. Une fenêtre déjà « toujours visible » le reste.
pub fn raise(hwnd_i: isize) {
    let hwnd = h(hwnd_i);
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    // SAFETY : appels sur une fenêtre d'un autre processus ; échec sans effet si elle a disparu.
    unsafe {
        if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 {
            return;
        }
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
        let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
    }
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
                Ok(true) => {}
                Ok(false) => rep.inexact += 1,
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

/// Ce qu'a donné `restaurer_sans_activer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Affichage {
    /// Elle n'est plus réduite.
    pub affichee: bool,
    /// Elle était agrandie avant sa réduction (placement : `WPF_RESTORETOMAXIMIZED`).
    pub agrandie_avant: bool,
    /// Elle est agrandie une fois affichée.
    pub agrandie: bool,
}

/// Affiche une fenêtre réduite à sa place d'avant, sans l'activer (SW_SHOWNOACTIVATE : le premier
/// plan et le focus clavier ne changent pas). Son placement est lu avant : une fenêtre réduite depuis
/// l'état agrandi le dit (`agrandie_avant`), et `agrandie` dit si Windows l'a bien rendue agrandie
/// (non vérifié en réel : la documentation de SW_SHOWNOACTIVATE parle de la taille normale ; aucun
/// ordre d'affichage agrandi n'existe sans activation, donc rien de plus n'est tenté).
pub fn restaurer_sans_activer(hwnd_i: isize) -> Affichage {
    let hwnd = h(hwnd_i);
    let agrandie_avant = placement(hwnd).is_some_and(|p| (p.flags.0 & WPF_RESTORETOMAXIMIZED.0) != 0);
    // SAFETY : appels Win32 sur une fenêtre désignée ; sans effet si elle n'existe plus.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Affichage { affichee: !IsIconic(hwnd).as_bool(), agrandie_avant, agrandie: IsZoomed(hwnd).as_bool() }
    }
}

/// Ce qui est relu après une remise en réduction (`reduire_sans_activer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reduction {
    /// Elle est réduite (relu : `IsIconic`).
    pub reduite: bool,
    /// Elle se rouvrira agrandie, d'après son placement relu APRÈS la remise
    /// (`WPF_RESTORETOMAXIMIZED`) ; `None` : placement illisible.
    pub rouvrira_agrandie: Option<bool>,
}

/// Réduit de nouveau une fenêtre sans l'activer (SW_SHOWMINNOACTIVE), après un affichage par
/// `restaurer_sans_activer` resté sans geste. `agrandie_avant` : elle était agrandie avant sa
/// réduction ; si elle a été affichée en taille normale, son placement est remis réduit avec
/// `WPF_RESTORETOMAXIMIZED` (SetWindowPlacement), pour qu'elle se rouvre agrandie comme avant.
/// Rien n'est supposé : l'état réduit et le placement sont relus ensuite (Windows ne garantit le
/// drapeau qu'avec SW_SHOWMINIMIZED ; la relecture dit ce qu'il en est).
pub fn reduire_sans_activer(hwnd_i: isize, agrandie_avant: bool) -> Reduction {
    let hwnd = h(hwnd_i);
    // SAFETY : appels Win32 sur une fenêtre désignée ; sans effet si elle n'existe plus.
    unsafe {
        if !IsIconic(hwnd).as_bool() {
            let mut fait = false;
            if agrandie_avant && !IsZoomed(hwnd).as_bool() {
                if let Some(mut p) = placement(hwnd) {
                    p.flags = WINDOWPLACEMENT_FLAGS(p.flags.0 | WPF_RESTORETOMAXIMIZED.0);
                    p.showCmd = SW_SHOWMINNOACTIVE.0 as u32;
                    fait = SetWindowPlacement(hwnd, &p).is_ok();
                }
            }
            if !fait {
                let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
            }
        }
        Reduction { reduite: IsIconic(hwnd).as_bool(), rouvrira_agrandie: placement(hwnd).map(|p| (p.flags.0 & WPF_RESTORETOMAXIMIZED.0) != 0) }
    }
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
        if GetForegroundWindow() == hwnd {
            return true;
        }
        if !IsWindow(Some(hwnd)).as_bool() {
            return false;
        }
        // Dernier recours (aperçu de la barre des tâches, menu Démarrer : pas de fil auquel
        // s'attacher) : Windows laisse prendre le premier plan au processus qui vient d'émettre
        // une frappe. Touche sans affectation (0xE8) : aucune application n'y réagit.
        use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY};
        let touche = |flags: KEYBD_EVENT_FLAGS| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0xE8), wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
        };
        let _ = SendInput(&[touche(KEYBD_EVENT_FLAGS(0)), touche(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32);
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        std::thread::sleep(std::time::Duration::from_millis(50));
        GetForegroundWindow() == hwnd
    }
}

// ------------------------------------------------------------------ conversation du pilote

/// Marque (`WinInfo::pilot_session`) la fenêtre qui héberge la conversation Claude du pilote :
/// « le terminal » en désigne une autre s'il y en a une. Rien n'est marqué sans conversation
/// ouverte, ni avec un seul terminal (rien à départager : aucun processus auxiliaire lancé).
///
/// Critère sûr : la fenêtre qui affiche la console de son `claude.exe`, lue par un processus
/// auxiliaire (`sooavoice console-fenetre <pid>`, comme `claude-ecrire` : le rattachement à une
/// console est global au processus). S'il échoue : le critère incertain (processus et titre).
pub fn mark_pilot_session(wins: &mut [WinInfo]) {
    if wins.iter().filter(|w| crate::win::foreground::is_terminal(&w.exe, &w.class)).count() < 2 {
        return;
    }
    let Some(pid) = pilot_claude_pid() else { return };
    let console = console_window_by_helper(pid);
    let marked = super::session_marks(wins, console, &crate::pilot::delegate::processes(), pid);
    tracing::info!(
        console_lue = console.is_some(),
        critere_sur = console.is_some_and(|c| marked == [c]),
        marquees = marked.len(),
        "pilote : fenêtre de la conversation Claude"
    );
    for w in wins.iter_mut() {
        w.pilot_session = marked.contains(&w.hwnd);
    }
}

/// Fenêtre de premier niveau qui affiche la console du processus `pid`. À appeler dans un
/// processus AUXILIAIRE : il quitte sa propre console pour se rattacher à celle de `pid`.
/// Console classique : la fenêtre de la console elle-même. Windows Terminal : la console est une
/// fenêtre cachée dont le propriétaire est la fenêtre du terminal qui l'affiche (`GA_ROOTOWNER`).
pub fn console_window(pid: u32) -> Result<isize, String> {
    use windows::Win32::System::Console::{AttachConsole, FreeConsole, GetConsoleWindow};
    use windows::Win32::UI::WindowsAndMessaging::{GA_ROOTOWNER, GetAncestor};
    // SAFETY : appels sans pointeur ; au pire ils échouent.
    unsafe {
        let _ = FreeConsole();
        AttachConsole(pid).map_err(|e| format!("console inaccessible : {e}"))?;
        let console = GetConsoleWindow();
        let _ = FreeConsole();
        if console.is_invalid() {
            return Err("ce processus n'a pas de fenêtre de console".into());
        }
        let root = GetAncestor(console, GA_ROOTOWNER);
        Ok(if root.is_invalid() { console } else { root }.0 as isize)
    }
}

/// `sooavoice console-fenetre <pid>` : écrit sur la sortie standard la fenêtre (entier décimal) qui
/// affiche la console de ce processus. La sortie est relevée AVANT le rattachement.
pub fn console_window_command(pid: u32) -> Result<(), String> {
    use std::io::Write;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    let out = std::io::stdout().as_raw_handle();
    if out.is_null() {
        return Err("sortie standard absente".into());
    }
    let hwnd = console_window(pid)?;
    // SAFETY : poignée de la sortie standard du processus, valide jusqu'à sa fin ; jamais fermée
    // ici (ManuallyDrop).
    let mut f = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_handle(out) });
    f.write_all(format!("{hwnd}\n").as_bytes()).map_err(|e| e.to_string())
}

/// Attente au plus du processus auxiliaire.
const HELPER_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Fenêtre de la console de `pid`, lue par le processus auxiliaire ; `None` : illisible.
fn console_window_by_helper(pid: u32) -> Option<isize> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = std::env::current_exe().ok()?;
    let mut child = std::process::Command::new(exe)
        .args(["console-fenetre", &pid.to_string()])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let t = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if t.elapsed() < HELPER_WAIT => std::thread::sleep(std::time::Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut text = String::new();
    child.stdout.take()?.read_to_string(&mut text).ok()?;
    if !status.success() {
        return None;
    }
    parse_hwnd(&text)
}

/// Fenêtre écrite par `console_window_command` (entier décimal non nul).
pub(super) fn parse_hwnd(text: &str) -> Option<isize> {
    text.trim().parse::<isize>().ok().filter(|h| *h != 0)
}

/// `claude.exe` de la conversation du pilote : celui dont la ligne de commande porte l'identifiant
/// de session écrit par `claude::Session` (`pilote\claude\session.id`).
fn pilot_claude_pid() -> Option<u32> {
    let file = crate::config::local_data_dir().ok()?.join("pilote").join("claude").join("session.id");
    let uuid = std::fs::read_to_string(file).ok()?.trim().to_string();
    if uuid.len() != 36 {
        return None;
    }
    crate::pilot::delegate::processes()
        .into_iter()
        .filter(|p| p.exe.eq_ignore_ascii_case("claude.exe"))
        .find(|p| command_line(p.pid).is_some_and(|c| c.contains(&uuid)))
        .map(|p| p.pid)
}

/// Ligne de commande d'un processus (None : terminé ou inaccessible). Même lecture que
/// `claude::command_line` (privée à ce module).
fn command_line(pid: u32) -> Option<String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, UNICODE_STRING};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationProcess(process: HANDLE, class: u32, info: *mut core::ffi::c_void, len: u32, ret: *mut u32) -> i32;
    }
    const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
    // Mots de 8 octets : le tampon commence par une UNICODE_STRING (alignement).
    let mut buf = vec![0u64; 8 * 1024 + 4];
    // SAFETY : tampon local de la taille déclarée ; la chaîne rendue pointe dans ce tampon et sa
    // longueur est vérifiée ; poignée fermée avant de sortir.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let size = size_of_val(buf.as_slice());
        let status = NtQueryInformationProcess(handle, PROCESS_COMMAND_LINE_INFORMATION, buf.as_mut_ptr().cast(), size as u32, std::ptr::null_mut());
        let _ = CloseHandle(handle);
        if status < 0 {
            return None;
        }
        let s = &*buf.as_ptr().cast::<UNICODE_STRING>();
        if s.Buffer.is_null() || s.Length as usize + size_of::<UNICODE_STRING>() > size {
            return None;
        }
        Some(String::from_utf16_lossy(std::slice::from_raw_parts(s.Buffer.0, s.Length as usize / 2)))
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
    /// Ce que le rangement a ouvert et que l'annulation ne défait pas.
    ajouts: Ajouts,
}

/// Ce qu'un rangement a ouvert avant de placer les fenêtres : l'annulation remet les fenêtres à
/// leur place, mais ne rattache pas un onglet et ne referme pas un programme.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ajouts {
    /// Onglets détachés dans une nouvelle fenêtre.
    pub onglets: usize,
    /// Programmes lancés parce qu'ils n'étaient pas ouverts.
    pub programmes: usize,
}

/// Ajouts du rangement en cours, pris par [`save`] dans l'instantané.
static AJOUTS: Mutex<Ajouts> = Mutex::new(Ajouts { onglets: 0, programmes: 0 });

/// Début d'un rangement : les ajouts d'un rangement interrompu ne passent pas au suivant.
pub fn oublier_ajouts() {
    *AJOUTS.lock().unwrap_or_else(|e| e.into_inner()) = Ajouts::default();
}

/// Le rangement en cours vient de détacher un onglet.
pub fn noter_onglet_detache() {
    AJOUTS.lock().unwrap_or_else(|e| e.into_inner()).onglets += 1;
}

/// Le rangement en cours vient de lancer un programme.
pub fn noter_programme_lance() {
    AJOUTS.lock().unwrap_or_else(|e| e.into_inner()).programmes += 1;
}

// SAFETY : seulement des entiers (poignées de fenêtres en isize, structures Win32 sans pointeur).
unsafe impl Send for Snapshot {}

/// Dernier rangement (un seul niveau).
static LAST: Mutex<Option<Snapshot>> = Mutex::new(None);

/// Mémorise l'état (position, taille, agrandie / réduite / normale) des fenêtres `hwnds`, avec
/// les ajouts notés depuis le début du rangement.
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
    let ajouts = std::mem::take(&mut *AJOUTS.lock().unwrap_or_else(|e| e.into_inner()));
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Snapshot { windows, foreground, ajouts });
}

/// Fenêtres mémorisées pour l'annulation.
pub fn saved_count() -> usize {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |s| s.windows.len())
}

/// Remet chaque fenêtre du dernier rangement comme avant, puis la fenêtre active d'alors au
/// premier plan. Rend (fenêtres encore ouvertes à remettre, fenêtres RELUES à leur état d'avant :
/// réduite, agrandie, ou à son rectangle à `PLACE_TOLERANCE` près, ce que le rangement avait
/// ouvert et qui n'est pas défait).
pub fn undo() -> Result<(usize, usize, Ajouts), String> {
    let snap = LAST.lock().unwrap_or_else(|e| e.into_inner()).take().ok_or("aucun rangement à annuler")?;
    let mut n = 0;
    let mut total = 0;
    for s in &snap.windows {
        let hwnd = h(s.hwnd);
        // SAFETY : fenêtre peut-être disparue (IsWindow) ; structures locales.
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() {
                continue;
            }
            total += 1;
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
            // Relu : l'état d'avant est-il revenu ?
            let back = if minimized {
                IsIconic(hwnd).as_bool()
            } else if maximized {
                IsZoomed(hwnd).as_bool()
            } else {
                !IsIconic(hwnd).as_bool() && !IsZoomed(hwnd).as_bool() && rects(hwnd).0.near(&s.rect, super::PLACE_TOLERANCE)
            };
            if back {
                n += 1;
            }
        }
    }
    if let Some(f) = snap.foreground {
        activate(f);
    }
    Ok((total, n, snap.ajouts))
}

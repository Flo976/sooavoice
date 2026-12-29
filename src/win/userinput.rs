//! Compteur de saisies RÉELLES de l'utilisateur (touches, clics), pour savoir si le curseur a pu
//! bouger depuis la dernière phrase tapée (espace de jonction).
//!
//! Crochets bas niveau `WH_KEYBOARD_LL` / `WH_MOUSE_LL` sur un thread dédié ("sv-input") qui ne fait
//! que pomper ses messages : le reste du système n'est jamais ralenti par l'appli. Rien n'est
//! enregistré : seul un compteur est incrémenté. Sont ignorés :
//! - les événements injectés (notre propre frappe SendInput, les outils d'automatisation) ;
//! - les touches de modification seules et les combinaisons avec Ctrl / Alt / Win (raccourcis,
//!   dont ceux de Sooavoice) ;
//! - les déplacements de souris et les clics sur les fenêtres de Sooavoice (bouton flottant).
//!
//! Le même thread suit aussi la dernière fenêtre « réelle » au premier plan (ni Sooavoice, ni la
//! barre des tâches), pour lui rendre le premier plan après un menu de Sooavoice
//! (`restore_foreground_after_menu`).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, EVENT_SYSTEM_FOREGROUND, GA_ROOT, GetAncestor, GetForegroundWindow, GetMessageW,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, SetForegroundWindow, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED,
    LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, SetWindowsHookExW, TranslateMessage, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WindowFromPoint,
};

static SEQ: AtomicU64 = AtomicU64::new(0);
/// Comme `SEQ`, mais compte AUSSI les combinaisons avec Ctrl / Alt / Win (Ctrl+Z, Ctrl+←, Ctrl+V,
/// Alt+Tab…) : tout ce qui a pu déplacer le curseur ou changer le texte. Sert à « Sooaclean ».
static STRICT_SEQ: AtomicU64 = AtomicU64::new(0);
/// Clics seuls : ils peuvent changer de champ sans changer de fenêtre.
static CLICS: AtomicU64 = AtomicU64::new(0);
/// Dernière fenêtre au premier plan qui n'est ni à Sooavoice ni au shell (HWND en entier).
static LAST_REAL_FG: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
/// Faux si les crochets n'ont pas pu être posés (session 0, refus) : la jonction reste alors
/// fondée sur la fenêtre et le contrôle qui a le focus.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Nombre de saisies réelles de l'utilisateur depuis le lancement.
pub fn seq() -> u64 {
    SEQ.load(Ordering::Relaxed)
}

/// Nombre de saisies réelles de l'utilisateur, raccourcis compris (touches de modification seules
/// exclues). Tant qu'il ne change pas, l'utilisateur n'a rien tapé ni cliqué.
pub fn strict_seq() -> u64 {
    STRICT_SEQ.load(Ordering::Relaxed)
}

/// Nombre de clics réels de l'utilisateur.
pub fn clics() -> u64 {
    CLICS.load(Ordering::Relaxed)
}

/// Vrai si le compteur fonctionne.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Lance le thread des crochets (une seule fois par processus).
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let r = std::thread::Builder::new().name("sv-input".into()).spawn(|| {
        // SAFETY : crochets posés et pompés sur ce thread ; jamais retirés (fin du processus).
        unsafe {
            let k = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), None, 0);
            let m = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0);
            if k.is_err() || m.is_err() {
                tracing::warn!("crochets clavier/souris indisponibles : espace de jonction sans détection de frappe");
                return;
            }
            ACTIVE.store(true, Ordering::Relaxed);
            let _ = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(foreground_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            note_foreground(GetForegroundWindow());
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
    if let Err(e) = r {
        tracing::warn!("thread sv-input : {e}");
    }
}

fn note_foreground(h: HWND) {
    if h.is_invalid() {
        return;
    }
    let mut pid = 0u32;
    // SAFETY : lecture sans effet de bord.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    if pid == std::process::id() || pid == 0 {
        return;
    }
    if super::foreground::is_shell_class(&super::foreground::class_name(h.0 as isize)) {
        return;
    }
    LAST_REAL_FG.store(h.0 as isize, Ordering::Relaxed);
}

unsafe extern "system" fn foreground_event(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    note_foreground(hwnd);
}

/// Après un menu de Sooavoice (icône, bouton flottant) : si le premier plan est resté à Sooavoice
/// (fenêtre propriétaire du menu), on le rend à la dernière fenêtre réelle, pour que la dictée
/// continue là où l'utilisateur travaillait. Sans effet si l'utilisateur est déjà ailleurs.
pub fn restore_foreground_after_menu() {
    let prev = LAST_REAL_FG.load(Ordering::Relaxed);
    if prev == 0 {
        return;
    }
    // SAFETY : lectures et activation d'une fenêtre existante.
    unsafe {
        let fg = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid != std::process::id() {
            return;
        }
        let h = HWND(prev as *mut core::ffi::c_void);
        if IsWindow(Some(h)).as_bool() && IsWindowVisible(h).as_bool() {
            let _ = SetForegroundWindow(h);
        }
    }
}

fn shortcut_modifier_down() -> bool {
    [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
        .iter()
        // SAFETY : lecture d'état clavier.
        .any(|vk| unsafe { GetAsyncKeyState(vk.0 as i32) } as u16 & 0x8000 != 0)
}

/// Touches de modification (Maj, Ctrl, Alt, Win, gauche et droite) : jamais comptées seules.
pub(crate) fn is_modifier_vk(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5 | 0x14 /* Verr. Maj */)
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && (wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN) {
        // SAFETY : lparam pointe sur un KBDLLHOOKSTRUCT pour WH_KEYBOARD_LL.
        let k = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if k.flags.0 & LLKHF_INJECTED.0 == 0 && !is_modifier_vk(k.vkCode) {
            STRICT_SEQ.fetch_add(1, Ordering::Relaxed);
            if !shortcut_modifier_down() {
                SEQ.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    unsafe { CallNextHookEx(Some(HHOOK::default()), code, wparam, lparam) }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let m = wparam.0 as u32;
    if code >= 0 && (m == WM_LBUTTONDOWN || m == WM_RBUTTONDOWN || m == WM_MBUTTONDOWN) {
        // SAFETY : lparam pointe sur un MSLLHOOKSTRUCT pour WH_MOUSE_LL.
        let s = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        if s.flags & LLMHF_INJECTED == 0 && !own_window_at(s.pt) {
            CLICS.fetch_add(1, Ordering::Relaxed);
            SEQ.fetch_add(1, Ordering::Relaxed);
            STRICT_SEQ.fetch_add(1, Ordering::Relaxed);
        }
    }
    unsafe { CallNextHookEx(Some(HHOOK::default()), code, wparam, lparam) }
}

fn own_window_at(pt: POINT) -> bool {
    // SAFETY : lecture sans effet de bord.
    a_nous(unsafe { WindowFromPoint(pt) })
}

/// Fenêtre de Sooavoice ? On remonte à la fenêtre racine : la page de la grande fenêtre appartient
/// au processus de WebView2 (`msedgewebview2.exe`).
fn a_nous(h: HWND) -> bool {
    // SAFETY : lectures sans effet de bord.
    unsafe {
        let h = GetAncestor(h, GA_ROOT);
        if h.is_invalid() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        pid == std::process::id()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    /// Pour l'essai de la grande fenêtre (fenêtre enfant d'un autre processus).
    pub(crate) fn a_nous(h: windows::Win32::Foundation::HWND) -> bool {
        super::a_nous(h)
    }

    #[test]
    fn modificateurs() {
        for vk in [0x10, 0x11, 0x12, 0x5B, 0xA0, 0xA5] {
            assert!(super::is_modifier_vk(vk));
        }
        for vk in [0x0D, 0x20, 0x41, 0x25] {
            assert!(!super::is_modifier_vk(vk));
        }
    }
}

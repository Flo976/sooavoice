//! Événements de session Windows, sur une fenêtre de premier niveau cachée (classe
//! `SooavoiceSessionWindow`) : la fenêtre de messages `HWND_MESSAGE` ne reçoit pas les messages
//! diffusés comme `WM_QUERYENDSESSION` / `WM_ENDSESSION`.
//!
//! - Verrouillage (Win+L), déconnexion de la console ou d'une session RDP : `on_lock(true)` ;
//!   déverrouillage / reconnexion : `on_lock(false)` (`WTSRegisterSessionNotification`).
//! - Fermeture de session ou arrêt de Windows : `on_end_session()` est appelé AVANT que Windows ne
//!   termine le processus (au retour de `WM_ENDSESSION`), pour un arrêt rapide.

use std::cell::RefCell;

use anyhow::{Result, bail};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, WM_ENDSESSION, WM_QUERYENDSESSION,
    WM_WTSSESSION_CHANGE, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::w;

const WTS_CONSOLE_CONNECT: usize = 0x1;
const WTS_CONSOLE_DISCONNECT: usize = 0x2;
const WTS_REMOTE_CONNECT: usize = 0x3;
const WTS_REMOTE_DISCONNECT: usize = 0x4;
const WTS_SESSION_LOCK: usize = 0x7;
const WTS_SESSION_UNLOCK: usize = 0x8;

thread_local! {
    static ON_LOCK: RefCell<Option<Box<dyn Fn(bool)>>> = const { RefCell::new(None) };
    static ON_END: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Traduit un code `WM_WTSSESSION_CHANGE` : Some(true) = verrouillée/déconnectée,
/// Some(false) = rouverte, None = sans intérêt.
pub fn lock_change(code: usize) -> Option<bool> {
    match code {
        WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => Some(true),
        WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => Some(false),
        _ => None,
    }
}

/// Fenêtre cachée du thread principal ; les rappels s'exécutent sur ce thread.
pub struct SessionWindow {
    hwnd: HWND,
    registered: bool,
}

impl SessionWindow {
    pub fn create(on_lock: Box<dyn Fn(bool)>) -> Result<Self> {
        // SAFETY : classe et fenêtre du thread courant ; détruite au Drop.
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(session_wndproc),
                hInstance: hinst.into(),
                lpszClassName: w!("SooavoiceSessionWindow"),
                ..Default::default()
            };
            RegisterClassExW(&wc);
            // Fenêtre de premier niveau jamais affichée (pas de WS_VISIBLE), absente de la barre des tâches.
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("SooavoiceSessionWindow"),
                w!("Sooavoice"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            )?;
            if hwnd.is_invalid() {
                bail!("fenêtre de session non créée");
            }
            ON_LOCK.with(|c| *c.borrow_mut() = Some(on_lock));
            let registered = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION).is_ok();
            if !registered {
                tracing::warn!("notifications de verrouillage indisponibles : l'écoute ne sera pas coupée à Win+L");
            }
            Ok(Self { hwnd, registered })
        }
    }

    /// Rappel d'arrêt rapide (fermeture de session, arrêt de Windows).
    pub fn on_end_session(&self, f: Box<dyn Fn()>) {
        ON_END.with(|c| *c.borrow_mut() = Some(f));
    }
}

impl Drop for SessionWindow {
    fn drop(&mut self) {
        // SAFETY : fenêtre créée par `create`.
        unsafe {
            if self.registered {
                let _ = WTSUnRegisterSessionNotification(self.hwnd);
            }
            let _ = DestroyWindow(self.hwnd);
        }
        ON_LOCK.with(|c| c.borrow_mut().take());
        ON_END.with(|c| c.borrow_mut().take());
    }
}

unsafe extern "system" fn session_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_WTSSESSION_CHANGE => {
            if let Some(locked) = lock_change(wparam.0) {
                // Le rappel est sorti du RefCell avant l'appel (il peut réentrer).
                let f = ON_LOCK.with(|c| c.borrow_mut().take());
                if let Some(f) = f {
                    f(locked);
                    ON_LOCK.with(|c| {
                        let mut slot = c.borrow_mut();
                        if slot.is_none() {
                            *slot = Some(f);
                        }
                    });
                }
            }
            LRESULT(0)
        }
        // On ne bloque jamais la fermeture de session.
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                let f = ON_END.with(|c| c.borrow_mut().take());
                if let Some(f) = f {
                    f();
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn codes_de_session() {
        assert_eq!(super::lock_change(0x7), Some(true));
        assert_eq!(super::lock_change(0x4), Some(true));
        assert_eq!(super::lock_change(0x2), Some(true));
        assert_eq!(super::lock_change(0x8), Some(false));
        assert_eq!(super::lock_change(0x5), None); // ouverture de session
    }
}

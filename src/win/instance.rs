//! Instance unique : mutex nommé `Local\Sooavoice.Instance`. La 2e instance prévient la 1re
//! en postant `WM_APP_SECOND_INSTANCE` à sa fenêtre de messages (classe `SooavoiceMsgWindow`,
//! créée par `ui::msgloop`), puis quitte.

use std::time::Duration;

use anyhow::{Context, Result};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, FindWindowExW, GetWindowThreadProcessId, HWND_MESSAGE, PostMessageW, WM_APP};
use windows::core::PCWSTR;

pub const MUTEX_NAME: &str = r"Local\Sooavoice.Instance";
/// Classe de la fenêtre de messages de l'App (à utiliser par `ui::msgloop`).
pub const MSG_WINDOW_CLASS: &str = "SooavoiceMsgWindow";
/// Message posté par une 2e instance à la fenêtre de messages de la 1re.
/// Même valeur que `ui::msgloop::WM_APP_SECOND_INSTANCE` (WM_APP + 2), qui le traduit en
/// `AppEvent::SecondInstance` (valeur unifiée à l'intégration).
pub const WM_APP_SECOND_INSTANCE: u32 = WM_APP + 2;
/// Demande d'arrêt propre (`sooavoice.exe quitter`), même valeur que `ui::msgloop::WM_APP_QUIT`.
pub const WM_APP_QUIT: u32 = WM_APP + 3;

pub struct SingleInstance {
    handle: HANDLE,
}

// Le HANDLE d'un mutex peut être fermé depuis n'importe quel thread.
unsafe impl Send for SingleInstance {}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY : handle obtenu par CreateMutexW, fermé une seule fois.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

/// Some = on est la première instance. None = une autre tourne déjà ; elle est prévenue et ouvre sa
/// grande fenêtre, sauf si ce lancement vient de Windows (`prevenir` faux).
pub fn acquire(prevenir: bool) -> Result<Option<SingleInstance>> {
    acquire_named(MUTEX_NAME, prevenir.then_some(MSG_WINDOW_CLASS))
}

fn acquire_named(mutex: &str, class: Option<&str>) -> Result<Option<SingleInstance>> {
    let name = super::wide(mutex);
    // SAFETY : nom terminé par zéro ; handle fermé au Drop ou ci-dessous.
    unsafe {
        let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr())).context("CreateMutexW")?;
        // Lu immédiatement : CreateMutexW réussit aussi quand le mutex existe déjà.
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            if let Some(c) = class {
                notify_first(c, ESSAIS);
            }
            return Ok(None);
        }
        Ok(Some(SingleInstance { handle }))
    }
}

/// Demande à l'instance en cours (même session Windows) de s'arrêter proprement.
/// Renvoie faux si aucune instance n'a été trouvée.
pub fn ask_running_to_quit() -> bool {
    let class = super::wide(MSG_WINDOW_CLASS);
    // SAFETY : classe terminée par zéro ; on ne fait que poster un message.
    unsafe {
        match FindWindowExW(Some(HWND_MESSAGE), None, PCWSTR(class.as_ptr()), PCWSTR::null()) {
            Ok(hwnd) if !hwnd.is_invalid() => {
                PostMessageW(Some(hwnd), WM_APP_QUIT, WPARAM(0), LPARAM(0)).is_ok()
            }
            _ => false,
        }
    }
}

/// Vrai si une instance de l'application tourne dans cette session (fenêtre de messages présente).
pub fn is_running() -> bool {
    let class = super::wide(MSG_WINDOW_CLASS);
    // SAFETY : classe terminée par zéro ; simple recherche de fenêtre.
    unsafe { FindWindowExW(Some(HWND_MESSAGE), None, PCWSTR(class.as_ptr()), PCWSTR::null()).is_ok_and(|h| !h.is_invalid()) }
}

/// Prévient l'instance en cours de ce lancement.
pub fn prevenir_la_premiere() -> bool {
    notify_first(MSG_WINDOW_CLASS, ESSAIS)
}

/// Le même, pour une instance qu'on vient de lancer (tâche administrateur) : elle met quelques
/// secondes à créer sa fenêtre de messages.
pub fn prevenir_la_suivante() -> bool {
    notify_first(MSG_WINDOW_CLASS, 10 * ESSAIS)
}

/// Sooavoice en administrateur : laisse un lancement normal le prévenir ou lui demander de quitter
/// (Windows jetterait ces deux messages). Aucun autre message n'est ouvert.
pub fn accepter_les_lancements_normaux(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{ChangeWindowMessageFilterEx, MSGFLT_ALLOW};
    for m in [WM_APP_SECOND_INSTANCE, WM_APP_QUIT] {
        // SAFETY : fenêtre de ce processus.
        let _ = unsafe { ChangeWindowMessageFilterEx(hwnd, m, MSGFLT_ALLOW, None) };
    }
}

/// Essais (un tous les 100 ms) pour prévenir une instance déjà lancée.
const ESSAIS: u32 = 20;

/// Prévient la 1re instance ; elle peut être en train de démarrer : `essais` toutes les 100 ms.
/// Renvoie vrai si le message a été posté.
fn notify_first(class: &str, essais: u32) -> bool {
    let class = super::wide(class);
    for _ in 0..essais {
        // SAFETY : classe terminée par zéro ; on ne fait que poster un message.
        unsafe {
            if let Ok(hwnd) = FindWindowExW(Some(HWND_MESSAGE), None, PCWSTR(class.as_ptr()), PCWSTR::null()) {
                // Lancé par l'utilisateur, ce processus peut passer devant : il cède ce droit à la
                // 1re instance, qui ouvre sa fenêtre.
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                if !hwnd.is_invalid()
                    && PostMessageW(Some(hwnd), WM_APP_SECOND_INSTANCE, WPARAM(0), LPARAM(0)).is_ok()
                {
                    return true;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deuxieme_acquisition_refusee_puis_liberee() {
        let name = format!(r"Local\Sooavoice.Test.{}", std::process::id());
        // Classe inexistante : la notification échoue sans bloquer plus de 2 s.
        let class = "SooavoiceTestNoWindow";
        let first = acquire_named(&name, Some(class)).unwrap();
        assert!(first.is_some());
        let t = std::time::Instant::now();
        assert!(acquire_named(&name, Some(class)).unwrap().is_none());
        assert!(t.elapsed() < Duration::from_secs(4));
        // Lancement par Windows : refusé aussi, sans prévenir (donc sans attendre).
        let t = std::time::Instant::now();
        assert!(acquire_named(&name, None).unwrap().is_none());
        assert!(t.elapsed() < Duration::from_millis(500));
        drop(first);
        // Mutex libéré : on redevient la première instance.
        assert!(acquire_named(&name, None).unwrap().is_some());
    }
}

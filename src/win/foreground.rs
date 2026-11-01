//! Fenêtre au premier plan, processus cible, élévation (UIPI) et état des touches de modification.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::PWSTR;

use crate::types::WindowInfo;

/// Fenêtre au premier plan maintenant (GetForegroundWindow + processus + élévation).
pub fn foreground_window() -> Option<WindowInfo> {
    // SAFETY : appels Win32 sans pointeur conservé ; `pid` vit pendant l'appel.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let (process_name, elevated) = process_info(pid);
        Some(WindowInfo { hwnd: hwnd.0 as isize, pid, process_name, elevated })
    }
}

/// Vrai si Sooavoice lui-même tourne élevé.
pub fn current_process_elevated() -> bool {
    // SAFETY : pseudo-handle du processus courant, jamais fermé.
    unsafe { token_elevated(GetCurrentProcess()) }.unwrap_or(Some(false)).unwrap_or(false)
}

/// Attend le relâchement de Ctrl, Alt, Maj, Win ; false si toujours enfoncés après `timeout`.
pub fn wait_modifiers_released(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if !modifiers_down() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Vrai si l'une des touches Ctrl, Alt, Maj ou Win est enfoncée (état physique asynchrone).
pub fn modifiers_down() -> bool {
    [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
        .iter()
        // SAFETY : lecture d'état clavier, sans effet de bord.
        .any(|vk| unsafe { GetAsyncKeyState(vk.0 as i32) } as u16 & 0x8000 != 0)
}

/// Nom de l'exécutable et élévation du processus `pid`.
fn process_info(pid: u32) -> (String, Option<bool>) {
    if pid == 0 {
        return (String::new(), None);
    }
    // SAFETY : le handle est fermé avant de sortir.
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            // Processus protégé ou d'un autre utilisateur : on ne sait pas.
            return (String::new(), None);
        };
        let name = image_name(h);
        let elevated = match token_elevated(h) {
            Ok(v) => v,
            // Le jeton d'un processus de niveau d'intégrité supérieur (admin) n'est pas lisible
            // depuis un processus non élevé : on en déduit qu'il est élevé.
            Err(e) if e.code() == E_ACCESSDENIED && !current_process_elevated() => Some(true),
            Err(_) => None,
        };
        let _ = CloseHandle(h);
        (name, elevated)
    }
}

unsafe fn image_name(h: HANDLE) -> String {
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY : `buf` a `len` unités de capacité.
    let ok = unsafe {
        QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
    };
    if ok.is_err() {
        return String::new();
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    exe_file_name(&path).to_string()
}

/// "C:\\Program Files\\x\\WINWORD.EXE" → "WINWORD.EXE".
pub(crate) fn exe_file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// `Ok(Some(élevé))`, ou l'erreur d'ouverture du jeton.
unsafe fn token_elevated(process: HANDLE) -> windows::core::Result<Option<bool>> {
    let mut token = HANDLE::default();
    // SAFETY : `token` est fermé ci-dessous ; la structure a la taille annoncée.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
        let mut elevation = TOKEN_ELEVATION::default();
        let mut ret = 0u32;
        let r = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret,
        );
        let _ = CloseHandle(token);
        Ok(r.ok().map(|_| elevation.TokenIsElevated != 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nom_exe() {
        assert_eq!(exe_file_name(r"C:\Program Files\Microsoft Office\WINWORD.EXE"), "WINWORD.EXE");
        assert_eq!(exe_file_name("notepad.exe"), "notepad.exe");
        assert_eq!(exe_file_name(""), "");
    }

    #[test]
    fn processus_courant_lisible() {
        // Le processus de test n'est normalement pas lancé en administrateur.
        let (name, elevated) = process_info(std::process::id());
        assert!(name.to_ascii_lowercase().ends_with(".exe"), "nom : {name}");
        assert_eq!(elevated, Some(current_process_elevated()));
    }
}

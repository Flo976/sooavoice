//! Fenêtre au premier plan, processus cible, élévation (UIPI) et état des touches de modification.

use std::sync::atomic::{AtomicIsize, Ordering};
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
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUI_INMENUMODE, GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE, GUITHREADINFO, GetClassNameW, GetForegroundWindow,
    GetGUIThreadInfo, GetWindowThreadProcessId,
};
use windows::Win32::Foundation::HWND;
use windows::core::PWSTR;

use crate::types::{NotTypedReason, WindowInfo};

/// Vrai pour les fenêtres du shell où il ne faut jamais taper.
pub fn is_shell_class(class: &str) -> bool {
    SHELL_CLASSES.iter().any(|c| class.eq_ignore_ascii_case(c))
}

/// Classes de fenêtres du shell où il ne faut jamais taper (barre des tâches, zone de
/// notification, bureau).
const SHELL_CLASSES: &[&str] = &[
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "Progman",
    "WorkerW",
];
/// Fenêtres de Sooavoice où l'on peut dicter : ses dialogues (ex. un mot à ajouter), et les zones
/// de texte de premier niveau créées par les essais (`essai-saisie`, tests). Toutes les autres
/// (bouton flottant, fenêtre cachée de l'icône et de ses menus…) sont refusées.
const OWN_EDITABLE_CLASSES: &[&str] = &["SooavoiceDialog", "Edit"];

/// Fenêtre à page web (la grande, ou la fin de réunion) dont un champ de texte a le curseur, dit par
/// sa page : on peut y dicter. 0 : aucune.
pub static CHAMP_DE_PAGE: AtomicIsize = AtomicIsize::new(0);
/// Change chaque fois que le curseur va dans un autre champ d'une page, ou ailleurs dans le même.
pub static CURSEUR_DE_PAGE: AtomicIsize = AtomicIsize::new(0);

/// Pour Windows, une page n'est qu'un contrôle, le même pour tous ses champs. Ce faux contrôle, un par
/// place du curseur, fait voir ses changements comme dans un dialogue. Aucune fenêtre n'a une
/// valeur aussi basse.
fn focus_de_page() -> isize {
    isize::MIN + CURSEUR_DE_PAGE.load(Ordering::Relaxed)
}

/// Vrai pour un [`TargetDetails::focus`] qui n'est pas une fenêtre, mais un champ d'une page.
pub fn est_focus_de_page(focus: isize) -> bool {
    focus < isize::MIN / 2
}

/// Exécutables de terminaux : une phrase dictée qui y arrive peut être exécutée (une fin de ligne,
/// un collage multiligne). Comparaison sans tenir compte de la casse.
const TERMINAL_EXES: &[&str] = &[
    "WindowsTerminal.exe", "WindowsTerminalPreview.exe", "OpenConsole.exe", "conhost.exe", "cmd.exe",
    "powershell.exe", "pwsh.exe", "powershell_ise.exe", "wsl.exe", "wslhost.exe", "bash.exe", "ubuntu.exe",
    "ubuntu2204.exe", "ubuntu2404.exe", "debian.exe", "kali.exe", "mintty.exe", "git-bash.exe", "alacritty.exe",
    "wezterm.exe", "wezterm-gui.exe", "kitty.exe", "Hyper.exe", "Tabby.exe", "ConEmu.exe", "ConEmu64.exe",
    "Cmder.exe", "putty.exe", "kitty_portable.exe", "MobaXterm.exe", "Termius.exe", "FluentTerminal.App.exe",
    "ssh.exe", "Warp.exe", "rio.exe", "ghostty.exe",
];

/// Classes de fenêtres de console (si l'exécutable n'est pas lisible, ex. conhost d'un autre niveau).
const TERMINAL_CLASSES: &[&str] =
    &["ConsoleWindowClass", "CASCADIA_HOSTING_WINDOW_CLASS", "PuTTY", "mintty", "VirtualConsoleClass", "KiTTY"];

/// Vrai si la fenêtre est un terminal (par l'exécutable ou la classe). Le terminal intégré d'un
/// éditeur (VS Code) n'est pas détectable : limite documentée.
pub fn is_terminal(process_name: &str, class: &str) -> bool {
    TERMINAL_EXES.iter().any(|e| process_name.eq_ignore_ascii_case(e))
        || TERMINAL_CLASSES.iter().any(|c| class.eq_ignore_ascii_case(c))
}

/// État de la cible au moment de taper, au-delà de `WindowInfo`.
#[derive(Debug, Clone, Default)]
pub struct TargetDetails {
    /// Classe de la fenêtre au premier plan.
    pub class: String,
    /// Contrôle qui a le focus clavier dans le thread de la cible (0 = inconnu), ou place du curseur
    /// dans une page de Sooavoice ([`est_focus_de_page`]).
    pub focus: isize,
    /// Un menu (contextuel, barre de menus, menu système) est ouvert dans ce thread.
    pub in_menu: bool,
    /// Grande fenêtre de Sooavoice, avec le curseur dans un champ de sa page.
    pub champ_de_page: bool,
}

/// Classe Win32 d'une fenêtre.
pub fn class_name(hwnd: isize) -> String {
    let mut buf = [0u16; 256];
    // SAFETY : tampon local de taille connue.
    let n = unsafe { GetClassNameW(HWND(hwnd as *mut core::ffi::c_void), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Classe, focus et mode menu du thread de la fenêtre au premier plan.
pub fn target_details(w: &WindowInfo) -> TargetDetails {
    let class = class_name(w.hwnd);
    let champ_de_page = class == crate::ui::principale::CLASSE && CHAMP_DE_PAGE.load(Ordering::Relaxed) == w.hwnd;
    // SAFETY : structure locale de la taille annoncée.
    unsafe {
        let tid = GetWindowThreadProcessId(HWND(w.hwnd as *mut core::ffi::c_void), None);
        let mut gui = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if tid != 0 && GetGUIThreadInfo(tid, &mut gui).is_ok() {
            let menu = GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE;
            return TargetDetails {
                class,
                focus: if champ_de_page { focus_de_page() } else { gui.hwndFocus.0 as isize },
                in_menu: gui.flags.0 & menu.0 != 0,
                champ_de_page,
            };
        }
    }
    TargetDetails { class, focus: if champ_de_page { focus_de_page() } else { 0 }, in_menu: false, champ_de_page }
}

/// Faux si l'entrée clavier va à un autre bureau que « Default » : écran verrouillé, invite UAC
/// (bureau sécurisé), Ctrl+Alt+Suppr. Dans ce cas, rien de ce qu'on tape n'arriverait.
pub fn input_desktop_is_default() -> bool {
    // SAFETY : handle fermé avant de sortir ; tampon local.
    unsafe {
        let Ok(desk) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(0x0001 /* DESKTOP_READOBJECTS */))
        else {
            return false;
        };
        let mut buf = [0u16; 64];
        let mut needed = 0u32;
        let ok = GetUserObjectInformationW(
            windows::Win32::Foundation::HANDLE(desk.0),
            UOI_NAME,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            (buf.len() * 2) as u32,
            Some(&mut needed),
        );
        let _ = CloseDesktop(desk);
        if ok.is_err() {
            return false;
        }
        let name: String = String::from_utf16_lossy(&buf).trim_end_matches('\0').to_string();
        name.eq_ignore_ascii_case("Default")
    }
}

/// Raison de NE PAS taper dans cette fenêtre (règles pures, testables) ; None = on peut taper.
/// `own_pid` : processus de Sooavoice ; `current_elevated` : Sooavoice tourne-t-il en admin ?
pub fn refuse_reason(w: &WindowInfo, d: &TargetDetails, own_pid: u32, current_elevated: bool) -> Option<NotTypedReason> {
    if d.in_menu {
        return Some(NotTypedReason::MenuOpen);
    }
    if w.pid == own_pid {
        let editable = d.champ_de_page || OWN_EDITABLE_CLASSES.iter().any(|c| d.class.eq_ignore_ascii_case(c));
        return (!editable).then_some(NotTypedReason::OwnWindow);
    }
    if is_shell_class(&d.class) {
        return Some(NotTypedReason::Shell);
    }
    if !current_elevated {
        match w.elevated {
            Some(true) => return Some(NotTypedReason::Elevated),
            // Jeton illisible (processus protégé) : UIPI jetterait probablement les frappes.
            None if w.pid != 0 => return Some(NotTypedReason::ElevationUnknown),
            _ => {}
        }
    }
    None
}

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

/// Nom de l'exécutable du processus `pid` ("" si illisible).
pub fn process_name_of(pid: u32) -> String {
    process_info(pid).0
}

/// Nom de l'exécutable et élévation (`None` : inconnue) du processus `pid` (rangement des fenêtres).
pub fn process_name_and_elevation(pid: u32) -> (String, Option<bool>) {
    process_info(pid)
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

    fn win(pid: u32, elevated: Option<bool>) -> WindowInfo {
        WindowInfo { hwnd: 1, pid, process_name: "x.exe".into(), elevated }
    }

    fn det(class: &str, in_menu: bool) -> TargetDetails {
        TargetDetails { class: class.into(), in_menu, ..Default::default() }
    }

    #[test]
    fn regles_de_refus() {
        let me = 100;
        // Appli ordinaire : on tape.
        assert_eq!(refuse_reason(&win(5, Some(false)), &det("Chrome_WidgetWin_1", false), me, false), None);
        // Menu ouvert, quel que soit le processus.
        assert_eq!(refuse_reason(&win(5, Some(false)), &det("Notepad", true), me, false), Some(NotTypedReason::MenuOpen));
        // Fenêtres de Sooavoice : refus, sauf ses dialogues de saisie.
        assert_eq!(refuse_reason(&win(me, Some(false)), &det("SooavoiceFloat", false), me, false), Some(NotTypedReason::OwnWindow));
        assert_eq!(refuse_reason(&win(me, Some(false)), &det("tray_icon_app", false), me, false), Some(NotTypedReason::OwnWindow));
        assert_eq!(refuse_reason(&win(me, Some(false)), &det("SooavoiceDialog", false), me, false), None);
        assert_eq!(refuse_reason(&win(me, Some(false)), &det("Edit", false), me, false), None);
        // Grande fenêtre : seulement quand un champ de sa page a le curseur.
        assert_eq!(refuse_reason(&win(me, Some(false)), &det("SooavoiceMain", false), me, false), Some(NotTypedReason::OwnWindow));
        let champ = TargetDetails { champ_de_page: true, ..det("SooavoiceMain", false) };
        assert_eq!(refuse_reason(&win(me, Some(false)), &champ, me, false), None);
        // Barre des tâches et bureau.
        assert_eq!(refuse_reason(&win(7, Some(false)), &det("Shell_TrayWnd", false), me, false), Some(NotTypedReason::Shell));
        assert_eq!(refuse_reason(&win(7, Some(false)), &det("Progman", false), me, false), Some(NotTypedReason::Shell));
        // Élévation.
        assert_eq!(refuse_reason(&win(8, Some(true)), &det("X", false), me, false), Some(NotTypedReason::Elevated));
        assert_eq!(refuse_reason(&win(8, None), &det("X", false), me, false), Some(NotTypedReason::ElevationUnknown));
        assert_eq!(refuse_reason(&win(8, Some(true)), &det("X", false), me, true), None);
    }

    #[test]
    fn terminaux() {
        assert!(is_terminal("WindowsTerminal.exe", "CASCADIA_HOSTING_WINDOW_CLASS"));
        assert!(is_terminal("windowsterminal.exe", ""));
        assert!(is_terminal("", "ConsoleWindowClass"));
        for exe in ["cmd.exe", "powershell.exe", "pwsh.exe", "wsl.exe", "mintty.exe", "alacritty.exe", "wezterm-gui.exe", "putty.exe"] {
            assert!(is_terminal(exe, "x"), "{exe}");
        }
        assert!(!is_terminal("notepad.exe", "Notepad"));
        assert!(!is_terminal("Code.exe", "Chrome_WidgetWin_1"));
        assert!(!is_terminal("WINWORD.EXE", "OpusApp"));
    }

    #[test]
    fn processus_courant_lisible() {
        // Le processus de test n'est normalement pas lancé en administrateur.
        let (name, elevated) = process_info(std::process::id());
        assert!(name.to_ascii_lowercase().ends_with(".exe"), "nom : {name}");
        assert_eq!(elevated, Some(current_process_elevated()));
    }
}

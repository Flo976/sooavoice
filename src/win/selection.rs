//! Capture du texte sélectionné dans n'importe quelle application (raccourci « ajouter un mot ») :
//! Ctrl+C simulé, lecture du presse-papiers, puis restauration de son contenu d'origine.
//!
//! Limite connue : dans un terminal, Ctrl+C sans sélection envoie une interruption au programme.

use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

use super::{clipboard, foreground, inject};

/// Délai max d'attente du relâchement des touches du raccourci.
const MODIFIER_WAIT: Duration = Duration::from_millis(1500);
/// Après le délai sans copie, surveillance d'une copie tardive (appli lente, RDP) à annuler.
const LATE_COPY_WATCH: Duration = Duration::from_millis(1500);

/// Copie la sélection de la fenêtre active par Ctrl+C simulé, puis restaure le presse-papiers.
/// Ok(None) si rien n'est sélectionné (le presse-papiers n'a pas changé dans `timeout`).
pub fn capture_selection(timeout: Duration) -> Result<Option<String>> {
    // Sinon Ctrl+C deviendrait Ctrl+Alt+C (touches du raccourci encore enfoncées).
    if !foreground::wait_modifiers_released(MODIFIER_WAIT) {
        bail!("touches Ctrl/Alt/Maj/Win toujours enfoncées");
    }

    let saved = clipboard::backup()?;
    let seq0 = clipboard::sequence_number();

    let combo = inject::ctrl_combo(VIRTUAL_KEY(b'C' as u16));
    if inject::send(&combo) as usize != combo.len() {
        bail!("SendInput a refusé Ctrl+C (fenêtre administrateur ou écran verrouillé ?)");
    }

    // Attente de l'écriture par l'application source.
    let deadline = Instant::now() + timeout;
    while clipboard::sequence_number() == seq0 {
        if Instant::now() >= deadline {
            // Rien copié dans le délai. Une appli lente (Word, RDP) peut encore écrire : on
            // surveille un peu, et si la copie arrive, on rend son presse-papiers à l'utilisateur.
            let watch_end = Instant::now() + LATE_COPY_WATCH;
            while Instant::now() < watch_end {
                std::thread::sleep(Duration::from_millis(20));
                if clipboard::sequence_number() != seq0 {
                    // Laisse l'appli finir d'écrire, puis restaure (sauf écriture encore plus récente).
                    std::thread::sleep(Duration::from_millis(150));
                    let _ = clipboard::restore(saved, Some(clipboard::sequence_number()));
                    return Ok(None);
                }
            }
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    // L'appli peut vider puis remplir en deux temps (le numéro bouge dès EmptyClipboard) :
    // on relit jusqu'à obtenir du texte, dans la limite du délai (+ 200 ms de marge).
    // Le numéro de séquence est relevé AVANT chaque lecture : si une autre appli écrit après notre
    // lecture, il change et la restauration ne l'écrase pas.
    let read_deadline = deadline.max(Instant::now()) + Duration::from_millis(200);
    let (text, seq_read) = loop {
        std::thread::sleep(Duration::from_millis(15));
        let seq = clipboard::sequence_number();
        match clipboard::get_text() {
            Ok(Some(t)) => break (Some(t), seq),
            _ if Instant::now() >= read_deadline => break (None, seq),
            _ => {}
        }
    };

    // On rend son presse-papiers à l'utilisateur, sauf si quelqu'un a écrit depuis la lecture.
    let _ = clipboard::restore(saved, Some(seq_read));

    Ok(text.and_then(normalize_selection))
}

/// Retire les espaces et sauts de ligne autour ; `None` si rien ne reste.
pub(crate) fn normalize_selection(s: String) -> Option<String> {
    let t = s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if t.is_empty() { None } else { Some(t.to_string()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalisation() {
        assert_eq!(normalize_selection("  Sooatek\r\n".into()).as_deref(), Some("Sooatek"));
        assert_eq!(normalize_selection("\u{feff} Antananarivo ".into()).as_deref(), Some("Antananarivo"));
        assert_eq!(normalize_selection(" \r\n\t".into()), None);
        assert_eq!(normalize_selection("Jean-Marc Dupré".into()).as_deref(), Some("Jean-Marc Dupré"));
    }

    /// Capture réelle d'une sélection dans une zone de texte créée par le test (session de
    /// l'utilisateur : scripts/test-interactive.ps1 -Filter capture_reelle -IncludeIgnored).
    /// Vérifie aussi que le presse-papiers est rendu tel qu'il était. Fenêtre ouverte ~1 s.
    #[test]
    #[ignore]
    fn capture_reelle() {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        use windows::Win32::UI::WindowsAndMessaging::*;
        use windows::core::w;
        if crate::win::in_service_session() {
            eprintln!("session 0 : pas de bureau d'entrée, test ignoré");
            return;
        }
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST, w!("EDIT"), w!("Nosy Be Hell-Ville"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0, 0, 400, 120, None, None, None, None,
            )
            .unwrap();
            let ours = || crate::win::foreground::foreground_window().map(|f| f.hwnd) == Some(hwnd.0 as isize);
            let _ = SetForegroundWindow(hwnd);
            if !ours() {
                let fg_tid = GetWindowThreadProcessId(GetForegroundWindow(), None);
                let me = GetCurrentThreadId();
                let _ = AttachThreadInput(me, fg_tid, true);
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
                let _ = AttachThreadInput(me, fg_tid, false);
            }
            if !ours() {
                let _ = DestroyWindow(hwnd);
                eprintln!("premier plan refusé : test non exécuté");
                return;
            }
            // EM_SETSEL(0, -1) : tout sélectionner.
            let _ = SendMessageW(hwnd, 0x00B1, Some(WPARAM(0)), Some(LPARAM(-1)));
            let before = crate::win::clipboard::get_text().ok().flatten();
            let worker = std::thread::spawn(|| capture_selection(Duration::from_millis(400)));
            let mut msg = MSG::default();
            while !worker.is_finished() {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let got = worker.join().unwrap();
            let after = crate::win::clipboard::get_text().ok().flatten();
            let _ = DestroyWindow(hwnd);
            eprintln!("sélection capturée : {got:?} ; presse-papiers rendu intact : {}", before == after);
            assert_eq!(got.unwrap().as_deref(), Some("Nosy Be Hell-Ville"));
            assert_eq!(before, after, "presse-papiers non restauré");
        }
    }
}

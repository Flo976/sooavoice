//! Injection de texte dans la fenêtre au premier plan.
//!
//! Mode par défaut : `SendInput` avec `KEYEVENTF_UNICODE` (une frappe par unité UTF-16, donc
//! accents, apostrophe typographique, guillemets et emojis passent sans dépendre de la disposition
//! du clavier). Mode presse-papiers : écriture privée + Ctrl+V simulé + restauration.

use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_CONTROL,
    VK_RETURN, VK_TAB,
};

use super::{clipboard, foreground};
use crate::types::{InjectMode, InjectOutcome, InjectionSettings};

/// Tape `text` dans la fenêtre au premier plan (bloquant, à appeler depuis "sv-output").
/// Gère : attente des modificateurs, détection UIPI, découpage, \n → VK_RETURN, mode presse-papiers.
pub fn inject_text(text: &str, settings: &InjectionSettings) -> InjectOutcome {
    if text.is_empty() {
        return InjectOutcome::Typed { utf16_units: 0 };
    }

    // 1. Ctrl / Alt / Maj / Win enfoncés : les caractères deviendraient des raccourcis.
    if !foreground::wait_modifiers_released(ms(settings.modifier_wait_ms)) {
        return leave_in_clipboard(text, InjectOutcome::ModifiersHeld);
    }

    // 2. Cible élevée (UIPI) : SendInput échouerait en silence.
    let Some(target) = foreground::foreground_window() else {
        return leave_in_clipboard(text, InjectOutcome::Failed("aucune fenêtre au premier plan".into()));
    };
    if target.elevated == Some(true) && !foreground::current_process_elevated() {
        return leave_in_clipboard(text, InjectOutcome::BlockedElevated);
    }

    // 3. Frappe ou collage.
    if use_clipboard(text, settings) {
        paste(text, settings)
    } else {
        type_unicode(text, settings)
    }
}

/// Vrai si ce texte doit passer par le presse-papiers selon le mode.
pub(crate) fn use_clipboard(text: &str, settings: &InjectionSettings) -> bool {
    match settings.mode {
        InjectMode::Unicode => false,
        InjectMode::Clipboard => true,
        InjectMode::Auto => text.chars().count() > settings.paste_threshold_chars as usize,
    }
}

/// Conversion pure texte → séquence INPUT (testable sans envoyer).
pub fn build_inputs(text: &str) -> Vec<INPUT> {
    plan_chunks(text, usize::MAX).into_iter().flatten().collect()
}

/// Découpe en paquets d'au plus `chunk_chars` caractères ; un caractère (et donc une paire de
/// substitution, ou une frappe bas/haut) n'est jamais coupé entre deux paquets.
pub(crate) fn plan_chunks(text: &str, chunk_chars: usize) -> Vec<Vec<INPUT>> {
    let chunk_chars = chunk_chars.max(1);
    let mut chunks = Vec::new();
    let mut cur = Vec::new();
    let mut n = 0usize;
    for c in text.chars() {
        match c {
            '\r' => continue,
            '\n' => push_vk(&mut cur, VK_RETURN),
            '\t' => push_vk(&mut cur, VK_TAB),
            // Autres caractères de contrôle : ignorés (ils déclencheraient des raccourcis).
            c if c.is_control() => continue,
            c => {
                let mut buf = [0u16; 2];
                for &unit in c.encode_utf16(&mut buf).iter() {
                    cur.push(key(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE));
                    cur.push(key(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
                }
            }
        }
        n += 1;
        if n >= chunk_chars {
            chunks.push(std::mem::take(&mut cur));
            n = 0;
        }
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}

fn key(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    }
}

fn scan_code(vk: VIRTUAL_KEY) -> u16 {
    // SAFETY : conversion de table, sans effet de bord.
    unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) as u16 }
}

fn push_vk(out: &mut Vec<INPUT>, vk: VIRTUAL_KEY) {
    let sc = scan_code(vk);
    out.push(key(vk, sc, KEYBD_EVENT_FLAGS(0)));
    out.push(key(vk, sc, KEYEVENTF_KEYUP));
}

/// Séquence Ctrl+<touche> (bas, bas, haut, haut).
pub(crate) fn ctrl_combo(vk: VIRTUAL_KEY) -> Vec<INPUT> {
    let (sc_ctrl, sc) = (scan_code(VK_CONTROL), scan_code(vk));
    vec![
        key(VK_CONTROL, sc_ctrl, KEYBD_EVENT_FLAGS(0)),
        key(vk, sc, KEYBD_EVENT_FLAGS(0)),
        key(vk, sc, KEYEVENTF_KEYUP),
        key(VK_CONTROL, sc_ctrl, KEYEVENTF_KEYUP),
    ]
}

/// Envoie une séquence d'un seul bloc (non entrelacée avec la frappe de l'utilisateur).
/// Renvoie le nombre d'événements acceptés.
pub(crate) fn send(inputs: &[INPUT]) -> u32 {
    if inputs.is_empty() {
        return 0;
    }
    // SAFETY : tableau valide, taille de structure exacte.
    unsafe { SendInput(inputs, size_of::<INPUT>() as i32) }
}

fn type_unicode(text: &str, settings: &InjectionSettings) -> InjectOutcome {
    let chunks = plan_chunks(text, settings.chunk_chars as usize);
    let total = chunks.len();
    for (i, chunk) in chunks.iter().enumerate() {
        let sent = send(chunk);
        if sent as usize != chunk.len() {
            // SendInput renvoie 0 si l'entrée est bloquée (écran verrouillé, bureau sécurisé).
            let err = windows::core::Error::from_thread();
            return InjectOutcome::Failed(format!(
                "SendInput : {sent}/{} événements acceptés (paquet {}/{total}) : {err}",
                chunk.len(),
                i + 1
            ));
        }
        if i + 1 < total && settings.chunk_delay_ms > 0 {
            std::thread::sleep(ms(settings.chunk_delay_ms));
        }
    }
    let utf16_units = text
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
        .map(char::len_utf16)
        .sum();
    InjectOutcome::Typed { utf16_units }
}

fn paste(text: &str, settings: &InjectionSettings) -> InjectOutcome {
    // Sauvegarde best effort : si elle échoue on colle quand même, sans restaurer.
    let saved = clipboard::backup().ok();
    let seq = match clipboard::set_text_private(text) {
        Ok(s) => s,
        Err(e) => return InjectOutcome::Failed(format!("presse-papiers : {e:#}")),
    };
    let combo = ctrl_combo(VIRTUAL_KEY(b'V' as u16));
    if send(&combo) as usize != combo.len() {
        // Le texte reste dans le presse-papiers : l'utilisateur peut coller lui-même.
        return InjectOutcome::Failed("SendInput a refusé Ctrl+V (texte laissé dans le presse-papiers)".into());
    }
    // L'appli lit le presse-papiers en asynchrone après Ctrl+V.
    std::thread::sleep(ms(settings.paste_restore_delay_ms));
    if let Some(saved) = saved {
        let _ = clipboard::restore(saved, Some(seq));
    }
    InjectOutcome::Pasted
}

/// Laisse le texte dans le presse-papiers (sans restauration) et renvoie `outcome`,
/// ou `Failed` si même le presse-papiers est inaccessible.
fn leave_in_clipboard(text: &str, outcome: InjectOutcome) -> InjectOutcome {
    match clipboard::set_text_private(text) {
        Ok(_) => outcome,
        Err(e) => InjectOutcome::Failed(format!("{outcome:?}, et presse-papiers inaccessible : {e:#}")),
    }
}

fn ms(v: u32) -> Duration {
    Duration::from_millis(v as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (vk, scan, keyup, unicode) pour comparer facilement.
    fn decode(inputs: &[INPUT]) -> Vec<(u16, u16, bool, bool)> {
        inputs
            .iter()
            .map(|i| {
                assert_eq!(i.r#type, INPUT_KEYBOARD);
                // SAFETY : on vient de vérifier que c'est une entrée clavier.
                let k = unsafe { i.Anonymous.ki };
                (k.wVk.0, k.wScan, k.dwFlags.contains(KEYEVENTF_KEYUP), k.dwFlags.contains(KEYEVENTF_UNICODE))
            })
            .collect()
    }

    fn units(s: &str) -> Vec<(u16, u16, bool, bool)> {
        s.encode_utf16().flat_map(|u| [(0, u, false, true), (0, u, true, true)]).collect()
    }

    #[test]
    fn accents_et_apostrophes() {
        let t = "Déjà l’été, « ça » c'est où ?";
        assert_eq!(decode(&build_inputs(t)), units(t));
    }

    #[test]
    fn emoji_en_paire_de_substitution() {
        let d = decode(&build_inputs("😀"));
        assert_eq!(d, vec![(0, 0xD83D, false, true), (0, 0xD83D, true, true), (0, 0xDE00, false, true), (0, 0xDE00, true, true)]);
    }

    #[test]
    fn saut_de_ligne_et_tabulation() {
        let d = decode(&build_inputs("a\r\n\tb"));
        assert_eq!(d.len(), 2 + 2 + 2 + 2);
        assert_eq!(d[0], (0, 'a' as u16, false, true));
        assert_eq!((d[2].0, d[2].2, d[2].3), (VK_RETURN.0, false, false));
        assert_eq!((d[3].0, d[3].2, d[3].3), (VK_RETURN.0, true, false));
        assert_eq!((d[4].0, d[5].0), (VK_TAB.0, VK_TAB.0));
        assert_eq!(d[6], (0, 'b' as u16, false, true));
    }

    #[test]
    fn controles_ignores() {
        assert!(build_inputs("\u{0}\u{7}\u{1b}").is_empty());
        assert!(build_inputs("").is_empty());
    }

    #[test]
    fn decoupage_sans_couper_un_caractere() {
        let t = "ab😀cdé";
        let chunks = plan_chunks(t, 2);
        // 6 caractères → 3 paquets de 2 caractères.
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].len(), 4); // a, b
        assert_eq!(chunks[1].len(), 6); // 😀 (2 unités), c
        assert_eq!(chunks[2].len(), 4); // d, é
        let flat: Vec<_> = chunks.into_iter().flatten().collect();
        assert_eq!(decode(&flat), units(t));
        // Taille 0 traitée comme 1.
        assert_eq!(plan_chunks("abc", 0).len(), 3);
    }

    #[test]
    fn choix_du_mode() {
        let mut s = InjectionSettings::default();
        s.paste_threshold_chars = 5;
        s.mode = InjectMode::Unicode;
        assert!(!use_clipboard("phrase très longue", &s));
        s.mode = InjectMode::Clipboard;
        assert!(use_clipboard("a", &s));
        s.mode = InjectMode::Auto;
        assert!(!use_clipboard("ééééé", &s)); // 5 caractères (pas 10 octets)
        assert!(use_clipboard("éééééé", &s));
    }

    #[test]
    fn combinaison_ctrl_v() {
        let d = decode(&ctrl_combo(VIRTUAL_KEY(b'V' as u16)));
        let order: Vec<(u16, bool)> = d.iter().map(|x| (x.0, x.2)).collect();
        assert_eq!(order, vec![(VK_CONTROL.0, false), (0x56, false), (0x56, true), (VK_CONTROL.0, true)]);
        assert!(d.iter().all(|x| !x.3 && x.1 != 0));
    }

    /// Injection réelle dans une zone de texte créée par le test, dans la session de
    /// l'utilisateur (scripts/test-interactive.ps1 -IncludeIgnored). Ouvre une petite fenêtre
    /// ~1 s puis la ferme. Ne tape RIEN si Windows refuse de mettre cette fenêtre au premier plan.
    /// En session 0 (WSL) : impossible, pas de bureau d'entrée (vérifié : aucun premier plan).
    #[test]
    #[ignore]
    fn injection_reelle() {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::*;
        use windows::core::w;
        if crate::win::in_service_session() {
            eprintln!("session 0 : pas de bureau d'entrée, test ignoré");
            return;
        }
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST, w!("EDIT"), w!(""),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE | WINDOW_STYLE(0x0004 /* ES_MULTILINE */),
                0, 0, 400, 200, None, None, None, None,
            ).unwrap();
            let _ = SetForegroundWindow(hwnd);
            let ours = |fg: Option<crate::types::WindowInfo>| fg.map(|f| f.hwnd) == Some(hwnd.0 as isize);
            if !ours(crate::win::foreground::foreground_window()) {
                // Processus lancé en arrière-plan (tâche planifiée) : Windows refuse le premier plan ;
                // rattachement temporaire à la file d'entrée de la fenêtre active (intégrateur).
                use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
                let fg_tid = GetWindowThreadProcessId(GetForegroundWindow(), None);
                let me = GetCurrentThreadId();
                let _ = AttachThreadInput(me, fg_tid, true);
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
                let _ = AttachThreadInput(me, fg_tid, false);
            }
            if !ours(crate::win::foreground::foreground_window()) {
                let _ = DestroyWindow(hwnd);
                eprintln!("Windows a refusé le premier plan à la fenêtre de test : rien n'est tapé");
                return;
            }
            let pump = || {
                let t = std::time::Instant::now();
                let mut msg = MSG::default();
                while t.elapsed() < Duration::from_millis(300) {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            let read = || {
                let mut buf = vec![0u16; 1024];
                let n = SendMessageW(hwnd, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0;
                String::from_utf16_lossy(&buf[..n as usize])
            };
            let mut s = InjectionSettings::default();
            s.chunk_chars = 4;
            let texte = "Déjà l’été, « ça » 😀 c'est ‑ ok";
            assert!(ours(crate::win::foreground::foreground_window()), "premier plan perdu");
            let r1 = inject_text(texte, &s);
            pump();
            let got1 = read();
            s.mode = InjectMode::Clipboard;
            let _ = SendMessageW(hwnd, WM_SETTEXT, None, Some(LPARAM(w!("").as_ptr() as isize)));
            if !ours(crate::win::foreground::foreground_window()) {
                let _ = DestroyWindow(hwnd);
                panic!("premier plan perdu avant le collage");
            }
            // Le collage se fait sur un autre thread pendant que celui-ci pompe les messages : la
            // zone de texte doit lire le presse-papiers AVANT la restauration (300 ms), comme une
            // vraie appli cible le ferait dans son propre processus.
            let worker = std::thread::spawn(move || inject_text("Collé : Sooatek à Nosy Be", &s));
            while !worker.is_finished() {
                pump();
            }
            let r2 = worker.join().unwrap();
            pump();
            let got2 = read();
            let _ = DestroyWindow(hwnd);
            eprintln!("frappe : {r1:?} → {got1:?}\ncollage : {r2:?} → {got2:?}");
            assert_eq!(r1, InjectOutcome::Typed { utf16_units: texte.encode_utf16().count() });
            assert_eq!(got1, texte);
            assert_eq!(r2, InjectOutcome::Pasted);
            assert_eq!(got2, "Collé : Sooatek à Nosy Be");
        }
    }
}

//! Injection de texte dans la fenêtre au premier plan.
//!
//! Mode par défaut : `SendInput` avec `KEYEVENTF_UNICODE` (une frappe par unité UTF-16, donc
//! accents, apostrophe typographique, guillemets et emojis passent sans dépendre de la disposition
//! du clavier). Mode presse-papiers : écriture privée + Ctrl+V simulé + restauration.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_BACK,
    VK_CONTROL, VK_INSERT, VK_RETURN, VK_SHIFT, VK_TAB,
};

use super::{clipboard, foreground};
use crate::types::{ActiveScreen, InjectMode, InjectOutcome, InjectionSettings, NotTyped, NotTypedReason, WindowInfo};

/// Une seule frappe simulée à la fois (sortie de la dictée, Ctrl+C de la capture de sélection,
/// ordres simples du mode pilote).
pub static INPUT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Délai maximal d'attente de la lecture du presse-papiers par la cible après Ctrl+V.
const PASTE_CONFIRM_TIMEOUT: Duration = Duration::from_secs(3);

/// Tape `text` dans la fenêtre au premier plan (bloquant, à appeler depuis "sv-output").
/// Gère : bureau sécurisé, attente des modificateurs, fenêtres où il ne faut pas taper (Sooavoice,
/// barre des tâches, menu ouvert, cible administrateur), découpage, \n → VK_RETURN, collage.
pub fn inject_text(text: &str, settings: &InjectionSettings) -> InjectOutcome {
    if text.is_empty() {
        return InjectOutcome::Typed { utf16_units: 0 };
    }
    let Some(target) = foreground::foreground_window() else {
        return leave_in_clipboard(text, NotTypedReason::NoWindow, 0, 0);
    };
    let details = foreground::target_details(&target);
    inject_into(text, settings, &target, &details)
}

/// Comme `inject_text`, pour une cible déjà relevée par l'appelant (`app::deliver`).
pub fn inject_into(
    text: &str,
    settings: &InjectionSettings,
    target: &WindowInfo,
    details: &foreground::TargetDetails,
) -> InjectOutcome {
    if text.is_empty() {
        return InjectOutcome::Typed { utf16_units: 0 };
    }
    // 1. Écran verrouillé, invite UAC : rien n'arriverait.
    if !foreground::input_desktop_is_default() {
        return leave_in_clipboard(text, NotTypedReason::SecureDesktop, 0, 0);
    }
    // 2. Ctrl / Alt / Maj / Win enfoncés : les caractères deviendraient des raccourcis.
    if !foreground::wait_modifiers_released(ms(settings.modifier_wait_ms)) {
        return leave_in_clipboard(text, NotTypedReason::ModifiersHeld, 0, 0);
    }
    // 3. Fenêtres où il ne faut pas taper (Sooavoice, barre des tâches, menu, administrateur).
    if let Some(r) = foreground::refuse_reason(
        target,
        details,
        std::process::id(),
        foreground::current_process_elevated(),
    ) {
        return leave_in_clipboard(text, r, 0, 0);
    }
    // 4. Terminal : une phrase pourrait y être exécutée (sauf autorisation explicite).
    if let Some(r) = terminal_refusal(settings, target, details) {
        return leave_in_clipboard(text, r, 0, 0);
    }
    // 5. Terminal autorisé : jamais de fin de ligne ni de tabulation (une phrase dictée ne doit
    //    jamais s'exécuter ni déclencher une complétion toute seule).
    let terminal = foreground::is_terminal(&target.process_name, &details.class);
    let text = if terminal { terminal_safe(text) } else { Cow::Borrowed(text) };
    // 6. Frappe ou collage.
    if use_clipboard(&text, settings) {
        paste(&text, settings, terminal)
    } else {
        type_unicode(&text, settings, target.hwnd)
    }
}

/// Texte pour un terminal : retours à la ligne et tabulations remplacés par une espace (« \r\n »
/// compte pour une). Aucune touche Entrée n'est donc jamais envoyée à un terminal.
pub fn terminal_safe(text: &str) -> Cow<'_, str> {
    if !text.contains(['\n', '\r', '\t']) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.replace("\r\n", " ").replace(['\n', '\r', '\t'], " "))
}

/// Refus « terminal » (`allow_terminals = false`, défaut).
pub fn terminal_refusal(settings: &InjectionSettings, target: &WindowInfo, details: &foreground::TargetDetails) -> Option<NotTypedReason> {
    (!settings.allow_terminals && foreground::is_terminal(&target.process_name, &details.class))
        .then(|| NotTypedReason::Terminal(target.process_name.clone()))
}

/// Commande vocale « Sooa colle » : envoie Ctrl+V pour coller le contenu ACTUEL du presse-papiers,
/// sans le lire ni le modifier. Codes de touches virtuelles (VK_CONTROL + 'V') et non
/// KEYEVENTF_UNICODE : Synergy relaie des touches, pas des caractères Unicode.
///
/// Garde-fous : jamais sur l'écran verrouillé / l'invite UAC, ni avec Ctrl/Alt/Maj/Win enfoncé.
/// Curseur sur Windows (`ActiveScreen::Local`) : mêmes refus que la dictée (fenêtres de
/// Sooavoice, barre des tâches et bureau, menu ouvert, fenêtre administrateur, terminal).
/// Curseur sur une autre machine : JAMAIS de Ctrl+V ici (constaté le 02/11/2026 : Synergy ne
/// relaie pas les frappes simulées, elles arrivent dans la dernière fenêtre active de Windows) ;
/// l'appelant passe par le relais de l'autre machine.
pub fn paste_shortcut(
    screen: &ActiveScreen,
    target: Option<&WindowInfo>,
    details: Option<&foreground::TargetDetails>,
    settings: &InjectionSettings,
) -> Result<(), NotTypedReason> {
    if let ActiveScreen::Remote(name) = screen {
        return Err(NotTypedReason::RemoteNoRelay(name.clone()));
    }
    if !foreground::input_desktop_is_default() {
        return Err(NotTypedReason::SecureDesktop);
    }
    if !foreground::wait_modifiers_released(ms(settings.modifier_wait_ms)) {
        return Err(NotTypedReason::ModifiersHeld);
    }
    {
        let (Some(w), Some(d)) = (target, details) else {
            return Err(NotTypedReason::NoWindow);
        };
        if let Some(r) = foreground::refuse_reason(w, d, std::process::id(), foreground::current_process_elevated()) {
            return Err(r);
        }
        if let Some(r) = terminal_refusal(settings, w, d) {
            return Err(r);
        }
    }
    let terminal = target.zip(details).is_some_and(|(w, d)| foreground::is_terminal(&w.process_name, &d.class));
    let combo = paste_combo(terminal);
    let sent = send(&combo);
    if sent as usize != combo.len() {
        let err = windows::core::Error::from_thread();
        if sent > 0 {
            // Modificateur resté enfoncé (bas envoyé, haut refusé) : on tente de le relâcher.
            let m = if terminal { VK_SHIFT } else { VK_CONTROL };
            send(&[key(m, scan_code(m), KEYEVENTF_KEYUP)]);
        }
        return Err(NotTypedReason::SendInputRefused(format!(
            "{} refusé ({sent}/4) : {}",
            paste_combo_label(terminal),
            err.message()
        )));
    }
    Ok(())
}

/// « Sooa valide » : une touche Entrée réelle (VK_RETURN, sans modificateur) dans la fenêtre au
/// premier plan de CE PC, avec les garde-fous de la dictée (écran verrouillé / UAC, Ctrl/Alt/Maj/
/// Win tenu, fenêtres de Sooavoice, barre des tâches et bureau, menu ouvert, fenêtre
/// administrateur) ; dans un terminal seulement si `allow_terminals` (c'est le moyen voulu de
/// valider une commande, la dictée n'y envoyant jamais d'Entrée).
pub fn enter_key(
    target: Option<&WindowInfo>,
    details: Option<&foreground::TargetDetails>,
    settings: &InjectionSettings,
) -> Result<(), NotTypedReason> {
    erase_guards(target, details, settings)?;
    if let (Some(w), Some(d)) = (target, details)
        && let Some(r) = terminal_refusal(settings, w, d)
    {
        return Err(r);
    }
    let inputs = enter_inputs();
    let sent = send(&inputs);
    if sent as usize != inputs.len() {
        let err = windows::core::Error::from_thread();
        if sent == 1 {
            send(&[key(VK_RETURN, scan_code(VK_RETURN), KEYEVENTF_KEYUP)]);
        }
        return Err(NotTypedReason::SendInputRefused(format!("Entrée refusée ({sent}/2) : {}", err.message())));
    }
    Ok(())
}

/// Entrée enfoncée puis relâchée (code de touche, pas Unicode).
pub(crate) fn enter_inputs() -> Vec<INPUT> {
    let mut v = Vec::with_capacity(2);
    push_vk(&mut v, VK_RETURN);
    v
}

/// « Sooaclean » : garde-fous avant d'effacer dans une fenêtre de CE PC (mêmes refus que la
/// dictée) : écran verrouillé / UAC, Ctrl/Alt/Maj/Win tenu, fenêtres de Sooavoice, barre des
/// tâches et bureau, menu ouvert, fenêtre administrateur ou protégée.
pub fn erase_guards(
    target: Option<&WindowInfo>,
    details: Option<&foreground::TargetDetails>,
    settings: &InjectionSettings,
) -> Result<(), NotTypedReason> {
    if !foreground::input_desktop_is_default() {
        return Err(NotTypedReason::SecureDesktop);
    }
    if !foreground::wait_modifiers_released(ms(settings.modifier_wait_ms)) {
        return Err(NotTypedReason::ModifiersHeld);
    }
    let (Some(w), Some(d)) = (target, details) else {
        return Err(NotTypedReason::NoWindow);
    };
    if let Some(r) = foreground::refuse_reason(w, d, std::process::id(), foreground::current_process_elevated()) {
        return Err(r);
    }
    Ok(())
}

/// Séquence de `n` Retour arrière (codes de touches, pas Unicode) ; `ctrl` : Ctrl+Retour arrière.
pub(crate) fn backspace_inputs(n: usize, ctrl: bool) -> Vec<INPUT> {
    if ctrl {
        return (0..n).flat_map(|_| ctrl_combo(VK_BACK)).collect();
    }
    let mut out = Vec::with_capacity(n * 2);
    for _ in 0..n {
        push_vk(&mut out, VK_BACK);
    }
    out
}

/// Envoie `n` Retour arrière (ou Ctrl+Retour arrière) à `target_hwnd`, par paquets de
/// `chunk_chars` ; avant chaque paquet (le premier compris), s'arrête si Ctrl/Alt/Maj/Win est
/// enfoncé (Ctrl+Retour arrière effacerait des mots, Alt+Retour arrière vaut « Annuler ») ou si la
/// fenêtre active a changé. Chaque paquet part d'un seul bloc (jamais entrelacé avec la frappe de
/// l'utilisateur). Erreur : (Retour arrière certainement envoyés, raison).
pub fn send_backspaces(
    n: usize,
    ctrl: bool,
    target_hwnd: isize,
    settings: &InjectionSettings,
) -> Result<(), (usize, NotTypedReason)> {
    let chunk = (settings.chunk_chars as usize).max(1);
    let mut done = 0usize;
    while done < n {
        let fg = foreground::foreground_window().map(|w| w.hwnd);
        if fg != Some(target_hwnd) {
            return Err((done, NotTypedReason::SendInputRefused("la fenêtre active a changé pendant l'effacement".into())));
        }
        if foreground::modifiers_down() {
            return Err((done, NotTypedReason::ModifiersHeld));
        }
        let k = chunk.min(n - done);
        let inputs = backspace_inputs(k, ctrl);
        let sent = send(&inputs);
        if sent as usize != inputs.len() {
            let err = windows::core::Error::from_thread();
            if ctrl && sent > 0 {
                let sc = scan_code(VK_CONTROL);
                send(&[key(VK_CONTROL, sc, KEYEVENTF_KEYUP)]);
            }
            let why = format!("{sent}/{} Retour arrière acceptés : {}", inputs.len(), err.message());
            return Err((done, NotTypedReason::SendInputRefused(why)));
        }
        done += k;
        if done < n && settings.chunk_delay_ms > 0 {
            std::thread::sleep(ms(settings.chunk_delay_ms));
        }
    }
    Ok(())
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
    plan_chunks_pos(text, chunk_chars).into_iter().map(|c| c.inputs).collect()
}

/// Paquet de frappes avec sa position dans le texte.
pub(crate) struct Chunk {
    pub inputs: Vec<INPUT>,
    /// Octet de `text` où commence le paquet.
    pub start: usize,
    /// Nombre de caractères du texte couverts par le paquet.
    pub chars: usize,
}

pub(crate) fn plan_chunks_pos(text: &str, chunk_chars: usize) -> Vec<Chunk> {
    let chunk_chars = chunk_chars.max(1);
    let mut chunks = Vec::new();
    let mut cur = Vec::new();
    let mut start = 0usize;
    let mut covered = 0usize;
    let mut n = 0usize;
    for (pos, c) in text.char_indices() {
        covered += 1;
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
            chunks.push(Chunk { inputs: std::mem::take(&mut cur), start, chars: covered });
            start = pos + c.len_utf8();
            covered = 0;
            n = 0;
        }
    }
    if !cur.is_empty() {
        chunks.push(Chunk { inputs: cur, start, chars: covered });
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

/// Séquence Maj+Inser (bas, bas, haut, haut ; Inser est une touche étendue) : le collage commun à
/// tous les terminaux Windows (Windows Terminal, console classique, mintty, PuTTY), alors que
/// Ctrl+V n'y colle pas toujours (mintty, PuTTY : non par défaut).
pub(crate) fn shift_insert_combo() -> Vec<INPUT> {
    let (sc_shift, sc_ins) = (scan_code(VK_SHIFT), scan_code(VK_INSERT));
    vec![
        key(VK_SHIFT, sc_shift, KEYBD_EVENT_FLAGS(0)),
        key(VK_INSERT, sc_ins, KEYEVENTF_EXTENDEDKEY),
        key(VK_INSERT, sc_ins, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
        key(VK_SHIFT, sc_shift, KEYEVENTF_KEYUP),
    ]
}

/// Raccourci de collage : Maj+Inser dans un terminal, Ctrl+V ailleurs.
pub(crate) fn paste_combo(terminal: bool) -> Vec<INPUT> {
    if terminal { shift_insert_combo() } else { ctrl_combo(VIRTUAL_KEY(b'V' as u16)) }
}

fn paste_combo_label(terminal: bool) -> &'static str {
    if terminal { "Maj+Inser" } else { "Ctrl+V" }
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

/// Frappe interrompue : ce qui n'est pas parti commence à l'octet `debut`.
struct Interrompue {
    debut: usize,
    tapes: usize,
    raison: NotTypedReason,
}

fn type_unicode(text: &str, settings: &InjectionSettings, target_hwnd: isize) -> InjectOutcome {
    if let Err(i) = frapper(text, settings, target_hwnd) {
        return leave_in_clipboard(&text[i.debut..], i.raison, i.tapes, text.chars().count());
    }
    let utf16_units = text
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
        .map(char::len_utf16)
        .sum();
    InjectOutcome::Typed { utf16_units }
}

/// Texte provisoire (frappe en direct) : tapé sans jamais toucher au presse-papiers ni attendre.
/// L'appelant a vérifié la fenêtre. Erreur : (caractères tapés, raison).
pub fn taper_provisoire(text: &str, settings: &InjectionSettings, target_hwnd: isize) -> Result<(), (usize, NotTypedReason)> {
    frapper(text, settings, target_hwnd).map_err(|i| (i.tapes, i.raison))
}

/// Un texte provisoire peut-il être tapé dans cette fenêtre, là, sans attendre ? Mêmes refus que la
/// dictée, sans message : la phrase finale les dira.
pub fn provisoire_possible(settings: &InjectionSettings, target: &WindowInfo, details: &foreground::TargetDetails) -> bool {
    settings.mode != InjectMode::Clipboard
        && foreground::input_desktop_is_default()
        && !foreground::modifiers_down()
        && foreground::refuse_reason(target, details, std::process::id(), foreground::current_process_elevated()).is_none()
        && terminal_refusal(settings, target, details).is_none()
}

fn frapper(text: &str, settings: &InjectionSettings, target_hwnd: isize) -> Result<(), Interrompue> {
    let chunks = plan_chunks_pos(text, settings.chunk_chars as usize);
    let total = chunks.len();
    let mut typed = 0usize;
    for (i, chunk) in chunks.iter().enumerate() {
        let arret = |raison| Err(Interrompue { debut: chunk.start, tapes: typed, raison });
        if i > 0 {
            // Entre deux paquets : l'utilisateur a pu appuyer sur Ctrl/Alt (les lettres suivantes
            // deviendraient des raccourcis) ou changer de fenêtre. On s'arrête proprement.
            if foreground::modifiers_down() {
                return arret(NotTypedReason::ModifiersHeld);
            }
            let fg = foreground::foreground_window().map(|w| w.hwnd);
            if fg != Some(target_hwnd) {
                return arret(NotTypedReason::SendInputRefused("la fenêtre active a changé pendant la frappe".into()));
            }
        }
        let sent = send(&chunk.inputs);
        if sent as usize != chunk.inputs.len() {
            // SendInput renvoie 0 si l'entrée est bloquée (écran verrouillé, bureau sécurisé).
            // Un paquet accepté en partie : on ne sait pas exactement où la frappe s'est arrêtée,
            // tout le paquet compte comme non tapé.
            let err = windows::core::Error::from_thread();
            let why = format!("{sent}/{} frappes acceptées, paquet {}/{total} : {}", chunk.inputs.len(), i + 1, err.message());
            return arret(NotTypedReason::SendInputRefused(why));
        }
        typed += chunk.chars;
        if i + 1 < total && settings.chunk_delay_ms > 0 {
            std::thread::sleep(ms(settings.chunk_delay_ms));
        }
    }
    Ok(())
}

/// Collage : le texte est proposé en « rendu différé » (WM_RENDERFORMAT), ce qui prouve que la
/// cible l'a lu ; le presse-papiers d'origine n'est restauré qu'APRÈS cette preuve. Sans preuve
/// dans le délai, le texte reste dans le presse-papiers (rien n'est restauré : jamais de risque de
/// coller l'ancien contenu, par exemple un mot de passe, à la place de la phrase).
fn paste(text: &str, settings: &InjectionSettings, terminal: bool) -> InjectOutcome {
    let total = text.chars().count();
    // Sauvegarde best effort : si elle échoue on colle quand même, sans restaurer.
    let saved = clipboard::backup().ok();
    let owner = match clipboard::DelayedText::offer(text) {
        Ok(o) => o,
        Err(e) => {
            return InjectOutcome::NotTyped(NotTyped {
                reason: NotTypedReason::Clipboard(format!("{e:#}")),
                typed_chars: 0,
                total_chars: total,
                in_clipboard: false,
            });
        }
    };
    let combo = paste_combo(terminal);
    owner.arm();
    if send(&combo) as usize != combo.len() {
        let err = windows::core::Error::from_thread();
        let in_clipboard = owner.render_now();
        return InjectOutcome::NotTyped(NotTyped {
            reason: NotTypedReason::SendInputRefused(format!("{} refusé : {}", paste_combo_label(terminal), err.message())),
            typed_chars: 0,
            total_chars: total,
            in_clipboard,
        });
    }
    // Attente de la lecture par la cible (messages pompés sur ce thread).
    let deadline = Instant::now() + PASTE_CONFIRM_TIMEOUT;
    let read = owner.wait_rendered(deadline);
    if !read {
        let in_clipboard = owner.render_now();
        return InjectOutcome::NotTyped(NotTyped {
            reason: NotTypedReason::PasteUnconfirmed,
            typed_chars: 0,
            total_chars: total,
            in_clipboard,
        });
    }
    // La cible a lu : on lui laisse le temps de finir (lectures multiples), puis on restaure,
    // sauf si quelqu'un a écrit dans le presse-papiers entre-temps.
    let seq = clipboard::sequence_number();
    owner.pump_for(ms(settings.paste_restore_delay_ms));
    drop(owner);
    if let Some(saved) = saved {
        let _ = clipboard::restore(saved, Some(seq));
    }
    InjectOutcome::Pasted
}

/// Laisse `text` (la phrase, ou ce qui n'a pas été tapé) dans le presse-papiers, sans
/// restauration : le contenu précédent est remplacé, ce que dit le message de la bulle.
pub fn leave_in_clipboard(text: &str, reason: NotTypedReason, typed_chars: usize, total_chars: usize) -> InjectOutcome {
    let in_clipboard = clipboard::set_text_private(text).is_ok();
    let total_chars = if total_chars == 0 { text.chars().count() } else { total_chars };
    InjectOutcome::NotTyped(NotTyped { reason, typed_chars, total_chars, in_clipboard })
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
    fn terminaux_refuses_par_defaut() {
        let w = WindowInfo { hwnd: 1, pid: 5, process_name: "WindowsTerminal.exe".into(), elevated: Some(false) };
        let d = foreground::TargetDetails { class: "CASCADIA_HOSTING_WINDOW_CLASS".into(), focus: 0, in_menu: false, champ_de_page: false };
        let mut s = InjectionSettings::default();
        assert_eq!(terminal_refusal(&s, &w, &d), Some(NotTypedReason::Terminal("WindowsTerminal.exe".into())));
        s.allow_terminals = true;
        assert_eq!(terminal_refusal(&s, &w, &d), None);
        let n = WindowInfo { process_name: "notepad.exe".into(), ..w };
        let dn = foreground::TargetDetails { class: "Notepad".into(), ..d };
        assert_eq!(terminal_refusal(&InjectionSettings::default(), &n, &dn), None);
    }

    #[test]
    fn retours_arriere() {
        let d = decode(&backspace_inputs(3, false));
        assert_eq!(d.len(), 6);
        for (i, x) in d.iter().enumerate() {
            assert_eq!((x.0, x.2, x.3), (VK_BACK.0, i % 2 == 1, false));
            assert_ne!(x.1, 0);
        }
        let d = decode(&backspace_inputs(2, true));
        let order: Vec<(u16, bool)> = d.iter().map(|x| (x.0, x.2)).collect();
        let one = [(VK_CONTROL.0, false), (VK_BACK.0, false), (VK_BACK.0, true), (VK_CONTROL.0, true)];
        assert_eq!(order, [one, one].concat());
        assert!(backspace_inputs(0, false).is_empty());
    }

    #[test]
    fn combinaison_ctrl_v() {
        let d = decode(&ctrl_combo(VIRTUAL_KEY(b'V' as u16)));
        let order: Vec<(u16, bool)> = d.iter().map(|x| (x.0, x.2)).collect();
        assert_eq!(order, vec![(VK_CONTROL.0, false), (0x56, false), (0x56, true), (VK_CONTROL.0, true)]);
        assert!(d.iter().all(|x| !x.3 && x.1 != 0));
    }

    #[test]
    fn collage_dans_un_terminal() {
        let d = decode(&shift_insert_combo());
        let order: Vec<(u16, bool)> = d.iter().map(|x| (x.0, x.2)).collect();
        assert_eq!(order, vec![(VK_SHIFT.0, false), (VK_INSERT.0, false), (VK_INSERT.0, true), (VK_SHIFT.0, true)]);
        assert_eq!(decode(&paste_combo(false)), decode(&ctrl_combo(VIRTUAL_KEY(b'V' as u16))));
    }

    #[test]
    fn jamais_d_entree_dans_un_terminal() {
        assert_eq!(terminal_safe("ls -la"), "ls -la");
        assert!(matches!(terminal_safe("sans saut"), Cow::Borrowed(_)));
        assert_eq!(terminal_safe("rm -rf /\n"), "rm -rf / ");
        assert_eq!(terminal_safe("un\r\ndeux\rtrois\tquatre"), "un deux trois quatre");
        // Aucune touche Entrée ni Tab dans la séquence tapée.
        let d = decode(&build_inputs(&terminal_safe("ligne 1\nligne 2\t")));
        assert!(d.iter().all(|x| x.0 != VK_RETURN.0 && x.0 != VK_TAB.0), "{d:?}");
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
        // Le presse-papiers de l'utilisateur est sauvegardé et rendu à la fin, quoi qu'il arrive
        // (un échec de frappe y laisserait le texte du test).
        struct Rendre(Option<clipboard::ClipboardBackup>);
        impl Drop for Rendre {
            fn drop(&mut self) {
                if let Some(b) = self.0.take() {
                    let _ = clipboard::restore(b, None);
                }
            }
        }
        let _rendre = Rendre(clipboard::backup().ok());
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

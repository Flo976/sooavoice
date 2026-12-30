//! Fenêtre au premier plan sous X11. `class` : classe de la fenêtre (WM_CLASS) ; `process_name` : nom du
//! processus (/proc/<pid>/comm), coupé à quinze caractères par le noyau.

use std::sync::atomic::Ordering;

use sooavoice_linux::{Fenetre, Session, bureau, est_bureau_distant, est_terminal, fenetres, menu_ouvert, session};

use super::commun::{focus_de_page, raison_de_refus};
pub use super::commun::{CHAMP_DE_PAGE, TargetDetails, wait_modifiers_released};
use super::session::{Ecran, ecran};
use crate::types::{NotTypedReason, WindowInfo};

pub fn foreground_window() -> Option<WindowInfo> {
    let f = bureau()?.fenetre()?;
    Some(WindowInfo { hwnd: f.id as isize, pid: f.pid, process_name: process_name_of(f.pid), elevated: Some(false) })
}

/// Le contrôle qui a le focus n'est pas connu (0) : le suivi des frappes et des clics dit que le curseur a
/// bougé. Seul le champ d'une page de Sooavoice est connu, par la page elle-même.
pub fn target_details(w: &WindowInfo) -> TargetDetails {
    let champ_de_page = w.pid == std::process::id() && CHAMP_DE_PAGE.load(Ordering::Relaxed) == w.hwnd;
    TargetDetails {
        class: class_name(w.hwnd),
        focus: if champ_de_page { focus_de_page() } else { 0 },
        // Illisible : compté comme ouvert.
        in_menu: menu_ouvert() != Some(false),
        champ_de_page,
    }
}

/// "" : illisible.
pub fn class_name(id: isize) -> String {
    let voulue = |f: &Fenetre| f.id as isize == id;
    let devant = bureau().and_then(|b| b.fenetre()).filter(voulue);
    devant.or_else(|| fenetres::titres().into_iter().find(voulue)).map(|f| f.classe).unwrap_or_default()
}

/// Ni classe ni processus : on ne sait pas ce qu'est cette fenêtre. Rien n'y est jamais effacé.
pub(super) fn inconnue(process_name: &str, class: &str) -> bool {
    process_name.is_empty() && class.is_empty()
}

/// Terminal reconnu, ou fenêtre inconnue : dans le doute, une phrase pourrait y être exécutée.
pub fn is_terminal(process_name: &str, class: &str) -> bool {
    inconnue(process_name, class) || est_terminal(&[class, process_name])
}

/// Raison de NE PAS taper dans cette fenêtre ; None : on peut taper. Aucune fenêtre native de Sooavoice ne
/// prend de texte : seuls les champs de ses pages.
pub(super) fn refuse_reason(w: &WindowInfo, d: &TargetDetails) -> Option<NotTypedReason> {
    raison_de_refus(w, d, std::process::id(), &[], || {
        if fenetres::est_du_bureau(w.hwnd as u64) == Some(true) {
            return Some(NotTypedReason::Shell);
        }
        est_bureau_distant(&[&d.class, &w.process_name])
            .then(|| NotTypedReason::SendInputRefused("bureau à distance : la frappe partirait sur l'autre machine".into()))
    })
}

/// Pourquoi rien n'est possible dans cette session, quelle que soit la fenêtre. None : session X11.
pub fn sans_x11() -> Option<String> {
    match session() {
        Session::X11 => None,
        Session::Portail => Some("session Wayland, pas encore prise en charge : ouvrez une session X11 (Xorg)".into()),
        Session::Aucune(e) => Some(e.clone()),
    }
}

/// Raison de ne rien taper nulle part : session sans X11, écran verrouillé ou dans un état inconnu.
pub(super) fn empechement() -> Option<NotTypedReason> {
    if let Some(e) = sans_x11() {
        return Some(NotTypedReason::SendInputRefused(e));
    }
    match ecran() {
        Ecran::Ouvert => None,
        Ecran::Verrouille => Some(NotTypedReason::SecureDesktop),
        Ecran::Inconnu => Some(NotTypedReason::SendInputRefused("impossible de savoir si l'écran est verrouillé : logind ne répond pas".into())),
    }
}

/// Faux : écran verrouillé, autre compte à l'écran, ou état inconnu.
pub fn input_desktop_is_default() -> bool {
    ecran() == Ecran::Ouvert
}

/// Illisibles : comptées comme tenues.
pub fn modifiers_down() -> bool {
    bureau().and_then(|b| b.modificateurs()) != Some(false)
}

/// Droits différents entre fenêtres : propre à Windows.
pub fn current_process_elevated() -> bool {
    false
}

/// "" : illisible.
pub fn process_name_of(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    std::fs::read_to_string(format!("/proc/{pid}/comm")).map(|s| s.trim().to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminaux() {
        for (processus, classe) in [("xterm", "XTerm"), ("gnome-terminal-", ""), ("", "Gnome-terminal"), ("konsole", "konsole"), ("python3", "Guake"), ("kgx", "org.gnome.Console"), ("", "")] {
            assert!(is_terminal(processus, classe), "{processus:?} {classe:?}");
        }
        for (processus, classe) in [("gedit", "Gedit"), ("code", "Code"), ("", "Firefox"), ("soffice.bin", "")] {
            assert!(!is_terminal(processus, classe), "{processus:?} {classe:?}");
        }
    }

    #[test]
    fn processus_lisible() {
        assert!(!process_name_of(std::process::id()).is_empty());
        assert_eq!(process_name_of(0), "");
        assert_eq!(process_name_of(u32::MAX), "");
    }
}

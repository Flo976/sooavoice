//! Fenêtre au premier plan de macOS. `class` : identifiant de l'application (« com.apple.TextEdit »).

use super::commun::{focus_de_page, raison_de_refus};
pub use super::commun::{CHAMP_DE_PAGE, TargetDetails, wait_modifiers_released};
use crate::types::{NotTypedReason, WindowInfo};
use sooavoice_mac::{clavier, fenetre, regles, session};
use std::sync::atomic::Ordering;

pub fn foreground_window() -> Option<WindowInfo> {
    let f = fenetre::au_premier_plan()?;
    Some(WindowInfo { hwnd: f.id, pid: f.pid as u32, process_name: f.nom, elevated: Some(false) })
}

pub fn target_details(w: &WindowInfo) -> TargetDetails {
    let champ_de_page = w.pid == std::process::id() && CHAMP_DE_PAGE.load(Ordering::Relaxed) == w.hwnd;
    let d = fenetre::details(w.pid as i32);
    TargetDetails { class: d.paquet, focus: if champ_de_page { focus_de_page() } else { d.element }, in_menu: d.menu_ouvert, champ_de_page }
}

/// Raison de NE PAS taper dans cette fenêtre ; None : on peut taper. Aucune fenêtre native de Sooavoice ne
/// prend de texte : seuls les champs de ses pages.
pub(super) fn refuse_reason(w: &WindowInfo, d: &TargetDetails) -> Option<NotTypedReason> {
    raison_de_refus(w, d, std::process::id(), &[], || regles::est_du_systeme(&d.class).then_some(NotTypedReason::Shell))
}

pub fn is_terminal(process_name: &str, class: &str) -> bool {
    regles::est_terminal(process_name, class)
}

/// Faux : écran verrouillé, ou autre compte à l'écran.
pub fn input_desktop_is_default() -> bool {
    session::ouverte()
}

pub fn modifiers_down() -> bool {
    clavier::modificateurs()
}

/// Droits différents entre fenêtres : propre à Windows.
pub fn current_process_elevated() -> bool {
    false
}

/// "" : illisible.
pub fn process_name_of(pid: u32) -> String {
    fenetre::nom_du_programme(pid as i32)
}

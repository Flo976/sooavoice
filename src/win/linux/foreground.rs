//! Fenêtre au premier plan : pas encore porté. Chaque réponse est celle qui fait refuser la frappe.

use super::commun::focus_de_page;
pub use super::commun::{CHAMP_DE_PAGE, TargetDetails, wait_modifiers_released};
use crate::types::WindowInfo;

/// Inconnue.
pub fn foreground_window() -> Option<WindowInfo> {
    None
}

/// Seul le champ d'une page de Sooavoice est connu, par la page elle-même.
pub fn target_details(w: &WindowInfo) -> TargetDetails {
    let champ_de_page = w.pid == std::process::id() && CHAMP_DE_PAGE.load(std::sync::atomic::Ordering::Relaxed) == w.hwnd;
    TargetDetails { class: String::new(), focus: if champ_de_page { focus_de_page() } else { 0 }, in_menu: false, champ_de_page }
}

pub fn class_name(_id: isize) -> String {
    String::new()
}

/// Dans le doute, tout est un terminal : rien n'y est tapé, et jamais une fin de ligne.
pub fn is_terminal(_process_name: &str, _class: &str) -> bool {
    true
}

/// Écran verrouillé ou non : inconnu, donc non.
pub fn input_desktop_is_default() -> bool {
    false
}

/// État des touches inconnu : comme si l'une d'elles était tenue.
pub fn modifiers_down() -> bool {
    true
}

/// Droits différents entre fenêtres : propre à Windows.
pub fn current_process_elevated() -> bool {
    false
}

/// "" : illisible.
pub fn process_name_of(_pid: u32) -> String {
    String::new()
}

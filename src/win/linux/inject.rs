//! Frappe dans la fenêtre au premier plan : pas encore porté, tout est refusé.

pub use super::commun::{INPUT_LOCK, leave_in_clipboard, terminal_safe};
use super::foreground::TargetDetails;
use crate::types::{ActiveScreen, InjectOutcome, InjectionSettings, NotTypedReason, WindowInfo};

fn refus() -> NotTypedReason {
    NotTypedReason::SendInputRefused(crate::sys::pas_encore("frappe"))
}

pub fn inject_text(text: &str, _settings: &InjectionSettings) -> InjectOutcome {
    leave_in_clipboard(text, refus(), 0, 0)
}

pub fn inject_into(text: &str, _settings: &InjectionSettings, _target: &WindowInfo, _details: &TargetDetails) -> InjectOutcome {
    leave_in_clipboard(text, refus(), 0, 0)
}

pub fn paste_shortcut(
    _screen: &ActiveScreen,
    _target: Option<&WindowInfo>,
    _details: Option<&TargetDetails>,
    _settings: &InjectionSettings,
) -> Result<(), NotTypedReason> {
    Err(refus())
}

pub fn enter_key(_target: Option<&WindowInfo>, _details: Option<&TargetDetails>, _settings: &InjectionSettings) -> Result<(), NotTypedReason> {
    Err(refus())
}

pub fn erase_guards(_target: Option<&WindowInfo>, _details: Option<&TargetDetails>, _settings: &InjectionSettings) -> Result<(), NotTypedReason> {
    Err(refus())
}

pub fn send_backspaces(_n: usize, _ctrl: bool, _target: isize, _settings: &InjectionSettings) -> Result<(), (usize, NotTypedReason)> {
    Err((0, refus()))
}

pub fn taper_provisoire(_text: &str, _settings: &InjectionSettings, _target: isize) -> Result<(), (usize, NotTypedReason)> {
    Err((0, refus()))
}

pub fn provisoire_possible(_settings: &InjectionSettings, _target: &WindowInfo, _details: &TargetDetails) -> bool {
    false
}

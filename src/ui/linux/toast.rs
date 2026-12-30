//! Bulles : pas encore porté. Le journal dit qu'une bulle manque, jamais son texte (il peut citer une dictée).

use crate::types::{ToastAction, ToastKind};

fn manque(kind: ToastKind) {
    tracing::warn!(genre = ?kind, "{}", crate::sys::pas_encore("bulle"));
}

pub fn show(_text: &str, kind: ToastKind) {
    manque(kind);
}

pub fn show_action(_text: &str, kind: ToastKind, _action: ToastAction) {
    manque(kind);
}

pub fn set_sticky(toast: Option<(&str, ToastKind)>) {
    if let Some((_, kind)) = toast {
        manque(kind);
    }
}

pub fn set_click_through(_on: bool) {}

pub fn close() {}

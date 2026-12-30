//! Dialogues : pas encore porté.

pub use super::commun::{HISTORY_MAX, history_text, validate_replacement, validate_word};
use crate::types::{EventSink, HistoryEntry, HotkeySettings, Replacement};

fn manque() {
    tracing::warn!("{}", crate::sys::pas_encore("dialogue"));
}

pub fn open_add_word(_prefill: Option<&str>, _words: &[String], _sink: EventSink) {
    manque();
}

pub fn open_replacements(_rules: &[Replacement], _sink: EventSink) {
    manque();
}

pub fn open_history(_entries: &[HistoryEntry]) {
    manque();
}

pub fn open_hotkeys(_current: &HotkeySettings, _validate: fn(&str) -> Result<(), String>, _sink: EventSink) {
    manque();
}

pub fn open_pairing(_code: &str, _paired: &[String], _sink: EventSink) {
    manque();
}

// Aucun dialogue ouvert : rien à mettre à jour ni à fermer.
pub fn refresh_words(_words: &[String]) {}
pub fn refresh_replacements(_rules: &[Replacement]) {}
pub fn reponse_remplacement(_ok: bool, _texte: &str) {}
pub fn pairing_status(_text: &str) {}
pub fn close_all() {}

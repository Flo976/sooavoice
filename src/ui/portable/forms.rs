//! Formulaires du mode réunion : pas encore porté.

pub use super::commun::{FormResult, NamingData, NamingResult, NamingSpeaker, VoiceprintRow};
use crate::types::EventSink;

fn manque() {
    tracing::warn!("{}", crate::sys::pas_encore("formulaire de réunion"));
}

/// Faux : l'écran des noms n'est pas ouvert.
pub fn montrer_nommage() -> bool {
    false
}

pub fn open_naming(_d: &NamingData, _sink: EventSink) {
    manque();
}

pub fn open_title(_current: &str, _sink: EventSink) {
    manque();
}

pub fn open_voiceprints(_rows: &[VoiceprintRow], _folder: &str, _sink: EventSink) {
    manque();
}

pub fn close_all() {}

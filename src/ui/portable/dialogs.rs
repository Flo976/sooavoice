//! Dialogues d'origine : sous Linux et macOS, la grande fenêtre contient tout. Chacun y montre sa page.

pub use super::commun::{HISTORY_MAX, history_text, validate_replacement, validate_word};
use super::principale::aller_a;
use crate::types::{EventSink, HistoryEntry, HotkeySettings, Replacement};

/// « Ajouter un mot » : le curseur est dans le champ, avec le texte sélectionné ailleurs s'il y en a un.
pub fn open_add_word(prefill: Option<&str>, _words: &[String], sink: EventSink) {
    aller_a("vocabulaire", "Mots", Some(prefill.unwrap_or_default()), Some(&sink));
}

pub fn open_replacements(_rules: &[Replacement], sink: EventSink) {
    aller_a("vocabulaire", "Remplacements", None, Some(&sink));
}

/// Appelée du seul menu réduit, quand la grande fenêtre ne peut pas s'ouvrir : montrée si elle est là.
pub fn open_history(_entries: &[HistoryEntry]) {
    aller_a("historique", "", None, None);
}

pub fn open_hotkeys(_current: &HotkeySettings, _validate: fn(&str) -> Result<(), String>, sink: EventSink) {
    aller_a("reglages", "Activer ou couper la dictée", None, Some(&sink));
}

/// L'écriture sur un autre ordinateur part de Windows : aucune commande de ces systèmes ne mène ici.
pub fn open_pairing(_code: &str, _paired: &[String], _sink: EventSink) {
    tracing::warn!("association avec un ordinateur Linux : sans objet ici");
}

// La grande fenêtre reçoit les listes et les réponses par l'App : rien de plus à tenir à jour ici.
pub fn refresh_words(_words: &[String]) {}
pub fn refresh_replacements(_rules: &[Replacement]) {}
pub fn reponse_remplacement(_ok: bool, _texte: &str) {}
pub fn pairing_status(_text: &str) {}
pub fn close_all() {}

//! Presse-papiers : pas encore porté.

use anyhow::{Result, bail};

/// Contenu sauvegardé. Sans valeur tant que `backup` n'est pas porté.
#[derive(Debug)]
pub enum ClipboardBackup {}

pub fn sequence_number() -> u32 {
    0
}

pub fn backup() -> Result<ClipboardBackup> {
    bail!(crate::sys::pas_encore("presse-papiers"))
}

pub fn restore(backup: ClipboardBackup, _written_seq: Option<u32>) -> Result<bool> {
    match backup {}
}

pub fn set_text_private(_text: &str) -> Result<u32> {
    bail!(crate::sys::pas_encore("presse-papiers"))
}

pub fn get_text() -> Result<Option<String>> {
    bail!(crate::sys::pas_encore("presse-papiers"))
}

//! Presse-papiers de macOS. Numéro de séquence : `changeCount`, réduit à 32 bits.

use anyhow::{Error, Result};
use sooavoice_mac::presse_papiers as natif;

pub use natif::Sauvegarde as ClipboardBackup;

pub fn sequence_number() -> u32 {
    natif::changements() as u32
}

pub fn backup() -> Result<ClipboardBackup> {
    natif::sauver().map_err(Error::msg)
}

/// Restaure si personne n'a écrit depuis `written_seq` (sinon ne touche à rien et rend Ok(false)).
pub fn restore(backup: ClipboardBackup, written_seq: Option<u32>) -> Result<bool> {
    let compteur = natif::changements();
    if written_seq.is_some_and(|s| s != compteur as u32) {
        return Ok(false);
    }
    natif::rendre(backup, written_seq.map(|_| compteur)).map_err(Error::msg)
}

pub fn set_text_private(text: &str) -> Result<u32> {
    natif::ecrire(text).map(|n| n as u32).map_err(Error::msg)
}

pub fn get_text() -> Result<Option<String>> {
    natif::lire().map_err(Error::msg)
}

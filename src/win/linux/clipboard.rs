//! Presse-papiers (sélection CLIPBOARD de X11, ou protocole du bureau sous Wayland). Le numéro d'une écriture est le nôtre : X11 n'en a pas.

use anyhow::{Error, Result};
use std::sync::Mutex;

use sooavoice_linux::presse_papiers::{self as natif, Offre};

pub use natif::Sauvegarde as ClipboardBackup;

/// Dernier texte écrit par `set_text_private`, et son numéro.
static DERNIERE: Mutex<Option<(u32, Offre)>> = Mutex::new(None);

pub fn backup() -> Result<ClipboardBackup> {
    natif::sauver().map_err(Error::msg)
}

/// Restaure si personne n'a écrit depuis `written_seq` (sinon ne touche à rien et rend Ok(false)).
/// `None` : restaure quoi qu'il y ait.
pub fn restore(backup: ClipboardBackup, written_seq: Option<u32>) -> Result<bool> {
    let seq = match written_seq {
        Some(s) => s,
        None => set_text_private("")?,
    };
    match DERNIERE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some((n, offre)) if *n == seq => backup.rendre(offre).map_err(Error::msg),
        _ => Ok(false),
    }
}

pub fn set_text_private(text: &str) -> Result<u32> {
    let mut derniere = DERNIERE.lock().unwrap_or_else(|e| e.into_inner());
    let offre = natif::offrir(text).map_err(Error::msg)?;
    let n = derniere.as_ref().map_or(1, |d| d.0.wrapping_add(1));
    *derniere = Some((n, offre));
    Ok(n)
}

pub fn get_text() -> Result<Option<String>> {
    natif::lire().map_err(Error::msg)
}

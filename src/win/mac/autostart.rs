//! Démarrage avec la session : pas encore porté.

use anyhow::{Result, bail};

pub use super::commun::RunKeyCheck;

pub fn is_enabled() -> Result<bool> {
    sooavoice_mac::demarrage::actif().map_err(anyhow::Error::msg)
}

pub fn set_enabled(on: bool) -> Result<()> {
    sooavoice_mac::demarrage::regler(on).map_err(anyhow::Error::msg)
}

pub fn refresh_if_missing() -> Result<Option<RunKeyCheck>> {
    bail!(crate::sys::pas_encore("démarrage automatique"))
}

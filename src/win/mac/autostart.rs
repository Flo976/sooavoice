//! Démarrage avec la session (SMAppService).

use anyhow::Result;

pub use super::commun::RunKeyCheck;

pub fn is_enabled() -> Result<bool> {
    sooavoice_mac::demarrage::actif().map_err(anyhow::Error::msg)
}

pub fn set_enabled(on: bool) -> Result<()> {
    sooavoice_mac::demarrage::regler(on).map_err(anyhow::Error::msg)
}

/// macOS suit lui-même l'application déplacée : rien à réécrire.
pub fn refresh_if_missing() -> Result<Option<RunKeyCheck>> {
    Ok(is_enabled()?.then_some(RunKeyCheck::Current))
}

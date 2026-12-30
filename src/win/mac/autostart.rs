//! Démarrage avec la session : pas encore porté.

use anyhow::{Result, bail};

pub use super::commun::RunKeyCheck;

pub fn is_enabled() -> Result<bool> {
    bail!(crate::sys::pas_encore("démarrage automatique"))
}

pub fn set_enabled(_on: bool) -> Result<()> {
    bail!(crate::sys::pas_encore("démarrage automatique"))
}

pub fn refresh_if_missing() -> Result<Option<RunKeyCheck>> {
    bail!(crate::sys::pas_encore("démarrage automatique"))
}

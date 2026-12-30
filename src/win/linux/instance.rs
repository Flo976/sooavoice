//! Instance unique : pas encore porté.

use anyhow::{Result, bail};

/// Sans valeur tant que `acquire` n'est pas porté.
pub enum SingleInstance {}

pub fn acquire(_prevenir: bool) -> Result<Option<SingleInstance>> {
    bail!(crate::sys::pas_encore("instance unique"))
}

/// Faux : aucune instance prévenue.
pub fn ask_running_to_quit() -> bool {
    false
}

pub fn is_running() -> bool {
    false
}

//! Capture du texte sélectionné : pas encore porté.

use anyhow::{Result, bail};
use std::time::Duration;

pub fn capture_selection(_timeout: Duration) -> Result<Option<String>> {
    bail!(crate::sys::pas_encore("capture de la sélection"))
}

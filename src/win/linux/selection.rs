//! Texte sélectionné : sous X11, il est lisible dès qu'il est surligné (sélection PRIMARY). Aucune touche
//! n'est envoyée et le presse-papiers n'est pas touché.

use anyhow::{Error, Result, bail};
use std::time::Duration;

use super::commun::normalize_selection;
use super::foreground;

/// Ok(None) : rien de surligné dans la fenêtre au premier plan.
pub fn capture_selection(_timeout: Duration) -> Result<Option<String>> {
    if let Some(e) = foreground::sans_x11() {
        bail!(e);
    }
    Ok(sooavoice_linux::presse_papiers::selection_primaire().map_err(Error::msg)?.and_then(normalize_selection))
}

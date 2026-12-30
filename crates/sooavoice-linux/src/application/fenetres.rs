//! Fenêtres ouvertes, pour le titre de la réunion.

use super::{bureau, clavier, Fenetre};

/// Fenêtre au premier plan d'abord, puis de l'avant vers l'arrière. Vide hors de X11.
pub fn titres() -> Vec<Fenetre> {
    if bureau().is_none() {
        return Vec::new();
    }
    clavier::x11().as_ref().map(|b| b.fenetres()).unwrap_or_default()
}

/// Cette fenêtre est le fond de l'écran ou un panneau du bureau. None : illisible.
pub fn est_du_bureau(id: u64) -> Option<bool> {
    bureau()?;
    clavier::x11().as_ref().ok()?.est_du_bureau(id)
}

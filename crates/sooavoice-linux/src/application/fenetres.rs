//! Fenêtres ouvertes, pour le titre de la réunion.

use super::{x11_entier, Fenetre};

/// Fenêtre au premier plan d'abord, puis de l'avant vers l'arrière. Vide hors de X11.
pub fn titres() -> Vec<Fenetre> {
    x11_entier().map(|b| b.fenetres()).unwrap_or_default()
}

/// Cette fenêtre est le fond de l'écran ou un panneau du bureau. None : illisible.
pub fn est_du_bureau(id: u64) -> Option<bool> {
    x11_entier()?.est_du_bureau(id)
}

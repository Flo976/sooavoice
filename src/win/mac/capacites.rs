use super::Capacites;
use sooavoice_mac::{Autorisation, accordee, saisies};

/// Relu à chaque appel : une autorisation se donne et se retire pendant que l'application tourne. Les
/// raccourcis (Carbon) et la barre des menus n'en demandent aucune.
pub fn capacites() -> Capacites {
    let accessibilite = accordee(Autorisation::Accessibilite);
    Capacites {
        fenetre_lisible: accessibilite,
        saisies_suivies: saisies::actif(),
        raccourcis_globaux: true,
        champ_lisible: accessibilite,
        icone_notification: true,
    }
}

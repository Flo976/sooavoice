//! Suivi des frappes et des clics de l'utilisateur (`sooavoice_mac::saisies`). Sans l'autorisation
//! « Surveillance de l'entrée », `active` est faux et rien n'est jamais effacé.

use sooavoice_mac::{Autorisation, MainThreadMarker, accordee, demander, fenetre, saisies};

pub fn seq() -> u64 {
    saisies::jonction()
}

pub fn strict_seq() -> u64 {
    saisies::strictes()
}

pub fn clics() -> u64 {
    saisies::clics()
}

pub fn active() -> bool {
    saisies::actif()
}

/// Sans autorisation, elle est demandée, et le suivi commence dès qu'elle est donnée.
pub fn start() {
    if !accordee(Autorisation::SurveillanceEntree) {
        demander(Autorisation::SurveillanceEntree);
    }
    if let Err(e) = saisies::demarrer() {
        tracing::warn!("suivi des frappes : {e}");
    }
}

pub fn restore_foreground_after_menu() {
    if let Some(mtm) = MainThreadMarker::new() {
        fenetre::rendre_la_main(mtm);
    }
}

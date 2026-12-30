use super::Capacites;

/// Rien n'est encore porté : rien n'est promis.
pub fn capacites() -> Capacites {
    Capacites { fenetre_lisible: false, saisies_suivies: false, raccourcis_globaux: false, champ_lisible: false, icone_notification: false }
}

//! Champ qui a le clavier, par l'API AX.

use crate::autorisations::{Autorisation, accordee, saisie_securisee};
use crate::{ax, fenetre, regles};
use objc2::MainThreadMarker;
use objc2_application_services::AXUIElement;
use objc2_core_foundation::CFRetained;

fn actif() -> Option<CFRetained<AXUIElement>> {
    if !accordee(Autorisation::Accessibilite) {
        return None;
    }
    let pid = fenetre::pid_devant()?;
    // Une page de Sooavoice répond par le fil principal : lui poser la question depuis ce fil attendrait
    // pour rien.
    if u32::try_from(pid) == Ok(std::process::id()) && MainThreadMarker::new().is_some() {
        return None;
    }
    ax::element_actif(pid)
}

/// None : nature inconnue, donc refus.
pub fn mot_de_passe() -> Option<bool> {
    nature(&*actif()?)
}

fn nature(e: &AXUIElement) -> Option<bool> {
    let role = ax::chaine(e, "AXRole").ok()??;
    let sous_role = ax::chaine(e, "AXSubrole").ok().map(Option::unwrap_or_default);
    regles::mot_de_passe(&role, sous_role.as_deref(), saisie_securisee())
}

/// Au plus `n` caractères avant le curseur, et s'il y a une sélection. None : illisible, ou mot de passe.
pub fn avant_curseur(n: usize) -> Option<(String, bool)> {
    let e = actif()?;
    if nature(&e) == Some(true) {
        return None;
    }
    let (curseur, selection) = ax::selection(&e)?;
    let (debut, longueur) = regles::plage_avant(curseur, n);
    let unites = if longueur == 0 {
        Vec::new()
    } else if let Some(u) = ax::texte_de_la_plage(&e, debut, longueur).filter(|u| u.len() == longueur) {
        u
    } else {
        // L'application ne sait pas lire une plage : la valeur entière, si elle va jusqu'au curseur.
        ax::chaine_utf16(&e, "AXValue")?.get(debut..debut + longueur)?.to_vec()
    };
    Some((regles::derniers_caracteres(&unites, n)?, selection > 0))
}

/// Texte sélectionné. None : illisible. Some("") : rien de sélectionné.
pub fn selection() -> Option<String> {
    let e = actif()?;
    if nature(&e) == Some(true) {
        return None;
    }
    ax::chaine(&e, "AXSelectedText").ok()?
}

//! Code natif macOS de Sooavoice. Vide sur les autres systèmes.
//!
//! Signatures fixées : d'autres fichiers s'en servent déjà. Tant qu'un service n'est pas porté, il refuse.
#![cfg(target_os = "macos")]

fn pas_encore(quoi: &str) -> String {
    format!("{quoi} : pas encore porté sur ce système")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Autorisation {
    Accessibilite,
    SurveillanceEntree,
    Micro,
}

pub fn accordee(_a: Autorisation) -> bool {
    false
}

/// Montre la demande du système. La réponse se lit par [`accordee`].
pub fn demander(_a: Autorisation) {}

/// Vrai : une application protège sa saisie, on ne tape pas.
pub fn saisie_securisee() -> bool {
    true
}

/// Champ qui a le focus dans le bureau, par l'API AX.
pub mod champ {
    /// None : nature inconnue, donc refus.
    pub fn mot_de_passe() -> Option<bool> {
        None
    }

    /// Au plus `n` caractères avant le curseur, et s'il y a une sélection. None : illisible.
    pub fn avant_curseur(_n: usize) -> Option<(String, bool)> {
        None
    }
}

/// Dialogues et réglages du bureau.
pub mod bureau {
    use super::pas_encore;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// Message suivi de l'arrêt du programme, avant toute boucle d'événements. Erreur : pas montré.
    pub fn erreur_fatale(_message: &str) -> Result<(), String> {
        Err(pas_encore("message d'erreur"))
    }

    /// Oui ou non. Erreur : question pas posée.
    pub fn confirmer(_texte: &str) -> Result<bool, String> {
        Err(pas_encore("question"))
    }

    /// Appelé hors du fil principal, et bloque le sien. Ok(None) : annulé.
    pub fn choisir_dossier(_depart: &Path) -> Result<Option<PathBuf>, String> {
        Err(pas_encore("choix d'un dossier"))
    }

    /// None : illisible.
    pub fn delai_double_clic() -> Option<Duration> {
        None
    }

    /// None : illisible.
    pub fn prefere_sombre() -> Option<bool> {
        None
    }
}

pub mod son {
    pub fn jouer_wav(_octets: Vec<u8>) -> Result<(), String> {
        Err(super::pas_encore("écoute"))
    }

    pub fn arreter() {}
}

/// Démarrage avec la session (SMAppService).
pub mod demarrage {
    pub fn actif() -> Result<bool, String> {
        Err(super::pas_encore("démarrage automatique"))
    }

    pub fn regler(_actif: bool) -> Result<(), String> {
        Err(super::pas_encore("démarrage automatique"))
    }
}

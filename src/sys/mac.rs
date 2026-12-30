//! Services propres à macOS.

pub use super::unix::{fichiers, secret};

pub mod champ {
    use crate::reecriture::Champ;

    /// `focus` ne sert qu'à Windows : ici, le système donne lui-même le champ qui a le focus.
    pub fn mot_de_passe(_focus: isize) -> Option<bool> {
        sooavoice_mac::champ::mot_de_passe()
    }

    pub fn lire(n: usize) -> Option<Champ> {
        sooavoice_mac::champ::avant_curseur(n).map(|(texte, selection)| Champ::AvantCurseur { texte, selection })
    }
}

pub mod son {
    pub use sooavoice_mac::son::arreter;

    pub fn jouer_wav(octets: Vec<u8>) -> anyhow::Result<()> {
        sooavoice_mac::son::jouer_wav(octets).map_err(anyhow::Error::msg)
    }
}

pub mod bureau {
    use super::super::unix::bureau as commun;
    pub use commun::{identite_application, nom_machine, ouvrir, preparer_console, preparer_fil_principal};
    use sooavoice_mac::bureau as natif;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// Toujours écrite aussi sur la sortie d'erreur.
    pub fn erreur_fatale(message: &str) {
        commun::erreur_fatale(message);
        if let Err(e) = natif::erreur_fatale(message) {
            tracing::warn!("{e}");
        }
    }

    /// Question impossible à afficher : refus.
    pub fn confirmer(texte: &str) -> bool {
        natif::confirmer(texte).unwrap_or_else(|e| {
            tracing::warn!("{e} ({texte})");
            false
        })
    }

    pub fn choisir_dossier(_proprietaire: isize, depart: &Path) -> Option<PathBuf> {
        natif::choisir_dossier(depart).unwrap_or_else(|e| {
            tracing::warn!("{e}");
            None
        })
    }

    pub fn delai_double_clic() -> Duration {
        natif::delai_double_clic().unwrap_or_else(commun::delai_double_clic)
    }

    pub fn prefere_sombre() -> bool {
        natif::prefere_sombre().unwrap_or_else(commun::prefere_sombre)
    }
}

pub mod dossiers {
    use anyhow::{Context, Result};
    use std::path::PathBuf;

    /// `~/Library/Application Support`, le même que [`local`].
    pub fn itinerant() -> Result<PathBuf> {
        local()
    }

    pub fn local() -> Result<PathBuf> {
        Ok(maison().context("HOME n'est pas défini")?.join("Library").join("Application Support"))
    }

    fn maison() -> Option<PathBuf> {
        std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
    }

    pub fn itinerant_ou_courant() -> PathBuf {
        local_ou_courant()
    }

    pub fn local_ou_courant() -> PathBuf {
        local().unwrap_or_else(|_| PathBuf::from("."))
    }

    pub fn documents() -> PathBuf {
        maison().unwrap_or_default().join("Documents")
    }
}

pub mod processus {
    pub use super::super::unix::processus::*;

    /// Illisible pour l'instant.
    pub fn ram_libre() -> u64 {
        0
    }
}

pub mod textes {
    pub const CODE: &str = "mac";
    pub const SYSTEME: &str = "macOS";
    pub const COLLER: &str = "Cmd+V";
    pub const ACTION_COLLER: &str = "coller (Cmd+V)";
    pub const AIDE_MICRO: &str = "Le micro par défaut suit le choix fait dans les Réglages Système.";
    pub const MICRO_DEFAUT: &str = "par défaut du système";
    pub const DEMARRER: &str = "Démarrer à l'ouverture de la session";
    pub const DEMARRAGE: &str = "Démarrage à l'ouverture de la session";
    pub const THEME_DU_SYSTEME: &str = "Comme le système";
    pub const AJOUTER_UNE_TOUCHE: &str = "Ajoutez Ctrl, Option ou Cmd.";
    pub const TOUCHE_ENFONCEE: &str = "touche Ctrl, Option, Maj ou Cmd enfoncée";
    pub const ECRAN_VERROUILLE: &str = "écran verrouillé";
    pub const FRAPPE_REFUSEE: &str = "le système a refusé la frappe";
    pub const AUTRE_COMPTE: &str = "autre compte, ou trousseau changé ?";
    pub const SANS_NAVIGATEUR: &str = "La grande fenêtre ne peut pas s'ouvrir sur ce poste. Les réglages sont dans config.toml.";
}

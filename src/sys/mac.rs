//! Services propres à macOS.

pub use super::unix::{bureau, champ, fichiers, secret, son};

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

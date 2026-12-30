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

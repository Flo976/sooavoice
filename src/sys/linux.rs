//! Services propres à Linux.

pub use super::unix::{bureau, fichiers, secret, son};

pub mod champ {
    use crate::reecriture::Champ;

    /// `focus` ne sert qu'à Windows : ici, le système donne lui-même le champ qui a le focus.
    pub fn mot_de_passe(_focus: isize) -> Option<bool> {
        sooavoice_linux::champ::mot_de_passe()
    }

    pub fn lire(n: usize) -> Option<Champ> {
        sooavoice_linux::champ::avant_curseur(n).map(|(texte, selection)| Champ::AvantCurseur { texte, selection })
    }
}

pub mod dossiers {
    use anyhow::{Context, Result};
    use std::path::PathBuf;

    /// `$XDG_CONFIG_HOME`, sinon `~/.config`.
    pub fn itinerant() -> Result<PathBuf> {
        xdg("XDG_CONFIG_HOME", ".config")
    }

    /// `$XDG_DATA_HOME`, sinon `~/.local/share`.
    pub fn local() -> Result<PathBuf> {
        xdg("XDG_DATA_HOME", ".local/share")
    }

    /// La norme XDG fait ignorer un chemin relatif.
    fn xdg(var: &str, repli: &str) -> Result<PathBuf> {
        if let Some(p) = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()) {
            return Ok(p);
        }
        Ok(maison().with_context(|| format!("ni {var} ni HOME ne sont définis"))?.join(repli))
    }

    fn maison() -> Option<PathBuf> {
        std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
    }

    pub fn itinerant_ou_courant() -> PathBuf {
        itinerant().unwrap_or_else(|_| PathBuf::from("."))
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

    /// Mémoire vive libre, en Mio ; 0 si elle est illisible.
    pub fn ram_libre() -> u64 {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("MemAvailable:")?.split_whitespace().next()?.parse::<u64>().ok()))
            .map_or(0, |kio| kio >> 10)
    }
}

pub mod textes {
    pub const CODE: &str = "linux";
    pub const SYSTEME: &str = "Linux";
    pub const COLLER: &str = "Ctrl+V";
    pub const ACTION_COLLER: &str = "coller (Ctrl+V)";
    pub const AIDE_MICRO: &str = "Le micro par défaut suit les réglages du son de votre bureau.";
    pub const MICRO_DEFAUT: &str = "par défaut du système";
    pub const DEMARRER: &str = "Démarrer à l'ouverture de la session";
    pub const DEMARRAGE: &str = "Démarrage à l'ouverture de la session";
    pub const THEME_DU_SYSTEME: &str = "Comme le système";
    pub const AJOUTER_UNE_TOUCHE: &str = "Ajoutez Ctrl, Alt ou Super.";
    pub const TOUCHE_ENFONCEE: &str = "touche Ctrl, Alt, Maj ou Super enfoncée";
    pub const ECRAN_VERROUILLE: &str = "écran verrouillé";
    pub const FRAPPE_REFUSEE: &str = "le système a refusé la frappe";
    pub const AUTRE_COMPTE: &str = "autre compte, ou trousseau changé ?";
    pub const SANS_NAVIGATEUR: &str = "La grande fenêtre ne peut pas s'ouvrir sur ce poste. Les réglages sont dans config.toml.";
}

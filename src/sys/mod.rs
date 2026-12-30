//! Services du système : dossiers, fichiers, secrets, processus, champ actif, son et bureau. Le
//! reste de l'application passe par ici, sans savoir sur quel système il tourne.
//!
//! `win32` : Windows. `unix` : commun à Linux et macOS ; `linux` et `mac` : ce qui leur est propre.
//! Un service pas encore porté rend une erreur, jamais un faux succès.

#[cfg(windows)]
pub(crate) mod win32;
#[cfg(windows)]
use win32 as systeme;

#[cfg(unix)]
mod unix;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as systeme;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as systeme;

pub mod dossiers {
    //! `itinerant` : `%APPDATA%`, `$XDG_CONFIG_HOME` ou Application Support. `local` :
    //! `%LOCALAPPDATA%`, `$XDG_DATA_HOME` ou Application Support. Sans « Sooavoice », et pas créés.
    pub use super::systeme::dossiers::{documents, itinerant, itinerant_ou_courant, local, local_ou_courant};
}

pub mod fichiers {
    pub use super::systeme::fichiers::{en_ligne, sha256};
}

pub mod secret {
    /// Ce que le secret protège : chaque usage a son sceau, un secret ne s'ouvre pas pour un autre.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Usage {
        Relais,
        Empreintes,
    }
    #[cfg(unix)]
    pub use super::systeme::secret::fil_de_l_interface;
    pub use super::systeme::secret::{ouvrir, proteger};
}

pub mod processus {
    pub use super::systeme::processus::{
        LienEnfants, bibliotheque_chargeable, charger_bibliotheque, detache, nom_exe, ram_libre, sans_fenetre, vivant,
    };
    #[cfg(unix)]
    pub use super::systeme::processus::{GARDIEN, gardien};
}

pub mod champ {
    //! `mot_de_passe` : None quand la nature du champ est inconnue, donc refus. `lire` : au plus `n`
    //! caractères avant le curseur, ou la valeur entière.
    pub use super::systeme::champ::{lire, mot_de_passe};
}

pub mod son {
    pub use super::systeme::son::{arreter, jouer_wav};
}

pub mod bureau {
    pub use super::systeme::bureau::{
        choisir_dossier, confirmer, delai_double_clic, erreur_fatale, identite_application, nom_machine, ouvrir, prefere_sombre,
        preparer_console, preparer_fil_principal,
    };
    #[cfg(not(windows))]
    pub use super::systeme::bureau::refuser_les_questions;
}

pub mod textes {
    //! Phrases qui nomment le système ou ses touches. Les mêmes constantes partout.
    //! - `CODE` : Pour la page et les échanges avec un autre ordinateur : « windows », « linux » ou « mac ».
    //! - `COLLER` : Raccourci « coller ».
    //! - `MICRO_DEFAUT` : Suit « Micro : » ou le nom du micro.
    //! - `AJOUTER_UNE_TOUCHE` : Raccourci saisi sans touche de modification.
    //! - `FRAPPE_REFUSEE` : Suivi de la raison, entre parenthèses.
    //! - `DOCUMENTS` : Où est le dossier « Sooavoice » des réunions et des rapports.
    //! - `SANS_NAVIGATEUR` : Le navigateur embarqué manque.
    pub use super::systeme::textes::*;
}

#[cfg(unix)]
pub(crate) fn pas_encore(quoi: &str) -> String {
    format!("{quoi} : pas encore porté sur ce système")
}

//! Code natif macOS de Sooavoice. Sur les autres systèmes, il ne reste que les règles sans appel au
//! système ([`touches`] et [`regles`]) : elles s'essaient partout.
//!
//! D'autres fichiers se servent déjà de `accordee`, `demander`, `saisie_securisee`, `champ`, `bureau`,
//! `son` et `demarrage` : leurs signatures sont fixées. Un service impossible rend une erreur, jamais
//! un faux succès.
//!
//! Fils : `panneau`, `menu`, `bulle` et `session::Suivi` vivent sur le fil principal. Le reste s'appelle de
//! partout ; `son` et `bureau::choisir_dossier` y passent d'eux-mêmes.

pub mod regles;
pub mod touches;

#[cfg(target_os = "macos")]
mod autorisations;
#[cfg(target_os = "macos")]
mod ax;
#[cfg(target_os = "macos")]
pub mod bulle;
#[cfg(target_os = "macos")]
pub mod bureau;
#[cfg(target_os = "macos")]
pub mod champ;
#[cfg(target_os = "macos")]
pub mod clavier;
#[cfg(target_os = "macos")]
pub mod demarrage;
#[cfg(target_os = "macos")]
pub mod fenetre;
#[cfg(target_os = "macos")]
mod fil;
#[cfg(target_os = "macos")]
pub mod menu;
#[cfg(target_os = "macos")]
pub mod panneau;
#[cfg(target_os = "macos")]
pub mod presse_papiers;
#[cfg(target_os = "macos")]
pub mod saisies;
#[cfg(target_os = "macos")]
pub mod session;
#[cfg(target_os = "macos")]
pub mod son;

#[cfg(target_os = "macos")]
pub use autorisations::{Autorisation, accordee, demander, saisie_securisee};
/// Preuve qu'on est sur le fil principal : `MainThreadMarker::new()` rend None ailleurs.
#[cfg(target_os = "macos")]
pub use objc2::MainThreadMarker;

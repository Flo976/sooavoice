//! Code natif Linux de Sooavoice. Vide sur les autres systèmes.
//!
//! Avec la fonction « application » : ce que l'application appelle. Signatures fixées, d'autres fichiers
//! s'en servent déjà ; tant qu'un service n'est pas porté, il refuse. Sans elle : seulement ce que le
//! relais partage.
#![cfg(target_os = "linux")]

#[cfg(feature = "application")]
mod application;
#[cfg(feature = "application")]
pub use application::*;

//! Lancement en administrateur : propre à Windows.

pub use super::commun::demande_la_fenetre;

/// Rien à relayer : ce processus continue.
pub fn relayer(_args: &[String]) -> bool {
    false
}

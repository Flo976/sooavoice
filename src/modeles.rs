//! Modèles hors de Windows, où l'installateur ne les télécharge pas : `sooavoice modeles`. Pas encore porté.

/// Options de la sous-commande.
#[derive(clap::Args)]
pub struct Arguments {}

/// Rend le code de sortie.
pub fn commande(_a: Arguments) -> anyhow::Result<i32> {
    anyhow::bail!(crate::sys::pas_encore("téléchargement des modèles"))
}

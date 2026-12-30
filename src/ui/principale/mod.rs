//! Grande fenêtre « Sooavoice » : une page embarquée dans l'exécutable, affichée par WebView2.
//!
//! - `cadre` : taille, place et couleurs ; `fenetre` : la fenêtre Win32 (classe `SooavoiceMain`) ;
//!   `webview` : le navigateur, ses verrous ; `fichiers` : la page, servie en mémoire ; `pont` : les messages, validés ;
//!   `etat` : ce qui est affiché ; `donnees` : les listes, envoyées à part.
//! - La page demande une valeur, l'App l'applique et répond par l'état réel. Les rappels du
//!   navigateur ne touchent jamais l'App : ils envoient un [`Evenement`].
//! - La même page sert à la petite fenêtre de fin de réunion ([`Genre::Fin`]).
//! - Fermer détruit la fenêtre et le navigateur (rien ne reste en mémoire).
//! - Sans WebView2, l'App le dit et ses dialogues habituels sont sous « Réglages » dans le menu de l'icône.

mod cadre;
pub mod donnees;
pub mod etat;
mod fichiers;
#[cfg(windows)]
mod fenetre;
#[cfg(not(windows))]
#[path = "../portable/fenetre.rs"]
mod fenetre;
/// Navigateur de Linux et de macOS, pour toutes les pages.
#[cfg(not(windows))]
#[path = "../portable/navigateur.rs"]
pub(in crate::ui) mod navigateur;
pub mod pont;
pub mod resume;
#[cfg(windows)]
mod webview;

#[cfg(windows)]
pub use cadre::CLASSE;
pub use cadre::{Genre, Place};
#[cfg(not(windows))]
pub use navigateur::version_installee;
/// Montre un endroit de la grande fenêtre.
#[cfg(not(windows))]
pub(in crate::ui) use fenetre::aller_a;
pub use fenetre::{Fenetre, prevenir_du_theme};
#[cfg(windows)]
pub use webview::version_installee;

/// Ce que la fenêtre envoie à l'App.
#[derive(Debug, Clone, PartialEq)]
pub enum Evenement {
    /// La page est chargée et attend l'état.
    Prete,
    Demande { id: u64, quoi: pont::Demande },
    /// La page montre une autre rubrique.
    Vue(pont::Vue),
    /// Réponse d'un travail fait sur un autre fil (copie, lecture d'un compte rendu).
    Reponse { id: u64, ok: bool, texte: String },
    /// Liste lue sur un autre fil, prête pour la page (`pont::donnees`).
    Donnees(String),
    /// Réunions où il reste des mots à vérifier, relues sur un autre fil.
    Restes(Vec<crate::meeting::mots::Reste>),
    /// Remplacement contrôlé sur un autre fil : ce qui le rend risqué, s'il l'est. Sans `id`, il vient
    /// du dialogue « Remplacements ».
    Controle { id: Option<u64>, mot: Option<String>, regle: crate::types::Replacement, risque: Option<String> },
    /// Dossier choisi pour les réunions (None : annulé).
    DossierChoisi { id: u64, dossier: Option<std::path::PathBuf> },
    /// Windows a pu changer de thème.
    ThemeWindows,
    /// L'utilisateur ferme la fenêtre.
    Fermee,
    /// Le navigateur n'a pas pu s'ouvrir, ou s'est arrêté.
    Panne(String),
}

#[cfg(all(test, windows))]
mod essais;
#[cfg(all(test, target_os = "linux"))]
#[path = "../portable/essais.rs"]
mod essais;

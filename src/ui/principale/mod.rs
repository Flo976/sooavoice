//! Grande fenêtre « Sooavoice » : une page embarquée dans l'exécutable, affichée par WebView2.
//!
//! - `fenetre` : la fenêtre Win32 (classe `SooavoiceMain`) ; `webview` : le navigateur, la page
//!   servie en mémoire, ses verrous ; `pont` : les messages, validés ; `etat` : ce qui est affiché.
//! - La page demande une valeur, l'App l'applique et répond par l'état réel. Les rappels du
//!   navigateur ne touchent jamais l'App : ils envoient un [`Evenement`].
//! - Fermer détruit la fenêtre et le navigateur (rien ne reste en mémoire).
//! - Sans WebView2, l'App le dit et ses dialogues habituels restent dans le menu de l'icône.

pub mod etat;
mod fenetre;
pub mod pont;
mod webview;

pub use fenetre::{CLASSE, Fenetre, prevenir_du_theme};
pub use webview::version_installee;

/// Ce que la fenêtre envoie à l'App.
#[derive(Debug, Clone, PartialEq)]
pub enum Evenement {
    /// La page est chargée et attend l'état.
    Prete,
    Demande { id: u64, quoi: pont::Demande },
    /// Réponse d'un travail fait sur un autre fil (copie).
    Reponse { id: u64, ok: bool, texte: String },
    /// Windows a pu changer de thème.
    ThemeWindows,
    /// L'utilisateur ferme la fenêtre.
    Fermee,
    /// Le navigateur n'a pas pu s'ouvrir, ou s'est arrêté.
    Panne(String),
}

#[cfg(test)]
mod essais;

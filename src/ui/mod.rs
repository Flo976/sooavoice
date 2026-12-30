//! Interface : icône de notification, bouton flottant, bulles, dialogues, boucle de messages.
//! Tout ce module s'exécute sur le thread principal (fenêtres liées à leur thread).
//! Code Windows à la racine ; `portable/` pour les autres systèmes, `linux/` et `mac/` pour ce qui les
//! distingue ; `commun` ne dépend d'aucun système.
//! Dépendances : `types` uniquement (plus `config`/`history` pour « Ouvrir le dossier »).

pub mod commun;
pub mod icons;
pub mod principale;
pub mod theme;
pub mod tray;
/// Dessin GDI.
#[cfg(windows)]
pub mod paint;

#[cfg(windows)]
pub mod dialogs;
#[cfg(not(windows))]
#[path = "portable/dialogs.rs"]
pub mod dialogs;

#[cfg(windows)]
pub mod forms;
#[cfg(not(windows))]
#[path = "portable/forms.rs"]
pub mod forms;

#[cfg(windows)]
pub mod meeting_window;
#[cfg(not(windows))]
#[path = "portable/meeting_window.rs"]
pub mod meeting_window;

#[cfg(windows)]
pub mod msgloop;
#[cfg(not(windows))]
#[path = "portable/msgloop.rs"]
pub mod msgloop;

#[cfg(windows)]
pub mod float;
#[cfg(target_os = "linux")]
#[path = "linux/float.rs"]
pub mod float;
#[cfg(target_os = "macos")]
#[path = "mac/float.rs"]
pub mod float;

#[cfg(windows)]
pub mod toast;
#[cfg(target_os = "linux")]
#[path = "linux/toast.rs"]
pub mod toast;
#[cfg(target_os = "macos")]
#[path = "mac/toast.rs"]
pub mod toast;

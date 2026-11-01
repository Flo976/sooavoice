//! Interface : icône de notification, bouton flottant, bulles, dialogues, boucle de messages.
//! Tout ce module s'exécute sur le thread principal (fenêtres Win32 liées à leur thread).
//! Dépendances : `types` uniquement (plus `config`/`history` pour « Ouvrir le dossier »).

pub mod dialogs;
pub mod float;
pub mod icons;
pub mod msgloop;
pub mod toast;
pub mod tray;

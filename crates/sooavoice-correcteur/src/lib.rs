//! Correcteur automatique local de Sooavoice (contrat : docs/superpowers/specs/2026-12-21-correcteur-design.md).
//!
//! - [`garde`] : le gardien du sens. Le modèle propose, le gardien décide (§2).
//! - [`passe`] : la passe sans modèle (remplacements, vocabulaire, hésitations, doublons).
//! - [`phrases`] : découpe en phrases, pour corriger phrase par phrase et recoller à l'identique.
//! - [`llama`] : client du modèle local (llama-server lancé en sous-processus, ou Ollama) et
//!   chaîne complète [`corriger_texte`].
//! - [`resume`] : résumé d'une réunion par le même modèle, et son propre gardien.
//!
//! Seul [`llama`] fait des entrées-sorties (réseau local, processus) ; le reste est pur.

pub mod garde;
pub mod llama;
pub mod passe;
pub mod phrases;
pub mod resume;

mod jetons;
mod lexique;

pub use garde::{invariants_de_sens, verifier, Dictionnaire, DictionnaireListe, Edition, Origine, TypeEdition, Verdict, Vocab};
pub use llama::{corriger_texte, corriger_une, Client, ConfigServeur, DetailPhrase, Issue};
pub use passe::passe;
pub use phrases::{decouper, recoller, Phrase};

//! Résumé d'une réunion par le modèle local du correcteur, sans rien inventer.
//!
//! - [`redaction`] : la réunion est lue par morceaux (coupés entre deux prises de parole), le modèle
//!   relève ce qui y est dit en citant ses passages, chaque décision, action et question est relue
//!   avec ce qui la suit, puis quelques phrases de synthèse sont écrites à partir de ces relevés.
//! - [`garde`] : le gardien. Il retire ce que les passages cités ne disent pas.
//! - [`banc`] : mesure sur des réunions inventées (`testdata/resume`).
//!
//! Le texte de la réunion est une donnée : il n'arrive au modèle que dans des lignes numérotées, la
//! réponse est contrainte par un schéma, et rien n'en sort sans passer par le gardien.

pub mod banc;
pub mod garde;
pub mod redaction;

pub use redaction::{rediger, Erreur, Modele, Reglages, Suivi};

use serde::{Deserialize, Serialize};

/// Une prise de parole : un segment de la transcription.
#[derive(Debug, Clone, PartialEq)]
pub struct Replique {
    pub qui: String,
    pub texte: String,
}

/// Une phrase du résumé et les passages qui la prouvent (numéros de segments, à partir de 0).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Element {
    pub texte: String,
    pub passages: Vec<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Action {
    pub texte: String,
    /// None : la réunion ne dit pas clairement qui s'en charge.
    pub personne: Option<String>,
    /// Mots de la réunion ; None : aucune échéance dite.
    pub echeance: Option<String>,
    pub passages: Vec<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Resume {
    /// Quelques phrases.
    pub resume: Vec<Element>,
    pub points: Vec<Element>,
    pub decisions: Vec<Element>,
    pub actions: Vec<Action>,
    pub questions: Vec<Element>,
}

impl Resume {
    pub fn est_vide(&self) -> bool {
        self.resume.is_empty() && self.points.is_empty() && self.decisions.is_empty() && self.actions.is_empty() && self.questions.is_empty()
    }
}

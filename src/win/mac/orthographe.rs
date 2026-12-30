//! Dictionnaire du français : pas encore porté. Le correcteur travaille en mode coupé.

use std::sync::Arc;

pub use super::commun::Absent;

/// Sans valeur tant que `francais` n'est pas porté.
pub enum Orthographe {}

impl sooavoice_correcteur::Dictionnaire for Orthographe {
    fn est_francais(&self, _: &str) -> Option<bool> {
        match *self {}
    }
}

/// Le même dictionnaire, pour un long texte lu en arrière-plan.
pub struct Patient(Arc<Orthographe>);

impl Patient {
    pub fn new(dictionnaire: Arc<Orthographe>) -> Self {
        Self(dictionnaire)
    }
}

impl sooavoice_correcteur::Dictionnaire for Patient {
    fn est_francais(&self, mot: &str) -> Option<bool> {
        self.0.est_francais(mot)
    }
}

pub fn francais() -> Option<Arc<Orthographe>> {
    None
}

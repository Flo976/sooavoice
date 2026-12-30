//! Grande fenêtre : pas encore porté.

use super::etat::Etat;
use super::{Genre, Place};
use crate::types::EventSink;
use anyhow::{Result, bail};
use std::path::Path;

/// Sans valeur tant que `ouvrir` n'est pas porté.
pub enum Fenetre {}

impl Fenetre {
    pub fn ouvrir(_genre: Genre, _place: Option<Place>, _dossier: &Path, _sink: EventSink) -> Result<Self> {
        bail!(crate::sys::pas_encore("grande fenêtre"))
    }

    pub fn devant(&self) {
        match *self {}
    }

    pub fn place(&self) -> Place {
        match *self {}
    }

    pub fn montrer(&self, _e: &Etat) {
        match *self {}
    }

    pub fn repondre(&self, _id: u64, _ok: bool, _texte: &str) {
        match *self {}
    }

    pub fn donner(&self, _message: &str) {
        match *self {}
    }

    /// Fenêtre propriétaire d'un dialogue du système.
    pub fn id(&self) -> isize {
        match *self {}
    }
}

/// Aucune page ne peut encore s'afficher.
pub fn version_installee() -> Option<String> {
    None
}

pub fn prevenir_du_theme() {}

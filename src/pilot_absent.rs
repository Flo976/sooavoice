//! Façade du mode pilote hors de Windows, où il n'existe pas : son verrou de sécurité classe des commandes
//! Windows et ne protégerait rien ailleurs. Seulement ce que le code commun appelle encore.
//! [`PilotHandle`] n'a pas de valeur : `Option<PilotHandle>` vaut toujours None, le compilateur le garantit.

#![allow(dead_code)] // champs écrits par le code commun, lus par le seul vrai pilote

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use crate::types::{BackendKind, EventSink};

#[derive(Clone)]
pub enum PilotHandle {}

impl PilotHandle {
    pub fn accord_ouvert(&self) -> bool {
        match *self {}
    }
    pub fn accord_ouvert_avant(&self, _debut_parole: Instant) -> bool {
        match *self {}
    }
    pub fn mot_d_accord(&self, _text: &str) -> bool {
        match *self {}
    }
    pub fn question_confiee(&self, _id: u64, _question: u64, _consigne: u64) {
        match *self {}
    }
    pub fn question_muette(&self, _id: u64) {
        match *self {}
    }
    pub fn set_voix_possible(&self, _on: bool) {
        match *self {}
    }
    pub fn set_sans_touche(&self, _on: bool) {
        match *self {}
    }
    pub fn utterance(&self, _u: Utterance) {
        match *self {}
    }
    pub fn set_active(&self, _on: bool) {
        match *self {}
    }
    pub fn set_active_since(&self, _on: bool, _first_segment: u64) {
        match *self {}
    }
    pub fn is_control_word(&self, _text: &str) -> bool {
        match *self {}
    }
    pub fn is_stop_word(&self, _text: &str) -> bool {
        match *self {}
    }
    pub fn stop_task(&self, _why: &'static str) {
        match *self {}
    }
    pub fn check_model(&self) {
        match *self {}
    }
    pub fn task_active(&self) -> bool {
        match *self {}
    }
    pub fn shutdown(&self) {
        match *self {}
    }
}

/// Mêmes champs que sous Windows.
pub struct Utterance {
    pub segment_id: u64,
    pub text: String,
    pub detected_at: Instant,
    pub backend: BackendKind,
    pub forced_cut: bool,
    pub ptt: bool,
    pub origine: Origine,
    pub speech_end_at: Instant,
    pub transcribed_at: Instant,
    pub audio_ms: u32,
    pub inference_ms: u32,
}

pub enum Origine {
    Micro,
}

/// Toujours None.
pub fn demarrer_pilote(
    _cfg: &crate::config::Config,
    _local: &Path,
    _history: &Arc<crate::history::History>,
    _sink: &EventSink,
    _geste: impl Fn(bool, Option<&str>) -> Result<(), String> + Send + Sync + 'static,
) -> Option<PilotHandle> {
    None
}

/// Aucune trace à supprimer : aucune tâche n'a pu en laisser.
pub fn purge_runs(_dir: &Path, _days: u32) -> usize {
    0
}

pub mod canal {
    use super::PilotHandle;

    pub fn observer(pilot: &PilotHandle, _ev: &crate::types::AppEvent) {
        match *pilot {}
    }

    pub fn voix_observee(pilot: &PilotHandle, _texte: &str, _numero: Option<u64>, _lecture: bool) {
        match *pilot {}
    }
}

pub mod parole {
    /// Rien n'est dit : la lecture à voix haute dépend du pilote.
    pub fn dits(_reponse: &str) -> Vec<String> {
        Vec::new()
    }
}

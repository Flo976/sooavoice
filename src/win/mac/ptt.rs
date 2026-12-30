//! Touche du pilote : le pilote n'existe que sous Windows. Le nom enregistré reste lisible.

pub use super::commun::{DEFAULT_KEY, noms, parse_key};
use crate::types::EventSink;

/// Sans valeur possible.
pub struct PttKey {
    pub label: String,
    _jamais: std::convert::Infallible,
}

impl PttKey {
    pub fn spawn(_name: &str, _sink: EventSink) -> anyhow::Result<Self> {
        anyhow::bail!("le mode pilote n'existe que sous Windows")
    }
}

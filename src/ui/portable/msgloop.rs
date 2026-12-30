//! Boucle d'événements du thread principal : pas encore porté.

use anyhow::{Result, bail};
use std::sync::Arc;

/// Sans valeur tant que `create` n'est pas porté.
pub enum MsgWindow {}

impl MsgWindow {
    pub fn create() -> Result<Self> {
        bail!(crate::sys::pas_encore("boucle d'événements"))
    }

    pub fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        match *self {}
    }

    pub fn on_second_instance(&self, _f: Box<dyn Fn()>) {
        match *self {}
    }
}

/// Rend le code de sortie : 1, une erreur.
pub fn run(_on_wake: &mut dyn FnMut(), _on_tick: &mut dyn FnMut()) -> i32 {
    tracing::error!("{}", crate::sys::pas_encore("boucle d'événements"));
    1
}

pub fn quit() {}

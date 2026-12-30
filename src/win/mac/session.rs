//! Verrouillage et fin de session : pas encore porté.

use anyhow::{Result, bail};

/// Sans valeur tant que `create` n'est pas porté.
pub enum SessionWindow {}

impl SessionWindow {
    pub fn create(_on_lock: Box<dyn Fn(bool)>) -> Result<Self> {
        bail!(crate::sys::pas_encore("suivi de la session"))
    }

    pub fn on_end_session(&self, _f: Box<dyn Fn()>) {
        match *self {}
    }
}

//! Verrouillage et fin de session de macOS. Fil principal.

use anyhow::{Context, Result};
use sooavoice_mac::MainThreadMarker;
use sooavoice_mac::session::Suivi;
use std::cell::RefCell;
use std::rc::Rc;

type Fin = Rc<RefCell<Option<Box<dyn Fn()>>>>;

/// Le nom vient de Windows : ici, un suivi d'annonces, sans fenêtre.
pub struct SessionWindow {
    _suivi: Suivi,
    fin: Fin,
}

impl SessionWindow {
    pub fn create(on_lock: Box<dyn Fn(bool)>) -> Result<Self> {
        let mtm = MainThreadMarker::new().context("suivi de la session hors du fil principal")?;
        let fin: Fin = Rc::default();
        let f = fin.clone();
        let a_la_fin = Box::new(move || {
            let prise = f.borrow_mut().take();
            if let Some(f) = prise {
                f();
            }
        });
        Ok(Self { _suivi: Suivi::demarrer(on_lock, a_la_fin, mtm), fin })
    }

    /// Appelé juste avant l'arrêt : Quitter (menu, Dock), fermeture de session, extinction.
    pub fn on_end_session(&self, f: Box<dyn Fn()>) {
        *self.fin.borrow_mut() = Some(f);
    }
}

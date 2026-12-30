//! Passage par le fil principal, seul à pouvoir montrer une fenêtre.

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_foundation::{NSOperationQueue, NSRunLoop, NSRunLoopCommonModes, NSTimer};
use std::cell::RefCell;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// Exécute `f` sur le fil principal et attend sa réponse. Si `f` n'a pas commencé après `attente`, elle est
/// retirée et ne s'exécutera jamais. Une fois commencée, elle prend le temps qu'il lui faut.
pub fn sur_le_principal<R: Send + 'static>(
    attente: Duration,
    f: impl FnOnce(MainThreadMarker) -> R + Send + 'static,
) -> Result<R, String> {
    if let Some(mtm) = MainThreadMarker::new() {
        return Ok(f(mtm));
    }
    let travail = Arc::new(Mutex::new(Some(f)));
    let (envoi, reponse) = mpsc::channel();
    let t = travail.clone();
    let bloc = RcBlock::new(move || {
        let Some(mtm) = MainThreadMarker::new() else { return };
        // Le verrou est rendu avant l'appel : il ne protège que la prise du travail.
        let pris = t.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(f) = pris {
            let _ = envoi.send(f(mtm));
        }
    });
    // SAFETY : le bloc ne contient que des valeurs Send.
    unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&bloc) };
    drop(bloc);
    match reponse.recv_timeout(attente) {
        Ok(r) => Ok(r),
        Err(_) => {
            let retire = travail.lock().unwrap_or_else(|e| e.into_inner()).take().is_some();
            if retire {
                return Err("le fil principal ne répond pas".into());
            }
            reponse.recv().map_err(|_| "opération interrompue sur le fil principal".to_string())
        }
    }
}

/// Action différée sur le fil principal, annulée à l'abandon de cette valeur.
pub struct Minuterie(Retained<NSTimer>);

impl Minuterie {
    /// L'action peut abandonner la minuterie qui l'a lancée.
    pub fn lancer(delai: Duration, action: Box<dyn FnOnce()>, _mtm: MainThreadMarker) -> Self {
        let action = RefCell::new(Some(action));
        let bloc = RcBlock::new(move |_: NonNull<NSTimer>| {
            let prise = action.borrow_mut().take();
            if let Some(f) = prise {
                f();
            }
        });
        // SAFETY : créée, déclenchée et annulée sur le fil principal. Modes communs : elle part aussi
        // pendant qu'un menu est ouvert.
        unsafe {
            let m = NSTimer::timerWithTimeInterval_repeats_block(delai.as_secs_f64(), false, &bloc);
            NSRunLoop::mainRunLoop().addTimer_forMode(&m, NSRunLoopCommonModes);
            Self(m)
        }
    }
}

/// Exécute `f` au prochain tour de la boucle principale, hors du rappel en cours : elle peut y ouvrir un
/// menu ou un dialogue sans retenir les autres événements. Pas la file principale du système : elle
/// s'arrête tant qu'un de ses blocs n'a pas fini.
pub fn plus_tard(f: Box<dyn FnOnce()>, mtm: MainThreadMarker) {
    // Oubliée, pas annulée : la boucle garde la minuterie jusqu'à son déclenchement.
    std::mem::forget(Minuterie::lancer(Duration::ZERO, f, mtm));
}

impl Drop for Minuterie {
    fn drop(&mut self) {
        self.0.invalidate();
    }
}

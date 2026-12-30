//! Verrouillage de l'écran et fin de session, par logind et l'économiseur d'écran. Le suivi tourne sur ses
//! propres fils ; les rappels de l'application s'exécutent sur le fil principal, dans la boucle GTK.

use anyhow::{Context, Result};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Once, mpsc};
use std::time::Duration;

use gtk::glib;
use sooavoice_linux::session_bureau;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Ecran {
    /// Pas encore lu, ou logind absent : rien n'est tapé.
    Inconnu,
    Ouvert,
    Verrouille,
}

static ECRAN: AtomicU8 = AtomicU8::new(Ecran::Inconnu as u8);
/// Tentative de suivi en cours : une ancienne, qui répondrait enfin, n'a plus la parole.
static TENTATIVE: AtomicU32 = AtomicU32::new(0);

/// L'arrêt du poste attend au plus cinq secondes d'ordinaire ; au-delà, il n'attend plus personne.
const FIN_MAX: Duration = Duration::from_secs(30);
const ENTRE_TENTATIVES: Duration = Duration::from_secs(15);

#[derive(Default)]
struct Rappels {
    verrou: Option<Rc<dyn Fn(bool)>>,
    /// Faux : l'application est occupée, à redemander.
    fin: Option<Rc<dyn Fn() -> bool>>,
}

thread_local! {
    /// Sur le fil principal seulement.
    static RAPPELS: RefCell<Rappels> = RefCell::default();
}

pub fn ecran() -> Ecran {
    match ECRAN.load(Ordering::Acquire) {
        1 => Ecran::Ouvert,
        2 => Ecran::Verrouille,
        _ => Ecran::Inconnu,
    }
}

fn poser(e: Ecran) {
    ECRAN.store(e as u8, Ordering::Release);
}

/// Exécute `f` au prochain tour de la boucle GTK, jamais sur le fil qui appelle.
fn au_principal(f: impl FnOnce() + Send + 'static) {
    glib::timeout_add_once(Duration::ZERO, f);
}

fn verrou(verrouille: bool) {
    poser(if verrouille { Ecran::Verrouille } else { Ecran::Ouvert });
    au_principal(move || {
        // Sorti de la cellule avant l'appel, qui peut revenir ici.
        let f = RAPPELS.with_borrow(|r| r.verrou.clone());
        if let Some(f) = f {
            f(verrouille);
        }
    });
}

/// Ne revient qu'une fois le travail fini : c'est ce que l'arrêt du poste attend.
fn fin() {
    crate::sys::bureau::refuser_les_questions();
    let (fini, attente) = mpsc::channel();
    au_principal(move || demander_la_fin(fini));
    if attente.recv_timeout(FIN_MAX).is_err() {
        tracing::error!("fin de session : l'arrêt n'a pas pu se terminer");
    }
}

/// Fil principal. L'application peut être au milieu d'un geste (une question vient d'être refermée) : on
/// redemande jusqu'à ce qu'elle ait vraiment tout enregistré.
fn demander_la_fin(fini: mpsc::Sender<()>) {
    let f = RAPPELS.with_borrow(|r| r.fin.clone());
    if f.is_some_and(|f| !f()) {
        glib::timeout_add_once(Duration::from_millis(50), move || demander_la_fin(fini));
        return;
    }
    RAPPELS.with_borrow_mut(|r| r.fin = None);
    let _ = fini.send(());
}

/// Tant que logind ne répond pas, l'état reste inconnu, donc fermé.
fn suivre() {
    for essai in 1u32.. {
        TENTATIVE.store(essai, Ordering::Release);
        let actuelle = move || TENTATIVE.load(Ordering::Acquire) == essai;
        let sur_verrou = Box::new(move |v| if actuelle() { verrou(v) });
        let sur_fin = Box::new(move || if actuelle() { fin() });
        let Err(e) = session_bureau::suivre(sur_verrou, sur_fin) else {
            // Un verrouillage déjà annoncé l'emporte.
            let _ = ECRAN.compare_exchange(Ecran::Inconnu as u8, Ecran::Ouvert as u8, Ordering::AcqRel, Ordering::Acquire);
            return;
        };
        TENTATIVE.store(0, Ordering::Release);
        poser(Ecran::Inconnu);
        if essai == 1 {
            tracing::warn!("suivi de la session : {e} ; rien ne sera tapé d'ici là");
        }
        std::thread::sleep(ENTRE_TENTATIVES);
    }
}

/// Le nom vient de Windows : ici, un suivi d'annonces, sans fenêtre. À créer et à garder sur le fil
/// principal.
pub struct SessionWindow {
    _fil_principal: std::marker::PhantomData<Rc<()>>,
}

impl SessionWindow {
    /// Ne bloque pas : l'état de l'écran arrive un instant plus tard.
    pub fn create(on_lock: Box<dyn Fn(bool)>) -> Result<Self> {
        RAPPELS.with_borrow_mut(|r| r.verrou = Some(on_lock.into()));
        static SUIVI: Once = Once::new();
        let mut lance = Ok(());
        SUIVI.call_once(|| lance = std::thread::Builder::new().name("sv-verrou".into()).spawn(suivre).map(drop));
        lance.context("suivi de la session")?;
        Ok(Self { _fil_principal: std::marker::PhantomData })
    }

    /// Appelé avant la fermeture de la session ou l'arrêt du poste, qui attend. `f` rend faux si elle n'a
    /// rien pu faire encore : elle est alors rappelée.
    pub fn on_end_session(&self, f: Box<dyn Fn() -> bool>) {
        RAPPELS.with_borrow_mut(|r| r.fin = Some(f.into()));
    }
}

impl Drop for SessionWindow {
    fn drop(&mut self) {
        RAPPELS.take();
    }
}

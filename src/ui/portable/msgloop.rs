//! Boucle d'événements du thread principal, sous Linux (GTK) et macOS : tao.
//!
//! Même contrat que sous Windows : les autres fils réveillent la boucle, qui appelle `on_wake` (un seul
//! réveil en attente à la fois) et `on_tick` chaque minute. `on_wake` emprunte l'App : tout le reste ne
//! fait que mettre un événement ou une tâche en attente.
//!
//! Une fenêtre ne se crée qu'avec la cible de tao, prêtée par [`avec_cible`] avant la boucle et pendant
//! ses appels. Ce qui vient d'ailleurs (minuterie, rappel du navigateur) passe par [`plus_tard`].

use crate::win::instance::{Demande, recevoir};
use anyhow::{Context, Result};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::WindowId;

/// Période du tick d'entretien.
const TICK: Duration = Duration::from_secs(60);

/// Ce qui réveille la boucle.
#[derive(Debug, Clone, Copy)]
pub(super) enum Reveil {
    /// Des `AppEvent` attendent.
    App,
    /// Une tâche ou une échéance est peut-être arrivée.
    Taches,
    /// Deuxième lancement : montrer la grande fenêtre.
    Fenetre,
    /// `sooavoice basculer`.
    Basculer,
    Quitter,
}

type Tache = Box<dyn FnOnce()>;
type Ecoute = Rc<dyn Fn(&WindowEvent)>;

thread_local! {
    static BOUCLE: RefCell<Option<EventLoop<Reveil>>> = const { RefCell::new(None) };
    /// Valable pendant un appel de la boucle ; nul sinon.
    static CIBLE: Cell<*const EventLoopWindowTarget<Reveil>> = const { Cell::new(std::ptr::null()) };
    static ENVOI: RefCell<Option<EventLoopProxy<Reveil>>> = const { RefCell::new(None) };
    static ARRET: Cell<bool> = const { Cell::new(false) };
    static SECONDE: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
    static BASCULE: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
    static ECOUTES: RefCell<HashMap<WindowId, Ecoute>> = RefCell::default();
    static ECHEANCES: RefCell<Vec<(Instant, Tache)>> = const { RefCell::new(Vec::new()) };
    /// Vrai quand un réveil de l'App est déjà en file.
    static POSTE: Arc<AtomicBool> = Arc::default();
}

fn envoyer(r: Reveil) {
    ENVOI.with(|e| {
        if let Some(e) = &*e.borrow() {
            let _ = e.send_event(r);
        }
    });
}

/// Prête la cible de tao, nécessaire pour créer une fenêtre. Erreur : appelé hors d'un tour de boucle.
pub(super) fn avec_cible<R>(f: impl FnOnce(&EventLoopWindowTarget<Reveil>) -> R) -> Result<R> {
    let p = CIBLE.get();
    if !p.is_null() {
        // SAFETY : posé par `run` pour la durée de son rappel, sur ce fil ; `f` ne peut pas garder la référence.
        return Ok(f(unsafe { &*p }));
    }
    BOUCLE.with(|b| b.try_borrow().ok()?.as_ref().map(|b| f(b))).context("la boucle d'événements n'est pas prête")
}

/// Événements d'une fenêtre, jusqu'à [`oublier`]. `f` ne touche jamais l'App.
pub(super) fn ecouter(id: WindowId, f: Ecoute) {
    ECOUTES.with(|e| e.borrow_mut().insert(id, f));
}

pub(super) fn oublier(id: WindowId) {
    let _ = ECOUTES.try_with(|e| e.borrow_mut().remove(&id));
}

/// Exécute `f` au prochain tour de boucle, où l'on peut créer et détruire des fenêtres.
pub(super) fn plus_tard(f: impl FnOnce() + 'static) {
    dans(Duration::ZERO, f);
}

/// Exécute `f` dans la boucle, après ce délai.
pub(super) fn dans(delai: Duration, f: impl FnOnce() + 'static) {
    ECHEANCES.with(|e| e.borrow_mut().push((Instant::now() + delai, Box::new(f))));
    if delai.is_zero() {
        return envoyer(Reveil::Taches);
    }
    // GTK attend sans regarder l'échéance de tao : une minuterie le réveille.
    #[cfg(target_os = "linux")]
    gtk::glib::timeout_add_local_once(delai + Duration::from_millis(5), || envoyer(Reveil::Taches));
    #[cfg(not(target_os = "linux"))]
    envoyer(Reveil::Taches);
}

fn echues() -> Vec<Tache> {
    let ici = Instant::now();
    ECHEANCES.with(|e| {
        let (dues, reste) = e.take().into_iter().partition(|(t, _)| *t <= ici);
        *e.borrow_mut() = reste;
        let dues: Vec<(Instant, Tache)> = dues;
        dues.into_iter().map(|(_, f)| f).collect()
    })
}

/// La boucle, créée avant toute fenêtre. Une seule par processus.
pub struct MsgWindow(());

impl MsgWindow {
    pub fn create() -> Result<Self> {
        #[cfg(target_os = "linux")]
        {
            // Sous Wayland, une fenêtre ne peut ni choisir sa place, ni rester au-dessus : le bouton et les
            // bulles passent par XWayland. Pas par une variable : les programmes lancés d'ici en hériteraient.
            let wayland = *sooavoice_linux::session() == sooavoice_linux::Session::Portail;
            if wayland && std::env::var_os("DISPLAY").is_some() && std::env::var_os("GDK_BACKEND").is_none() {
                gtk::gdk::set_allowed_backends("x11");
            }
            // tao s'arrête net sans écran ; GTK, lui, le dit.
            gtk::init().map_err(|_| anyhow::anyhow!("aucun écran graphique (DISPLAY ou WAYLAND_DISPLAY)"))?;
            // Nom des fenêtres pour le bureau : celui du fichier sooavoice.desktop.
            gtk::glib::set_prgname(Some("sooavoice"));
            gtk::glib::set_application_name("Sooavoice");
        }
        let mut b = EventLoopBuilder::<Reveil>::with_user_event();
        #[cfg(all(test, target_os = "linux"))]
        tao::platform::unix::EventLoopBuilderExtUnix::with_any_thread(&mut b, true);
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut boucle = b.build();
        // Lancée à l'ouverture de la session, l'application ne passe pas devant les autres.
        #[cfg(target_os = "macos")]
        tao::platform::macos::EventLoopExtMacOS::set_activate_ignoring_other_apps(&mut boucle, false);
        let p = boucle.create_proxy();
        ENVOI.with(|e| *e.borrow_mut() = Some(p.clone()));
        BOUCLE.with(|c| *c.borrow_mut() = Some(boucle));
        let p = std::sync::Mutex::new(p);
        recevoir(move |d| {
            let r = match d {
                Demande::Fenetre => Reveil::Fenetre,
                Demande::Basculer => Reveil::Basculer,
                Demande::Quitter => {
                    // Une question ouverte occupe la boucle : elle vaut un refus.
                    #[cfg(target_os = "linux")]
                    crate::sys::bureau::refuser_les_questions();
                    #[cfg(target_os = "macos")]
                    sooavoice_mac::bureau::refuser_les_questions();
                    Reveil::Quitter
                }
            };
            let _ = p.lock().unwrap_or_else(|e| e.into_inner()).send_event(r);
        });
        Ok(Self(()))
    }

    /// Réveil appelable de tout fil, pour `EventSink::new`.
    pub fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        let poste = POSTE.with(Clone::clone);
        let p = ENVOI.with(|e| e.borrow().clone()).map(std::sync::Mutex::new);
        Arc::new(move || {
            if !poste.swap(true, Ordering::AcqRel) {
                let envoye = p.as_ref().is_some_and(|p| p.lock().unwrap_or_else(|e| e.into_inner()).send_event(Reveil::App).is_ok());
                if !envoye {
                    poste.store(false, Ordering::Release);
                }
            }
        })
    }

    /// Le réveil de la boucle déjà créée, pour un essai qui n'a pas gardé celle-ci.
    #[cfg(all(test, target_os = "linux"))]
    pub fn reveil_d_essai() -> Arc<dyn Fn() + Send + Sync> {
        Self(()).waker()
    }

    /// Appelé quand Sooavoice est lancée une deuxième fois, ou rouverte depuis le Dock.
    pub fn on_second_instance(&self, f: Box<dyn Fn()>) {
        SECONDE.with(|s| *s.borrow_mut() = Some(f.into()));
    }

    /// Appelé à chaque `sooavoice basculer`.
    #[allow(dead_code)] // à brancher dans app.rs
    pub fn on_basculer(&self, f: Box<dyn Fn()>) {
        BASCULE.with(|s| *s.borrow_mut() = Some(f.into()));
    }
}

/// Tourne jusqu'à [`quit`]. Rend le code de sortie : 1, boucle absente.
pub fn run(on_wake: &mut dyn FnMut(), on_tick: &mut dyn FnMut()) -> i32 {
    let Some(mut boucle) = BOUCLE.with(|b| b.borrow_mut().take()) else {
        tracing::error!("boucle d'événements absente");
        return 1;
    };
    let mut prochain = Instant::now() + TICK;
    #[cfg(target_os = "linux")]
    let minuterie = gtk::glib::timeout_add_local(TICK, || {
        envoyer(Reveil::Taches);
        gtk::glib::ControlFlow::Continue
    });
    let code = boucle.run_return(|evenement, cible, flux| {
        struct Prete;
        impl Drop for Prete {
            fn drop(&mut self) {
                CIBLE.set(std::ptr::null());
            }
        }
        CIBLE.set(cible);
        let _prete = Prete;
        let mut reveil = false;
        match evenement {
            // Sous X11, tao transmet aussi chaque mouvement de la souris.
            Event::DeviceEvent { .. } => return,
            Event::LoopDestroyed => return,
            Event::UserEvent(Reveil::App) => reveil = true,
            Event::UserEvent(Reveil::Quitter) => ARRET.set(true),
            Event::UserEvent(Reveil::Fenetre) | Event::Reopen { .. } => {
                let f = SECONDE.with(|s| s.borrow().clone());
                if let Some(f) = f {
                    f();
                }
            }
            Event::UserEvent(Reveil::Basculer) => {
                let f = BASCULE.with(|s| s.borrow().clone());
                if let Some(f) = f {
                    f();
                }
            }
            Event::WindowEvent { window_id, event, .. } => {
                let f = ECOUTES.with(|e| e.borrow().get(&window_id).cloned());
                if let Some(f) = f {
                    f(&event);
                }
            }
            #[cfg(target_os = "macos")]
            Event::NewEvents(tao::event::StartCause::Init) => {
                demandes_du_mac();
                super::principale::navigateur::au_demarrage_du_mac();
            }
            _ => {}
        }
        for f in echues() {
            f();
        }
        // Une seconde de marge : la minuterie peut passer juste avant l'heure, et la suivante est dans une minute.
        let tick = Instant::now() + Duration::from_secs(1) >= prochain;
        if reveil {
            // Remis à zéro avant de vider le canal : un événement arrivé pendant `on_wake` réveille encore.
            POSTE.with(|p| p.store(false, Ordering::Release));
            on_wake();
        }
        if tick {
            prochain = Instant::now() + TICK;
            on_tick();
            super::principale::navigateur::suivre_le_theme();
        }
        *flux = if ARRET.get() {
            // Un menu ouvert retiendrait la fin de la boucle.
            #[cfg(target_os = "macos")]
            sooavoice_mac::menu::fermer();
            ControlFlow::ExitWithCode(0)
        } else if cfg!(target_os = "linux") {
            ControlFlow::Wait
        } else {
            let e = ECHEANCES.with(|e| e.borrow().iter().map(|(t, _)| *t).min());
            ControlFlow::WaitUntil(e.map_or(prochain, |e| e.min(prochain)))
        };
    });
    #[cfg(target_os = "linux")]
    minuterie.remove();
    // Gardée : l'App détruit ses fenêtres après la boucle.
    BOUCLE.with(|b| *b.borrow_mut() = Some(boucle));
    ARRET.set(false);
    code
}

/// Quitter et rouvrir demandés par macOS ou le Dock. Une question ouverte occupe la boucle : comme pour la
/// commande `quitter`, elle vaut un refus.
#[cfg(target_os = "macos")]
fn demandes_du_mac() {
    let Some(mtm) = sooavoice_mac::MainThreadMarker::new() else { return };
    let quitter = || {
        tracing::info!("fermeture demandée par macOS ou le Dock");
        sooavoice_mac::bureau::refuser_les_questions();
        envoyer(Reveil::Quitter);
    };
    sooavoice_mac::session::recevoir_les_demandes(Box::new(quitter), Box::new(|| envoyer(Reveil::Fenetre)), mtm);
}

/// Termine [`run`] avec le code 0.
pub fn quit() {
    ARRET.set(true);
    envoyer(Reveil::Taches);
}

//! Bouton flottant de macOS : panneau qui ne prend jamais le clavier. Places en points, depuis le coin haut
//! gauche de l'écran principal.

use crate::types::{AppEvent, EventSink, FloatEvent, UiStatus};
use crate::ui::icons;
use anyhow::{Context, Result};
use sooavoice_mac::MainThreadMarker;
use sooavoice_mac::panneau::{Panneau, Souris, ecrans, souris};
use sooavoice_mac::regles::{Cadre, est_un_clic, place_du_bouton};
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};

/// Écart avec le coin de l'écran.
const MARGE: f64 = 24.0;

thread_local! {
    /// Place du bouton affiché, pour poser la bulle au-dessus.
    static AFFICHE: RefCell<Weak<Bouton>> = const { RefCell::new(Weak::new()) };
}

/// None : pas de bouton affiché.
pub(crate) fn cadre_affiche() -> Option<Cadre> {
    let b = AFFICHE.with(|a| a.borrow().upgrade())?;
    let p = b.panneau.get()?;
    p.est_visible().then(|| p.cadre())
}

#[derive(Clone, Copy)]
struct Glisser {
    souris: (f64, f64),
    fenetre: (f64, f64),
    deplace: bool,
    /// Appui sur le carré « correction auto ».
    carre: bool,
}

struct Bouton {
    panneau: OnceCell<Panneau>,
    sink: EventSink,
    etat: RefCell<UiStatus>,
    reunion: Cell<bool>,
    enfonce: Cell<bool>,
    glisser: Cell<Option<Glisser>>,
    mtm: MainThreadMarker,
}

impl Bouton {
    /// Côté de l'image, en pixels de l'écran où se trouve le bouton.
    fn pixels(p: &Panneau) -> u32 {
        (p.cadre().l * p.echelle()).round().max(1.0) as u32
    }

    fn dessiner(&self) {
        let Some(p) = self.panneau.get() else { return };
        let cote = Self::pixels(p);
        let image = icons::float_bgra(&self.etat.borrow(), cote, self.enfonce.get(), self.reunion.get());
        if let Err(e) = p.image(&image, cote as usize) {
            tracing::warn!("bouton flottant : {e}");
        }
    }

    fn souris(&self, s: Souris) {
        let Some(p) = self.panneau.get() else { return };
        match s {
            Souris::Appui { x, y } => {
                let (c, e) = (p.cadre(), p.echelle());
                let carre = icons::clic_sur_le_carre((x * e) as i32, (y * e) as i32, Self::pixels(p) as i32, &self.etat.borrow());
                self.glisser.set(Some(Glisser { souris: souris(self.mtm), fenetre: (c.x, c.y), deplace: false, carre }));
                self.enfonce.set(true);
                self.dessiner();
            }
            Souris::Glisse => {
                let Some(mut g) = self.glisser.get() else { return };
                let ici = souris(self.mtm);
                if g.deplace || !est_un_clic(g.souris, ici) {
                    g.deplace = true;
                    self.glisser.set(Some(g));
                    p.deplacer(g.fenetre.0 + ici.0 - g.souris.0, g.fenetre.1 + ici.1 - g.souris.1);
                }
            }
            Souris::Relache => {
                self.enfonce.set(false);
                // Après un déplacement, l'écran d'arrivée peut avoir une autre finesse.
                self.dessiner();
                let Some(g) = self.glisser.take() else { return };
                let evenement = if g.deplace {
                    let (x, y) = position(p);
                    FloatEvent::Moved { x, y }
                } else if g.carre {
                    FloatEvent::ToggleCorrectionAuto
                } else {
                    FloatEvent::Clicked
                };
                self.sink.send(AppEvent::Float(evenement));
            }
            Souris::Menu { x, y } => self.sink.send(AppEvent::Float(FloatEvent::ContextMenu { x: x.round() as i32, y: y.round() as i32 })),
        }
    }
}

fn position(p: &Panneau) -> (i32, i32) {
    let c = p.cadre();
    (c.x.round() as i32, c.y.round() as i32)
}

pub struct FloatButton(Rc<Bouton>);

impl FloatButton {
    /// Créé caché. `pos` absente, ou sur un écran débranché : en bas à droite de l'écran principal.
    pub fn create(pos: Option<(i32, i32)>, size: u32, status: &UiStatus, sink: EventSink) -> Result<Self> {
        let mtm = MainThreadMarker::new().context("bouton flottant hors du fil principal")?;
        let bouton = Rc::new(Bouton {
            panneau: OnceCell::new(),
            sink,
            etat: RefCell::new(status.clone()),
            reunion: Cell::new(false),
            enfonce: Cell::new(false),
            glisser: Cell::new(None),
            mtm,
        });
        let cote = f64::from(size.max(1));
        let e = ecrans(mtm);
        let (x, y) = place_du_bouton(pos.map(|(x, y)| (f64::from(x), f64::from(y))), cote, &e.ecrans, e.travail, MARGE);
        let b = Rc::downgrade(&bouton);
        let gerer = Rc::new(move |s| {
            if let Some(b) = b.upgrade() {
                b.souris(s);
            }
        });
        let _ = bouton.panneau.set(Panneau::nouveau(Cadre { x, y, l: cote, h: cote }, gerer, mtm));
        bouton.dessiner();
        AFFICHE.with(|a| *a.borrow_mut() = Rc::downgrade(&bouton));
        Ok(Self(bouton))
    }

    pub fn set_status(&mut self, status: &UiStatus) {
        if *self.0.etat.borrow() != *status {
            *self.0.etat.borrow_mut() = status.clone();
            self.0.dessiner();
        }
    }

    pub fn set_meeting(&mut self, on: bool) {
        if self.0.reunion.replace(on) != on {
            self.0.dessiner();
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        if let Some(p) = self.0.panneau.get() {
            p.montrer(visible);
        }
    }

    pub fn position(&self) -> (i32, i32) {
        self.0.panneau.get().map(position).unwrap_or_default()
    }

    pub fn hwnd(&self) -> isize {
        self.0.panneau.get().map_or(0, Panneau::numero)
    }
}

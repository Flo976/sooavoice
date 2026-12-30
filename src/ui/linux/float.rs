//! Bouton flottant de Linux, mêmes règles que sous Windows (`src/ui/float.rs`). Places en points, depuis le
//! coin haut gauche du bureau. Fil de l'interface ; ses rappels ne font qu'envoyer un `AppEvent`.

pub(super) mod petite;
#[cfg(test)]
mod essais;

use crate::types::{AppEvent, EventSink, FloatEvent, UiStatus};
use crate::ui::{icons, theme};
use anyhow::Result;
use gtk::cairo::{Context, Format, ImageSurface, Operator};
use gtk::gdk;
use gtk::glib::{Propagation, SignalHandlerId};
use gtk::prelude::*;
use petite::{Cadre, Petite, a_l_ecran, ecran, region, silhouette, travail};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// Écart avec le coin de l'écran.
const MARGE: i32 = 24;
/// Un clic bouge moins que cela.
const SEUIL: f64 = 4.0;
/// Sans transparence, un pixel moins opaque n'est pas montré : l'ombre disparaît, la tuile reste.
const OPAQUE: u8 = 200;

thread_local! {
    static AFFICHE: RefCell<Weak<Bouton>> = const { RefCell::new(Weak::new()) };
}

/// Bouton affiché, pour poser la bulle au-dessus.
pub(super) fn cadre_affiche() -> Option<Cadre> {
    let b = AFFICHE.with(|a| a.borrow().upgrade())?;
    b.petite.visible().then(|| b.petite.cadre())
}

#[derive(Clone, Copy)]
struct Glisser {
    souris: (f64, f64),
    fenetre: (i32, i32),
    deplace: bool,
    /// Appui sur le carré « correction auto ».
    carre: bool,
}

struct Bouton {
    petite: Petite,
    sink: EventSink,
    /// Côté à 100 %.
    taille: u32,
    cote: Cell<i32>,
    etat: RefCell<UiStatus>,
    reunion: Cell<bool>,
    enfonce: Cell<bool>,
    glisser: Cell<Option<Glisser>>,
}

fn est_un_clic(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < SEUIL && (a.1 - b.1).abs() < SEUIL
}

fn cote(taille: u32) -> i32 {
    theme::px(taille.clamp(1, 1024) as i32, petite::dpi())
}

/// Place retenue si son centre est encore sur un écran, sinon en bas à droite de l'écran principal.
fn place(retenue: Option<(i32, i32)>, cote: i32) -> (i32, i32) {
    match retenue {
        Some((x, y)) if a_l_ecran((x.saturating_add(cote / 2), y.saturating_add(cote / 2))) => (x, y),
        _ => {
            let (_, _, d, b) = travail(None);
            let marge = theme::px(MARGE, petite::dpi());
            (d - cote - marge, b - cote - marge)
        }
    }
}

/// Couleurs pleines d'une image prémultipliée, pour un écran sans transparence.
fn sans_transparence(image: &mut [u8]) {
    for p in image.chunks_exact_mut(4) {
        let a = u32::from(p[3]);
        if a > 0 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
            p[3] = 255;
        }
    }
}

impl Bouton {
    fn image(&self) -> (Vec<u8>, i32) {
        let c = self.cote.get() * self.petite.echelle();
        (icons::float_bgra(&self.etat.borrow(), c as u32, self.enfonce.get(), self.reunion.get()), c)
    }

    fn peindre(&self, cr: &Context) -> Result<(), gtk::cairo::Error> {
        let (mut image, c) = self.image();
        if !self.petite.transparence() {
            sans_transparence(&mut image);
        }
        // BGRA prémultiplié : le format ARgb32 de cairo sur un processeur petit-boutiste, comme tout x86.
        let s = ImageSurface::create_for_data(image, Format::ARgb32, c, c, c * 4)?;
        let e = f64::from(self.petite.echelle());
        s.set_device_scale(e, e);
        cr.set_operator(Operator::Source);
        cr.set_source_surface(&s, 0.0, 0.0)?;
        cr.paint()
    }

    /// Redessine. Les pixels transparents laissent passer les clics, comme sous Windows.
    fn dessiner(&self) {
        let (image, c) = self.image();
        let forme = |seuil| region(&silhouette(&image, c as usize, self.petite.echelle() as usize, seuil));
        let f = &self.petite.fen;
        if self.petite.transparence() {
            f.shape_combine_region(None);
            f.input_shape_combine_region(Some(&forme(1)));
        } else {
            f.shape_combine_region(Some(&forme(OPAQUE)));
            f.input_shape_combine_region(None);
        }
        f.queue_draw();
    }

    /// Un écran a été débranché, ou la finesse a changé.
    fn replacer(&self) {
        let c = cote(self.taille);
        if self.cote.replace(c) != c {
            self.petite.redimensionner((c, c));
            self.dessiner();
        }
        let ici = self.petite.place();
        let voulue = place(Some(ici), c);
        if voulue != ici {
            self.petite.deplacer(voulue);
        }
    }

    fn envoyer(&self, e: FloatEvent) {
        self.sink.send(AppEvent::Float(e));
    }

    fn appui(&self, e: &gdk::EventButton) {
        // Un double-clic ajoute un évènement aux deux appuis.
        if e.button() != 1 || e.event_type() != gdk::EventType::ButtonPress {
            return;
        }
        let k = f64::from(self.petite.echelle());
        let (x, y) = e.position();
        let carre = icons::clic_sur_le_carre((x * k) as i32, (y * k) as i32, self.cote.get() * k as i32, &self.etat.borrow());
        self.glisser.set(Some(Glisser { souris: e.root(), fenetre: self.petite.place(), deplace: false, carre }));
        self.enfonce.set(true);
        self.dessiner();
    }

    fn mouvement(&self, ici: (f64, f64)) {
        let Some(mut g) = self.glisser.get() else { return };
        if g.deplace || !est_un_clic(g.souris, ici) {
            g.deplace = true;
            self.glisser.set(Some(g));
            self.petite.deplacer((g.fenetre.0 + (ici.0 - g.souris.0).round() as i32, g.fenetre.1 + (ici.1 - g.souris.1).round() as i32));
        }
    }

    /// `clic` : faux si la souris a été prise par autre chose, ou le bouton caché.
    fn relache(&self, clic: bool) {
        let Some(g) = self.glisser.take() else { return };
        self.enfonce.set(false);
        self.dessiner();
        if g.deplace {
            let (x, y) = self.petite.place();
            self.envoyer(FloatEvent::Moved { x, y });
        } else if clic {
            self.envoyer(if g.carre { FloatEvent::ToggleCorrectionAuto } else { FloatEvent::Clicked });
        }
    }
}

pub struct FloatButton {
    bouton: Rc<Bouton>,
    suivis: Vec<SignalHandlerId>,
}

impl FloatButton {
    /// Créé caché.
    pub fn create(pos: Option<(i32, i32)>, size: u32, status: &UiStatus, sink: EventSink) -> Result<Self> {
        // Taille inconnue avant l'ouverture de l'écran, que `Petite` contrôle.
        let petite = Petite::nouvelle(gdk::WindowTypeHint::Utility, (0, 0), (1, 1))?;
        let c = cote(size);
        petite.redimensionner((c, c));
        petite.deplacer(place(pos, c));
        let bouton = Rc::new(Bouton {
            petite,
            sink,
            taille: size,
            cote: Cell::new(c),
            etat: RefCell::new(status.clone()),
            reunion: Cell::new(false),
            enfonce: Cell::new(false),
            glisser: Cell::new(None),
        });
        let f = &bouton.petite.fen;
        // Chaque rappel ne tient le bouton que le temps de l'appel.
        let avec = |r: fn(&Bouton)| {
            let b = Rc::downgrade(&bouton);
            move || {
                if let Some(b) = b.upgrade() {
                    r(&b);
                }
            }
        };
        let b = Rc::downgrade(&bouton);
        f.connect_draw(move |_, cr| {
            if let Some(Err(e)) = b.upgrade().map(|b| b.peindre(cr)) {
                tracing::warn!("bouton flottant : {e}");
            }
            Propagation::Stop
        });
        let b = Rc::downgrade(&bouton);
        f.connect_button_press_event(move |_, e| {
            if let Some(b) = b.upgrade() {
                b.appui(e);
            }
            Propagation::Stop
        });
        let b = Rc::downgrade(&bouton);
        f.connect_motion_notify_event(move |_, e| {
            if let Some(b) = b.upgrade() {
                b.mouvement(e.root());
            }
            Propagation::Stop
        });
        let b = Rc::downgrade(&bouton);
        f.connect_button_release_event(move |_, e| {
            if let Some(b) = b.upgrade() {
                match e.button() {
                    1 => b.relache(true),
                    3 => {
                        let (x, y) = e.root();
                        b.envoyer(FloatEvent::ContextMenu { x: x as i32, y: y as i32 });
                    }
                    _ => {}
                }
            }
            Propagation::Stop
        });
        let perdue = avec(|b| b.relache(false));
        f.connect_grab_broken_event(move |_, _| {
            perdue();
            Propagation::Proceed
        });
        let echelle = avec(Bouton::dessiner);
        f.connect_scale_factor_notify(move |_| echelle());
        if let Some(w) = f.window() {
            w.set_cursor(gdk::Cursor::from_name(&f.display(), "pointer").as_ref());
        }
        let mut suivis = Vec::new();
        if let Some(e) = ecran() {
            let (composition, ecrans) = (avec(Bouton::dessiner), avec(Bouton::replacer));
            suivis.push(e.connect_composited_changed(move |_| composition()));
            suivis.push(e.connect_monitors_changed(move |_| ecrans()));
        }
        bouton.dessiner();
        AFFICHE.with(|a| *a.borrow_mut() = Rc::downgrade(&bouton));
        Ok(Self { bouton, suivis })
    }

    pub fn set_status(&mut self, status: &UiStatus) {
        if *self.bouton.etat.borrow() != *status {
            *self.bouton.etat.borrow_mut() = status.clone();
            self.bouton.dessiner();
        }
    }

    pub fn set_meeting(&mut self, on: bool) {
        if self.bouton.reunion.replace(on) != on {
            self.bouton.dessiner();
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        if visible {
            self.bouton.replacer();
            self.bouton.petite.montrer();
        } else {
            self.bouton.relache(false);
            self.bouton.petite.cacher();
        }
    }

    pub fn position(&self) -> (i32, i32) {
        self.bouton.petite.place()
    }

    pub fn hwnd(&self) -> isize {
        self.bouton.petite.numero()
    }
}

impl Drop for FloatButton {
    fn drop(&mut self) {
        if let Some(e) = ecran() {
            for s in self.suivis.drain(..) {
                e.disconnect(s);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clic_ou_glisser() {
        assert!(est_un_clic((100.0, 100.0), (103.0, 97.0)));
        assert!(!est_un_clic((100.0, 100.0), (104.0, 100.0)) && !est_un_clic((100.0, 100.0), (100.0, 90.0)));
    }

    #[test]
    fn couleurs_pleines_sans_transparence() {
        // Rouge à moitié transparent, puis pixel vide.
        let mut i = [0, 0, 128, 128, 0, 0, 0, 0];
        sans_transparence(&mut i);
        assert_eq!(i, [0, 0, 255, 255, 0, 0, 0, 0]);
    }
}

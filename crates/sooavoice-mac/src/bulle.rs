//! Bulle d'information : titre, texte, croix et bouton facultatifs. Fil principal.

pub use crate::fil::Minuterie;
use crate::panneau::{Couleur, Panneau, Souris, couleur, ecrans};
use crate::regles::{Cadre, place_de_la_bulle};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSFont, NSTextField};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use std::cell::Cell;
use std::rc::Rc;

pub struct Couleurs {
    pub fond: Couleur,
    pub filet: Couleur,
    pub texte: Couleur,
    pub discret: Couleur,
    pub accent: Couleur,
}

pub struct Contenu<'a> {
    pub titre: Option<(&'a str, Couleur)>,
    pub texte: &'a str,
    pub bouton: Option<&'a str>,
    /// Sans croix ni clic : la fenêtre dessous les reçoit.
    pub traversee: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clic {
    Bouton,
    Ailleurs,
}

/// Marges, espace réservé à la croix, largeur maximale du texte, corps du texte (points).
const MARGE_X: f64 = 14.0;
const MARGE_Y: f64 = 12.0;
const CROIX: f64 = 26.0;
const TEXTE_MAX: f64 = 320.0;
const TEXTE_MIN: f64 = 120.0;
const CORPS: f64 = 13.0;
const ECART: f64 = 8.0;

/// Texte posé, sa largeur et sa hauteur, arrondies au point supérieur.
fn etiquette(texte: &str, c: Couleur, gras: bool, largeur: f64, mtm: MainThreadMarker) -> (Retained<NSTextField>, f64, f64) {
    let e = NSTextField::wrappingLabelWithString(&NSString::from_str(texte), mtm);
    let police = if gras { NSFont::boldSystemFontOfSize(CORPS) } else { NSFont::systemFontOfSize(CORPS) };
    e.setFont(Some(&police));
    e.setTextColor(Some(&couleur(c)));
    e.setSelectable(false);
    e.setPreferredMaxLayoutWidth(largeur);
    let t = e.sizeThatFits(NSSize::new(largeur, 10_000.0));
    (e, t.width.ceil().min(largeur), t.height.ceil())
}

/// Fermée à l'abandon de cette valeur.
pub struct Bulle {
    _panneau: Panneau,
}

impl Bulle {
    /// Montre la bulle au-dessus de `ancre` (le bouton flottant), sinon en bas à droite. `clic` est appelé au
    /// plus une fois, et peut abandonner la bulle.
    pub fn montrer(c: &Contenu, k: &Couleurs, ancre: Option<Cadre>, clic: Box<dyn FnOnce(Clic)>, mtm: MainThreadMarker) -> Self {
        let titre = c.titre.map(|(t, col)| etiquette(t, col, true, TEXTE_MAX, mtm));
        let texte = etiquette(c.texte, k.texte, false, TEXTE_MAX, mtm);
        let bouton = c.bouton.map(|b| etiquette(b, k.accent, true, TEXTE_MAX, mtm));
        let large = |e: &Option<(_, f64, f64)>| e.as_ref().map_or(0.0, |e| e.1);
        let haut = |e: &Option<(_, f64, f64)>| e.as_ref().map_or(0.0, |e| e.2);
        let l_texte = texte.1.max(large(&titre)).max(large(&bouton)).max(TEXTE_MIN);
        let l = MARGE_X + l_texte + if c.traversee { MARGE_X } else { CROIX + MARGE_X };
        let y_texte = MARGE_Y + haut(&titre);
        let y_bouton = y_texte + texte.2 + ECART;
        let h = if bouton.is_some() { y_bouton + haut(&bouton) + MARGE_Y } else { y_texte + texte.2 + MARGE_Y };
        // Zone du bouton élargie : plus facile à viser que son seul texte.
        let zone = bouton.as_ref().map(|b| Cadre { x: 0.0, y: y_bouton - ECART / 2.0, l: MARGE_X + b.1 + MARGE_X, h: h - y_bouton + ECART / 2.0 });

        let (x, y) = place_de_la_bulle(ecrans(mtm).travail, ancre, l, h, ECART);
        let clic = Cell::new(Some(clic));
        let depart = Cell::new(None);
        let gerer = Rc::new(move |s| {
            let choix = match s {
                Souris::Appui { x, y } => return depart.set(Some(zone.is_some_and(|z| z.contient(x, y)))),
                Souris::Glisse => return,
                Souris::Relache if depart.take() == Some(true) => Clic::Bouton,
                Souris::Relache | Souris::Menu { .. } => Clic::Ailleurs,
            };
            if let Some(f) = clic.take() {
                f(choix);
            }
        });
        let p = Panneau::nouveau(Cadre { x, y, l, h }, gerer, mtm);
        p.fond_de_bulle(k.fond, k.filet);
        p.laisser_passer_les_clics(c.traversee);
        let poser = |e: &NSTextField, x: f64, y: f64, l: f64, h: f64| {
            e.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(l, h)));
            p.ajouter(e);
        };
        if let Some(t) = &titre {
            poser(&t.0, MARGE_X, MARGE_Y, l_texte, t.2);
        }
        poser(&texte.0, MARGE_X, y_texte, l_texte, texte.2);
        if let Some(b) = &bouton {
            poser(&b.0, MARGE_X, y_bouton, b.1, b.2);
        }
        if !c.traversee {
            let (croix, lc, hc) = etiquette("✕", k.discret, false, CROIX, mtm);
            poser(&croix, l - MARGE_X - lc, MARGE_Y, lc, hc);
        }
        p.montrer(true);
        Self { _panneau: p }
    }
}

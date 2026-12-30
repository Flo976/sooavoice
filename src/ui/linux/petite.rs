//! Petites fenêtres de Linux (bouton flottant, bulles), dessinées avec cairo. Le gestionnaire de fenêtres ne
//! s'en occupe pas (« override-redirect ») : place exacte, au-dessus des autres, jamais le clavier, même sur
//! un clic. Cela n'existe que sous X11, XWayland compris.
//!
//! Places et tailles en points de GTK ; un point vaut [`Petite::echelle`] pixels. Fil de l'interface.

use anyhow::{Result, ensure};
use gtk::cairo::{RectangleInt, Region};
use gtk::gdk::{self, WindowTypeHint};
use gtk::glib::object::ObjectExt;
use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;
use std::cell::Cell;

/// Gauche, haut, droite, bas.
pub type Cadre = (i32, i32, i32, i32);

unsafe extern "C" {
    /// libgdk-3, déjà liée par gtk.
    fn gdk_x11_window_get_xid(w: *mut gdk::ffi::GdkWindow) -> libc::c_ulong;
}

pub struct Petite {
    pub fen: gtk::Window,
    place: Cell<(i32, i32)>,
    taille: Cell<(i32, i32)>,
}

impl Petite {
    /// Créée cachée.
    pub fn nouvelle(genre: WindowTypeHint, place: (i32, i32), taille: (i32, i32)) -> Result<Self> {
        ensure!(gtk::is_initialized_main_thread(), "pas d'écran graphique, ou hors du fil de l'interface");
        ensure!(gdk::Display::default().is_some_and(|d| d.type_().name() == "GdkX11Display"), "affichage impossible sans X11");
        let fen = gtk::Window::new(gtk::WindowType::Popup);
        fen.set_title("Sooavoice");
        fen.set_type_hint(genre);
        fen.set_accept_focus(false);
        fen.set_app_paintable(true);
        // La transparence se décide avant la création de la fenêtre X11.
        fen.set_visual(ecran().and_then(|e| e.rgba_visual()).as_ref());
        fen.add_events(gdk::EventMask::BUTTON_PRESS_MASK | gdk::EventMask::BUTTON_RELEASE_MASK | gdk::EventMask::BUTTON1_MOTION_MASK);
        let p = Self { fen, place: Cell::new(place), taille: Cell::new(taille) };
        p.redimensionner(taille);
        p.fen.realize();
        p.deplacer(place);
        Ok(p)
    }

    pub fn redimensionner(&self, (l, h): (i32, i32)) {
        self.taille.set((l, h));
        self.fen.set_size_request(l, h);
        self.fen.resize(l, h);
    }

    pub fn deplacer(&self, (x, y): (i32, i32)) {
        self.place.set((x, y));
        self.fen.move_(x, y);
    }

    pub fn place(&self) -> (i32, i32) {
        self.place.get()
    }

    pub fn cadre(&self) -> Cadre {
        let ((x, y), (l, h)) = (self.place.get(), self.taille.get());
        (x, y, x + l, y + h)
    }

    /// Montre la fenêtre, devant les autres.
    pub fn montrer(&self) {
        // Cachée, GTK oublie sa place.
        self.deplacer(self.place.get());
        self.fen.show();
        if let Some(w) = self.fen.window() {
            w.raise();
        }
    }

    pub fn cacher(&self) {
        self.fen.hide();
    }

    pub fn visible(&self) -> bool {
        self.fen.is_visible()
    }

    /// Pixels par point : 1, ou 2 sur un écran très dense.
    pub fn echelle(&self) -> i32 {
        self.fen.scale_factor().max(1)
    }

    /// Un gestionnaire de composition affiche la transparence. Sans lui, elle serait noire.
    pub fn transparence(&self) -> bool {
        self.fen.visual().is_some_and(|v| v.depth() == 32) && ecran().is_some_and(|e| e.is_composited())
    }

    /// Numéro X11.
    pub fn numero(&self) -> isize {
        // SAFETY : fenêtre réalisée par `nouvelle`, sur un écran X11 contrôlé avant.
        self.fen.window().map_or(0, |w| unsafe { gdk_x11_window_get_xid(w.to_glib_none().0) } as isize)
    }
}

impl Drop for Petite {
    fn drop(&mut self) {
        // SAFETY : `fen` n'est plus utilisée après ; GTK garde sa propre référence pendant un rappel.
        unsafe { self.fen.destroy() };
    }
}

pub fn ecran() -> Option<gdk::Screen> {
    gdk::Screen::default()
}

/// Finesse du texte demandée au bureau : 96 à 100 %, 120 à 125 %. Un facteur entier de GTK (200 %) n'y est
/// pas compté.
pub fn dpi() -> u32 {
    let d = gtk::Settings::default().map_or(-1, |s| s.gtk_xft_dpi());
    if d <= 0 { 96 } else { ((d + 512) / 1024).clamp(96, 288) as u32 }
}

fn bords(r: gdk::Rectangle) -> Cadre {
    (r.x(), r.y(), r.x() + r.width(), r.y() + r.height())
}

pub fn dedans((g, h, d, b): Cadre, (x, y): (i32, i32)) -> bool {
    x >= g && x < d && y >= h && y < b
}

fn moniteurs() -> Vec<gdk::Monitor> {
    gdk::Display::default().map_or_else(Vec::new, |d| (0..d.n_monitors()).filter_map(|i| d.monitor(i)).collect())
}

/// Ce point est-il sur un écran branché ?
pub fn a_l_ecran(p: (i32, i32)) -> bool {
    moniteurs().iter().any(|m| dedans(bords(m.geometry()), p))
}

/// Zone de travail de l'écran où est ce point, sinon de l'écran principal.
pub fn travail(p: Option<(i32, i32)>) -> Cadre {
    let v = moniteurs();
    let ici = p.and_then(|p| v.iter().find(|m| dedans(bords(m.geometry()), p)));
    ici.or_else(|| v.iter().find(|m| m.is_primary())).or(v.first()).map_or((0, 0, 1280, 720), |m| bords(m.workarea()))
}

/// Points d'une image BGRA de `cote` pixels, à `echelle` pixels par point, dont chaque pixel est aussi opaque
/// que `seuil`.
pub fn silhouette(image: &[u8], cote: usize, echelle: usize, seuil: u8) -> Vec<RectangleInt> {
    let opaque = |x: usize, y: usize| {
        (0..echelle).all(|j| (0..echelle).all(|i| image.get(((y * echelle + j) * cote + x * echelle + i) * 4 + 3).is_some_and(|a| *a >= seuil)))
    };
    let n = cote / echelle.max(1);
    let mut v = Vec::new();
    for y in 0..n {
        let mut debut = None;
        for x in 0..=n {
            match (debut, x < n && opaque(x, y)) {
                (None, true) => debut = Some(x),
                (Some(d), false) => {
                    v.push(RectangleInt::new(d as i32, y as i32, (x - d) as i32, 1));
                    debut = None;
                }
                _ => {}
            }
        }
    }
    v
}

pub fn region(r: &[RectangleInt]) -> Region {
    Region::create_rectangles(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silhouette_par_lignes() {
        // 4 × 4 pixels : un carré de 2 × 2 au centre, un pixel léger en haut à gauche.
        let mut i = vec![0u8; 64];
        for (x, y, a) in [(1, 1, 255), (2, 1, 255), (1, 2, 255), (2, 2, 255), (0, 0, 40)] {
            i[(y * 4 + x) * 4 + 3] = a;
        }
        let lus = |v: Vec<RectangleInt>| v.iter().map(|r| (r.x(), r.y(), r.width(), r.height())).collect::<Vec<_>>();
        assert_eq!(lus(silhouette(&i, 4, 1, 128)), [(1, 1, 2, 1), (1, 2, 2, 1)]);
        assert_eq!(lus(silhouette(&i, 4, 1, 1)), [(0, 0, 1, 1), (1, 1, 2, 1), (1, 2, 2, 1)]);
        // Deux pixels par point : aucun n'est entier. Une fois l'image pleine, tous.
        assert!(silhouette(&i, 4, 2, 128).is_empty());
        assert_eq!(lus(silhouette(&[255; 64], 4, 2, 128)), [(0, 0, 2, 1), (0, 1, 2, 1)]);
    }

    #[test]
    fn bord_droit_exclu() {
        assert!(dedans((0, 0, 10, 10), (9, 9)) && !dedans((0, 0, 10, 10), (10, 9)) && !dedans((0, 0, 10, 10), (-1, 0)));
    }
}

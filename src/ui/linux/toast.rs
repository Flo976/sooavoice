//! Bulles de Linux, une seule à la fois, mêmes règles que sous Windows (`src/ui/toast.rs`). Fil de
//! l'interface. Le journal ne cite jamais leur texte : il peut contenir une dictée.

use crate::types::{ToastAction, ToastKind};
use crate::ui::float::cadre_affiche;
use crate::ui::float::petite::{Cadre, Petite, dedans, dpi, region, travail};
use crate::ui::theme::{self, Rgb, radius, size};
use anyhow::Result;
use gtk::cairo::{Context, LineCap, Operator};
use gtk::glib::Propagation;
use gtk::pango::{self, FontDescription, SCALE, Weight, WrapMode};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const BULLE_MS: u64 = 2_500;
const LECTURE_MAX_MS: u64 = 15_000;
/// Le temps de décider d'« Annuler ».
const ACTION_MS: u64 = 10_000;
/// Durée maximale d'une bulle persistante, qui est normalement retirée avant.
const PERSISTANTE_MS: u64 = 60_000;

// Points à 100 %, comme sous Windows.
const TEXTE_MAX_L: i32 = 320;
const TEXTE_MIN_L: i32 = 120;
const BORD_X: i32 = 14;
const BORD_Y: i32 = 12;
const CROIX_L: i32 = 30;
const BOUTON_H: i32 = 30;
const BOUTON_BORD: i32 = 12;
const BOUTON_ECART: i32 = 10;
/// Écart avec le bouton flottant, ou avec le coin de l'écran.
const ECART: i32 = 8;

struct Affichee {
    numero: u64,
    persistante: bool,
    petite: Petite,
}

thread_local! {
    static AFFICHEE: RefCell<Option<Affichee>> = const { RefCell::new(None) };
    static NUMERO: Cell<u64> = const { Cell::new(0) };
    /// Question en cours, montrée de nouveau quand une autre bulle l'a remplacée.
    static PERSISTANTE: RefCell<Option<(String, ToastKind)>> = const { RefCell::new(None) };
    static TRAVERSEE: Cell<bool> = const { Cell::new(false) };
}

pub fn show(text: &str, kind: ToastKind) {
    montrer(text, kind, false, None);
}

/// Bulle avec un bouton, 10 s au moins.
pub fn show_action(text: &str, kind: ToastKind, action: ToastAction) {
    montrer(text, kind, false, Some(action));
}

/// Bulle persistante (Some) jusqu'à son retrait (None).
pub fn set_sticky(toast: Option<(&str, ToastKind)>) {
    PERSISTANTE.with(|p| *p.borrow_mut() = toast.map(|(t, k)| (t.to_string(), k)));
    match toast {
        Some((texte, genre)) => montrer(texte, genre, true, None),
        None if AFFICHEE.with(|a| a.borrow().as_ref().is_some_and(|a| a.persistante)) => close(),
        None => {}
    }
}

/// Pour les prochaines bulles : les clics vont à la fenêtre dessous.
pub fn set_click_through(on: bool) {
    TRAVERSEE.with(|t| t.set(on));
}

pub fn close() {
    // Sortie de la cellule avant d'être fermée : la fermeture peut rappeler ce module.
    let fermee = AFFICHEE.with(|a| a.borrow_mut().take());
    drop(fermee);
}

fn montrer(texte: &str, genre: ToastKind, persistante: bool, action: Option<ToastAction>) {
    close();
    let numero = NUMERO.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    let ms = duree_ms(texte, persistante, action.is_some());
    match construire(texte, genre, numero, persistante, action) {
        Ok(petite) => {
            petite.montrer();
            AFFICHEE.with(|a| *a.borrow_mut() = Some(Affichee { numero, persistante, petite }));
            gtk::glib::timeout_add_local_once(Duration::from_millis(ms), move || terminer(numero, persistante, None));
        }
        Err(e) => tracing::warn!(?genre, "bulle : {e:#}"),
    }
}

/// Délai écoulé, ou clic. La question en attente revient ; si c'est elle qui se ferme, elle est oubliée.
fn terminer(numero: u64, persistante: bool, action: Option<ToastAction>) {
    if AFFICHEE.with(|a| a.borrow().as_ref().is_none_or(|a| a.numero != numero)) {
        // Déjà remplacée ou fermée.
        return;
    }
    close();
    if persistante {
        PERSISTANTE.with(|p| *p.borrow_mut() = None);
    } else if let Some((texte, genre)) = PERSISTANTE.with(|p| p.borrow().clone()) {
        montrer(&texte, genre, true, None);
    }
    if let Some(a) = action {
        (a.run)();
    }
}

/// Le temps de lire, 15 s au plus.
fn duree_ms(texte: &str, persistante: bool, action: bool) -> u64 {
    let lecture = (1_000 + 45 * texte.chars().take(1_000).count() as u64).clamp(BULLE_MS, LECTURE_MAX_MS);
    if persistante {
        PERSISTANTE_MS
    } else if action {
        lecture.max(ACTION_MS)
    } else {
        lecture
    }
}

/// Coin haut gauche d'une bulle : au-dessus du bouton flottant et alignée à sa droite, dessous s'il est en
/// haut ; sans lui, en bas à droite. Toujours dans la zone de travail.
fn placer((g, h, d, b): Cadre, bouton: Option<Cadre>, (l, ht): (i32, i32), ecart: i32) -> (i32, i32) {
    let (x, y) = match bouton {
        Some((_, bh, bd, bb)) => (bd - l, if bh - ecart - ht >= h { bh - ecart - ht } else { bb + ecart }),
        None => (d - l - ecart, b - ht - ecart),
    };
    (x.clamp(g, (d - l).max(g)), y.clamp(h, (b - ht).max(h)))
}

/// Mise en page, en points.
struct Page {
    dpi: u32,
    taille: (i32, i32),
    /// Vide au-dessus du texte dans sa ligne, plus haute que lui.
    creux: f64,
    titre: Option<(pango::Layout, ToastKind)>,
    texte: pango::Layout,
    /// Libellé et cadre du bouton.
    bouton: Option<(pango::Layout, Cadre)>,
    croix: bool,
}

/// Texte d'une taille et d'une hauteur de ligne de la charte.
fn texte_de(f: &gtk::Window, dpi: u32, texte: &str, gras: bool, taille: i32) -> pango::Layout {
    let l = f.create_pango_layout(Some(texte));
    let mut police = FontDescription::from_string(&format!("{}, Inter, sans-serif", polices::famille(&l.context())));
    police.set_weight(if gras { Weight::Semibold } else { Weight::Normal });
    police.set_absolute_size(f64::from(theme::px(taille, dpi) * SCALE));
    l.set_font_description(Some(&police));
    l
}

impl Page {
    fn calculer(f: &gtk::Window, texte: &str, genre: ToastKind, action: Option<&str>, croix: bool) -> Self {
        let dpi = dpi();
        let p = |v| theme::px(v, dpi);
        let titre = match genre {
            ToastKind::Info => None,
            ToastKind::Warning => Some("Attention"),
            ToastKind::Error => Some("Erreur"),
        };
        let titre = titre.map(|t| (texte_de(f, dpi, t, true, size::BODY), genre));
        let bouton = action.map(|a| texte_de(f, dpi, a, true, size::SMALL));
        let t = texte_de(f, dpi, texte, false, size::BODY);
        let bouton_l = bouton.as_ref().map_or(0, |b| b.pixel_size().0 + 2 * p(BOUTON_BORD));
        let mini = titre.as_ref().map_or(0, |(t, _)| t.pixel_size().0).max(bouton_l).max(p(TEXTE_MIN_L));
        let l = t.pixel_size().0.min(p(TEXTE_MAX_L)).max(mini);
        t.set_width(l * SCALE);
        // Un chemin ou une adresse se coupe où il faut.
        t.set_wrap(WrapMode::WordChar);
        let ligne = p(size::line(size::BODY));
        let naturelle = texte_de(f, dpi, "Ég", false, size::BODY).pixel_size().1;
        let vide = (ligne - naturelle).max(0);
        t.set_spacing(vide * SCALE);
        let texte_h = t.pixel_size().1 + vide + if titre.is_some() { ligne } else { 0 };
        let l = p(BORD_X) + l + if croix { p(CROIX_L + BORD_X) } else { p(BORD_X) };
        let h = p(BORD_Y) + texte_h + p(BORD_Y) + if bouton.is_some() { p(BOUTON_H + BOUTON_ECART) } else { 0 };
        let bas = h - p(BORD_Y);
        let bouton = bouton.map(|b| (b, (p(BORD_X), bas - p(BOUTON_H), p(BORD_X) + bouton_l, bas)));
        Self { dpi, taille: (l, h), creux: f64::from(vide / 2), titre, texte: t, bouton, croix }
    }

    fn sur_le_bouton(&self, (x, y): (f64, f64)) -> bool {
        self.bouton.as_ref().is_some_and(|(_, c)| dedans(*c, (x as i32, y as i32)))
    }

    fn peindre(&self, f: &gtk::Window, cr: &Context, arrondie: bool) -> Result<(), gtk::cairo::Error> {
        let pal = theme::current();
        let p = |v| f64::from(theme::px(v, self.dpi));
        let (l, h) = (f64::from(self.taille.0), f64::from(self.taille.1));
        let ecrire = |t: &pango::Layout, x: f64, y: f64, c: Rgb| {
            let a = pango::AttrList::new();
            let c16 = |v: u8| u16::from(v) * 257;
            a.insert(pango::AttrColor::new_foreground(c16(c.0), c16(c.1), c16(c.2)));
            t.set_attributes(Some(&a));
            gtk::render_layout(&f.style_context(), cr, x, y, t);
        };
        cr.set_operator(Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        cr.paint()?;
        cr.set_operator(Operator::Over);
        // Ni ombre ni bordure du bureau ici : le filet marqué la détache d'une fenêtre de même couleur.
        cadre(cr, (0.5, 0.5, l - 0.5, h - 0.5), if arrondie { p(radius::SM) } else { 0.0 });
        couleur(cr, pal.surface);
        cr.fill_preserve()?;
        couleur(cr, pal.line_strong);
        cr.set_line_width(1.0);
        cr.stroke()?;
        let (x, mut y) = (p(BORD_X), p(BORD_Y));
        if let Some((t, genre)) = &self.titre {
            ecrire(t, x, y + self.creux, if *genre == ToastKind::Error { pal.danger } else { pal.warn });
            y += p(size::line(size::BODY));
        }
        ecrire(&self.texte, x, y + self.creux, pal.text);
        if self.croix {
            let (cx, cy, r) = (l - p(6) - p(CROIX_L) / 2.0, p(8) + p(CROIX_L) / 2.0, p(4));
            couleur(cr, pal.text_2);
            cr.set_line_width(p(10) / 7.0);
            cr.set_line_cap(LineCap::Round);
            for s in [-1.0, 1.0] {
                cr.move_to(cx - r, cy - r * s);
                cr.line_to(cx + r, cy + r * s);
            }
            cr.stroke()?;
        }
        if let Some((t, (g, h, d, b))) = &self.bouton {
            let (g, h, d, b) = (f64::from(*g), f64::from(*h), f64::from(*d), f64::from(*b));
            cadre(cr, (g + 0.5, h + 0.5, d - 0.5, b - 0.5), p(radius::SM));
            couleur(cr, pal.line_strong);
            cr.set_line_width(1.0);
            cr.stroke()?;
            let (tl, th) = t.pixel_size();
            ecrire(t, ((g + d - f64::from(tl)) / 2.0).round(), ((h + b - f64::from(th)) / 2.0).round(), pal.text);
        }
        Ok(())
    }
}

fn couleur(cr: &Context, c: Rgb) {
    let f = |v: u8| f64::from(v) / 255.0;
    cr.set_source_rgb(f(c.0), f(c.1), f(c.2));
}

/// Trace un rectangle aux coins arrondis de `r`.
fn cadre(cr: &Context, (g, h, d, b): (f64, f64, f64, f64), r: f64) {
    use std::f64::consts::FRAC_PI_2 as Q;
    cr.new_path();
    for (i, (x, y)) in [(d - r, h + r), (d - r, b - r), (g + r, b - r), (g + r, h + r)].into_iter().enumerate() {
        let a = Q * (i as f64 - 1.0);
        cr.arc(x, y, r, a, a + Q);
    }
    cr.close_path();
}

fn construire(texte: &str, genre: ToastKind, numero: u64, persistante: bool, action: Option<ToastAction>) -> Result<Petite> {
    let petite = Petite::nouvelle(gtk::gdk::WindowTypeHint::Notification, (0, 0), (1, 1))?;
    let traversee = TRAVERSEE.with(Cell::get);
    let page = Rc::new(Page::calculer(&petite.fen, texte, genre, action.as_ref().map(|a| a.label.as_str()), !traversee));
    petite.redimensionner(page.taille);
    let bouton = cadre_affiche();
    let zone = travail(bouton.map(|(g, h, d, b)| ((g + d) / 2, (h + b) / 2)));
    petite.deplacer(placer(zone, bouton, page.taille, theme::px(ECART, page.dpi)));
    if traversee {
        petite.fen.input_shape_combine_region(Some(&region(&[])));
    }
    let (p, arrondie) = (page.clone(), petite.transparence());
    petite.fen.connect_draw(move |f, cr| {
        if let Err(e) = p.peindre(f, cr, arrondie) {
            tracing::warn!("bulle : {e}");
        }
        Propagation::Stop
    });
    petite.fen.connect_button_release_event(move |_, e| {
        let a = action.clone().filter(|_| e.button() == 1 && page.sur_le_bouton(e.position()));
        if matches!(e.button(), 1 | 3) {
            terminer(numero, persistante, a);
        }
        Propagation::Stop
    });
    Ok(petite)
}

/// Inter, embarquée dans le programme, donnée à fontconfig pour ce seul processus.
mod polices {
    use gtk::glib::translate::ToGlibPtr;
    use gtk::pango;
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::io::Write;
    use std::os::fd::{FromRawFd, IntoRawFd};
    use std::sync::OnceLock;

    const POLICES: [&[u8]; 2] = [include_bytes!("../../../assets/fonts/inter-regular.ttf"), include_bytes!("../../../assets/fonts/inter-semibold.ttf")];

    /// Nom interne des fichiers embarqués, ou une police du système.
    pub fn famille(c: &pango::Context) -> &'static str {
        static CHARGEES: OnceLock<bool> = OnceLock::new();
        let ok = *CHARGEES.get_or_init(|| {
            let ok = charger(c).is_some();
            if !ok {
                tracing::warn!("bulles : police de la charte non chargée, celle du système la remplace");
            }
            ok
        });
        if ok { "Sooa Inter" } else { "sans-serif" }
    }

    /// Fonction d'une bibliothèque que GTK a déjà chargée, et qui le reste.
    fn fonction(bibliotheque: &CStr, nom: &CStr) -> Option<*mut c_void> {
        // SAFETY : noms terminés par zéro.
        let f = unsafe {
            let b = libc::dlopen(bibliotheque.as_ptr(), libc::RTLD_LAZY);
            if b.is_null() { b } else { libc::dlsym(b, nom.as_ptr()) }
        };
        (!f.is_null()).then_some(f)
    }

    /// Fichiers en mémoire, gardés ouverts : la police est relue pendant toute la vie du programme.
    fn charger(c: &pango::Context) -> Option<()> {
        type Ajouter = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
        type Relire = unsafe extern "C" fn(*mut pango::ffi::PangoFontMap);
        let ajouter = fonction(c"libfontconfig.so.1", c"FcConfigAppFontAddFile")?;
        let relire = fonction(c"libpangoft2-1.0.so.0", c"pango_fc_font_map_config_changed")?;
        // SAFETY : signatures publiques et stables de fontconfig et de Pango.
        let (ajouter, relire) = unsafe { (std::mem::transmute::<*mut c_void, Ajouter>(ajouter), std::mem::transmute::<*mut c_void, Relire>(relire)) };
        for octets in POLICES {
            // SAFETY : descripteur neuf, à nous seuls.
            let mut f = unsafe {
                let d = libc::memfd_create(c"inter".as_ptr(), libc::MFD_CLOEXEC);
                if d < 0 {
                    return None;
                }
                std::fs::File::from_raw_fd(d)
            };
            f.write_all(octets).ok()?;
            let chemin = CString::new(format!("/proc/self/fd/{}", f.into_raw_fd())).ok()?;
            // SAFETY : chaîne terminée par zéro, valide pendant l'appel. Configuration nulle : celle du processus.
            if unsafe { ajouter(std::ptr::null_mut(), chemin.as_ptr()) } == 0 {
                return None;
            }
        }
        // Pango a déjà lu les polices dès qu'un menu ou une fenêtre a écrit un mot.
        let carte = c.font_map()?;
        // SAFETY : sous X11, la carte des polices de GTK est toujours celle de fontconfig.
        unsafe { relire(carte.to_glib_none().0) };
        Some(())
    }
}

#[cfg(test)]
pub(super) fn essai() -> Option<(isize, Cadre)> {
    AFFICHEE.with(|a| a.borrow().as_ref().map(|a| (a.petite.numero(), a.petite.cadre())))
}

#[cfg(test)]
pub(super) fn fenetre() -> Option<gtk::Window> {
    AFFICHEE.with(|a| a.borrow().as_ref().map(|a| a.petite.fen.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mêmes places que sous Windows.
    #[test]
    fn placement() {
        let zone = (0, 0, 1920, 1040);
        assert_eq!(placer(zone, None, (300, 50), 8), (1612, 982));
        assert_eq!(placer(zone, Some((1848, 968, 1896, 1016)), (300, 50), 8), (1596, 910));
        // Bouton collé en haut : dessous. Bulle plus large que l'écran : collée à gauche.
        assert_eq!(placer(zone, Some((100, 0, 148, 48)), (300, 50), 8), (0, 56));
        assert_eq!(placer((0, 0, 200, 200), None, (400, 50), 8).0, 0);
        // Second écran, à gauche.
        assert_eq!(placer((-1280, 0, 0, 720), Some((-100, 600, -52, 648)), (300, 50), 8), (-352, 542));
    }

    #[test]
    fn durees() {
        assert_eq!(duree_ms("Écoute activée.", false, false), BULLE_MS);
        assert_eq!(duree_ms(&"a".repeat(5_000), false, false), LECTURE_MAX_MS);
        assert_eq!(duree_ms("Phrase corrigée.", false, true), ACTION_MS);
        assert_eq!(duree_ms("", true, false), PERSISTANTE_MS);
    }
}

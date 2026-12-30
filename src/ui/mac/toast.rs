//! Bulles de macOS, une seule à la fois, mêmes règles que sous Windows (`src/ui/toast.rs`). Fil principal.

use crate::types::{ToastAction, ToastKind};
use crate::ui::theme::{self, Rgb};
use sooavoice_mac::MainThreadMarker;
use sooavoice_mac::bulle::{Bulle, Clic, Contenu, Couleurs, Minuterie};
use sooavoice_mac::regles::duree_de_la_bulle_ms;
use std::cell::{Cell, RefCell};
use std::time::Duration;

/// Durée maximale d'une bulle persistante, qui est normalement retirée avant.
const PERSISTANTE_MS: u64 = 60_000;

struct Affichee {
    persistante: bool,
    _bulle: Bulle,
    _fin: Minuterie,
}

thread_local! {
    static AFFICHEE: RefCell<Option<Affichee>> = const { RefCell::new(None) };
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
    let Some(mtm) = MainThreadMarker::new() else {
        tracing::warn!(?genre, "bulle demandée hors du fil principal");
        return;
    };
    let p = theme::current();
    let c = |Rgb(r, v, b): Rgb| (r, v, b);
    let titre = match genre {
        ToastKind::Info => None,
        ToastKind::Warning => Some(("Attention", c(p.warn))),
        ToastKind::Error => Some(("Erreur", c(p.danger))),
    };
    let bouton = action.as_ref().map(|a| a.label.clone());
    let ms = if persistante { PERSISTANTE_MS } else { duree_de_la_bulle_ms(texte, action.is_some()) };
    let bulle = Bulle::montrer(
        &Contenu { titre, texte, bouton: bouton.as_deref(), traversee: TRAVERSEE.with(Cell::get) },
        &Couleurs { fond: c(p.surface), filet: c(p.line), texte: c(p.text), discret: c(p.text_2), accent: c(p.accent_text) },
        crate::ui::float::cadre_affiche(),
        Box::new(move |clic| terminer(persistante, action.filter(|_| clic == Clic::Bouton))),
        mtm,
    );
    let fin = Minuterie::lancer(Duration::from_millis(ms), Box::new(move || terminer(persistante, None)), mtm);
    AFFICHEE.with(|a| *a.borrow_mut() = Some(Affichee { persistante, _bulle: bulle, _fin: fin }));
}

/// Délai écoulé, ou clic. La question en attente revient ; si c'est elle qui se ferme, elle est oubliée.
fn terminer(persistante: bool, action: Option<ToastAction>) {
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

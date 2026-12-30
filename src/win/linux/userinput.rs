//! Suivi des frappes et des clics de l'utilisateur (XInput2, `sooavoice_linux::saisies`). Sans lui, `active`
//! est faux et rien n'est jamais effacé.

use std::sync::atomic::{AtomicBool, Ordering};

use sooavoice_linux::saisies;

static LANCE: AtomicBool = AtomicBool::new(false);

pub fn seq() -> u64 {
    saisies::touches_simples() + saisies::clics()
}

pub fn strict_seq() -> u64 {
    saisies::total()
}

pub fn clics() -> u64 {
    saisies::clics()
}

pub fn active() -> bool {
    LANCE.load(Ordering::Acquire) && saisies::demarrer()
}

pub fn start() {
    LANCE.store(true, Ordering::Release);
    super::systeme::relire();
    if !saisies::demarrer() {
        let e = super::foreground::sans_x11().unwrap_or_else(|| "XInput2 absent".into());
        tracing::warn!("suivi des frappes impossible, rien ne sera effacé : {e}");
    }
}

/// Sous X11, un menu ne prend pas le premier plan : il n'y a rien à rendre.
pub fn restore_foreground_after_menu() {}

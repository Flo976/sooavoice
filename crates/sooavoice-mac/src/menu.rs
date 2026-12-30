//! Menu ouvert à une place de l'écran. Fil principal.

use crate::{fil, panneau};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::NSMenu;
use objc2_foundation::NSPoint;
use std::cell::RefCell;

thread_local! {
    static OUVERT: RefCell<Option<Retained<NSMenu>>> = const { RefCell::new(None) };
}

/// Montre ce menu, son coin haut gauche à cette place (points, depuis le coin haut gauche de l'écran
/// principal). Rend la main tout de suite ; le menu s'ouvre au tour de boucle suivant, et les événements
/// continuent d'être traités pendant qu'il est ouvert.
///
/// # Safety
/// `menu` est nul ou désigne un NSMenu vivant.
pub unsafe fn montrer(menu: *mut std::ffi::c_void, x: f64, y: f64, mtm: MainThreadMarker) {
    // SAFETY : promis par l'appelant. Gardé ici jusqu'à la fermeture.
    let Some(menu) = (unsafe { Retained::retain(menu.cast::<NSMenu>()) }) else { return };
    fermer();
    let ouvrir = move || {
        OUVERT.with(|o| *o.borrow_mut() = Some(menu.clone()));
        let y = panneau::ecrans(mtm).hauteur - y;
        // Sans vue, la place est celle de l'écran. Bloque ce rappel jusqu'à la fermeture.
        menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(x, y), None);
        OUVERT.with(|o| {
            let mut o = o.borrow_mut();
            if o.as_ref() == Some(&menu) {
                *o = None;
            }
        });
    };
    fil::plus_tard(Box::new(ouvrir), mtm);
}

/// Referme le menu ouvert par [`montrer`] : il retiendrait la fin de l'application.
pub fn fermer() {
    if let Some(m) = OUVERT.with(|o| o.borrow_mut().take()) {
        m.cancelTracking();
    }
}

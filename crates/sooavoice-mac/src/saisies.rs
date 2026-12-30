//! Compteurs des saisies réelles de l'utilisateur, par une écoute PASSIVE du clavier et de la souris : elle
//! ne peut ni retenir ni changer un événement. Une écoute active figerait le clavier si l'autorisation
//! était retirée pendant qu'elle tourne. Rien n'est enregistré, seuls des nombres changent.
//!
//! Dès qu'une saisie a pu échapper (saisie protégée, écoute coupée par le système), les compteurs avancent
//! quand même : Sooavoice croit que le curseur a bougé, et refuse d'effacer.

use crate::autorisations::{Autorisation, accordee, saisie_securisee};
use crate::regles::{Saisie, effet};
use crate::{clavier, fenetre};
use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, kCFRunLoopCommonModes, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
};
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

static JONCTION: AtomicU64 = AtomicU64::new(0);
static STRICT: AtomicU64 = AtomicU64::new(0);
static CLICS: AtomicU64 = AtomicU64::new(0);
static ACTIF: AtomicBool = AtomicBool::new(false);
/// L'écoute vient d'être coupée par le système ; à rétablir par son fil.
static COUPEE: AtomicBool = AtomicBool::new(false);

/// Contrôle de l'écoute et de la saisie protégée, dont rien ne prévient.
const CONTROLE_S: f64 = 0.2;
const ATTENTE_AUTORISATION: Duration = Duration::from_secs(2);

/// Des saisies ont pu nous échapper.
fn doute() {
    JONCTION.fetch_add(1, Relaxed);
    STRICT.fetch_add(1, Relaxed);
}

fn a_jour() {
    if saisie_securisee() {
        doute();
    }
}

/// Frappes et clics, sans les raccourcis.
pub fn jonction() -> u64 {
    a_jour();
    JONCTION.load(Relaxed)
}

/// Frappes et clics, raccourcis compris.
pub fn strictes() -> u64 {
    a_jour();
    STRICT.load(Relaxed)
}

pub fn clics() -> u64 {
    CLICS.load(Relaxed)
}

/// L'écoute fonctionne en ce moment.
pub fn actif() -> bool {
    ACTIF.load(Relaxed)
}

/// Lance le fil d'écoute, une fois par processus. Sans autorisation, il attend qu'elle soit donnée.
pub fn demarrer() -> Result<(), String> {
    static LANCE: AtomicBool = AtomicBool::new(false);
    if LANCE.swap(true, Relaxed) {
        return Ok(());
    }
    std::thread::Builder::new().name("sv-input".into()).spawn(|| {
        loop {
            if accordee(Autorisation::SurveillanceEntree) {
                ecouter();
                ACTIF.store(false, Relaxed);
                doute();
            }
            std::thread::sleep(ATTENTE_AUTORISATION);
        }
    }).map(|_| ()).map_err(|e| format!("fil d'écoute : {e}"))
}

fn masque(types: &[CGEventType]) -> u64 {
    types.iter().fold(0, |m, t| m | 1 << t.0)
}

/// Rend la main quand l'écoute ne peut plus continuer.
fn ecouter() {
    let types = [CGEventType::KeyDown, CGEventType::LeftMouseDown, CGEventType::RightMouseDown, CGEventType::OtherMouseDown];
    // SAFETY : fonction de rappel de la bonne signature, sans donnée associée.
    let port = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::ListenOnly,
            masque(&types),
            Some(recevoir),
            ptr::null_mut(),
        )
    };
    let Some(port) = port else { return };
    let garde = Port(port);
    let (Some(source), Some(boucle)) = (CFMachPort::new_run_loop_source(None, Some(&garde.0), 0), CFRunLoop::current()) else { return };
    // SAFETY : modes constants de CoreFoundation.
    let (communs, defaut) = unsafe { (kCFRunLoopCommonModes, kCFRunLoopDefaultMode) };
    boucle.add_source(Some(&source), communs);
    CGEvent::tap_enable(&garde.0, true);
    COUPEE.store(false, Relaxed);
    // Tout ce qui a précédé est inconnu.
    doute();
    while garde.0.is_valid() && accordee(Autorisation::SurveillanceEntree) {
        if COUPEE.swap(false, Relaxed) || !CGEvent::tap_is_enabled(&garde.0) {
            CGEvent::tap_enable(&garde.0, true);
            doute();
        }
        ACTIF.store(CGEvent::tap_is_enabled(&garde.0), Relaxed);
        a_jour();
        CFRunLoop::run_in_mode(defaut, CONTROLE_S, false);
    }
    boucle.remove_source(Some(&source), communs);
}

struct Port(CFRetained<CFMachPort>);
impl Drop for Port {
    fn drop(&mut self) {
        CGEvent::tap_enable(&self.0, false);
        self.0.invalidate();
    }
}

unsafe extern "C-unwind" fn recevoir(_: CGEventTapProxy, genre: CGEventType, evenement: NonNull<CGEvent>, _: *mut c_void) -> *mut CGEvent {
    let e = Some(match genre {
        // Ces deux annonces n'ont pas toujours d'événement : ne pas y toucher.
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput => {
            COUPEE.store(true, Relaxed);
            ACTIF.store(false, Relaxed);
            doute();
            return evenement.as_ptr();
        }
        // SAFETY : événement valide pendant ce rappel.
        _ => unsafe { evenement.as_ref() },
    });
    let champ = |c| CGEvent::integer_value_field(e, c);
    let saisie = if genre == CGEventType::KeyDown { Saisie::Touche } else { Saisie::Clic };
    let de_sooavoice = match saisie {
        Saisie::Touche => champ(CGEventField::EventSourceUserData) == clavier::MARQUE,
        Saisie::Clic => fenetre::est_a_nous(champ(CGEventField::MouseEventWindowUnderMousePointer)),
    };
    let raccourci = CGEvent::flags(e).intersects(CGEventFlags::MaskControl | CGEventFlags::MaskCommand);
    let effet = effet(saisie, de_sooavoice, raccourci);
    for (compte, compteur) in [(effet.jonction, &JONCTION), (effet.strict, &STRICT), (effet.clic, &CLICS)] {
        if compte {
            compteur.fetch_add(1, Relaxed);
        }
    }
    evenement.as_ptr()
}

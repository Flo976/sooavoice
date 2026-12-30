//! Frappe simulée (CGEvent). Le système n'accuse jamais réception : tout ce qui la ferait jeter est donc
//! vérifié avant chaque paquet ([`touches::frapper`]).

use crate::autorisations::{Autorisation, accordee, saisie_securisee};
use crate::touches::{self, Geste, Poste, Refus};
use crate::{fenetre, session};
use objc2::MainThreadMarker;
use objc2_core_foundation::{CFData, CFRetained, CFString, CFType};
use objc2_core_graphics::{CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

/// Inscrite dans chacun de nos événements : le suivi des saisies ne les compte pas.
pub(crate) const MARQUE: i64 = 0x534F_4F41;

/// Ctrl, Option, Maj ou Cmd physiquement enfoncé. Verr. Maj ne compte pas.
pub fn modificateurs() -> bool {
    let surveilles = CGEventFlags::MaskShift | CGEventFlags::MaskControl | CGEventFlags::MaskAlternate | CGEventFlags::MaskCommand;
    CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState).intersects(surveilles)
}

/// Raison du système de ne rien envoyer maintenant.
pub fn empechement() -> Option<Refus> {
    if !session::ouverte() {
        Some(Refus::EcranVerrouille)
    } else if !accordee(Autorisation::Accessibilite) {
        Some(Refus::Autorisation)
    } else if saisie_securisee() {
        Some(Refus::SaisieSecurisee)
    } else {
        None
    }
}

pub struct Systeme;

impl Poste for Systeme {
    fn empeche(&mut self) -> Option<Refus> {
        empechement()
    }
    fn modificateurs(&mut self) -> bool {
        modificateurs()
    }
    fn fenetre(&mut self) -> Option<isize> {
        fenetre::id_au_premier_plan()
    }
    fn envoyer(&mut self, gestes: &[Geste]) -> Result<(), String> {
        envoyer(gestes)
    }
    fn attendre(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// Crée tous les événements, puis les envoie : jamais une touche enfoncée sans son relâchement.
pub fn envoyer(gestes: &[Geste]) -> Result<(), String> {
    // Source privée : les touches que tient l'utilisateur ne se mélangent pas aux nôtres.
    let source = CGEventSource::new(CGEventSourceStateID::Private).ok_or("source d'événements refusée")?;
    // Sans cela, le système peut ignorer le vrai clavier un quart de seconde après chaque envoi.
    CGEventSource::set_local_events_suppression_interval(Some(&source), 0.0);
    let mut evenements = Vec::new();
    let mut ajouter = |touche: u16, enfoncee: bool, drapeaux: CGEventFlags, texte: Option<&[u16]>| {
        let e = CGEvent::new_keyboard_event(Some(&source), touche, enfoncee).ok_or("événement clavier refusé")?;
        CGEvent::set_flags(Some(&e), drapeaux);
        CGEvent::set_integer_value_field(Some(&e), CGEventField::EventSourceUserData, MARQUE);
        if let Some(t) = texte {
            // SAFETY : pointeur et longueur du même tampon, copié pendant l'appel.
            unsafe { CGEvent::keyboard_set_unicode_string(Some(&e), t.len() as _, t.as_ptr()) };
        }
        evenements.push(e);
        Ok::<(), String>(())
    };
    let (rien, option, commande) = (CGEventFlags::empty(), CGEventFlags::MaskAlternate, CGEventFlags::MaskCommand);
    for g in gestes {
        match g {
            Geste::Texte(t) => {
                ajouter(0, true, rien, Some(t))?;
                ajouter(0, false, rien, Some(t))?;
            }
            Geste::Touche(k) => {
                ajouter(*k, true, rien, None)?;
                ajouter(*k, false, rien, None)?;
            }
            Geste::AvecOption(k) => {
                ajouter(*k, true, option, None)?;
                ajouter(*k, false, option, None)?;
            }
            Geste::AvecCommande(k) => {
                ajouter(touches::COMMANDE, true, commande, None)?;
                ajouter(*k, true, commande, None)?;
                ajouter(*k, false, commande, None)?;
                ajouter(touches::COMMANDE, false, rien, None)?;
            }
        }
    }
    for e in &evenements {
        CGEvent::post(CGEventTapLocation::SessionEventTap, Some(e));
    }
    Ok(())
}

// ------------------------------------------------------------------ disposition du clavier

static TOUCHE_C: AtomicU16 = AtomicU16::new(touches::C_PAR_DEFAUT);
static TOUCHE_V: AtomicU16 = AtomicU16::new(touches::V_PAR_DEFAUT);

pub fn coller() -> Geste {
    Geste::AvecCommande(TOUCHE_V.load(Ordering::Relaxed))
}

pub fn copier() -> Geste {
    Geste::AvecCommande(TOUCHE_C.load(Ordering::Relaxed))
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: &'static CFString;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> Option<NonNull<CFType>>;
    /// Règle « Get » : la valeur appartient à la source.
    fn TISGetInputSourceProperty(source: &CFType, cle: &CFString) -> *const CFType;
    fn LMGetKbdType() -> u8;
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn UCKeyTranslate(
        disposition: *const c_void,
        touche: u16,
        action: u16,
        modificateurs: u32,
        clavier: u32,
        options: u32,
        accent: *mut u32,
        place: usize,
        longueur: *mut usize,
        texte: *mut u16,
    ) -> i32;
}

/// Retrouve les touches C et V de la disposition courante, avec Cmd tenu (certaines dispositions changent
/// alors). À appeler au lancement et à chaque changement. Fil principal seulement : ces fonctions
/// arrêtent le programme ailleurs.
pub fn relire_la_disposition(_mtm: MainThreadMarker) {
    // SAFETY : source possédée (règle « Copy ») et vivante pendant toute la lecture de sa disposition.
    unsafe {
        let source = TISCopyCurrentKeyboardLayoutInputSource().map(|s| CFRetained::from_raw(s));
        let Some(source) = source else { return };
        let donnees = TISGetInputSourceProperty(&source, kTISPropertyUnicodeKeyLayoutData);
        let Some(donnees) = donnees.as_ref().and_then(|d| d.downcast_ref::<CFData>()) else { return };
        let disposition = donnees.byte_ptr();
        if disposition.is_null() {
            return;
        }
        let clavier = LMGetKbdType() as u32;
        let traduire = |touche: u16| {
            // `kUCKeyActionDisplay`, `cmdKey >> 8`, `kUCKeyTranslateNoDeadKeysMask`.
            const ACTION: u16 = 3;
            const CMD: u32 = 1;
            const SANS_ACCENT: u32 = 1;
            let (mut accent, mut n, mut texte) = (0, 0, [0u16; 4]);
            let r = UCKeyTranslate(disposition.cast(), touche, ACTION, CMD, clavier, SANS_ACCENT, &mut accent, texte.len(), &mut n, texte.as_mut_ptr());
            (r == 0 && n == 1).then(|| char::from_u32(texte[0] as u32)).flatten()
        };
        TOUCHE_C.store(touches::touche_de('c', traduire).unwrap_or(touches::C_PAR_DEFAUT), Ordering::Relaxed);
        TOUCHE_V.store(touches::touche_de('v', traduire).unwrap_or(touches::V_PAR_DEFAUT), Ordering::Relaxed);
    }
}

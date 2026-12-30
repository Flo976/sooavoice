//! Verrouillage, changement de compte et fin de l'application.
//!
//! La fermeture de session et l'extinction passent par la demande de quitter, que macOS envoie à chaque
//! application ([`recevoir_les_demandes`]). `NSApplicationWillTerminate` ne sert plus que de filet, pour un
//! arrêt décidé par AppKit. L'annonce de l'extinction elle-même n'est pas suivie : l'utilisateur peut encore
//! l'annuler.

use crate::regles::{EtatSession, Signal, session_ouverte};
use crate::{clavier, fenetre};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, NSObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplicationWillTerminateNotification, NSWorkspace, NSWorkspaceDidActivateApplicationNotification,
    NSWorkspaceSessionDidBecomeActiveNotification, NSWorkspaceSessionDidResignActiveNotification,
};
use objc2_core_foundation::{CFBoolean, CFNumber, CFString, CFType};
use objc2_core_graphics::CGSessionCopyCurrentDictionary;
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSNotificationName, NSNotificationSuspensionBehavior, ns_string,
};
use std::cell::Cell;
use std::rc::Rc;

/// Session à l'écran et déverrouillée : ce qu'on tape arrivera. Lu à chaque appel.
pub fn ouverte() -> bool {
    let Some(d) = CGSessionCopyCurrentDictionary() else { return false };
    // SAFETY : cette fonction rend un dictionnaire à clés CFString.
    let d = unsafe { d.cast_unchecked::<CFString, CFType>() };
    let vrai = |cle: &'static str| {
        let v = d.get(&CFString::from_static_str(cle))?;
        v.downcast_ref::<CFBoolean>().map(CFBoolean::as_bool).or_else(|| Some(v.downcast_ref::<CFNumber>()?.as_i64()? != 0))
    };
    // La première clé est `kCGSessionOnConsoleKey`. La seconde n'est pas documentée, mais tous les
    // logiciels qui suivent le verrouillage la lisent.
    session_ouverte(vrai("kCGSSessionOnConsoleKey"), vrai("CGSSessionScreenIsLocked"))
}

define_class!(
    // SAFETY : NSObject n'impose rien à ses sous-classes ; pas de Drop.
    #[unsafe(super(NSObject))]
    #[name = "SooavoiceObservateur"]
    #[ivars = Box<dyn Fn()>]
    struct Observateur;

    impl Observateur {
        #[unsafe(method(recevoir:))]
        fn recevoir(&self, _: &NSNotification) {
            (self.ivars())();
        }
    }
);

impl Observateur {
    fn nouveau(f: Box<dyn Fn()>) -> Retained<Self> {
        let this: Allocated<Self> = Self::alloc();
        let this = this.set_ivars(f);
        // SAFETY : initialiseur de NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

type Demande = Box<dyn Fn()>;

define_class!(
    // SAFETY : NSObject n'impose rien à ses sous-classes ; pas de Drop.
    #[unsafe(super(NSObject))]
    #[name = "SooavoiceDemandes"]
    #[ivars = (Demande, Demande)]
    struct Demandes;

    impl Demandes {
        #[unsafe(method(quitter:reponse:))]
        fn quitter(&self, _: &NSAppleEventDescriptor, _: &NSAppleEventDescriptor) {
            (self.ivars().0)();
        }

        #[unsafe(method(rouvrir:reponse:))]
        fn rouvrir(&self, _: &NSAppleEventDescriptor, _: &NSAppleEventDescriptor) {
            (self.ivars().1)();
        }
    }
);

/// Demandes de macOS et du Dock : `quitter` (aussi à la fermeture de la session et à l'extinction), et
/// `rouvrir`. Elles remplacent celles d'AppKit, qui arrêterait le programme sur-le-champ, et de tao, qui se
/// bloquerait si une question est ouverte : la boucle s'y occupe déjà d'un événement. À appeler une fois
/// l'application lancée ; les rappels ne font que prévenir la boucle.
pub fn recevoir_les_demandes(quitter: Demande, rouvrir: Demande, _mtm: MainThreadMarker) {
    let d = Demandes::alloc().set_ivars((quitter, rouvrir));
    // SAFETY : initialiseur de NSObject.
    let d: Retained<Demandes> = unsafe { msg_send![super(d), init] };
    let centre = NSAppleEventManager::sharedAppleEventManager();
    let code = |c: &[u8; 4]| u32::from_be_bytes(*c);
    // kAEQuitApplication, kAEReopenApplication, kAEOpenDocuments.
    for (evenement, methode) in [(b"quit", sel!(quitter:reponse:)), (b"rapp", sel!(rouvrir:reponse:)), (b"odoc", sel!(rouvrir:reponse:))] {
        // SAFETY : méthodes de la bonne signature ; les codes sont des entiers de 32 bits. Appelée directement : sa
        // déclaration dans objc2 demanderait une dépendance de plus.
        let _: () = unsafe { msg_send![&centre, setEventHandler: &*d, andSelector: methode, forEventClass: code(b"aevt"), andEventID: code(evenement)] };
    }
    // Le gestionnaire du système ne garde pas l'objet : il vit autant que le processus.
    std::mem::forget(d);
}

/// Suivi actif tant que cette valeur vit. Fil principal seulement.
pub struct Suivi {
    observateurs: Vec<(Retained<NSNotificationCenter>, Retained<Observateur>)>,
}

impl Suivi {
    /// `ferme(vrai)` au verrouillage ou au passage à un autre compte, `ferme(faux)` au retour. `fin` : une
    /// fois, juste avant l'arrêt de l'application, quelle qu'en soit la cause sauf un arrêt forcé.
    pub fn demarrer(ferme: Box<dyn Fn(bool)>, fin: Box<dyn Fn()>, mtm: MainThreadMarker) -> Self {
        clavier::relire_la_disposition(mtm);
        fenetre::noter_l_application_active();
        let mut s = Self { observateurs: Vec::new() };
        let etat = Rc::new(Cell::new(EtatSession::default()));
        let ferme: Rc<dyn Fn(bool)> = ferme.into();
        let signaler = |signal: Signal| -> Box<dyn Fn()> {
            let (etat, ferme) = (etat.clone(), ferme.clone());
            Box::new(move || {
                let mut e = etat.get();
                let change = e.recevoir(signal);
                etat.set(e);
                if let Some(v) = change {
                    ferme(v);
                }
            })
        };
        let bureau = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY : noms constants d'AppKit.
        unsafe {
            s.suivre(&bureau, NSWorkspaceSessionDidResignActiveNotification, signaler(Signal::AutreCompte(true)));
            s.suivre(&bureau, NSWorkspaceSessionDidBecomeActiveNotification, signaler(Signal::AutreCompte(false)));
            s.suivre(&bureau, NSWorkspaceDidActivateApplicationNotification, Box::new(fenetre::noter_l_application_active));
            s.suivre(&NSNotificationCenter::defaultCenter(), NSApplicationWillTerminateNotification, fin);
        }
        s.suivre_partout(ns_string!("com.apple.screenIsLocked"), signaler(Signal::Verrouillage(true)));
        s.suivre_partout(ns_string!("com.apple.screenIsUnlocked"), signaler(Signal::Verrouillage(false)));
        s.suivre_partout(
            ns_string!("com.apple.Carbon.TISNotifySelectedKeyboardInputSourceChanged"),
            Box::new(|| {
                if let Some(mtm) = MainThreadMarker::new() {
                    clavier::relire_la_disposition(mtm);
                }
            }),
        );
        s
    }

    fn suivre(&mut self, centre: &NSNotificationCenter, nom: &NSNotificationName, f: Box<dyn Fn()>) {
        let o = Observateur::nouveau(f);
        // SAFETY : la méthode existe avec cette signature ; retiré dans Drop.
        unsafe { centre.addObserver_selector_name_object(&o, sel!(recevoir:), Some(nom), None) };
        self.observateurs.push((centre.retain(), o));
    }

    /// Annonces d'autres programmes. « Tout de suite » : AppKit retient les autres tant que l'application
    /// n'est pas active, ce que Sooavoice n'est presque jamais.
    fn suivre_partout(&mut self, nom: &NSNotificationName, f: Box<dyn Fn()>) {
        let o = Observateur::nouveau(f);
        let centre = NSDistributedNotificationCenter::defaultCenter();
        // SAFETY : comme ci-dessus.
        unsafe {
            centre.addObserver_selector_name_object_suspensionBehavior(
                &o,
                sel!(recevoir:),
                Some(nom),
                None,
                NSNotificationSuspensionBehavior::DeliverImmediately,
            );
        }
        self.observateurs.push((Retained::into_super(centre), o));
    }
}

impl Drop for Suivi {
    fn drop(&mut self) {
        for (centre, o) in &self.observateurs {
            let o: &AnyObject = o;
            // SAFETY : observateur ajouté à ce centre.
            unsafe { centre.removeObserver(o) };
        }
    }
}

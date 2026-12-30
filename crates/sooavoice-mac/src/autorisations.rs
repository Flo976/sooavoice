//! Autorisations de macOS, et saisie protégée.

use block2::RcBlock;
use objc2::msg_send;
use objc2::rc::autoreleasepool;
use objc2::runtime::{AnyClass, Bool};
use objc2_application_services::{AXIsProcessTrusted, AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFString};
use objc2_core_graphics::{CGPreflightListenEventAccess, CGRequestListenEventAccess};
use objc2_foundation::{NSBundle, NSInteger, NSString, ns_string};

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeAudio: Option<&'static NSString>;
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Autorisation {
    /// Taper et lire le champ actif.
    Accessibilite,
    /// Savoir que l'utilisateur a tapé ou cliqué.
    SurveillanceEntree,
    Micro,
}

/// `AVAuthorizationStatusAuthorized`.
const ACCORDE: NSInteger = 3;

pub fn accordee(a: Autorisation) -> bool {
    match a {
        // SAFETY : lecture sans argument.
        Autorisation::Accessibilite => unsafe { AXIsProcessTrusted() },
        Autorisation::SurveillanceEntree => CGPreflightListenEventAccess(),
        Autorisation::Micro => autoreleasepool(|_| {
            // SAFETY : constante d'AVFoundation ; méthode de classe (NSString) -> NSInteger.
            unsafe {
                let (Some(classe), Some(audio)) = (AnyClass::get(c"AVCaptureDevice"), AVMediaTypeAudio) else { return false };
                let etat: NSInteger = msg_send![classe, authorizationStatusForMediaType: audio];
                etat == ACCORDE
            }
        }),
    }
}

/// Montre la demande du système. La réponse se lit par [`accordee`].
pub fn demander(a: Autorisation) {
    match a {
        Autorisation::Accessibilite => {
            // SAFETY : dictionnaire { CFString : CFBoolean }, comme le veut cette option.
            unsafe {
                let options = CFDictionary::<CFString, CFBoolean>::from_slices(&[kAXTrustedCheckOptionPrompt], &[CFBoolean::new(true)]);
                AXIsProcessTrustedWithOptions(Some(options.as_opaque()));
            }
        }
        Autorisation::SurveillanceEntree => {
            CGRequestListenEventAccess();
        }
        Autorisation::Micro => autoreleasepool(|_| {
            // Sans ce texte, macOS arrête le programme au lieu de poser la question.
            if NSBundle::mainBundle().objectForInfoDictionaryKey(ns_string!("NSMicrophoneUsageDescription")).is_none() {
                eprintln!("micro : NSMicrophoneUsageDescription manque dans Info.plist, l'autorisation n'est pas demandée");
                return;
            }
            // SAFETY : signature d'AVFoundation, (NSString, bloc (BOOL) -> void).
            unsafe {
                let (Some(classe), Some(audio)) = (AnyClass::get(c"AVCaptureDevice"), AVMediaTypeAudio) else { return };
                let suite = RcBlock::new(|_: Bool| {});
                let _: () = msg_send![classe, requestAccessForMediaType: audio, completionHandler: &*suite];
            }
        }),
    }
}

/// Vrai : une application, pas forcément celle de devant, protège sa saisie. On ne tape pas, et les
/// frappes de l'utilisateur ne sont plus visibles.
pub fn saisie_securisee() -> bool {
    // SAFETY : lecture sans argument.
    unsafe { IsSecureEventInputEnabled() != 0 }
}

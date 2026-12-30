//! Démarrage avec la session (SMAppService, macOS 13 et suivants). Il ne vaut que pour l'application
//! empaquetée (.app).

use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};
use objc2_service_management::{SMAppService, SMAppServiceStatus};

const A_AUTORISER: &str =
    "à autoriser dans Réglages Système, Général, Ouverture (Sooavoice y a été désactivée)";

/// Vrai seulement si macOS lancera vraiment l'application.
pub fn actif() -> Result<bool, String> {
    // SAFETY : lecture d'un service toujours présent.
    Ok(autoreleasepool(|_| unsafe { SMAppService::mainAppService().status() }) == SMAppServiceStatus::Enabled)
}

pub fn regler(actif: bool) -> Result<(), String> {
    // SAFETY : inscription de l'application en cours, sans pointeur conservé.
    autoreleasepool(|_| unsafe {
        let s = SMAppService::mainAppService();
        let avant = s.status();
        let r = match (actif, avant) {
            (true, SMAppServiceStatus::Enabled) => return Ok(()),
            // « Introuvable » : jamais inscrite. Rien à retirer.
            (false, SMAppServiceStatus::NotRegistered | SMAppServiceStatus::NotFound) => return Ok(()),
            (true, _) => s.registerAndReturnError(),
            (false, _) => s.unregisterAndReturnError(),
        };
        // L'état obtenu fait foi : une inscription peut réussir et rester à autoriser.
        match (actif, s.status()) {
            (true, SMAppServiceStatus::Enabled) => Ok(()),
            (true, SMAppServiceStatus::RequiresApproval) => Err(A_AUTORISER.into()),
            (false, e) if e != SMAppServiceStatus::Enabled && r.is_ok() => Ok(()),
            _ => Err(match r {
                Err(e) => e.localizedDescription().to_string(),
                Ok(()) => "macOS n'a pas appliqué le changement".into(),
            }),
        }
    })
}

const fn code(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

/// Application ouverte par macOS au début de la session, et non par l'utilisateur ? SMAppService ne passe
/// aucun argument : seul l'événement d'ouverture le dit. Il n'est lisible que pendant
/// `applicationWillFinishLaunching` et `applicationDidFinishLaunching` ; faux à tout autre moment.
pub fn lancee_par_la_session() -> bool {
    autoreleasepool(|_| {
        let Some(e) = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent() else { return false };
        // SAFETY : méthodes de NSAppleEventDescriptor ; les codes sont des entiers de 32 bits. Appelées
        // directement : leur déclaration dans objc2 demanderait une dépendance de plus.
        unsafe {
            // kAEOpenApplication, keyAEPropData, keyAELaunchedAsLogInItem.
            let genre: u32 = msg_send![&e, eventID];
            let cause: Option<Retained<NSAppleEventDescriptor>> = msg_send![&e, paramDescriptorForKeyword: code(b"prdt")];
            genre == code(b"oapp") && cause.is_some_and(|d| d.enumCodeValue() == code(b"lgit"))
        }
    })
}

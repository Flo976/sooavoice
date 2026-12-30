//! Dialogues et réglages du bureau.

use crate::fil;
use objc2::MainThreadMarker;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSApplication, NSEvent, NSEventMask, NSModalResponseOK, NSOpenPanel};
use objc2_core_foundation::{
    CFDictionary, CFOptionFlags, CFString, CFUserNotification, kCFUserNotificationAlertHeaderKey, kCFUserNotificationAlertMessageKey,
    kCFUserNotificationAlternateButtonTitleKey, kCFUserNotificationAlternateResponse, kCFUserNotificationCautionAlertLevel,
    kCFUserNotificationDefaultButtonTitleKey, kCFUserNotificationStopAlertLevel,
};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSString, NSURL, NSUserDefaults, ns_string};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// Les deux bits du bouton choisi, dans la réponse.
const REPONSE: CFOptionFlags = 3;

/// L'application s'arrête de toute façon : plus personne ne répondra.
static ARRET: AtomicBool = AtomicBool::new(false);

/// Répond « Non » à la question affichée et à toutes les suivantes. De n'importe quel fil.
pub fn refuser_les_questions() {
    ARRET.store(true, Ordering::SeqCst);
}

/// Message suivi de l'arrêt du programme, avant toute boucle d'événements. Erreur : pas montré.
/// Le système le montre lui-même : ni boucle ni fil principal, mais l'appel bloque jusqu'à la réponse.
pub fn erreur_fatale(message: &str) -> Result<(), String> {
    let (titre, texte, bouton) = (CFString::from_static_str("Sooavoice"), CFString::from_str(message), CFString::from_static_str("OK"));
    let mut reponse = 0;
    // SAFETY : chaînes vivantes pendant l'appel ; `reponse` reçoit un entier. Délai 0 : sans limite.
    let r = unsafe {
        CFUserNotification::display_alert(
            0.0, kCFUserNotificationStopAlertLevel, None, None, None, Some(&titre), Some(&texte), Some(&bouton), None, None, &mut reponse,
        )
    };
    if r == 0 { Ok(()) } else { Err(format!("macOS n'a pas pu afficher le message (code {r})")) }
}

/// Oui ou non. Erreur : question pas posée. « Non » est le bouton par défaut : c'est aussi ce que donnent
/// Entrée, une fermeture sans choix et [`refuser_les_questions`].
///
/// Sur le fil principal, les événements continuent d'être traités : sans cela, la demande de quitter que
/// macOS envoie à la fermeture de la session attendrait une réponse.
pub fn confirmer(texte: &str) -> Result<bool, String> {
    let texte = texte.to_string();
    let Some(mtm) = MainThreadMarker::new() else { return poser(&texte) };
    let (envoi, reponse) = mpsc::channel();
    std::thread::Builder::new()
        .name("sv-question".into())
        .spawn(move || {
            let _ = envoi.send(poser(&texte));
        })
        .map_err(|e| format!("fil de la question : {e}"))?;
    let app = NSApplication::sharedApplication(mtm);
    loop {
        match reponse.try_recv() {
            Ok(r) => return r,
            Err(mpsc::TryRecvError::Disconnected) => return Err("question interrompue".into()),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        autoreleasepool(|_| {
            let fin = NSDate::dateWithTimeIntervalSinceNow(0.05);
            // SAFETY : mode constant de Foundation.
            let mode = unsafe { NSDefaultRunLoopMode };
            if let Some(e) = app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&fin), mode, true) {
                app.sendEvent(&e);
            }
        });
    }
}

/// Bloque ce fil jusqu'à la réponse, ou jusqu'à [`refuser_les_questions`].
fn poser(texte: &str) -> Result<bool, String> {
    if ARRET.load(Ordering::SeqCst) {
        return Ok(false);
    }
    // SAFETY : clés constantes de CoreFoundation.
    let cles = unsafe {
        [
            kCFUserNotificationAlertHeaderKey,
            kCFUserNotificationAlertMessageKey,
            kCFUserNotificationDefaultButtonTitleKey,
            kCFUserNotificationAlternateButtonTitleKey,
        ]
    };
    let [Some(titre), Some(message), Some(non), Some(oui)] = cles else { return Err("dialogues du système absents".into()) };
    let valeurs = ["Sooavoice", texte, "Non", "Oui"].map(CFString::from_str);
    let options = CFDictionary::<CFString, CFString>::from_slices(&[titre, message, non, oui], &valeurs.each_ref().map(|v| &**v));
    let mut erreur = 0;
    // SAFETY : dictionnaire { CFString : CFString }, comme le veulent ces clés ; `erreur` reçoit un entier. Délai 0 :
    // sans limite.
    let q = unsafe { CFUserNotification::new(None, 0.0, kCFUserNotificationCautionAlertLevel, &mut erreur, Some(options.as_opaque())) };
    let Some(q) = q.filter(|_| erreur == 0) else { return Err(format!("macOS n'a pas pu afficher la question (code {erreur})")) };
    loop {
        let mut reponse = 0;
        // SAFETY : `reponse` reçoit un entier. Autre que 0 : pas encore de réponse.
        if unsafe { q.receive_response(0.2, &mut reponse) } == 0 {
            return Ok(reponse & REPONSE == kCFUserNotificationAlternateResponse);
        }
        if ARRET.load(Ordering::SeqCst) {
            q.cancel();
            return Ok(false);
        }
    }
}

/// Appelé hors du fil principal, et bloque le sien. Ok(None) : annulé.
pub fn choisir_dossier(depart: &Path) -> Result<Option<PathBuf>, String> {
    let depart = depart.to_path_buf();
    fil::sur_le_principal(Duration::from_secs(5), move |mtm| {
        let p = NSOpenPanel::openPanel(mtm);
        p.setCanChooseDirectories(true);
        p.setCanChooseFiles(false);
        p.setAllowsMultipleSelection(false);
        p.setCanCreateDirectories(true);
        p.setMessage(Some(ns_string!("Choisissez un dossier")));
        p.setPrompt(Some(ns_string!("Choisir")));
        if let Some(d) = depart.to_str().filter(|_| depart.is_dir()) {
            p.setDirectoryURL(Some(&NSURL::fileURLWithPath_isDirectory(&NSString::from_str(d), true)));
        }
        NSApplication::sharedApplication(mtm).activate();
        if p.runModal() != NSModalResponseOK {
            return Ok(None);
        }
        let chemin = p.URL().and_then(|u| u.path()).ok_or("dossier choisi illisible")?;
        Ok(Some(PathBuf::from(chemin.to_string())))
    })?
}

/// None : illisible.
pub fn delai_double_clic() -> Option<Duration> {
    Duration::try_from_secs_f64(NSEvent::doubleClickInterval()).ok().filter(|d| !d.is_zero())
}

/// Thème courant du système, y compris quand il suit l'heure. None : illisible.
pub fn prefere_sombre() -> Option<bool> {
    autoreleasepool(|_| {
        // Cette clé n'existe que pendant le thème sombre.
        let style = NSUserDefaults::standardUserDefaults().stringForKey(ns_string!("AppleInterfaceStyle"));
        Some(style.is_some_and(|s| s.to_string().eq_ignore_ascii_case("Dark")))
    })
}

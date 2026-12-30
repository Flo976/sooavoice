//! Dialogues et réglages du bureau.

use crate::fil;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSApplication, NSEvent, NSModalResponseOK, NSOpenPanel};
use objc2_core_foundation::{
    CFOptionFlags, CFString, CFUserNotification, kCFUserNotificationAlternateResponse, kCFUserNotificationCautionAlertLevel,
    kCFUserNotificationStopAlertLevel,
};
use objc2_foundation::{NSString, NSURL, NSUserDefaults, ns_string};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Les deux bits du bouton choisi, dans la réponse.
const REPONSE: CFOptionFlags = 3;

/// Fenêtre montrée par le système lui-même : elle ne demande ni boucle d'événements ni fil principal, et
/// bloque jusqu'à la réponse.
fn alerte(niveau: CFOptionFlags, texte: &str, bouton: &str, autre: Option<&str>) -> Result<CFOptionFlags, String> {
    let (titre, texte, bouton) = (CFString::from_static_str("Sooavoice"), CFString::from_str(texte), CFString::from_str(bouton));
    let autre = autre.map(CFString::from_str);
    let mut reponse = 0;
    // SAFETY : chaînes vivantes pendant l'appel ; `reponse` reçoit un entier. Délai 0 : sans limite.
    let r = unsafe {
        CFUserNotification::display_alert(
            0.0, niveau, None, None, None, Some(&titre), Some(&texte), Some(&bouton), autre.as_deref(), None, &mut reponse,
        )
    };
    if r == 0 { Ok(reponse & REPONSE) } else { Err(format!("macOS n'a pas pu afficher le message (code {r})")) }
}

/// Message suivi de l'arrêt du programme, avant toute boucle d'événements. Erreur : pas montré.
pub fn erreur_fatale(message: &str) -> Result<(), String> {
    alerte(kCFUserNotificationStopAlertLevel, message, "OK", None).map(drop)
}

/// Oui ou non. Erreur : question pas posée. « Non » est le bouton par défaut : c'est aussi ce que donnent
/// Entrée et une fermeture sans choix.
pub fn confirmer(texte: &str) -> Result<bool, String> {
    alerte(kCFUserNotificationCautionAlertLevel, texte, "Non", Some("Oui")).map(|r| r == kCFUserNotificationAlternateResponse)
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

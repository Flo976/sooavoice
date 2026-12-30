//! Presse-papiers (NSPasteboard). Le système ne dit pas quand une application l'a lu : seul le compteur de
//! changements est sûr.

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::sel;
use objc2_app_kit::{NSPasteboard, NSPasteboardAccessBehavior, NSPasteboardContentsOptions, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString, ns_string};
use std::sync::{Mutex, MutexGuard};

/// Taille maximale sauvegardée, tous formats confondus.
const TAILLE_MAX: usize = 64 * 1024 * 1024;

/// Un accès à la fois depuis Sooavoice.
fn verrou() -> MutexGuard<'static, ()> {
    static V: Mutex<()> = Mutex::new(());
    V.lock().unwrap_or_else(|e| e.into_inner())
}

/// Contenu sauvegardé : pour chaque élément, ses formats et leurs octets.
pub struct Sauvegarde {
    elements: Vec<Vec<(String, Vec<u8>)>>,
    partielle: bool,
}

impl Sauvegarde {
    /// Des formats ont été laissés de côté (illisibles ou trop gros).
    pub fn est_partielle(&self) -> bool {
        self.partielle
    }
}

impl Drop for Sauvegarde {
    /// Le contenu peut être confidentiel (mot de passe copié) : effacé de la mémoire.
    fn drop(&mut self) {
        for o in self.elements.iter_mut().flatten().flat_map(|(_, d)| d.iter_mut()) {
            // SAFETY : écriture dans un tampon possédé ; volatile pour ne pas être optimisée.
            unsafe { std::ptr::write_volatile(o, 0) };
        }
    }
}

impl std::fmt::Debug for Sauvegarde {
    /// Jamais le contenu : formats et tailles seulement.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let tailles: Vec<_> = self.elements.iter().flatten().map(|(t, d)| (t, d.len())).collect();
        f.debug_struct("Sauvegarde").field("formats", &tailles).field("partielle", &self.partielle).finish()
    }
}

/// Change à chaque écriture, par n'importe quelle application.
pub fn changements() -> i64 {
    autoreleasepool(|_| NSPasteboard::generalPasteboard().changeCount() as i64)
}

/// Depuis macOS 15.4, lire peut afficher une question à l'utilisateur. Vrai si ce sera le cas à chaque
/// fois, ou si la lecture est interdite. Le réglage « par défaut » n'en pose qu'une, la première.
fn lecture_genee(p: &NSPasteboard) -> bool {
    p.respondsToSelector(sel!(accessBehavior))
        && matches!(p.accessBehavior(), NSPasteboardAccessBehavior::Ask | NSPasteboardAccessBehavior::AlwaysDeny)
}

pub fn sauver() -> Result<Sauvegarde, String> {
    let _v = verrou();
    autoreleasepool(|_| {
        let p = NSPasteboard::generalPasteboard();
        if lecture_genee(&p) {
            return Err("macOS demande une confirmation à chaque lecture du presse-papiers".into());
        }
        let avant = p.changeCount();
        let mut s = Sauvegarde { elements: Vec::new(), partielle: false };
        let mut total = 0;
        for element in p.pasteboardItems().ok_or("presse-papiers illisible")?.iter() {
            let mut formats = Vec::new();
            for t in element.types().iter() {
                match element.dataForType(&t) {
                    Some(d) if total + d.len() <= TAILLE_MAX => {
                        total += d.len();
                        formats.push((t.to_string(), d.to_vec()));
                    }
                    _ => s.partielle = true,
                }
            }
            s.elements.push(formats);
        }
        if p.changeCount() != avant {
            return Err("le presse-papiers a changé pendant sa lecture".into());
        }
        Ok(s)
    })
}

/// Rend le contenu sauvegardé. Avec `attendu`, seulement si personne n'a écrit depuis ; Ok(false) sinon.
pub fn rendre(s: Sauvegarde, attendu: Option<i64>) -> Result<bool, String> {
    let _v = verrou();
    autoreleasepool(|_| {
        // Tout est préparé avant de vider : un échec laisse le presse-papiers tel quel.
        let mut objets: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = Vec::new();
        for formats in s.elements.iter().filter(|f| !f.is_empty()) {
            let e = NSPasteboardItem::new();
            for (t, d) in formats {
                // Un format refusé n'empêche pas de rendre les autres.
                e.setData_forType(&NSData::with_bytes(d), &NSString::from_str(t));
            }
            objets.push(ProtocolObject::from_retained(e));
        }
        let p = NSPasteboard::generalPasteboard();
        // Entre ce contrôle et l'écriture, une autre application garde un instant pour passer : macOS
        // n'offre pas de verrou.
        if attendu.is_some_and(|a| p.changeCount() as i64 != a) {
            return Ok(false);
        }
        p.clearContents();
        if !objets.is_empty() && !p.writeObjects(&NSArray::from_retained_slice(&objets)) {
            return Err("macOS a refusé de rendre le contenu du presse-papiers".into());
        }
        Ok(true)
    })
}

/// Écrit un texte que l'historique des gestionnaires de presse-papiers et les autres appareils Apple
/// ignorent. Rend le compteur de changements obtenu.
pub fn ecrire(texte: &str) -> Result<i64, String> {
    let _v = verrou();
    autoreleasepool(|_| {
        let p = NSPasteboard::generalPasteboard();
        p.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
        // SAFETY : constante d'AppKit.
        if !p.setString_forType(&NSString::from_str(texte), unsafe { NSPasteboardTypeString }) {
            return Err("macOS a refusé l'écriture dans le presse-papiers".into());
        }
        // Convention de nspasteboard.org, suivie par les gestionnaires connus.
        let vide = NSData::new();
        for t in [ns_string!("org.nspasteboard.ConcealedType"), ns_string!("org.nspasteboard.TransientType")] {
            p.setData_forType(Some(&vide), t);
        }
        Ok(p.changeCount() as i64)
    })
}

/// Ok(None) : pas de texte.
pub fn lire() -> Result<Option<String>, String> {
    let _v = verrou();
    autoreleasepool(|_| {
        let p = NSPasteboard::generalPasteboard();
        if p.respondsToSelector(sel!(accessBehavior)) && p.accessBehavior() == NSPasteboardAccessBehavior::AlwaysDeny {
            return Err("lecture du presse-papiers interdite à Sooavoice dans Réglages Système".into());
        }
        // SAFETY : constante d'AppKit.
        Ok(p.stringForType(unsafe { NSPasteboardTypeString }).map(|s| s.to_string()))
    })
}

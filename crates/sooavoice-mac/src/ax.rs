//! Lecture de l'API d'accessibilité (AX) : attributs, application et élément qui ont le clavier.

use crate::regles::Registre;
use objc2_application_services::{AXError, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{CFRange, CFRetained, CFString, CFType};
use std::ptr::{self, NonNull};
use std::sync::{Mutex, Once};

/// Attente maximale d'une réponse. Le système en admet 6 s ; la dictée ne peut pas attendre autant.
const ATTENTE_S: f32 = 1.0;

/// Objet racine, commun à toutes les applications.
fn systeme() -> CFRetained<AXUIElement> {
    static DELAI: Once = Once::new();
    // SAFETY : sans argument. Réglé sur l'objet racine, le délai vaut pour tout le processus.
    unsafe {
        let s = AXUIElement::new_system_wide();
        DELAI.call_once(|| {
            let _ = s.set_messaging_timeout(ATTENTE_S);
        });
        s
    }
}

/// Ok(None) : l'attribut existe sans valeur, ou n'existe pas pour cet élément. Err : illisible.
pub fn attribut(e: &AXUIElement, nom: &'static str) -> Result<Option<CFRetained<CFType>>, AXError> {
    let mut valeur: *const CFType = ptr::null();
    // SAFETY : `valeur` reçoit un objet dont nous devenons propriétaires (règle « Copy »).
    let r = unsafe { e.copy_attribute_value(&CFString::from_static_str(nom), NonNull::from(&mut valeur)) };
    recu(r, valeur)
}

fn attribut_avec(e: &AXUIElement, nom: &'static str, parametre: &CFType) -> Result<Option<CFRetained<CFType>>, AXError> {
    let mut valeur: *const CFType = ptr::null();
    // SAFETY : même règle de propriété ; `parametre` a le type attendu par l'attribut.
    let r = unsafe { e.copy_parameterized_attribute_value(&CFString::from_static_str(nom), parametre, NonNull::from(&mut valeur)) };
    recu(r, valeur)
}

fn recu(r: AXError, valeur: *const CFType) -> Result<Option<CFRetained<CFType>>, AXError> {
    match r {
        // SAFETY : objet rendu par une fonction « Copy » : un compte nous appartient.
        AXError::Success => Ok(NonNull::new(valeur.cast_mut()).map(|v| unsafe { CFRetained::from_raw(v) })),
        AXError::NoValue | AXError::AttributeUnsupported | AXError::ParameterizedAttributeUnsupported => Ok(None),
        e => Err(e),
    }
}

/// Unités UTF-16 telles quelles : une plage peut couper un caractère en deux.
fn unites(v: &CFType) -> Option<Vec<u16>> {
    let s = v.downcast_ref::<CFString>()?;
    let n = s.length();
    let mut u = vec![0; usize::try_from(n).ok()?];
    // SAFETY : `u` a la place de la chaîne entière.
    unsafe { s.characters(CFRange { location: 0, length: n }, u.as_mut_ptr()) };
    Some(u)
}

pub fn chaine(e: &AXUIElement, nom: &'static str) -> Result<Option<String>, AXError> {
    Ok(attribut(e, nom)?.and_then(|v| unites(&v)).map(|u| String::from_utf16_lossy(&u)))
}

pub fn chaine_utf16(e: &AXUIElement, nom: &'static str) -> Option<Vec<u16>> {
    unites(&*attribut(e, nom).ok()??)
}

/// Texte d'une plage, en unités UTF-16. None : l'application ne sait pas le donner.
pub fn texte_de_la_plage(e: &AXUIElement, debut: usize, longueur: usize) -> Option<Vec<u16>> {
    let mut plage = CFRange { location: debut.try_into().ok()?, length: longueur.try_into().ok()? };
    // SAFETY : le type annoncé est celui de `plage`.
    let v = unsafe { AXValue::new(AXValueType::CFRange, NonNull::from(&mut plage).cast()) }?;
    unites(&*attribut_avec(e, "AXStringForRange", &v).ok()??)
}

/// Sélection (début, longueur) en unités UTF-16 ; longueur nulle : simple curseur.
pub fn selection(e: &AXUIElement) -> Option<(usize, usize)> {
    let v = attribut(e, "AXSelectedTextRange").ok()??;
    let mut plage = CFRange { location: 0, length: 0 };
    // SAFETY : `value` vérifie elle-même que la valeur est du type demandé.
    let lue = unsafe { v.downcast_ref::<AXValue>()?.value(AXValueType::CFRange, NonNull::from(&mut plage).cast()) };
    // `kCFNotFound` (-1) : pas de curseur.
    if !lue {
        return None;
    }
    Some((plage.location.try_into().ok()?, plage.length.try_into().ok()?))
}

fn element(e: &AXUIElement, nom: &'static str) -> Option<CFRetained<AXUIElement>> {
    attribut(e, nom).ok()??.downcast::<AXUIElement>().ok()
}

fn pid(e: &AXUIElement) -> Option<i32> {
    let mut p = 0;
    // SAFETY : écrit un entier local.
    (unsafe { e.pid(NonNull::from(&mut p)) } == AXError::Success && p > 0).then_some(p)
}

/// Processus de l'application qui reçoit le clavier, selon AX. Ce peut être un panneau posé devant
/// l'application active (Spotlight, terminal à raccourci). None : illisible, ou pas d'autorisation.
pub fn pid_du_clavier() -> Option<i32> {
    pid(&*element(&systeme(), "AXFocusedApplication")?)
}

fn application(pid: i32) -> CFRetained<AXUIElement> {
    systeme();
    // SAFETY : un numéro périmé donne un élément dont les lectures échouent.
    unsafe { AXUIElement::new_application(pid) }
}

pub fn fenetre_active(pid: i32) -> Option<CFRetained<AXUIElement>> {
    element(&application(pid), "AXFocusedWindow")
}

pub fn element_actif(pid: i32) -> Option<CFRetained<AXUIElement>> {
    element(&application(pid), "AXFocusedUIElement")
}

struct Objet(CFRetained<AXUIElement>);
// SAFETY : objet immuable dont le compte de références est atomique ; il n'est que comparé (CFEqual),
// toujours sous le verrou de son registre.
unsafe impl Send for Objet {}
impl PartialEq for Objet {
    fn eq(&self, autre: &Self) -> bool {
        *self.0 == *autre.0
    }
}

/// Au-dessus de tout numéro de fenêtre du système (32 bits).
static FENETRES: Mutex<Registre<Objet>> = Mutex::new(Registre::new(1 << 33, 64));
static ELEMENTS: Mutex<Registre<Objet>> = Mutex::new(Registre::new(1 << 40, 256));

pub fn numero_de_fenetre(e: CFRetained<AXUIElement>) -> isize {
    FENETRES.lock().unwrap_or_else(|e| e.into_inner()).numero(Objet(e))
}

pub fn numero_d_element(e: CFRetained<AXUIElement>) -> isize {
    ELEMENTS.lock().unwrap_or_else(|e| e.into_inner()).numero(Objet(e))
}

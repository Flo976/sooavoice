//! Fenêtre et application qui reçoivent le clavier.

use crate::{autorisations, ax, regles};
use objc2::MainThreadMarker;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType};
use objc2_core_graphics::{
    CGWindowID, CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
};
use std::sync::atomic::{AtomicI32, Ordering};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fenetre {
    /// Pour Sooavoice : `NSWindow.windowNumber`. Pour les autres : un numéro stable tant que la fenêtre
    /// vit, sans sens pour le système.
    pub id: isize,
    pub pid: i32,
    /// Nom du programme (« TextEdit »), "" si illisible.
    pub nom: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    /// Identifiant de l'application (« com.apple.TextEdit »), ou [`regles::BUREAU`]. "" si inconnu.
    pub paquet: String,
    /// Élément qui a le clavier ; 0 : inconnu.
    pub element: isize,
    pub menu_ouvert: bool,
}

fn application(pid: i32) -> Option<Retained<NSRunningApplication>> {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
}

/// L'application de devant selon AX si l'autorisation est donnée (réponse immédiate, panneaux compris),
/// sinon selon AppKit, qui n'est à jour que si la boucle principale tourne.
///
/// AX se tait parfois sur l'application de devant tout en répondant sur ses champs : vu sur macOS 15 pendant
/// qu'une demande d'autorisation du système est à l'écran.
pub(crate) fn pid_devant() -> Option<i32> {
    let ax = autorisations::accordee(autorisations::Autorisation::Accessibilite).then(ax::pid_du_clavier).flatten();
    ax.or_else(|| Some(NSWorkspace::sharedWorkspace().frontmostApplication()?.processIdentifier())).filter(|p| *p > 0)
}

fn moi(pid: i32) -> bool {
    u32::try_from(pid) == Ok(std::process::id())
}

pub fn au_premier_plan() -> Option<Fenetre> {
    autoreleasepool(|_| {
        let pid = pid_devant()?;
        Some(Fenetre { id: identifiant(pid), pid, nom: nom_du_programme(pid) })
    })
}

/// Le numéro seul, pour les contrôles répétés pendant la frappe.
pub fn id_au_premier_plan() -> Option<isize> {
    autoreleasepool(|_| Some(identifiant(pid_devant()?)))
}

/// Sans fenêtre lisible, un numéro propre à l'application : il change au moins avec elle.
fn identifiant(pid: i32) -> isize {
    // Nos fenêtres ne se demandent pas par AX : la réponse viendrait du fil qui pose la question.
    if let Some(f) = (!moi(pid)).then(|| ax::fenetre_active(pid)).flatten() {
        return ax::numero_de_fenetre(f);
    }
    fenetre_a_l_ecran(pid).map_or((1 << 32) + pid as isize, |n| n as isize)
}

pub fn details(pid: i32) -> Details {
    autoreleasepool(|_| {
        let mut paquet = application(pid).and_then(|a| a.bundleIdentifier()).map(|s| s.to_string()).unwrap_or_default();
        if moi(pid) {
            return Details { paquet, ..Default::default() };
        }
        if paquet.eq_ignore_ascii_case(regles::FINDER) {
            let role = ax::fenetre_active(pid).and_then(|f| ax::chaine(&f, "AXRole").ok().flatten());
            if role.as_deref() != Some("AXWindow") {
                paquet = regles::BUREAU.into();
            }
        }
        let Some(e) = ax::element_actif(pid) else { return Details { paquet, ..Default::default() } };
        let menu_ouvert = ax::chaine(&e, "AXRole").ok().flatten().is_some_and(|r| regles::est_un_menu(&r));
        Details { paquet, element: ax::numero_d_element(e), menu_ouvert }
    })
}

/// Nom du fichier exécuté, sans extension sur Mac. "" : illisible.
pub fn nom_du_programme(pid: i32) -> String {
    let mut chemin = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY : tampon local de la taille annoncée.
    let n = unsafe { libc::proc_pidpath(pid, chemin.as_mut_ptr().cast(), chemin.len() as u32) };
    let chemin = String::from_utf8_lossy(&chemin[..usize::try_from(n).unwrap_or(0)]).into_owned();
    chemin.rsplit('/').next().unwrap_or_default().to_string()
}

fn nombre(d: &CFDictionary<CFString, CFType>, cle: &CFString) -> Option<i64> {
    d.get(cle)?.downcast_ref::<CFNumber>()?.as_i64()
}

/// Descriptions des fenêtres, de la plus proche à la plus lointaine : (numéro, processus, niveau). Leur
/// titre demanderait une autorisation ; ces trois nombres, non.
fn descriptions(option: CGWindowListOption, autour: CGWindowID) -> Vec<(i64, i64, i64)> {
    let Some(liste) = CGWindowListCopyWindowInfo(option, autour) else { return Vec::new() };
    // SAFETY : cette fonction rend un tableau de dictionnaires à clés CFString.
    let liste = unsafe { liste.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    // SAFETY : clés constantes de CoreGraphics.
    let (numero, processus, niveau) = unsafe { (kCGWindowNumber, kCGWindowOwnerPID, kCGWindowLayer) };
    liste.iter().filter_map(|d| Some((nombre(&d, numero)?, nombre(&d, processus)?, nombre(&d, niveau)?))).collect()
}

/// Première fenêtre ordinaire (niveau 0) de ce processus.
fn fenetre_a_l_ecran(pid: i32) -> Option<i64> {
    let option = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    descriptions(option, 0).into_iter().find(|(_, p, niveau)| *p == pid as i64 && *niveau == 0).map(|(n, ..)| n)
}

/// Cette fenêtre du système est-elle à Sooavoice ?
pub fn est_a_nous(numero: i64) -> bool {
    let Ok(id) = CGWindowID::try_from(numero) else { return false };
    id != 0 && descriptions(CGWindowListOption::OptionIncludingWindow, id).iter().any(|(n, p, _)| *n == numero && *p == std::process::id() as i64)
}

// ------------------------------------------------------------------ rendre la main

/// Dernière application active qui n'est pas Sooavoice. 0 : aucune encore.
static DERNIERE: AtomicI32 = AtomicI32::new(0);

pub(crate) fn noter_l_application_active() {
    if let Some(a) = NSWorkspace::sharedWorkspace().frontmostApplication() {
        let pid = a.processIdentifier();
        let paquet = a.bundleIdentifier().map(|s| s.to_string()).unwrap_or_default();
        if pid > 0 && !moi(pid) && !regles::est_du_systeme(&paquet) {
            DERNIERE.store(pid, Ordering::Relaxed);
        }
    }
}

/// Si Sooavoice est restée devant après un de ses menus, rend le premier plan à l'application d'avant.
pub fn rendre_la_main(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    if !app.isActive() {
        return;
    }
    if let Some(a) = application(DERNIERE.load(Ordering::Relaxed)).filter(|a| !a.isTerminated()) {
        // Depuis macOS 14, l'application active doit céder sa place avant.
        app.yieldActivationToApplication(&a);
        a.activateFromApplication_options(&NSRunningApplication::currentApplication(), NSApplicationActivationOptions::empty());
    }
}

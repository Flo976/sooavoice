//! Services de l'application. Sous X11, tout ; sous Wayland, la frappe et le presse-papiers seulement
//! ([`portail`]) ; sans l'un ni l'autre, rien.
//!
//! Aucune de ces fonctions ne doit tourner sur le fil principal quand la fenêtre visée appartient à
//! Sooavoice : c'est ce fil qui répond alors au presse-papiers et à la lecture du champ.

use std::time::Duration;

pub mod champ;
mod clavier;
pub mod fenetres;
pub mod notification;
pub mod portail;
pub mod presse_papiers;
pub mod saisies;
mod serveur;
pub mod session_bureau;
mod wayland;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touche {
    Entree,
    Coller,
    CollerTerminal,
    Copier,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fenetre {
    pub id: u64,
    /// 0 : inconnu.
    pub pid: u32,
    pub classe: String,
    pub titre: String,
}

/// Le bureau de la session en cours, par X11 ou par le portail.
///
/// `cible` est toujours le numéro de la fenêtre que l'appelant a contrôlée ([`Fenetre::id`]) : rien ne part
/// si une autre est au premier plan, même quand l'appel a dû attendre la fin d'une autre frappe.
pub trait Bureau: Send + Sync {
    /// Fenêtre au premier plan. None : inconnue.
    fn fenetre(&self) -> Option<Fenetre>;
    /// Une touche Ctrl, Alt, Maj ou Super est tenue. None : illisible.
    fn modificateurs(&self) -> Option<bool>;
    /// Erreur : nombre de caractères déjà tapés, et raison.
    fn frapper(&self, cible: u64, texte: &str) -> Result<(), (usize, String)>;
    /// `n` appuis. Erreur : nombre d'appuis déjà faits, et raison.
    fn touche(&self, cible: u64, t: Touche, n: usize) -> Result<(), (usize, String)>;
    /// `n` Retour arrière ; `mots` : Ctrl+Retour arrière. `vues` : [`saisies::total`] relevé au moment où
    /// l'effacement est décidé, le même pour tous ses paquets. Une frappe ou un clic de l'utilisateur
    /// depuis : plus rien n'est effacé. Erreur : nombre d'appuis déjà faits, et raison.
    fn effacer(&self, cible: u64, mots: bool, n: usize, vues: u64) -> Result<(), (usize, String)>;
    /// Temps écoulé depuis la dernière frappe ou le dernier geste. None : illisible.
    fn inactif_depuis(&self) -> Option<Duration>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Session {
    X11,
    Portail,
    /// Aucune frappe possible, et pourquoi.
    Aucune(String),
}

/// Lue une fois, au premier appel. `Portail` : Wayland.
pub fn session() -> &'static Session {
    static SESSION: std::sync::OnceLock<Session> = std::sync::OnceLock::new();
    SESSION.get_or_init(|| {
        let present = |nom| std::env::var_os(nom).is_some_and(|v| !v.is_empty());
        let genre = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
        if sous_wayland(present("WAYLAND_DISPLAY"), &genre) {
            return Session::Portail;
        }
        match clavier::x11() {
            Ok(_) => Session::X11,
            Err(e) => Session::Aucune(e.clone()),
        }
    })
}

/// WAYLAND_DISPLAY l'emporte : sous Wayland, DISPLAY existe aussi (XWayland), et XTEST n'atteindrait
/// que les fenêtres de XWayland.
fn sous_wayland(affichage: bool, genre: &str) -> bool {
    affichage || genre.eq_ignore_ascii_case("wayland")
}

/// None : aucune session où taper.
pub fn bureau() -> Option<&'static dyn Bureau> {
    match session() {
        Session::X11 => clavier::x11().as_ref().ok().map(|b| b as &dyn Bureau),
        Session::Portail => Some(&portail::Portail),
        Session::Aucune(_) => None,
    }
}

/// Ce que seule une session X11 permet : fenêtres, menus, frappes de l'utilisateur. Sous Wayland, XWayland
/// répondrait, mais pour ses seules fenêtres.
fn x11_entier() -> Option<&'static clavier::X11> {
    if *session() == Session::X11 { clavier::x11().as_ref().ok() } else { None }
}

/// Faux : un caractère manque au clavier et il n'y a plus de touche libre pour lui (ou la disposition est
/// illisible). Rien ne serait tapé : ce texte est à coller.
pub fn tapable(texte: &str) -> bool {
    match session() {
        Session::Portail => portail::tapable(texte),
        _ => x11_entier().is_some_and(|b| b.tapable(texte)),
    }
}

/// Terminaux que le relais ne nomme pas.
const AUTRES_TERMINAUX: &[&str] = &[
    "lxterm", "koi8rxterm", "x-terminal-emulator", "org.kde.konsole", "org.kde.yakuake", "qmlkonsole", "org.gnome.terminal",
    "pantheon-terminal", "cosmic-term", "com.system76.cosmicterm", "ddterm", "com.github.amezin.ddterm", "mlterm", "roxterm",
    "kterm", "zutty", "sterm", "evilvte", "tym", "putty", "termius", "termius-app", "warp-terminal", "waveterm", "electerm",
    "extraterm",
];

/// Raisons d'arrêt que l'application distingue ; les autres sont dites telles quelles.
pub const TOUCHE_TENUE: &str = "une touche Ctrl, Alt, Maj ou Super est tenue";
pub const MENU_OUVERT: &str = "un menu est ouvert";
pub const AUCUNE_FENETRE: &str = "aucune fenêtre connue au premier plan";

/// Le noyau coupe le nom d'un processus à quinze caractères (« gnome-terminal- »).
fn nomme(liste: &[&str], noms: &[&str]) -> bool {
    let coupe = |n: &str| n.len() == 15 && liste.iter().any(|l| l.as_bytes().get(..15).is_some_and(|d| d.eq_ignore_ascii_case(n.as_bytes())));
    crate::x11::matches_any(liste, noms) || noms.iter().any(|n| coupe(n))
}

/// Un de ces noms (classe de la fenêtre, nom du processus) est celui d'un terminal.
pub fn est_terminal(noms: &[&str]) -> bool {
    nomme(crate::x11::TERMINALS, noms) || nomme(AUTRES_TERMINAUX, noms)
}

/// Un de ces noms est celui d'un bureau à distance : la frappe partirait sur une autre machine.
pub fn est_bureau_distant(noms: &[&str]) -> bool {
    nomme(crate::x11::REMOTE_DESKTOPS, noms)
}

/// Un menu est ouvert : il recevrait les touches. None : illisible.
pub fn menu_ouvert() -> Option<bool> {
    x11_entier()?.menu_ouvert()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wayland_l_emporte() {
        assert!(sous_wayland(true, "x11"), "XDG_SESSION_TYPE périmé");
        assert!(sous_wayland(false, "Wayland"));
        assert!(!sous_wayland(false, "x11"));
        assert!(!sous_wayland(false, ""));
    }

    #[test]
    fn programmes_a_part() {
        assert!(est_terminal(&["XTerm", ""]));
        assert!(est_terminal(&["", "wezterm-gui"]));
        assert!(!est_terminal(&["Gedit", "gedit"]));
        assert!(!est_terminal(&["", ""]));
        // Noms coupés par le noyau, et noms voisins.
        assert!(est_terminal(&["", "gnome-terminal-"]) && est_terminal(&["org.kde.konsole", ""]));
        assert!(!est_terminal(&["", "gnome-text-edit"]) && !est_terminal(&["Terminator2"]));
        assert!(est_bureau_distant(&["", "gnome-connectio"]));
        assert!(est_bureau_distant(&["org.remmina.Remmina", "remmina"]));
    }
}

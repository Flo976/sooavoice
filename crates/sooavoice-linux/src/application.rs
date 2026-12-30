//! Services de l'application : pas encore portés, tout est refusé.

use std::time::Duration;

fn pas_encore(quoi: &str) -> String {
    format!("{quoi} : pas encore porté sur ce système")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touche {
    Entree,
    RetourArriere,
    MotArriere,
    Coller,
    CollerTerminal,
    Copier,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fenetre {
    pub id: u64,
    pub pid: u32,
    pub classe: String,
    pub titre: String,
}

/// Le bureau de la session en cours, par X11 ou par le portail.
pub trait Bureau: Send + Sync {
    /// Fenêtre au premier plan. None : inconnue.
    fn fenetre(&self) -> Option<Fenetre>;
    /// Une touche Ctrl, Alt, Maj ou Super est tenue. None : illisible.
    fn modificateurs(&self) -> Option<bool>;
    /// Erreur : nombre de caractères déjà tapés, et raison.
    fn frapper(&self, texte: &str) -> Result<(), (usize, String)>;
    /// `n` appuis. Erreur : nombre d'appuis déjà faits, et raison.
    fn touche(&self, t: Touche, n: usize) -> Result<(), (usize, String)>;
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

pub fn session() -> &'static Session {
    static SESSION: std::sync::OnceLock<Session> = std::sync::OnceLock::new();
    SESSION.get_or_init(|| Session::Aucune(pas_encore("session graphique")))
}

/// None : aucune session où taper.
pub fn bureau() -> Option<&'static dyn Bureau> {
    None
}

pub mod presse_papiers {
    use std::time::Instant;

    /// Texte offert aux autres applications. Sans valeur tant que [`offrir`] n'est pas porté.
    pub struct Offre(std::convert::Infallible);

    pub fn offrir(_texte: &str) -> Result<Offre, String> {
        Err(super::pas_encore("presse-papiers"))
    }

    impl Offre {
        /// Vrai dès qu'une application a lu le texte ; faux si `fin` passe avant.
        pub fn attendre_lecture(&self, _fin: Instant) -> bool {
            match self.0 {}
        }
    }

    /// Ok(None) : pas de texte.
    pub fn lire() -> Result<Option<String>, String> {
        Err(super::pas_encore("presse-papiers"))
    }

    /// Texte sélectionné à la souris (PRIMARY).
    pub fn selection_primaire() -> Result<Option<String>, String> {
        Err(super::pas_encore("capture de la sélection"))
    }
}

pub mod saisies {
    /// Faux : les frappes ne sont pas suivies, donc rien n'est jamais effacé.
    pub fn demarrer() -> bool {
        false
    }

    pub fn touches() -> u64 {
        0
    }

    pub fn clics() -> u64 {
        0
    }
}

/// Champ qui a le focus dans le bureau, par AT-SPI.
pub mod champ {
    /// None : nature inconnue, donc refus.
    pub fn mot_de_passe() -> Option<bool> {
        None
    }

    /// Au plus `n` caractères avant le curseur, et s'il y a une sélection. None : illisible.
    pub fn avant_curseur(_n: usize) -> Option<(String, bool)> {
        None
    }
}

pub mod fenetres {
    /// Fenêtres ouvertes, pour le titre de la réunion.
    pub fn titres() -> Vec<super::Fenetre> {
        Vec::new()
    }
}

pub mod session_bureau {
    /// `verrou` : écran verrouillé (vrai) ou rouvert. `fin` : la session se ferme.
    pub fn suivre(_verrou: Box<dyn Fn(bool) + Send>, _fin: Box<dyn Fn() + Send>) -> Result<(), String> {
        Err(super::pas_encore("suivi de la session"))
    }
}

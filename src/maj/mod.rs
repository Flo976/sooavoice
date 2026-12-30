//! Mise à jour en un clic : chercher une version plus récente, la télécharger, la vérifier, puis
//! laisser l'installateur la poser et relancer Sooavoice.
//!
//! - `version` : comparaison ; `publication` : lecture de la réponse de GitHub (aucune adresse n'en
//!   est reprise, elles sont refaites ici) ; `reseau` : HTTPS par WinHTTP, redirections contrôlées ;
//! - `paquet` : dossier réservé, fichier gardé ouvert sans partage en écriture, SHA-256 ;
//! - `relais` : copie de l'exe, hors du dossier d'installation, qui lance l'installateur, attend sa
//!   fin et relance l'application avec les mêmes droits ;
//! - `suivi` : où on en est, sans fenêtre ni réseau. L'App (`app::maj`) relie le tout.
//!
//! Rien n'est envoyé à part la requête : ni identifiant, ni version, ni réglage.
//!
//! Linux et Mac (`portable`) : la nouvelle version est annoncée et sa page s'ouvre ; rien n'est téléchargé ici.

#[cfg(windows)]
pub mod paquet;
#[cfg(not(windows))]
mod portable;
pub mod publication;
#[cfg(windows)]
pub mod relais;
#[cfg(windows)]
pub mod reseau;
pub mod suivi;
pub mod version;

#[cfg(not(windows))]
pub use portable::{paquet, relais, reseau};
use publication::Publication;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Dépôt où les versions sont publiées.
pub const DEPOT: &str = "Flo976/sooavoice";

/// Pourquoi une recherche ou une mise à jour n'a pas abouti. `Display` : la phrase montrée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Echec {
    HorsLigne,
    /// Certificat refusé (horloge fausse, réseau qui intercepte les connexions).
    Certificat,
    /// Trop de demandes depuis cette adresse.
    Limite,
    Serveur(u32),
    /// Réponse incompréhensible, ou plus longue que prévu.
    Illisible,
    /// Adresse ou redirection refusée.
    Adresse,
    Empreinte,
    /// Le téléchargement s'est arrêté avant la fin.
    Coupe,
    DisquePlein,
    Disque(String),
    Relais(String),
    Annule,
}

impl std::fmt::Display for Echec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Echec::HorsLigne => "GitHub ne répond pas. Vérifiez la connexion à Internet.",
            Echec::Certificat => "La connexion sécurisée à GitHub a échoué. Vérifiez la date et l'heure de l'ordinateur.",
            Echec::Limite => "GitHub reçoit trop de demandes. Réessayez dans une heure.",
            Echec::Serveur(code) => return write!(f, "GitHub a répondu par une erreur ({code}). Réessayez plus tard."),
            Echec::Illisible => "La réponse de GitHub n'a pas pu être lue. Réessayez plus tard.",
            Echec::Adresse => "Le téléchargement menait à une adresse inconnue. Il a été refusé.",
            Echec::Empreinte => "Le fichier reçu n'est pas celui publié. Il a été supprimé, rien n'a été installé.",
            Echec::Coupe => "Le téléchargement s'est arrêté avant la fin. Réessayez.",
            Echec::DisquePlein => "Il n'y a pas assez de place sur le disque.",
            Echec::Disque(e) => return write!(f, "Le fichier n'a pas pu être écrit ({e})."),
            Echec::Relais(e) => return write!(f, "La mise à jour n'a pas pu commencer ({e}). Rien n'a changé."),
            Echec::Annule => "Mise à jour annulée.",
        })
    }
}

impl From<std::io::Error> for Echec {
    fn from(e: std::io::Error) -> Self {
        match e.raw_os_error() {
            // ERROR_HANDLE_DISK_FULL, ERROR_DISK_FULL
            #[cfg(windows)]
            Some(39 | 112) => Echec::DisquePlein,
            #[cfg(not(windows))]
            Some(libc::ENOSPC | libc::EDQUOT) => Echec::DisquePlein,
            _ => Echec::Disque(e.to_string()),
        }
    }
}

/// Ce que les fils de travail et les bulles disent à l'App. `op` : l'opération concernée ; une
/// réponse d'une opération abandonnée est ignorée.
#[derive(Debug, Clone)]
pub enum Evenement {
    Trouve { op: u64, resultat: Result<Option<Publication>, Echec> },
    Progression { op: u64, recu: u64 },
    /// Tout est vérifié : le relais attend l'ordre d'installer.
    Pret { op: u64, relais: Arc<relais::Attente> },
    Echoue { op: u64, echec: Echec },
    /// L'installateur s'est terminé alors que cette application tourne encore.
    Fini { op: u64, code: u32 },
    /// Bouton de la bulle.
    Voir,
}

/// Envoi vers l'App (canal de la boucle principale).
pub type Envoi = Arc<dyn Fn(Evenement) + Send + Sync>;

/// Interruption demandée par l'utilisateur, lue par le fil qui télécharge.
#[derive(Debug, Clone, Default)]
pub struct Annule(Arc<AtomicBool>);

impl Annule {
    pub fn demander(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    pub fn verifier(&self) -> Result<(), Echec> {
        if self.0.load(Ordering::Relaxed) { Err(Echec::Annule) } else { Ok(()) }
    }
}

/// Cherche la dernière version publiée, sur son propre fil.
pub fn chercher(op: u64, envoi: Envoi) {
    let e = envoi.clone();
    let r = std::thread::Builder::new().name("sv-maj".into()).spawn(move || {
        let resultat = reseau::Reseau::nouveau()
            .and_then(|r| r.derniere_publication())
            .map(|p| p.filter(|p| p.version > version::Version::actuelle()));
        if let Err(e) = &resultat {
            tracing::warn!("recherche de mise à jour : {e:?}");
        }
        envoi(Evenement::Trouve { op, resultat });
    });
    if let Err(x) = r {
        e(Evenement::Trouve { op, resultat: Err(Echec::Disque(x.to_string())) });
    }
}

/// Télécharge, vérifie et prépare le relais, sur son propre fil. Rien n'est installé avant
/// `Attente::installer`.
pub fn telecharger(op: u64, p: Publication, exe: std::path::PathBuf, annule: Annule, envoi: Envoi) {
    let e = envoi.clone();
    let r = std::thread::Builder::new().name("sv-maj".into()).spawn(move || {
        let suivi = envoi.clone();
        let r = reseau::Reseau::nouveau()
            .and_then(|r| paquet::telecharger(&r, &p, &annule, &|recu| suivi(Evenement::Progression { op, recu })))
            .and_then(|paquet| relais::preparer(op, paquet, &exe, &annule, envoi.clone()));
        match r {
            Ok(relais) => envoi(Evenement::Pret { op, relais }),
            Err(echec) => {
                tracing::warn!("mise à jour : {echec:?}");
                envoi(Evenement::Echoue { op, echec });
            }
        }
    });
    if let Err(x) = r {
        e(Evenement::Echoue { op, echec: Echec::Relais(x.to_string()) });
    }
}

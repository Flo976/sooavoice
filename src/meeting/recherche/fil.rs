//! La recherche sur son propre fil : ni la lecture des fichiers ni une question ne retiennent la fenêtre.

use super::{Index, Reponse};
use crossbeam_channel::{Receiver, Sender, TryRecvError, unbounded};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Pendant une question, le dossier est regardé au plus une fois par :
const REGARD: Duration = Duration::from_secs(3);
/// Première lecture longue : une réponse provisoire au plus une fois par :
const PROVISOIRE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq)]
pub struct Demande {
    pub racine: PathBuf,
    pub n: u32,
    pub question: String,
    /// Filtres retirés (leur texte).
    pub sans: Vec<String>,
}

enum Ordre {
    /// La liste des réunions est montrée ou a changé.
    Preparer(PathBuf),
    Chercher(Demande),
}

/// Fil de recherche. L'oublier l'arrête et libère l'index.
pub struct Fil(Sender<Ordre>);

impl Fil {
    pub fn lancer(repondre: impl Fn(&Reponse) + Send + 'static) -> std::io::Result<Self> {
        let (tx, rx) = unbounded();
        std::thread::Builder::new().name("sv-recherche".into()).spawn(move || tourner(&rx, repondre))?;
        Ok(Self(tx))
    }
    /// Lit d'avance ce qui a changé. Faux si le fil s'est arrêté.
    pub fn preparer(&self, racine: PathBuf) -> bool {
        self.0.send(Ordre::Preparer(racine)).is_ok()
    }
    /// Seule la dernière demande reçoit une réponse, et de nouveau si les réunions changent. Faux si le fil
    /// s'est arrêté.
    pub fn chercher(&self, d: Demande) -> bool {
        self.0.send(Ordre::Chercher(d)).is_ok()
    }
}

fn tourner(rx: &Receiver<Ordre>, repondre: impl Fn(&Reponse)) {
    let mut index = Index::default();
    let mut racine = PathBuf::new();
    let mut demande: Option<Demande> = None;
    let mut regarde: Option<Instant> = None;
    let mut repondu = Instant::now();
    let (mut a_repondre, mut a_regarder) = (false, false);
    loop {
        // Les ordres en attente, le dernier l'emporte ; sans rien à faire, le fil dort.
        let mut ordre = if index.a_lire() == 0 && !a_repondre && !a_regarder { rx.recv().map_err(|_| TryRecvError::Disconnected) } else { rx.try_recv() };
        let mut nouvelle = false;
        loop {
            let r = match ordre {
                Ok(Ordre::Preparer(r)) => {
                    a_regarder = true;
                    r
                }
                Ok(Ordre::Chercher(d)) => {
                    let r = d.racine.clone();
                    demande = Some(d);
                    nouvelle = true;
                    r
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            };
            if r != racine {
                racine = r;
                regarde = None;
            }
            ordre = rx.try_recv();
        }
        a_repondre |= nouvelle;
        if regarde.is_none() {
            index.balayer(&racine);
            regarde = Some(Instant::now());
            a_regarder = false;
            a_repondre = demande.is_some();
        }
        // Tout est lu, ou l'on tape : réponse immédiate. Sinon, de temps en temps.
        if a_repondre && (index.a_lire() == 0 || nouvelle || repondu.elapsed() >= PROVISOIRE) {
            if let Some(d) = &demande {
                repondre(&index.chercher(d.n, &d.question, &d.sans, chrono::Local::now().date_naive()));
            }
            repondu = Instant::now();
            // Une réponse provisoire sera complétée.
            a_repondre = index.a_lire() > 0;
            a_regarder |= regarde.is_none_or(|t| t.elapsed() >= REGARD);
            continue;
        }
        if index.a_lire() > 0 {
            index.lire_un_lot();
            a_repondre = demande.is_some();
        } else if a_regarder {
            a_repondre |= index.balayer(&racine) && demande.is_some();
            regarde = Some(Instant::now());
            a_regarder = false;
        }
    }
}

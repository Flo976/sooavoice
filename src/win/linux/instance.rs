//! Instance unique, sous Linux et macOS : un verrou de fichier, que le système rend à la mort du
//! processus, et un socket par lequel un autre lancement parle à l'instance en cours.
//!
//! Une demande par connexion, une ligne : « fenetre » (deuxième lancement) ou « quitter »,
//! ou « basculer ». Réponse :
//! « oui » si l'application l'a reçue, « pas encore » si elle démarre. « ici » demande seulement si
//! quelqu'un est là.

use std::fs::{File, TryLockError};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};

/// Ce qu'un autre lancement demande à l'instance en cours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Demande {
    /// `sooavoice` lancé une deuxième fois : ouvrir la grande fenêtre.
    Fenetre,
    /// `sooavoice quitter` : arrêt propre.
    Quitter,
    /// `sooavoice basculer` : démarre ou arrête l'écoute, comme le raccourci. Pour un raccourci du bureau,
    /// seul possible sous Wayland.
    Basculer,
}

type Recevoir = Arc<dyn Fn(Demande) + Send + Sync>;
type Place = Arc<Mutex<Option<Recevoir>>>;

/// Qui reçoit les demandes de cette application.
static RECEVEUR: std::sync::LazyLock<Place> = std::sync::LazyLock::new(Default::default);

/// Pour la boucle d'événements : `f` est appelée depuis un autre fil à chaque demande. Avant cet appel,
/// les demandes sont refusées et l'autre lancement réessaie.
pub fn recevoir(f: impl Fn(Demande) + Send + Sync + 'static) {
    *RECEVEUR.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(f));
}

pub struct SingleInstance {
    socket: PathBuf,
    fini: Arc<AtomicBool>,
    ecoute: Option<std::thread::JoinHandle<()>>,
    verrou: File,
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        self.fini.store(true, Ordering::SeqCst);
        // Réveille l'écoute, qui voit la fin.
        let reveillee = UnixStream::connect(&self.socket).is_ok();
        if let Some(t) = self.ecoute.take().filter(|_| reveillee) {
            let _ = t.join();
        }
        let _ = std::fs::remove_file(&self.socket);
        // Rendu en dernier, et explicitement : un processus en cours de lancement en garde une copie un
        // instant, qui le retiendrait.
        let _ = self.verrou.unlock();
    }
}

/// Some = on est la première instance. None = une autre tourne déjà ; elle est prévenue et ouvre sa
/// grande fenêtre, sauf si ce lancement vient de l'ouverture de la session (`prevenir` faux).
pub fn acquire(prevenir: bool) -> Result<Option<SingleInstance>> {
    acquerir(&dossier()?, prevenir, RECEVEUR.clone())
}

/// Demande à l'instance en cours de s'arrêter proprement. Faux si elle n'a pas reçu la demande.
pub fn ask_running_to_quit() -> bool {
    dossier().is_ok_and(|d| demander(&d, "quitter"))
}

/// Démarre ou arrête l'écoute de l'instance en cours. Faux si elle n'a pas reçu la demande.
#[allow(dead_code)] // `sooavoice basculer`, à brancher dans main.rs
pub fn basculer() -> bool {
    dossier().is_ok_and(|d| demander(&d, "basculer"))
}

/// Vrai si une instance tourne et répond.
pub fn is_running() -> bool {
    dossier().is_ok_and(|d| demander(&d, "ici"))
}

/// Dossier de la session (`$XDG_RUNTIME_DIR`, lisible par ce seul compte), sinon celui des données.
fn dossier() -> Result<PathBuf> {
    match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute() && d.is_dir()) {
        Some(d) => Ok(d.join("sooavoice")),
        None => Ok(crate::sys::dossiers::local()?.join("Sooavoice").join("instance")),
    }
}

/// Essais (un tous les 100 ms) pour prévenir une instance qui démarre.
const ESSAIS: u32 = 20;
/// Une instance bloquée ne bloque pas les autres lancements.
const DELAI: Duration = Duration::from_secs(1);

fn acquerir(dossier: &Path, prevenir: bool, receveur: Place) -> Result<Option<SingleInstance>> {
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dossier).with_context(|| format!("création de {}", dossier.display()))?;
    // Un dossier déjà là, ouvert à d'autres comptes, est refermé ; s'il n'est pas à nous, c'est une erreur.
    std::fs::set_permissions(dossier, std::fs::Permissions::from_mode(0o700)).with_context(|| format!("droits de {}", dossier.display()))?;
    let verrou = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dossier.join("verrou")).context("verrou de l'instance")?;
    if let Err(e) = verrou.try_lock() {
        if let TryLockError::Error(e) = e {
            return Err(e).context("verrou de l'instance");
        }
        if prevenir && !(0..ESSAIS).any(|i| {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(100));
            }
            demander(dossier, "fenetre")
        }) {
            tracing::warn!("Sooavoice tourne déjà, mais n'a pas répondu");
        }
        return Ok(None);
    }
    // Le verrou est à nous : ce socket est celui d'une instance morte.
    let socket = dossier.join("socket");
    let _ = std::fs::remove_file(&socket);
    let ecoute = UnixListener::bind(&socket).with_context(|| format!("écoute sur {}", socket.display()))?;
    let fini = Arc::new(AtomicBool::new(false));
    let f = fini.clone();
    let ecoute = std::thread::Builder::new().name("sv-instance".into()).spawn(move || ecouter(&ecoute, &receveur, &f)).context("fil de l'instance")?;
    Ok(Some(SingleInstance { socket, fini, ecoute: Some(ecoute), verrou }))
}

fn ecouter(ecoute: &UnixListener, receveur: &Place, fini: &AtomicBool) {
    for c in ecoute.incoming() {
        if fini.load(Ordering::SeqCst) {
            return;
        }
        match c {
            Ok(c) => {
                let _ = repondre(c, receveur);
            }
            // Trop de fichiers ouverts : sans pause, cette boucle prendrait un cœur entier.
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn repondre(c: UnixStream, receveur: &Place) -> std::io::Result<()> {
    c.set_read_timeout(Some(DELAI))?;
    c.set_write_timeout(Some(DELAI))?;
    let mut ligne = String::new();
    BufReader::new((&c).take(64)).read_line(&mut ligne)?;
    let demande = match ligne.trim_end() {
        "fenetre" => Some(Demande::Fenetre),
        "quitter" => Some(Demande::Quitter),
        "basculer" => Some(Demande::Basculer),
        "ici" => None,
        _ => return Ok(()),
    };
    let r = receveur.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let recu = match (demande, r) {
        (None, _) => true,
        (Some(d), Some(f)) => {
            f(d);
            true
        }
        (Some(_), None) => false,
    };
    (&c).write_all(if recu { b"oui\n" } else { b"pas encore\n" })
}

/// Vrai si l'instance en cours a répondu « oui ».
fn demander(dossier: &Path, quoi: &str) -> bool {
    let essai = || -> std::io::Result<bool> {
        let mut c = UnixStream::connect(dossier.join("socket"))?;
        c.set_read_timeout(Some(DELAI))?;
        c.set_write_timeout(Some(DELAI))?;
        c.write_all(format!("{quoi}\n").as_bytes())?;
        let mut r = String::new();
        BufReader::new(c.take(64)).read_line(&mut r)?;
        Ok(r == "oui\n")
    };
    essai().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervisor::essais::{attendre, mon_role, role};
    use std::time::Instant;

    fn dossier_d_essai(nom: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sooavoice-instance-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn vers(canal: crossbeam_channel::Sender<Demande>) -> Place {
        Arc::new(Mutex::new(Some(Arc::new(move |d| canal.send(d).unwrap()))))
    }

    #[test]
    fn deuxieme_lancement_reveille_le_premier() {
        let d = dossier_d_essai("reveil");
        let (tx, rx) = crossbeam_channel::unbounded();
        assert!(!demander(&d, "ici"));
        let premiere = acquerir(&d, true, vers(tx)).unwrap().unwrap();
        assert!(demander(&d, "ici") && rx.is_empty());
        assert!(acquerir(&d, true, Place::default()).unwrap().is_none());
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [Demande::Fenetre]);
        // Lancement par l'ouverture de la session : refusé aussi, sans rien ouvrir.
        assert!(acquerir(&d, false, Place::default()).unwrap().is_none());
        assert!(rx.is_empty());
        assert!(demander(&d, "quitter"));
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [Demande::Quitter]);
        assert!(demander(&d, "basculer"));
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [Demande::Basculer]);
        assert!(!demander(&d, "autre chose") && rx.is_empty());
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
        // Place rendue : on redevient la première instance.
        drop(premiere);
        assert!(!demander(&d, "ici"));
        assert!(acquerir(&d, true, Place::default()).unwrap().is_some());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn instance_qui_demarre_ne_promet_rien() {
        let d = dossier_d_essai("demarre");
        let receveur = Place::default();
        let _premiere = acquerir(&d, true, receveur.clone()).unwrap().unwrap();
        assert!(!demander(&d, "quitter") && !demander(&d, "basculer") && demander(&d, "ici"));
        // Prête pendant que l'autre lancement réessaie : la demande arrive.
        let (tx, rx) = crossbeam_channel::unbounded();
        let r = receveur.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            *r.lock().unwrap() = Some(Arc::new(move |d| tx.send(d).unwrap()));
        });
        assert!(acquerir(&d, true, Place::default()).unwrap().is_none());
        t.join().unwrap();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [Demande::Fenetre]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Tient le rôle de la première instance, dans un autre processus.
    #[test]
    fn role_de_la_premiere() {
        if mon_role().as_deref() != Some("instance") {
            return;
        }
        let (tx, rx) = crossbeam_channel::unbounded();
        recevoir(move |d| tx.send(d).unwrap());
        let _place = acquire(true).unwrap().expect("première instance");
        for d in rx {
            use std::io::Write;
            writeln!(std::fs::OpenOptions::new().create(true).append(true).open(std::env::var_os("SOOAVOICE_ESSAI_FICHIER").unwrap()).unwrap(), "{d:?}").unwrap();
            if d == Demande::Quitter {
                return;
            }
        }
    }

    #[test]
    fn deux_processus() {
        let d = dossier_d_essai("processus");
        std::fs::create_dir_all(&d).unwrap();
        let (place, journal) = (d.join("sooavoice"), d.join("journal"));
        let lancer = || {
            role(module_path!(), "role_de_la_premiere", "instance").env("XDG_RUNTIME_DIR", &d).env("SOOAVOICE_ESSAI_FICHIER", &journal).stdout(std::process::Stdio::null()).spawn().unwrap()
        };
        let mut p = lancer();
        attendre("la première instance", || demander(&place, "ici"));
        assert!(acquerir(&place, true, Place::default()).unwrap().is_none());
        attendre("la demande", || std::fs::read_to_string(&journal).is_ok_and(|t| t == "Fenetre\n"));
        // Tuée de force : son socket reste, son verrou non. La place est libre tout de suite.
        p.kill().unwrap();
        p.wait().unwrap();
        assert!(place.join("socket").exists() && !demander(&place, "ici"));
        let mut p = lancer();
        attendre("la suivante", || demander(&place, "ici"));
        let t = Instant::now();
        assert!(demander(&place, "quitter"));
        assert!(p.wait().unwrap().success() && t.elapsed() < Duration::from_secs(2));
        assert_eq!(std::fs::read_to_string(&journal).unwrap(), "Fenetre\nQuitter\n");
        assert!(!place.join("socket").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}

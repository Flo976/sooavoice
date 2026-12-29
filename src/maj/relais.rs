//! Relais : `sooavoice.exe maj-relais <installateur> <application>`, lancé depuis une COPIE de l'exe
//! rangée à côté de l'installateur vérifié. L'installateur arrête et remplace tout ce qui tourne
//! depuis le dossier d'installation : ce qui relance l'application ne peut donc pas y vivre.
//!
//! Lancé par l'application, il a les mêmes droits qu'elle, et les donne à l'installateur puis à
//! l'application relancée. Un installateur normal ne verrait pas une application en
//! administrateur (Windows lui cache son chemin) et trouverait ses fichiers occupés.
//!
//! Dialogue, une ligne à la fois : le relais dit `pret` (il tient son propre verrou sur
//! l'installateur) ; l'application répond `installer` ; à la fin il dit `fini <code>` ; si elle tourne
//! encore, l'application répond `vu`, sinon il la relance. Une application disparue avant `installer`,
//! ou qui annule, ferme le tube : rien n'est installé.

use super::paquet::{self, Paquet};
use super::{Annule, Echec, Envoi, Evenement};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

pub const COMMANDE: &str = "maj-relais";
/// Donné à l'application relancée, avec le code de l'installateur (0 : réussi). À garder d'une version
/// à l'autre : c'est l'ancienne qui le passe à la nouvelle.
pub const OPTION: &str = "--apres-maj=";
/// L'installateur n'a pas pu être lancé.
const NON_LANCE: u32 = 9999;
/// Le temps qu'un antivirus lise la copie de l'exe.
const ATTENTE_PRET: Duration = Duration::from_secs(60);
const COPIE: &str = "sooavoice-relais.exe";
/// Bibliothèques Visual C++, livrées à côté de l'exe : un PC peut ne pas les avoir ailleurs.
const BIBLIOTHEQUES: [&str; 3] = ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"];

/// Code de l'installateur, si cette application vient d'être relancée par le relais.
pub static RETOUR: OnceLock<u32> = OnceLock::new();

// ---------------------------------------------------------------- côté application

/// Relais prêt, qui attend l'ordre. Le lâcher sans `installer` annule tout.
pub struct Attente(Mutex<Box<dyn Write + Send>>);

impl std::fmt::Debug for Attente {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Attente(..)")
    }
}

impl Attente {
    fn nouvelle(e: impl Write + Send + 'static) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Box::new(e))))
    }
    /// Ce qui serait dit au relais arrive dans `vers`.
    #[cfg(test)]
    pub(crate) fn essai(vers: impl Write + Send + 'static) -> Arc<Self> {
        Self::nouvelle(vers)
    }
    fn dire(&self, l: &str) -> bool {
        let mut e = self.0.lock().unwrap_or_else(|e| e.into_inner());
        e.write_all(l.as_bytes()).and_then(|()| e.flush()).is_ok()
    }
    /// Lance l'installation. Faux : le relais a disparu, rien n'est lancé.
    pub fn installer(&self) -> bool {
        self.dire("installer\n")
    }
    /// L'installation est finie et cette application tourne encore : ne pas la relancer.
    pub fn vu(&self) {
        self.dire("vu\n");
    }
}

/// Copie l'exe à côté de l'installateur, lance le relais et attend qu'il soit prêt.
pub fn preparer(op: u64, paquet: Paquet, exe: &Path, annule: &Annule, envoi: Envoi) -> Result<Arc<Attente>, Echec> {
    let dossier = paquet.dossier.chemin().to_path_buf();
    let copie = dossier.join(COPIE);
    std::fs::copy(exe, &copie)?;
    for b in BIBLIOTHEQUES {
        let source = exe.with_file_name(b);
        if source.is_file() {
            std::fs::copy(source, dossier.join(b))?;
        }
    }
    let mut c = Command::new(&copie);
    c.arg(COMMANDE).arg(paquet.installateur()).arg(exe).current_dir(&dossier);
    annule.verifier()?;
    lancer(op, c, paquet, annule, envoi)
}

fn lancer(op: u64, mut c: Command, paquet: Paquet, annule: &Annule, envoi: Envoi) -> Result<Arc<Attente>, Echec> {
    let rate = |e: std::io::Error| Echec::Relais(e.to_string());
    let mut enfant = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(SANS_CONSOLE).spawn().map_err(rate)?;
    let (Some(entree), Some(sortie)) = (enfant.stdin.take(), enfant.stdout.take()) else {
        return Err(Echec::Relais("tubes".into()));
    };
    let (pret_tx, pret_rx) = crossbeam_channel::bounded(1);
    let suite = move |mut enfant: Child, paquet: Paquet| {
        let mut lignes = BufReader::new(sortie).lines().map_while(Result::ok);
        if lignes.next().as_deref() == Some("pret") {
            // Le relais tient maintenant l'installateur, ouvert pendant que notre verrou tenait encore.
            let Paquet { verrou, dossier } = paquet;
            drop(verrou);
            let _ = pret_tx.send(());
            envoi(match lignes.next().and_then(|l| l.strip_prefix("fini ")?.parse().ok()) {
                Some(code) => Evenement::Fini { op, code },
                // Annulée (l'App n'attend plus cette opération), ou relais disparu.
                None => Evenement::Echoue { op, echec: Echec::Relais("le programme d'aide s'est arrêté".into()) },
            });
            let _ = enfant.wait();
            drop(dossier);
        } else {
            drop(pret_tx);
            let _ = enfant.kill();
            let _ = enfant.wait();
            drop(paquet);
        }
    };
    std::thread::Builder::new().name("sv-maj-relais".into()).spawn(move || suite(enfant, paquet)).map_err(rate)?;
    let attente = Attente::nouvelle(entree);
    let fin = std::time::Instant::now() + ATTENTE_PRET;
    loop {
        annule.verifier()?;
        match pret_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(()) => return Ok(attente),
            Err(e) if e.is_disconnected() || std::time::Instant::now() > fin => return Err(Echec::Relais("le programme d'aide ne démarre pas".into())),
            Err(_) => {}
        }
    }
}

/// CREATE_NO_WINDOW
const SANS_CONSOLE: u32 = 0x0800_0000;

// ---------------------------------------------------------------- côté relais

/// Le processus relais. Rend son code de sortie.
pub fn executer(args: &[String]) -> i32 {
    let [installateur, exe] = args else { return 2 };
    let (installateur, exe) = (PathBuf::from(installateur), PathBuf::from(exe));
    let (Some(app), Some(ici)) = (exe.parent(), installateur.parent()) else { return 2 };
    let Ok(verrou) = paquet::verrouiller(&installateur) else { return 1 };
    let mut entree = BufReader::new(std::io::stdin());
    let installer = || {
        let code = commande(&installateur, app, ici).status().ok().and_then(|s| s.code()).map_or(NON_LANCE, |c| c as u32);
        // Plusieurs centaines de Mo, inutiles maintenant.
        drop(verrou);
        let _ = std::fs::remove_file(&installateur);
        code
    };
    if derouler(&mut entree, &mut std::io::stdout(), installer) == Fin::Relancer && !relancer(&exe) {
        prevenir();
        return 1;
    }
    0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fin {
    /// L'application a annulé, ou a disparu, avant de donner l'ordre.
    Annulee,
    /// L'application tourne encore : elle sait que c'est fini.
    Suivie,
    Relancer,
}

static CODE: OnceLock<u32> = OnceLock::new();

fn derouler(entree: &mut impl BufRead, sortie: &mut impl Write, installer: impl FnOnce() -> u32) -> Fin {
    let mut dire = |l: String| sortie.write_all(l.as_bytes()).and_then(|()| sortie.flush());
    let mut lire = || {
        let mut l = String::new();
        entree.read_line(&mut l).ok();
        l
    };
    if dire("pret\n".into()).is_err() || lire().trim_end() != "installer" {
        return Fin::Annulee;
    }
    let code = installer();
    let _ = CODE.set(code);
    // L'application arrêtée par l'installateur ne lit plus : tube fermé des deux côtés.
    if dire(format!("fini {code}\n")).is_ok() && lire().trim_end() == "vu" { Fin::Suivie } else { Fin::Relancer }
}

/// L'installateur, avec ses options. Rien ici ne vient du réseau.
///
/// - Les tâches de l'assistant sont toutes décochées : les modèles sont déjà là, et l'icône du bureau
///   comme « démarrer avec Windows » restent dans l'état où l'utilisateur les a mis (une tâche
///   décochée ne retire rien).
/// - `/SILENT` montre la barre d'avancement, sans question ; `/NOCANCEL` car une installation
///   arrêtée au milieu laisserait un mélange de deux versions.
/// - Ses fichiers de travail vont dans notre dossier, réservé lui aussi.
fn commande(installateur: &Path, app: &Path, ici: &Path) -> Command {
    let mut c = Command::new(installateur);
    c.args(["/SP-", "/SILENT", "/SUPPRESSMSGBOXES", "/NOCANCEL", "/NORESTART", "/MERGETASKS=!modeles,!correcteur,!demarrage,!bureau"]);
    c.arg(format!("/DIR={}", app.display()));
    c.env("TEMP", ici).env("TMP", ici).env_remove(crate::supervisor::ENV_SUPERVISED).current_dir(ici);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c
}

fn relancer(exe: &Path) -> bool {
    let code = CODE.get().copied().unwrap_or(NON_LANCE);
    // Un antivirus peut tenir le nouvel exe quelques secondes.
    for _ in 0..20 {
        let mut c = Command::new(exe);
        c.arg(format!("{OPTION}{code}")).env_remove(crate::supervisor::ENV_SUPERVISED);
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        if let Some(d) = exe.parent() {
            c.current_dir(d);
        }
        if c.spawn().is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

fn prevenir() {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MessageBoxW};
    use windows::core::w;
    // SAFETY : chaînes statiques.
    unsafe {
        MessageBoxW(
            None,
            w!("Sooavoice n'a pas pu redémarrer après la mise à jour.\n\nLancez-le depuis le menu Démarrer. S'il n'y est plus, réinstallez-le : vos réglages et vos réunions sont gardés."),
            w!("Sooavoice"),
            MB_OK | MB_ICONWARNING | MB_SETFOREGROUND,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::paquet::tests::Banc;
    use super::super::paquet::{Dossier, INSTALLATEUR};
    use super::*;
    use std::cell::Cell;

    fn dialogue(entree: &str, code: u32) -> (Fin, String, bool) {
        let lance = Cell::new(false);
        let mut sortie = Vec::new();
        let f = derouler(&mut entree.as_bytes(), &mut sortie, || {
            lance.set(true);
            code
        });
        (f, String::from_utf8(sortie).unwrap(), lance.get())
    }

    #[test]
    fn rien_ne_s_installe_sans_ordre() {
        for e in ["", "\n", "vu\n", "installe\n"] {
            assert_eq!(dialogue(e, 0), (Fin::Annulee, "pret\n".into(), false), "{e:?}");
        }
    }

    #[test]
    fn relance_apres_l_installation_meme_ratee() {
        for code in [0, 5] {
            // Application arrêtée par l'installateur : tube fermé.
            assert_eq!(dialogue("installer\n", code), (Fin::Relancer, format!("pret\nfini {code}\n"), true));
        }
        assert_eq!(dialogue("installer\nvu\n", 1).0, Fin::Suivie, "encore là : pas de deuxième exemplaire");
    }

    /// Application morte : écrire échoue, et elle est quand même relancée.
    #[test]
    fn relance_si_le_tube_est_casse() {
        struct Casse(u32);
        impl Write for Casse {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0 += 1;
                if self.0 > 1 { Err(std::io::ErrorKind::BrokenPipe.into()) } else { Ok(b.len()) }
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        assert_eq!(derouler(&mut "installer\n".as_bytes(), &mut Casse(0), || 0), Fin::Relancer);
    }

    #[test]
    fn options_de_l_installateur() {
        let c = commande(Path::new(r"C:\t\Sooavoice-Setup.exe"), Path::new(r"C:\Un dossier\Sooavoice"), Path::new(r"C:\t"));
        let a: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(a.contains(&r"/DIR=C:\Un dossier\Sooavoice".to_string()), "même dossier : {a:?}");
        let taches = a.iter().find_map(|x| x.strip_prefix("/MERGETASKS=")).unwrap();
        // Toutes les tâches de l'assistant, et aucune cochée : une nouvelle doit être décidée ici.
        let iss = include_str!("../../installer/sooavoice.iss");
        let connues: Vec<_> = iss.split("[Tasks]").nth(1).unwrap().split("[Files]").next().unwrap().lines().filter_map(|l| l.strip_prefix("Name: \"")?.split('"').next()).collect();
        assert_eq!(taches.split(',').map(|t| t.strip_prefix('!').expect(t)).collect::<Vec<_>>(), connues);
        assert!(a.iter().any(|x| x == "/NOCANCEL") && a.iter().any(|x| x == "/SUPPRESSMSGBOXES"));
        // Sans cela, l'application relancée croirait être déjà surveillée.
        assert!(c.get_envs().any(|(k, v)| k == crate::supervisor::ENV_SUPERVISED && v.is_none()));
    }

    /// Dossier « C:\Users\D'Essai » : l'apostrophe est doublée, sinon l'installateur n'arrête pas Sooavoice et
    /// échoue sur ses fichiers occupés.
    #[test]
    fn arret_malgre_une_apostrophe_dans_le_dossier() {
        let iss = include_str!("../../installer/sooavoice.iss");
        let arret = iss.split("procedure StopRunning").nth(1).unwrap().split("end;").next().unwrap();
        let double = arret.find("StringChangeEx(Dir, '''', '''''', True);").expect("apostrophe non doublée");
        assert!(double < arret.find("Cmd := ").unwrap());
    }

    fn paquet(b: &Banc) -> Paquet {
        let dossier = Dossier::essai(&b.0);
        std::fs::write(dossier.chemin().join(INSTALLATEUR), "MZ").unwrap();
        Paquet { verrou: paquet::verrouiller(&dossier.chemin().join(INSTALLATEUR)).unwrap(), dossier }
    }
    fn faux(script: &str) -> Command {
        let mut c = Command::new("cmd.exe");
        c.args(["/d", "/q", "/c"]).raw_arg(script);
        c
    }
    fn recus() -> (Envoi, crossbeam_channel::Receiver<Evenement>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        (Arc::new(move |e| drop(tx.send(e))), rx)
    }

    /// Un faux relais, vu de l'application : prêt, ordre, fin, puis tout est supprimé.
    #[test]
    fn application_et_faux_relais() {
        let b = Banc::nouveau("relais");
        let (envoi, rx) = recus();
        let a = lancer(7, faux("echo pret& set /p x=& call echo fini 5& set /p y="), paquet(&b), &Annule::default(), envoi).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err(), "rien avant l'ordre");
        assert!(a.installer());
        assert!(matches!(rx.recv_timeout(Duration::from_secs(10)), Ok(Evenement::Fini { op: 7, code: 5 })));
        a.vu();
        for _ in 0..100 {
            if std::fs::read_dir(&b.0).unwrap().next().is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("le dossier n'est pas supprimé");
    }

    #[test]
    fn relais_qui_ne_demarre_pas() {
        let b = Banc::nouveau("rate");
        let r = |c| lancer(1, c, paquet(&b), &Annule::default(), recus().0);
        assert!(matches!(r(faux("exit 1")), Err(Echec::Relais(_))));
        assert!(matches!(r(Command::new(b.0.join("absent.exe"))), Err(Echec::Relais(_))));
    }

    /// Chaîne entière avec le vrai exe et de faux programmes : voir `SOOAVOICE_FAUX` ci-dessous.
    /// `SOOAVOICE_FAUX` : petit programme qui écrit ses arguments dans `<son nom>.txt` à côté de lui et
    /// rend le code lu dans `code.txt` (0 s'il est absent). Il joue l'installateur ET l'application.
    #[test]
    #[ignore = "demande target\\release\\sooavoice.exe et un faux programme (SOOAVOICE_FAUX)"]
    fn chaine_entiere_avec_un_faux_installateur() {
        let faux = PathBuf::from(std::env::var_os("SOOAVOICE_FAUX").expect("SOOAVOICE_FAUX"));
        let vrai = Path::new(env!("CARGO_MANIFEST_DIR")).join(r"target\release\sooavoice.exe");
        for code in [0u32, 5] {
            let b = Banc::nouveau(&format!("chaine-{code}"));
            let app = b.0.join("Dossier de l'application");
            std::fs::create_dir(&app).unwrap();
            let exe = app.join("sooavoice.exe");
            std::fs::copy(&faux, &exe).unwrap();
            let dossier = Dossier::essai(&b.0);
            let installateur = dossier.chemin().join(INSTALLATEUR);
            std::fs::copy(&faux, &installateur).unwrap();
            std::fs::write(dossier.chemin().join("code.txt"), code.to_string()).unwrap();
            std::fs::copy(&vrai, dossier.chemin().join(COPIE)).unwrap();
            let p = Paquet { verrou: paquet::verrouiller(&installateur).unwrap(), dossier };
            let ici = p.dossier.chemin().to_path_buf();
            let mut c = Command::new(ici.join(COPIE));
            c.arg(COMMANDE).arg(&installateur).arg(&exe).current_dir(&ici).env(crate::supervisor::ENV_SUPERVISED, "1");
            let mut relais = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let mut sortie = BufReader::new(relais.stdout.take().unwrap());
            let mut l = String::new();
            sortie.read_line(&mut l).unwrap();
            assert_eq!(l, "pret\n");
            // Notre verrou lâché, le sien tient.
            drop(p.verrou);
            assert!(std::fs::OpenOptions::new().write(true).open(&installateur).is_err());
            relais.stdin.as_mut().unwrap().write_all(b"installer\n").unwrap();
            // L'installateur « arrête » l'application : ses deux tubes se ferment.
            drop((relais.stdin.take(), sortie));
            assert!(relais.wait().unwrap().success());
            let lu = std::fs::read_to_string(ici.join("Sooavoice-Setup.txt")).unwrap();
            assert!(lu.contains(&format!("/DIR={}", app.display())) && lu.contains("/SILENT"), "{lu}");
            assert!(!installateur.exists(), "l'installateur est supprimé");
            let trace = app.join("sooavoice.txt");
            for _ in 0..100 {
                if trace.exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_millis(200));
            let lu = std::fs::read_to_string(&trace).unwrap();
            assert_eq!(lu.lines().collect::<Vec<_>>(), [format!("--apres-maj={code}").as_str(), "surveille=non"]);
        }
    }
}

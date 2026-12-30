//! Surveillance légère du processus de l'application.
//!
//! Dans ggml-cuda, toute erreur CUDA pendant une transcription (VRAM reprise par un jeu pendant
//! que le pool grandit, pilote réinitialisé par Windows, « TDR ») appelle `abort()` : le processus
//! disparaît sans message et le repli « erreur GPU → CPU » du moteur ne peut pas jouer.
//!
//! En mode application, `sooavoice.exe` lance donc une copie de lui-même (variable
//! `SOOAVOICE_SUPERVISED=1`) et attend sa fin, sans rien charger d'autre (ni modèle, ni CUDA). Si
//! la copie se termine anormalement (abort, exception, panique), elle est relancée avec
//! `--apres-plantage=<code>` : le marqueur d'inférence GPU laissé par le processus mort force alors
//! le CPU de secours (engine.rs), et une bulle prévient Florent. Au plus 3 relances en 10 minutes.
//! Une sortie normale (Quitter, `sooavoice.exe quitter`, fin de tâche) arrête aussi la surveillance.
//!
//! Linux : même principe, avec les signaux (SIGABRT, SIGSEGV…) à la place des codes de Windows. SIGTERM,
//! SIGINT et SIGHUP reçus ici sont transmis à l'application, attendue un temps borné, et rien n'est
//! relancé. macOS : pas de surveillant, l'application ouverte par le Finder doit être ce processus-ci.

#[cfg(not(target_os = "linux"))]
use std::process::Command;
use std::time::Duration;
#[cfg(not(target_os = "linux"))]
use std::time::Instant;

/// Variable d'environnement posée pour le processus surveillé.
pub const ENV_SUPERVISED: &str = "SOOAVOICE_SUPERVISED";
const MAX_RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(600);

/// Vrai si ce code de sortie traduit un arrêt brutal : `abort()` (3), panique Rust non rattrapée
/// (101) ou exception Windows / fail-fast (NTSTATUS 0xC0000000 et plus, ex. 0xC0000409).
pub fn is_abnormal_exit(code: i32) -> bool {
    let u = code as u32;
    u == 3 || u == 101 || u >= 0xC000_0000
}

/// Vrai si ce processus doit jouer le rôle de surveillant (mode application, pas déjà surveillé).
pub fn should_supervise() -> bool {
    !cfg!(target_os = "macos") && std::env::var_os(ENV_SUPERVISED).is_none() && std::env::var_os("SOOAVOICE_SANS_SURVEILLANCE").is_none()
}

/// Lance l'application surveillée et la relance après un arrêt brutal. Renvoie son code de sortie.
#[cfg(not(target_os = "linux"))]
pub fn run(args: &[String]) -> i32 {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(_) => return 1,
    };
    let mut restarts: Vec<Instant> = Vec::new();
    let mut extra: Vec<String> = Vec::new();
    loop {
        let status = Command::new(&exe).args(args).args(&extra).env(ENV_SUPERVISED, "1").status();
        let code = match status {
            Ok(s) => s.code().unwrap_or(1),
            Err(_) => return 1,
        };
        if !is_abnormal_exit(code) {
            return code;
        }
        restarts.retain(|t| t.elapsed() < RESTART_WINDOW);
        if restarts.len() >= MAX_RESTARTS {
            return code;
        }
        restarts.push(Instant::now());
        extra = vec![format!("--apres-plantage={}", code as u32)];
        // Laisse le pilote se remettre (réinitialisation TDR) avant de relancer.
        std::thread::sleep(Duration::from_secs(2));
    }
}

#[cfg(target_os = "linux")]
pub use linux::run;

/// Appelle `f`, sur un fil à part, à chaque SIGTERM, SIGINT ou SIGHUP reçu : ces signaux n'arrêtent plus
/// le programme d'eux-mêmes. Celui que le lanceur fait ignorer (`nohup`) reste ignoré. Une seule fois
/// par processus.
#[cfg(unix)]
pub fn sur_arret(f: impl Fn(i32) + Send + 'static) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, Read};
    use std::os::fd::IntoRawFd;
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

    static DEJA: AtomicBool = AtomicBool::new(false);
    static TUBE: AtomicI32 = AtomicI32::new(-1);

    /// Seule action permise ici : écrire dans un tube. Le reste se fait sur le fil qui le lit.
    extern "C" fn noter(signal: libc::c_int) {
        let o = signal as u8;
        // SAFETY : écriture d'un octet local dans un tube jamais fermé ; `errno` rendu tel que trouvé au
        // code interrompu.
        unsafe {
            #[cfg(target_os = "linux")]
            let errno = libc::__errno_location();
            #[cfg(not(target_os = "linux"))]
            let errno = libc::__error();
            let avant = *errno;
            libc::write(TUBE.load(Ordering::Relaxed), (&raw const o).cast(), 1);
            *errno = avant;
        }
    }

    if DEJA.swap(true, Ordering::SeqCst) {
        return Err(Error::new(ErrorKind::AlreadyExists, "signaux d'arrêt déjà suivis"));
    }
    let (mut lecture, ecriture) = std::io::pipe()?;
    let fil = std::thread::Builder::new().name("sv-signaux".into());
    fil.spawn(move || {
        let mut o = [0u8];
        while lecture.read_exact(&mut o).is_ok() {
            f(o[0] as i32);
        }
    })?;
    TUBE.store(ecriture.into_raw_fd(), Ordering::SeqCst);
    for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY : structures locales mises à zéro (masque vide), fonction conforme à un signal.
        unsafe {
            let mut avant: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(s, std::ptr::null(), &mut avant) == 0 && avant.sa_sigaction == libc::SIG_IGN {
                continue;
            }
            let mut a: libc::sigaction = std::mem::zeroed();
            a.sa_sigaction = noter as extern "C" fn(libc::c_int) as libc::sighandler_t;
            a.sa_flags = libc::SA_RESTART;
            if libc::sigaction(s, &a, std::ptr::null_mut()) != 0 {
                return Err(Error::last_os_error());
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{ENV_SUPERVISED, MAX_RESTARTS, RESTART_WINDOW};
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, ExitStatus};
    use std::sync::{Arc, Condvar, Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    /// Laisse le pilote graphique se remettre avant de relancer.
    const PAUSE: Duration = Duration::from_secs(2);
    /// Après un signal d'arrêt : le temps de transcrire et de taper la dernière phrase, de garder une
    /// réunion. Au-delà, l'arrêt est forcé.
    const DELAI_ARRET: Duration = Duration::from_secs(20);

    /// Lance l'application surveillée et la relance après un arrêt brutal. Renvoie son code de sortie.
    pub fn run(args: &[String]) -> i32 {
        let Ok(exe) = std::env::current_exe() else { return 1 };
        surveiller(
            |plantage| {
                let mut c = Command::new(&exe);
                c.args(args).args(plantage.map(|p| format!("--apres-plantage={p}"))).env(ENV_SUPERVISED, "1");
                c
            },
            PAUSE,
            DELAI_ARRET,
        )
    }

    /// Code d'un arrêt brutal (128 + le signal, ou 101 : panique), None pour une fin ordinaire. SIGKILL en
    /// est une : quelqu'un l'a voulue.
    pub(super) fn plantage(s: ExitStatus) -> Option<i32> {
        const BRUTAUX: [i32; 5] = [libc::SIGABRT, libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE];
        match s.signal() {
            Some(n) => BRUTAUX.contains(&n).then_some(128 + n),
            None => s.code().filter(|c| *c == 101),
        }
    }

    #[derive(Default)]
    struct Etat {
        /// Application en cours ; None dès qu'elle est finie : son numéro ne désigne plus rien.
        application: Option<libc::pid_t>,
        /// Signal d'arrêt reçu : plus de relance.
        arret: Option<i32>,
    }

    #[derive(Default)]
    struct Partage(Mutex<Etat>, Condvar);

    impl Partage {
        fn etat(&self) -> MutexGuard<'_, Etat> {
            self.0.lock().unwrap_or_else(|e| e.into_inner())
        }

        /// Attend au plus `delai`, moins si `encore` devient faux.
        fn attendre(&self, delai: Duration, encore: impl Fn(&mut Etat) -> bool) -> MutexGuard<'_, Etat> {
            self.1.wait_timeout_while(self.etat(), delai, encore).unwrap_or_else(|e| e.into_inner()).0
        }

        /// Signal reçu par le surveillant : transmis, puis l'arrêt forcé si l'application tarde.
        fn arreter(&self, signal: i32, delai: Duration) {
            {
                let mut e = self.etat();
                // Un deuxième Ctrl+C n'interrompt pas l'arrêt propre déjà demandé.
                if e.arret.replace(signal).is_some() {
                    return;
                }
                if let Some(p) = e.application {
                    // SAFETY : numéro d'un enfant dont la fin n'a pas été prise.
                    unsafe { libc::kill(p, signal) };
                }
                self.1.notify_all();
            }
            let e = self.attendre(delai, |e| e.application.is_some());
            if let Some(p) = e.application {
                eprintln!("Sooavoice ne s'arrête pas : arrêt forcé.");
                // SAFETY : idem.
                unsafe { libc::kill(p, libc::SIGKILL) };
            }
        }
    }

    /// `commande` reçoit le code du plantage précédent.
    pub(super) fn surveiller(commande: impl Fn(Option<i32>) -> Command, pause: Duration, delai_arret: Duration) -> i32 {
        let partage = Arc::new(Partage::default());
        let p = partage.clone();
        if let Err(e) = super::sur_arret(move |s| p.arreter(s, delai_arret)) {
            eprintln!("Signaux d'arrêt non suivis : {e}");
        }
        let mut relances: Vec<Instant> = Vec::new();
        let mut precedent = None;
        loop {
            let mut enfant = {
                let mut e = partage.etat();
                if let Some(s) = e.arret {
                    return 128 + s;
                }
                let Ok(enfant) = commande(precedent).spawn() else { return 1 };
                e.application = Some(enfant.id() as libc::pid_t);
                enfant
            };
            attendre_la_fin(enfant.id());
            let arret = {
                let mut e = partage.etat();
                e.application = None;
                partage.1.notify_all();
                e.arret.is_some()
            };
            let Ok(fin) = enfant.wait() else { return 1 };
            let code = fin.code().unwrap_or_else(|| 128 + fin.signal().unwrap_or(0));
            let Some(plante) = plantage(fin).filter(|_| !arret) else { return code };
            relances.retain(|t| t.elapsed() < RESTART_WINDOW);
            if relances.len() >= MAX_RESTARTS {
                return code;
            }
            relances.push(Instant::now());
            precedent = Some(plante);
            drop(partage.attendre(pause, |e| e.arret.is_none()));
        }
    }

    /// Attend la fin sans prendre le code de sortie : d'ici là, le numéro reste celui de l'application.
    fn attendre_la_fin(pid: u32) {
        // SAFETY : structure locale, numéro de notre enfant.
        unsafe {
            let mut i: libc::siginfo_t = std::mem::zeroed();
            while libc::waitid(libc::P_PID, pid, &mut i, libc::WEXITED | libc::WNOWAIT) != 0
                && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
            {}
        }
    }
}

/// Rôles tenus par des copies du programme d'essai : l'application, son gardien, un autre lancement.
#[cfg(all(test, unix))]
pub(crate) mod essais {
    use std::process::Command;
    use std::time::{Duration, Instant};

    const ROLE: &str = "SOOAVOICE_ESSAI_ROLE";

    /// Une copie du programme d'essai, réduite à l'essai `essai` du module `module` (`module_path!()`),
    /// qui y tient le rôle `role`.
    pub(crate) fn role(module: &str, essai: &str, role: &str) -> Command {
        let module = module.split_once("::").expect("module de l'application").1;
        let mut c = Command::new(std::env::current_exe().expect("programme d'essai"));
        c.args(["--exact", &format!("{module}::{essai}"), "--nocapture", "--test-threads=1"]).env(ROLE, role);
        c
    }

    /// Le rôle confié à ce processus ; None pendant une suite d'essais ordinaire.
    pub(crate) fn mon_role() -> Option<String> {
        std::env::var(ROLE).ok()
    }

    /// Attend au plus dix secondes.
    pub(crate) fn attendre(quoi: &str, mut vrai: impl FnMut() -> bool) {
        let fin = Instant::now() + Duration::from_secs(10);
        while !vrai() {
            assert!(Instant::now() < fin, "toujours pas : {quoi}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn codes_anormaux() {
        assert!(super::is_abnormal_exit(3));
        assert!(super::is_abnormal_exit(101));
        assert!(super::is_abnormal_exit(0xC000_0409u32 as i32));
        assert!(super::is_abnormal_exit(0xC000_0005u32 as i32));
        assert!(!super::is_abnormal_exit(0));
        assert!(!super::is_abnormal_exit(1)); // fin de tâche (Gestionnaire des tâches)
        assert!(!super::is_abnormal_exit(2));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests_linux {
    use super::essais::{attendre, mon_role, role};
    use super::linux::{plantage, surveiller};
    use crate::meeting::recorder::{self, Fiche, RecorderHandle, Track};
    use std::io::Write;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::time::{Duration, Instant};

    /// Dossier de l'essai, commun à tous ses processus. C'est aussi leur marque.
    const DOSSIER: &str = "SOOAVOICE_ESSAI_DOSSIER";

    #[test]
    fn signaux_brutaux() {
        for s in [libc::SIGABRT, libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE] {
            assert_eq!(plantage(ExitStatus::from_raw(s)), Some(128 + s));
            assert_eq!(plantage(ExitStatus::from_raw(s | 0x80)), Some(128 + s), "avec un fichier core");
        }
        for s in [libc::SIGKILL, libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            assert_eq!(plantage(ExitStatus::from_raw(s)), None);
        }
        assert_eq!(plantage(ExitStatus::from_raw(101 << 8)), Some(101));
        for c in [0, 1, 2, 3, 134] {
            assert_eq!(plantage(ExitStatus::from_raw(c << 8)), None, "code {c}");
        }
    }

    fn noter(quoi: &str) {
        let f = PathBuf::from(std::env::var_os(DOSSIER).unwrap()).join("journal");
        writeln!(std::fs::OpenOptions::new().create(true).append(true).open(f).unwrap(), "{quoi}").unwrap();
    }

    /// Surveillant (vraie boucle, pause raccourcie) ou application fictive, selon le rôle.
    #[test]
    fn role_surveillant_ou_application() {
        let Some(r) = mon_role() else { return };
        if let Some(application) = r.strip_prefix("surveillant de ") {
            let code = surveiller(
                |plantage| {
                    let mut c = role(module_path!(), "role_surveillant_ou_application", application);
                    c.env("SOOAVOICE_ESSAI_PLANTAGE", plantage.map(|p| p.to_string()).unwrap_or_default());
                    c
                },
                Duration::from_millis(200),
                Duration::from_secs(if application == "sourde" { 1 } else { 10 }),
            );
            std::process::exit(code);
        }
        match r.as_str() {
            "plante" => {
                noter(&format!("lancée [{}]", std::env::var("SOOAVOICE_ESSAI_PLANTAGE").unwrap()));
                std::process::abort();
            }
            "sourde" => {
                super::sur_arret(|_| {}).unwrap();
                noter("prête");
                std::thread::sleep(Duration::from_secs(60));
            }
            "réunion" => reunion(),
            _ => {}
        }
    }

    /// Une réunion comme dans l'application : enregistreur réel, serveur confié au gardien, navigateur
    /// ouvert ; les signaux d'arrêt lâchent l'enregistrement, comme `meeting_shutdown`.
    fn reunion() {
        let (tx, rx) = std::sync::mpsc::channel();
        super::sur_arret(move |s| tx.send(s).unwrap()).unwrap();
        let lien = crate::sys::processus::LienEnfants::new().unwrap();
        let serveur = Command::new("sleep").arg("601").spawn().unwrap();
        lien.assign(&serveur).unwrap();
        crate::sys::bureau::ouvrir("https://exemple.invalid/page".as_ref()).unwrap();
        // Dix secondes déjà dites : une réunion trop courte ne serait pas proposée à la reprise.
        let debut = Instant::now() - Duration::from_secs(10);
        let fiche = Fiche { titre: "Essai".into(), debut: chrono::Local::now(), personnes: None };
        let e = RecorderHandle::spawn(debut, &fiche).unwrap();
        // Puis le son continue d'arriver, jusqu'au signal.
        let mut s = None;
        for i in 1.. {
            let c = |x: f32| crate::audio::TapChunk { end_at: debut + Duration::from_millis(100 * i), samples: vec![x; 1600] };
            e.track_sender(Track::Mic).send(c(0.25)).unwrap();
            e.track_sender(Track::Sys).send(c(-0.25)).unwrap();
            if i == 100 {
                noter("prête");
            }
            if i >= 100 {
                s = rx.recv_timeout(Duration::from_millis(100)).ok();
            }
            if s.is_some() {
                break;
            }
        }
        let s = s.unwrap();
        // Comme `LiveSession` à sa disparition : la file est vidée, les fichiers sont fermés.
        e.finish().unwrap();
        noter(&format!("arrêt propre {s}"));
        // Fin de l'application : le serveur, lui, n'est arrêté que par le gardien.
        std::process::exit(0);
    }

    struct Essai {
        dossier: PathBuf,
        surveillant: Child,
    }

    impl Essai {
        /// Lance un surveillant dans son propre groupe, comme un terminal.
        fn lancer(nom: &str, application: &str) -> Self {
            let dossier = std::env::temp_dir().join(format!("sooavoice-surveillant-{nom}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dossier);
            std::fs::create_dir_all(dossier.join("bin")).unwrap();
            // Faux navigateur, trouvé avant le vrai `xdg-open`.
            let x = dossier.join("bin").join("xdg-open");
            std::fs::write(&x, "#!/bin/sh\necho \"$1\" > \"$SOOAVOICE_ESSAI_DOSSIER/page\"\nexec sleep 602\n").unwrap();
            std::fs::set_permissions(&x, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            let chemin = format!("{}:{}", dossier.join("bin").display(), std::env::var("PATH").unwrap());
            let surveillant = role(module_path!(), "role_surveillant_ou_application", &format!("surveillant de {application}"))
                .env(DOSSIER, &dossier)
                .env("XDG_DATA_HOME", &dossier)
                .env("PATH", chemin)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn()
                .unwrap();
            Self { dossier, surveillant }
        }

        fn journal(&self) -> String {
            std::fs::read_to_string(self.dossier.join("journal")).unwrap_or_default()
        }

        /// Processus vivants de cet essai : (numéro, commande).
        fn vivants(&self) -> Vec<(i32, String)> {
            let marque = format!("{DOSSIER}={}", self.dossier.display());
            std::fs::read_dir("/proc")
                .unwrap()
                .flatten()
                .filter_map(|e| {
                    let pid = e.file_name().to_str()?.parse().ok()?;
                    let env = std::fs::read(e.path().join("environ")).ok()?;
                    let commande = String::from_utf8_lossy(&std::fs::read(e.path().join("cmdline")).ok()?).replace('\0', " ");
                    env.split(|o| *o == 0).any(|v| v == marque.as_bytes()).then_some((pid, commande))
                })
                .collect()
        }

        fn numero(&self, commande: &str) -> Option<i32> {
            self.vivants().into_iter().find(|(_, c)| c.contains(commande)).map(|(p, _)| p)
        }

        fn navigateur(&self) -> i32 {
            attendre("le navigateur", || self.numero("sleep 602").is_some());
            self.numero("sleep 602").unwrap()
        }

        fn enregistrement_garde(&self) {
            let racine = self.dossier.join("Sooavoice").join("reunion-temp");
            let d = std::fs::read_dir(&racine).unwrap().next().expect("enregistrement").unwrap().path();
            assert!(d.join("reunion.json").exists());
            for f in [recorder::MIC_FILE, recorder::SYS_FILE] {
                let w = hound::WavReader::open(d.join(f)).unwrap();
                assert!(w.duration() >= 16_000 * 9, "{f} : {} échantillons", w.duration());
            }
        }

        /// Il ne reste que le navigateur, arrêté ici.
        fn finir(mut self) {
            let n = self.navigateur();
            attendre("plus aucun autre processus", || self.vivants().iter().all(|(p, _)| *p == n));
            assert_eq!(std::fs::read_to_string(self.dossier.join("page")).unwrap(), "https://exemple.invalid/page\n");
            tuer(n, libc::SIGKILL);
            let _ = self.surveillant.wait();
            std::fs::remove_dir_all(&self.dossier).unwrap();
        }
    }

    fn tuer(pid: i32, signal: i32) {
        // SAFETY : processus, ou groupe si négatif, lancé par cet essai.
        assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
    }

    #[test]
    fn plantage_relance_trois_fois() {
        let mut e = Essai::lancer("plante", "plante");
        let fin = e.surveillant.wait().unwrap();
        assert_eq!(fin.code(), Some(128 + libc::SIGABRT));
        assert_eq!(e.journal(), "lancée []\nlancée [134]\nlancée [134]\nlancée [134]\n");
        assert!(e.vivants().is_empty());
        std::fs::remove_dir_all(&e.dossier).unwrap();
    }

    fn arret_propre(nom: &str, signal: i32, au_groupe: bool) {
        let mut e = Essai::lancer(nom, "réunion");
        attendre("l'application", || e.journal() == "prête\n");
        let p = e.surveillant.id() as i32;
        tuer(if au_groupe { -p } else { p }, signal);
        assert_eq!(e.surveillant.wait().unwrap().code(), Some(0));
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(e.journal(), format!("prête\narrêt propre {signal}\n"), "une fin, aucune relance");
        e.enregistrement_garde();
        e.finir();
    }

    #[test]
    fn sigterm_garde_la_reunion() {
        arret_propre("sigterm", libc::SIGTERM, false);
    }

    /// Un terminal envoie Ctrl+C à tout le groupe : l'application le reçoit deux fois.
    #[test]
    fn ctrl_c_garde_la_reunion() {
        arret_propre("ctrl-c", libc::SIGINT, true);
    }

    #[test]
    fn fermeture_du_terminal_garde_la_reunion() {
        arret_propre("sighup", libc::SIGHUP, false);
    }

    /// Application tuée de force : le serveur disparaît, le navigateur et l'enregistrement restent, rien
    /// n'est relancé.
    #[test]
    fn sigkill_arrete_les_enfants() {
        let mut e = Essai::lancer("sigkill", "réunion");
        attendre("l'application", || e.journal() == "prête\n");
        assert!(e.numero("sleep 601").is_some());
        e.navigateur();
        // Au moins une remise en ordre des fichiers, faite toutes les deux secondes.
        std::thread::sleep(Duration::from_millis(2500));
        let surveillant = e.surveillant.id() as i32;
        let application = e.vivants().into_iter().find(|(p, _)| parent(*p) == Some(surveillant)).unwrap().0;
        tuer(application, libc::SIGKILL);
        attendre("la fin du serveur", || e.numero("sleep 601").is_none());
        assert_eq!(e.surveillant.wait().unwrap().code(), Some(128 + libc::SIGKILL));
        assert_eq!(e.journal(), "prête\n");
        e.enregistrement_garde();
        e.finir();
    }

    fn parent(pid: i32) -> Option<i32> {
        std::fs::read_to_string(Path::new("/proc").join(pid.to_string()).join("status")).ok()?.lines().find_map(|l| l.strip_prefix("PPid:")?.trim().parse().ok())
    }

    #[test]
    fn application_sourde_arretee_de_force() {
        let mut e = Essai::lancer("sourde", "sourde");
        attendre("l'application", || e.journal() == "prête\n");
        let t = Instant::now();
        tuer(e.surveillant.id() as i32, libc::SIGTERM);
        assert_eq!(e.surveillant.wait().unwrap().code(), Some(128 + libc::SIGKILL));
        assert!((Duration::from_millis(900)..Duration::from_secs(5)).contains(&t.elapsed()), "{:?}", t.elapsed());
        assert_eq!(e.journal(), "prête\n");
        assert!(e.vivants().is_empty());
        std::fs::remove_dir_all(&e.dossier).unwrap();
    }
}

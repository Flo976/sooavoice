//! Services communs à Linux et macOS.

pub mod fichiers {
    use anyhow::{Context, Result};
    use sha2::{Digest, Sha256};
    use std::io::Read;
    use std::path::Path;

    /// Fichier resté dans un service de stockage en ligne : pas reconnu ici.
    pub fn en_ligne(_: &std::fs::Metadata) -> bool {
        false
    }

    pub fn sha256(path: &Path) -> Result<[u8; 32]> {
        let mut f = std::fs::File::open(path).with_context(|| format!("ouverture de {}", path.display()))?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf).with_context(|| format!("lecture de {}", path.display()))?;
            if n == 0 {
                return Ok(h.finalize().into());
            }
            h.update(&buf[..n]);
        }
    }
}

pub mod secret {
    //! Contenu chiffré ici (ChaCha20-Poly1305) par une clé aléatoire que garde le trousseau du système.
    //! Jamais de repli en clair : sans trousseau, rien n'est gardé.

    use super::super::{secret::Usage, systeme::trousseau};
    use anyhow::{Context, Result, anyhow, bail};
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};
    use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
    use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
    use std::thread::ThreadId;
    use std::time::{Duration, Instant};

    pub type Cle = [u8; 32];

    /// Forme du contenu : en-tête, nonce, puis texte chiffré et son sceau.
    const ENTETE: &[u8] = b"SVS1";
    const NONCE: usize = 12;

    pub fn proteger(u: Usage, clair: &[u8]) -> Result<Vec<u8>> {
        sceller(&cle(true)?, u, clair)
    }

    pub fn ouvrir(u: Usage, scelle: &[u8]) -> Result<Vec<u8>> {
        // Vérifié d'abord : un contenu qui n'est pas à nous ne fait pas ouvrir le trousseau.
        if !scelle.starts_with(ENTETE) || scelle.len() < ENTETE.len() + NONCE {
            bail!("ce contenu n'a pas été protégé par Sooavoice sur ce système");
        }
        desceller(&cle(false)?, u, scelle)
    }

    /// Authentifié avec le contenu : un secret ne s'ouvre pas pour un autre usage.
    fn sceau(u: Usage) -> &'static [u8] {
        match u {
            Usage::Relais => b"Sooavoice/relais/v1",
            Usage::Empreintes => b"Sooavoice empreintes vocales v1",
        }
    }

    pub(super) fn sceller(cle: &Cle, u: Usage, clair: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0u8; NONCE];
        getrandom::getrandom(&mut nonce).map_err(|e| anyhow!("générateur aléatoire : {e}"))?;
        let corps = ChaCha20Poly1305::new(Key::from_slice(cle))
            .encrypt(Nonce::from_slice(&nonce), Payload { msg: clair, aad: sceau(u) })
            .map_err(|_| anyhow!("chiffrement impossible"))?;
        Ok([ENTETE, &nonce, &corps].concat())
    }

    pub(super) fn desceller(cle: &Cle, u: Usage, scelle: &[u8]) -> Result<Vec<u8>> {
        let (nonce, corps) = scelle.strip_prefix(ENTETE).and_then(|r| r.split_at_checked(NONCE)).context("contenu incomplet")?;
        ChaCha20Poly1305::new(Key::from_slice(cle))
            .decrypt(Nonce::from_slice(nonce), Payload { msg: corps, aad: sceau(u) })
            .map_err(|_| anyhow!("contenu altéré, ou protégé par une autre clé"))
    }

    /// Le système peut demander le mot de passe du trousseau : le temps de le taper.
    const DELAI: Duration = Duration::from_secs(30);
    /// Sur le fil de l'interface, assez pour un trousseau ouvert, jamais pour attendre l'utilisateur : une
    /// réunion doit commencer à enregistrer. La demande continue sans nous, la clé servira ensuite.
    const DELAI_INTERFACE: Duration = Duration::from_millis(400);
    /// Après un échec, pas de nouvelle demande pendant ce temps : une liste de vingt voix ne doit pas
    /// ouvrir vingt fois la même fenêtre.
    const REPIT: Duration = Duration::from_secs(10);
    const ATTENTE: &str = "le trousseau du système ne répond pas : une fenêtre attend peut-être son mot de passe";

    #[derive(Default)]
    struct Etat {
        cle: Option<Cle>,
        /// Début de la demande en cours.
        demande: Option<Instant>,
        echec: Option<(Instant, String)>,
    }

    static ETAT: Mutex<Etat> = Mutex::new(Etat { cle: None, demande: None, echec: None });
    static REPONSE: Condvar = Condvar::new();
    static INTERFACE: OnceLock<ThreadId> = OnceLock::new();

    fn etat() -> MutexGuard<'static, Etat> {
        ETAT.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ce fil est celui de l'interface : le trousseau ne l'arrêtera pas.
    pub fn fil_de_l_interface() {
        let _ = INTERFACE.set(std::thread::current().id());
    }

    /// La clé du trousseau, demandée une fois par lancement. `creer` : la fabriquer si elle n'existe pas.
    fn cle(creer: bool) -> Result<Cle> {
        let delai = if INTERFACE.get() == Some(&std::thread::current().id()) { DELAI_INTERFACE } else { DELAI };
        let mut e = etat();
        let mut attendu = false;
        loop {
            if let Some(c) = e.cle {
                return Ok(c);
            }
            // Compté depuis le début de la demande : vingt voix n'attendent pas vingt fois.
            if let Some(debut) = e.demande {
                let reste = delai.saturating_sub(debut.elapsed());
                if reste.is_zero() {
                    bail!(ATTENTE);
                }
                e = REPONSE.wait_timeout(e, reste).unwrap_or_else(|p| p.into_inner()).0;
                attendu = true;
                continue;
            }
            if let Some((quand, raison)) = &e.echec
                && quand.elapsed() < REPIT
            {
                bail!(raison.clone());
            }
            // Demande finie sans clé ni échec : le trousseau n'en a pas, et personne ne devait la créer.
            if attendu && !creer {
                bail!("la clé de Sooavoice n'est pas dans le trousseau de ce compte");
            }
            // Une demande à la fois : deux premières fois ne fabriquent pas deux clés.
            std::thread::Builder::new()
                .name("sv-trousseau".into())
                .spawn(move || {
                    let r = std::panic::catch_unwind(|| chercher(creer)).unwrap_or_else(|_| Err(anyhow!("trousseau : erreur interne")));
                    let mut e = etat();
                    e.demande = None;
                    e.echec = r.as_ref().err().map(|r| (Instant::now(), format!("{r:#}")));
                    e.cle = r.unwrap_or_default();
                    REPONSE.notify_all();
                })
                .context("fil du trousseau")?;
            e.demande = Some(Instant::now());
        }
    }

    fn chercher(creer: bool) -> Result<Option<Cle>> {
        match trousseau::lire()? {
            None if creer => {
                let mut c = [0u8; 32];
                getrandom::getrandom(&mut c).map_err(|e| anyhow!("générateur aléatoire : {e}"))?;
                trousseau::creer(&c).map(Some)
            }
            c => Ok(c),
        }
    }
}

pub mod processus {
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// Vrai si un processus de ce PID existe encore, même à un autre utilisateur.
    pub fn vivant(pid: u32) -> bool {
        let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
        // SAFETY : signal 0, rien n'est envoyé. PID 0 (notre groupe) exclu.
        pid > 0 && (unsafe { libc::kill(pid, 0) } == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
    }

    /// Sans objet : un processus lancé ici n'ouvre pas de console.
    pub fn sans_fenetre(cmd: &mut Command) -> &mut Command {
        cmd
    }

    /// Dans son propre groupe : les signaux du terminal ne l'atteignent pas.
    pub fn detache(cmd: &mut Command) -> &mut Command {
        cmd.process_group(0)
    }

    pub fn nom_exe(base: &str) -> String {
        base.into()
    }

    /// Charge une bibliothèque (nom ou chemin complet), pour la durée du processus.
    pub fn charger_bibliotheque(nom: &str) -> io::Result<()> {
        // Un nom vide désignerait ce programme lui-même, toujours chargé.
        if nom.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "nom de bibliothèque vide"));
        }
        let c = std::ffi::CString::new(nom)?;
        // SAFETY : nom terminé par zéro ; la bibliothèque n'est jamais déchargée. `dlerror` rend le
        // message de ce fil, copié aussitôt.
        unsafe {
            if !libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL).is_null() {
                return Ok(());
            }
            let e = libc::dlerror();
            Err(io::Error::other(if e.is_null() {
                format!("{nom} : chargement impossible")
            } else {
                std::ffi::CStr::from_ptr(e).to_string_lossy().into_owned()
            }))
        }
    }

    pub fn bibliotheque_chargeable(nom: &str) -> bool {
        charger_bibliotheque(nom).is_ok()
    }

    /// Premier argument d'une copie de ce programme lancée en gardien : elle arrête les processus enfants
    /// quand l'application disparaît.
    pub const GARDIEN: &str = "gardien";

    // Échanges, par un socket : le gardien l'a pour entrée standard. Une ligne par ordre, réponse « 1 »
    // (fait) ou « 0 ». Le socket se ferme avec l'application, même tuée de force : les enfants connus
    // sont alors arrêtés.
    //   ?                    le gardien est-il là ?
    //   + <lien> <numéro>    surveiller cet enfant
    //   - <lien>             arrêter les enfants de ce lien

    /// Tout le travail du gardien. Rend son code de sortie.
    pub fn gardien(_args: &[String]) -> i32 {
        let mut genre: libc::c_int = 0;
        let mut taille = size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY : lecture d'une option de l'entrée standard, tampon local de la taille annoncée.
        if unsafe { libc::getsockopt(0, libc::SOL_SOCKET, libc::SO_TYPE, (&raw mut genre).cast(), &mut taille) } != 0 {
            eprintln!("« {GARDIEN} » est réservé à Sooavoice.");
            return 2;
        }
        // SAFETY : appels sans pointeur, avant tout autre fil de ce programme. Sa propre session et ces
        // signaux ignorés : rien ne l'arrête avant l'application, sauf SIGKILL. Descripteurs hérités
        // fermés : ils ne doivent pas survivre à l'application.
        unsafe {
            libc::setsid();
            for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
                libc::signal(s, libc::SIG_IGN);
            }
            for d in 3..libc::sysconf(libc::_SC_OPEN_MAX).clamp(3, 4096) as i32 {
                libc::close(d);
            }
        }
        let _ = std::env::set_current_dir("/");
        // SAFETY : l'entrée standard est ce socket, que rien d'autre ne lit ici.
        let socket = unsafe { <UnixStream as std::os::fd::FromRawFd>::from_raw_fd(0) };
        match garder(socket) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("gardien : {e}");
                1
            }
        }
    }

    fn garder(mut socket: UnixStream) -> io::Result<()> {
        let veille = Veille::new()?;
        let mut enfants: Vec<(u64, Suivi)> = Vec::new();
        let mut recu = Vec::new();
        let fin = loop {
            match veille.attendre(&mut enfants, true) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => break Err(e),
            }
            let mut t = [0u8; 512];
            match socket.read(&mut t) {
                Ok(0) => break Ok(()),
                Ok(n) => recu.extend_from_slice(&t[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break Ok(()),
            }
            while let Some(n) = recu.iter().position(|o| *o == b'\n') {
                let ligne: Vec<u8> = recu.drain(..=n).collect();
                let fait = obeir(&veille, &mut enfants, std::str::from_utf8(&ligne).unwrap_or_default());
                // Application disparue : la prochaine lecture le dira.
                let _ = socket.write_all(if fait { b"1\n" } else { b"0\n" });
            }
        };
        arreter(&veille, &mut enfants, |_| true);
        fin
    }

    fn obeir(veille: &Veille, enfants: &mut Vec<(u64, Suivi)>, ligne: &str) -> bool {
        let mots: Vec<&str> = ligne.split_whitespace().collect();
        match mots[..] {
            ["?"] => true,
            ["+", lien, pid] => match (lien.parse(), pid.parse()) {
                (Ok(lien), Ok(pid)) if pid > 1 => match veille.suivre(pid) {
                    Ok(s) => {
                        enfants.extend(s.map(|s| (lien, s)));
                        true
                    }
                    Err(_) => false,
                },
                _ => false,
            },
            ["-", lien] => lien.parse().is_ok_and(|lien: u64| arreter(veille, enfants, |l| l == lien)),
            _ => false,
        }
    }

    /// Arrête de force les enfants choisis, comme la fin d'un job de Windows. Faux si l'un résiste.
    fn arreter(veille: &Veille, enfants: &mut Vec<(u64, Suivi)>, choisi: impl Fn(u64) -> bool) -> bool {
        // Ceux qui viennent de finir sortent d'abord de la liste.
        let _ = veille.attendre(enfants, false);
        let mut fait = true;
        enfants.retain(|(l, s)| {
            if choisi(*l) {
                fait &= s.tuer();
            }
            !choisi(*l)
        });
        fait
    }

    /// Un enfant suivi par un descripteur du noyau : son numéro peut être réutilisé sans danger.
    #[cfg(target_os = "linux")]
    struct Suivi(OwnedFd);

    #[cfg(target_os = "linux")]
    impl Suivi {
        fn tuer(&self) -> bool {
            // SAFETY : descripteur de processus ouvert ; ni information ni option.
            let r = unsafe { libc::syscall(libc::SYS_pidfd_send_signal, self.0.as_raw_fd(), libc::SIGKILL, std::ptr::null::<libc::siginfo_t>(), 0) };
            r == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        }
    }

    #[cfg(target_os = "linux")]
    struct Veille;

    #[cfg(target_os = "linux")]
    impl Veille {
        fn new() -> io::Result<Self> {
            Ok(Self)
        }

        /// None : déjà fini. L'application n'a pas encore pris son code de sortie : le numéro est le bon.
        fn suivre(&self, pid: libc::pid_t) -> io::Result<Option<Suivi>> {
            // SAFETY : numéro de processus, aucune option ; descripteur neuf, à nous seuls.
            unsafe {
                let d = libc::syscall(libc::SYS_pidfd_open, pid, 0);
                if d < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Some(Suivi(<OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(d as i32))))
            }
        }

        /// Oublie les enfants finis. Vrai : l'application a écrit, ou disparu.
        fn attendre(&self, enfants: &mut Vec<(u64, Suivi)>, bloquer: bool) -> io::Result<bool> {
            let sonde = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            let mut l: Vec<libc::pollfd> = std::iter::once(sonde(0)).chain(enfants.iter().map(|(_, s)| sonde(s.0.as_raw_fd()))).collect();
            // SAFETY : tableau local de la longueur annoncée.
            if unsafe { libc::poll(l.as_mut_ptr(), l.len() as libc::nfds_t, if bloquer { -1 } else { 0 }) } < 0 {
                let e = io::Error::last_os_error();
                return if e.kind() == io::ErrorKind::Interrupted { Ok(false) } else { Err(e) };
            }
            let mut finis = l[1..].iter().map(|p| p.revents != 0);
            enfants.retain(|_| !finis.next().unwrap_or(false));
            Ok(l[0].revents != 0)
        }
    }

    /// Un enfant suivi par son numéro, oublié dès que le noyau annonce sa fin.
    #[cfg(target_os = "macos")]
    struct Suivi(libc::pid_t);

    #[cfg(target_os = "macos")]
    impl Suivi {
        fn tuer(&self) -> bool {
            // SAFETY : numéro d'un enfant dont la fin n'a pas été annoncée.
            let r = unsafe { libc::kill(self.0, libc::SIGKILL) };
            r == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        }
    }

    #[cfg(target_os = "macos")]
    struct Veille(OwnedFd);

    #[cfg(target_os = "macos")]
    impl Veille {
        fn new() -> io::Result<Self> {
            // SAFETY : descripteur neuf, à nous seuls.
            let v = unsafe {
                let d = libc::kqueue();
                if d < 0 {
                    return Err(io::Error::last_os_error());
                }
                Self(<OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(d))
            };
            v.ajouter(0, libc::EVFILT_READ, 0)?;
            Ok(v)
        }

        fn ajouter(&self, ident: usize, filter: i16, fflags: u32) -> io::Result<()> {
            let k = libc::kevent { ident, filter, flags: libc::EV_ADD, fflags, data: 0, udata: std::ptr::null_mut() };
            // SAFETY : une demande locale, aucune réponse attendue.
            if unsafe { libc::kevent(self.0.as_raw_fd(), &k, 1, std::ptr::null_mut(), 0, std::ptr::null()) } < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        /// None : déjà fini.
        fn suivre(&self, pid: libc::pid_t) -> io::Result<Option<Suivi>> {
            match self.ajouter(pid as usize, libc::EVFILT_PROC, libc::NOTE_EXIT) {
                Ok(()) => Ok(Some(Suivi(pid))),
                Err(e) if e.raw_os_error() == Some(libc::ESRCH) => Ok(None),
                Err(e) => Err(e),
            }
        }

        /// Oublie les enfants finis. Vrai : l'application a écrit, ou disparu.
        fn attendre(&self, enfants: &mut Vec<(u64, Suivi)>, bloquer: bool) -> io::Result<bool> {
            let vide = libc::kevent { ident: 0, filter: 0, flags: 0, fflags: 0, data: 0, udata: std::ptr::null_mut() };
            let mut l = [vide; 64];
            let zero = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            // SAFETY : tableau local de la longueur annoncée ; délai nul ou absent.
            let n = unsafe {
                libc::kevent(self.0.as_raw_fd(), std::ptr::null(), 0, l.as_mut_ptr(), l.len() as i32, if bloquer { std::ptr::null() } else { &zero })
            };
            if n < 0 {
                let e = io::Error::last_os_error();
                return if e.kind() == io::ErrorKind::Interrupted { Ok(false) } else { Err(e) };
            }
            let l = &l[..n as usize];
            enfants.retain(|(_, s)| !l.iter().any(|k| k.filter == libc::EVFILT_PROC && k.ident == s.0 as usize));
            Ok(l.iter().any(|k| k.filter == libc::EVFILT_READ))
        }
    }

    /// Le gardien vu de l'application.
    struct Lien {
        processus: Option<Child>,
        socket: BufReader<UnixStream>,
        /// Réponses pas encore lues, à des ordres dont on n'a pas attendu la fin.
        en_retard: u32,
    }

    /// Le gardien des prochains liens, lancé au premier besoin. Un gardien trop lent est remplacé ici,
    /// mais ses propres liens le gardent : ses enfants ne sont pas arrêtés pour autant.
    static LIEN: Mutex<Option<Arc<Mutex<Lien>>>> = Mutex::new(None);
    /// Lancement du programme compris.
    const DELAI_LANCEMENT: Duration = Duration::from_secs(10);
    const DELAI_REPONSE: Duration = Duration::from_secs(5);

    impl Lien {
        fn lancer() -> io::Result<Self> {
            // Les deux bouts se ferment dans tout autre processus lancé d'ici (CLOEXEC).
            let (ici, la_bas) = UnixStream::pair()?;
            let processus = commande_du_gardien()?.stdin(OwnedFd::from(la_bas)).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
            let mut l = Self { processus: Some(processus), socket: BufReader::new(ici), en_retard: 0 };
            l.socket.get_ref().set_read_timeout(Some(DELAI_LANCEMENT))?;
            l.demander("?")?;
            l.socket.get_ref().set_read_timeout(Some(DELAI_REPONSE))?;
            Ok(l)
        }

        fn demander(&mut self, ordre: &str) -> io::Result<bool> {
            self.socket.get_mut().write_all(format!("{ordre}\n").as_bytes())?;
            self.en_retard += 1;
            loop {
                let mut r = String::new();
                self.socket.read_line(&mut r)?;
                let fait = match r.as_str() {
                    "1\n" => true,
                    "0\n" => false,
                    _ => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "le gardien s'est arrêté")),
                };
                self.en_retard -= 1;
                if self.en_retard == 0 {
                    return Ok(fait);
                }
            }
        }
    }

    impl Drop for Lien {
        /// Le socket se ferme ensuite : un gardien encore là arrête ses enfants et finit.
        fn drop(&mut self) {
            if let Some(mut p) = self.processus.take()
                && !matches!(p.try_wait(), Ok(Some(_)))
            {
                let _ = std::thread::Builder::new().name("sv-gardien".into()).spawn(move || p.wait());
            }
        }
    }

    #[cfg(not(test))]
    fn commande_du_gardien() -> io::Result<Command> {
        // Sous Linux, ce lien désigne ce programme même après son remplacement par une mise à jour.
        let exe = if cfg!(target_os = "linux") { "/proc/self/exe".into() } else { std::env::current_exe()? };
        let mut c = Command::new(exe);
        c.arg(GARDIEN);
        Ok(c)
    }

    /// Le programme d'essai n'a pas le `main` de l'application : un de ses essais tient le rôle.
    #[cfg(test)]
    fn commande_du_gardien() -> io::Result<Command> {
        Ok(super::essais::gardien_d_essai())
    }

    fn ordonner(lien: &Mutex<Lien>, ordre: &str) -> io::Result<bool> {
        lien.lock().unwrap_or_else(|e| e.into_inner()).demander(ordre)
    }

    /// Processus arrêtés avec l'application, même tuée de force, ou dès que ce lien disparaît. Seuls les
    /// processus donnés à [`LienEnfants::assign`] le sont, pas ceux qu'ils lancent.
    ///
    /// Restent possibles : le gardien tué de force ; l'application tuée entre le lancement d'un enfant et
    /// son inscription.
    pub struct LienEnfants {
        numero: u64,
        gardien: Arc<Mutex<Lien>>,
        #[cfg(test)]
        inscrits: Mutex<Vec<u32>>,
    }

    impl LienEnfants {
        pub fn new() -> io::Result<Self> {
            static SUIVANT: AtomicU64 = AtomicU64::new(1);
            let mut l = LIEN.lock().unwrap_or_else(|e| e.into_inner());
            // Le gardien précédent a pu être tué, ou ne plus suivre sur une machine très chargée.
            let gardien = match l.as_ref().filter(|g| ordonner(g, "?").is_ok()) {
                Some(g) => g.clone(),
                None => l.insert(Arc::new(Mutex::new(Lien::lancer()?))).clone(),
            };
            Ok(Self {
                numero: SUIVANT.fetch_add(1, Ordering::Relaxed),
                gardien,
                #[cfg(test)]
                inscrits: Mutex::default(),
            })
        }

        pub fn assign(&self, enfant: &Child) -> io::Result<()> {
            if !ordonner(&self.gardien, &format!("+ {} {}", self.numero, enfant.id()))? {
                return Err(io::Error::other("le gardien n'a pas trouvé ce processus"));
            }
            #[cfg(test)]
            self.inscrits.lock().unwrap().push(enfant.id());
            Ok(())
        }

        #[cfg(test)]
        pub fn contient(&self, enfant: &Child) -> bool {
            self.inscrits.lock().unwrap().contains(&enfant.id())
        }

        /// Numéro du gardien de ce lien.
        #[cfg(test)]
        pub fn gardien(&self) -> u32 {
            self.gardien.lock().unwrap().processus.as_ref().unwrap().id()
        }

        pub fn terminate(&self) -> bool {
            ordonner(&self.gardien, &format!("- {}", self.numero)).unwrap_or(false)
        }
    }

    impl Drop for LienEnfants {
        fn drop(&mut self) {
            self.terminate();
        }
    }
}

pub mod bureau {
    use std::ffi::OsStr;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    /// Dossier, fichier ou page, par l'application que l'utilisateur a choisie. Elle survit à Sooavoice.
    pub fn ouvrir(chemin_ou_url: &OsStr) -> std::io::Result<()> {
        let outil = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let mut c = Command::new(outil);
        // Un Sooavoice lancé de là doit avoir son propre surveillant.
        c.arg(chemin_ou_url).env_remove(crate::supervisor::ENV_SUPERVISED);
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let mut p = super::processus::detache(&mut c)
            .spawn()
            .map_err(|e| std::io::Error::new(e.kind(), format!("« {outil} » : {e}")))?;
        // L'outil peut durer autant que l'application ouverte.
        std::thread::Builder::new().name("sv-ouvrir".into()).spawn(move || match p.wait() {
            Ok(s) if !s.success() => tracing::warn!("ouverture refusée par « {outil} » ({s})"),
            _ => {}
        })?;
        Ok(())
    }

    pub fn erreur_fatale(message: &str) {
        eprintln!("{message}");
    }

    pub fn delai_double_clic() -> Duration {
        Duration::from_millis(500)
    }

    pub fn prefere_sombre() -> bool {
        false
    }

    /// Sans objet : la console est celle du terminal.
    pub fn preparer_console(_interactive: bool) -> bool {
        false
    }

    pub fn identite_application() {}

    /// Nom de cette machine sur le réseau.
    pub fn nom_machine() -> Option<String> {
        let mut t = [0u8; 256];
        // SAFETY : tampon local, longueur exacte ; son dernier octet reste nul.
        if unsafe { libc::gethostname(t.as_mut_ptr().cast(), t.len() - 1) } != 0 {
            return None;
        }
        let nom = t.split(|o| *o == 0).next().and_then(|n| std::str::from_utf8(n).ok())?;
        (!nom.is_empty()).then(|| nom.to_string())
    }

    pub fn preparer_fil_principal() -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod essais {
    use super::super::secret::Usage;
    use crate::supervisor::essais::{mon_role, role};
    use super::processus::{LienEnfants, bibliotheque_chargeable, charger_bibliotheque, gardien};
    use super::secret::{desceller, sceller};
    use std::process::{Child, Command, Stdio};

    pub(super) fn gardien_d_essai() -> Command {
        role(module_path!(), "role_du_gardien", "gardien")
    }

    /// Sans rien à faire seul : le gardien des autres essais.
    #[test]
    fn role_du_gardien() {
        if mon_role().as_deref() == Some("gardien") {
            std::process::exit(gardien(&[]));
        }
    }

    fn dormeur() -> Child {
        Command::new("sleep").arg("600").stdin(Stdio::null()).spawn().unwrap()
    }

    #[test]
    fn enfants_arretes_avec_leur_lien() {
        let (a, b) = (LienEnfants::new().unwrap(), LienEnfants::new().unwrap());
        let (mut a1, mut a2, mut b1, mut libre) = (dormeur(), dormeur(), dormeur(), dormeur());
        a.assign(&a1).unwrap();
        a.assign(&a2).unwrap();
        b.assign(&b1).unwrap();
        assert!(a.contient(&a1) && !a.contient(&b1));
        // Un enfant qui finit de lui-même sort de la liste, et son numéro n'est plus accepté. macOS ne
        // distingue pas un numéro libéré d'un enfant tout juste fini.
        a2.kill().unwrap();
        a2.wait().unwrap();
        #[cfg(target_os = "linux")]
        assert!(a.assign(&a2).is_err());
        drop(a);
        assert!(!a1.wait().unwrap().success());
        assert!(b1.try_wait().unwrap().is_none() && libre.try_wait().unwrap().is_none());
        assert!(b.terminate());
        assert!(!b1.wait().unwrap().success());
        assert!(libre.try_wait().unwrap().is_none());
        libre.kill().unwrap();
        libre.wait().unwrap();
    }

    /// Un gardien arrêté un moment, comme sur une machine très chargée : un nouveau lien en prend un
    /// autre, les enfants du premier vivent, et son lien les commande encore ensuite. Dans une copie à
    /// part : les autres essais partagent leur gardien.
    #[test]
    fn gardien_lent_garde_ses_enfants() {
        if mon_role().as_deref() != Some("gardien lent") {
            let s = role(module_path!(), "gardien_lent_garde_ses_enfants", "gardien lent").stdout(Stdio::null()).status().unwrap();
            assert!(s.success());
            return;
        }
        let signal = |pid: u32, s| {
            // SAFETY : le gardien lancé par cet essai.
            assert_eq!(unsafe { libc::kill(pid as i32, s) }, 0);
        };
        let a = LienEnfants::new().unwrap();
        let (mut a1, mut a2, mut b1) = (dormeur(), dormeur(), dormeur());
        a.assign(&a1).unwrap();
        signal(a.gardien(), libc::SIGSTOP);
        // L'arrêt n'est complet qu'à son annonce : d'ici là, un de ses fils peut encore répondre.
        let mut etat = 0;
        // SAFETY : enfant de ce processus ; WUNTRACED annonce son arrêt sans prendre son code de sortie.
        assert_eq!(unsafe { libc::waitpid(a.gardien() as i32, &mut etat, libc::WUNTRACED) }, a.gardien() as i32);
        assert!(libc::WIFSTOPPED(etat));
        let b = LienEnfants::new().unwrap();
        assert_ne!(a.gardien(), b.gardien());
        b.assign(&b1).unwrap();
        signal(a.gardien(), libc::SIGCONT);
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(a1.try_wait().unwrap().is_none(), "enfant du gardien lent arrêté");
        // Les réponses en retard ne passent pas pour celles des nouveaux ordres.
        a.assign(&a2).unwrap();
        assert!(a.terminate());
        assert!(!a1.wait().unwrap().success() && !a2.wait().unwrap().success());
        assert!(b1.try_wait().unwrap().is_none());
        drop(b);
        assert!(!b1.wait().unwrap().success());
        std::process::exit(0);
    }

    #[test]
    fn gardien_refuse_un_lancement_a_la_main() {
        // Entrée standard qui n'est pas un socket.
        let s = role(module_path!(), "role_du_gardien", "gardien").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
        assert_eq!(s.code(), Some(2));
    }

    #[test]
    fn secret_scelle_par_usage() {
        let (cle, autre) = ([7u8; 32], [8u8; 32]);
        let clair = "empreinte de test : é à ü".as_bytes();
        let s = sceller(&cle, Usage::Relais, clair).unwrap();
        assert!(!s.windows(clair.len()).any(|w| w == clair));
        assert_ne!(s, sceller(&cle, Usage::Relais, clair).unwrap(), "nonce neuf à chaque fois");
        assert_eq!(desceller(&cle, Usage::Relais, &s).unwrap(), clair);
        assert!(desceller(&cle, Usage::Empreintes, &s).is_err(), "autre usage");
        assert!(desceller(&autre, Usage::Relais, &s).is_err(), "autre clé");
        for i in 0..s.len() {
            let mut abime = s.clone();
            abime[i] ^= 1;
            assert!(desceller(&cle, Usage::Relais, &abime).is_err(), "octet {i} changé");
            assert!(desceller(&cle, Usage::Relais, &s[..i]).is_err(), "coupé à {i}");
        }
    }

    #[test]
    fn bibliotheque_vraiment_chargee() {
        let presente = if cfg!(target_os = "macos") { "/usr/lib/libSystem.B.dylib" } else { "libc.so.6" };
        charger_bibliotheque(presente).unwrap();
        for absente in ["", "libsooavoice-absente.so", "/nulle/part/libc.so.6", "libc.so.6\0"] {
            assert!(!bibliotheque_chargeable(absente), "{absente:?}");
        }
        assert!(charger_bibliotheque("libsooavoice-absente.so").unwrap_err().to_string().contains("libsooavoice-absente"));
        // Un fichier présent, mais qui n'est pas une bibliothèque.
        let f = std::env::temp_dir().join(format!("sooavoice-fausse-{}.so", std::process::id()));
        std::fs::write(&f, "texte").unwrap();
        let r = bibliotheque_chargeable(f.to_str().unwrap());
        std::fs::remove_file(&f).unwrap();
        assert!(!r);
    }
}

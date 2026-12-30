//! Petit client Wayland, sans bibliothèque : les deux protocoles que KDE offre et que XWayland ne remplace
//! pas. Le presse-papiers (« data control ») : KDE ignore ce qu'un programme X11 y met quand sa fenêtre n'est
//! pas devant. Et le temps d'inactivité. GNOME n'a ni l'un ni l'autre : il relie lui-même le presse-papiers de
//! XWayland, et donne l'inactivité par D-Bus.
//!
//! Un fil lit les événements ; les demandes partent du fil qui appelle.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use super::presse_papiers::{image_gardee, conversion_d_image, LIMITE};

/// Le bureau répond à la connexion.
const REPONSE: Duration = Duration::from_secs(2);
/// Le programme qui tient le presse-papiers répond.
const LECTURE: Duration = Duration::from_secs(1);
/// Sans geste pendant ce temps, l'utilisateur est inactif.
const INACTIF_MS: u32 = 200;

/// Contenu dans une de ses formes : type MIME, et octets.
pub type Forme = (String, Arc<[u8]>);

const ECRAN: u32 = 1; // wl_display
const REGISTRE: u32 = 2;

/// Demande à envoyer, dans le format du protocole.
struct Demande {
    objet: u32,
    code: u16,
    corps: Vec<u8>,
}

impl Demande {
    fn nouvelle(objet: u32, code: u16) -> Self {
        Self { objet, code, corps: Vec::new() }
    }

    fn u(mut self, v: u32) -> Self {
        self.corps.extend(v.to_ne_bytes());
        self
    }

    fn texte(self, t: &str) -> Self {
        let mut s = self.u(t.len() as u32 + 1);
        s.corps.extend(t.as_bytes());
        // Un zéro final, puis jusqu'au multiple de quatre.
        s.corps.resize(s.corps.len() + 4 - t.len() % 4, 0);
        s
    }

    fn octets(&self) -> Vec<u8> {
        let taille = 8 + self.corps.len() as u32;
        let mut v = Vec::with_capacity(taille as usize);
        v.extend(self.objet.to_ne_bytes());
        v.extend((taille << 16 | u32::from(self.code)).to_ne_bytes());
        v.extend(&self.corps);
        v
    }
}

/// Événement reçu.
struct Recu {
    objet: u32,
    code: u16,
    corps: Vec<u8>,
}

/// Lecture des arguments d'un événement. None : message abîmé.
struct Arguments<'a>(&'a [u8]);

impl Arguments<'_> {
    fn u(&mut self) -> Option<u32> {
        let (v, reste) = self.0.split_first_chunk::<4>()?;
        self.0 = reste;
        Some(u32::from_ne_bytes(*v))
    }

    fn texte(&mut self) -> Option<String> {
        let n = self.u()? as usize;
        let place = n.checked_next_multiple_of(4)?;
        let t = self.0.get(..n.checked_sub(1)?)?;
        let t = String::from_utf8_lossy(t).into_owned();
        self.0 = self.0.get(place..)?;
        Some(t)
    }
}

/// Lit le flux ; les descripteurs arrivent à part, dans l'ordre.
struct Lecteur {
    prise: UnixStream,
    octets: Vec<u8>,
    fds: std::collections::VecDeque<OwnedFd>,
}

impl Lecteur {
    fn prendre(&mut self) -> Option<Recu> {
        let mut a = Arguments(&self.octets);
        let (objet, tete) = (a.u()?, a.u()?);
        let taille = (tete >> 16) as usize;
        if self.octets.len() < taille.max(8) {
            return None;
        }
        let corps = self.octets[8..taille.max(8)].to_vec();
        self.octets.drain(..taille.max(8));
        Some(Recu { objet, code: tete as u16, corps })
    }

    fn suivant(&mut self) -> Result<Recu, String> {
        loop {
            if let Some(r) = self.prendre() {
                return Ok(r);
            }
            self.remplir()?;
        }
    }

    fn remplir(&mut self) -> Result<(), String> {
        let mut tampon = [0u8; 4096];
        // Aligné comme un cmsghdr ; de quoi recevoir vingt-huit descripteurs, le plus que Wayland envoie.
        let mut annexe = [0u64; 32];
        let mut iov = libc::iovec { iov_base: tampon.as_mut_ptr().cast(), iov_len: tampon.len() };
        // SAFETY : structure C sans invariant, remplie ensuite.
        let mut m: libc::msghdr = unsafe { std::mem::zeroed() };
        m.msg_iov = &mut iov;
        m.msg_iovlen = 1;
        m.msg_control = annexe.as_mut_ptr().cast();
        m.msg_controllen = std::mem::size_of_val(&annexe) as _;
        // SAFETY : `m` ne désigne que des tampons vivants, de taille exacte.
        let n = unsafe { libc::recvmsg(self.prise.as_raw_fd(), &mut m, libc::MSG_CMSG_CLOEXEC) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            return if e.kind() == std::io::ErrorKind::Interrupted { Ok(()) } else { Err(e.to_string()) };
        }
        // SAFETY : en-têtes écrits par le noyau dans `annexe`, parcourus par les macros prévues ; chaque
        // descripteur reçu est à nous, une seule fois.
        unsafe {
            let mut c = libc::CMSG_FIRSTHDR(&m);
            while !c.is_null() {
                if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                    let place = libc::CMSG_DATA(c).cast::<i32>();
                    let nombre = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / 4;
                    for i in 0..nombre {
                        self.fds.push_back(OwnedFd::from_raw_fd(place.add(i).read_unaligned()));
                    }
                }
                c = libc::CMSG_NXTHDR(&m, c);
            }
        }
        if n == 0 {
            return Err("le bureau a fermé la connexion".into());
        }
        self.octets.extend(&tampon[..n as usize]);
        Ok(())
    }
}

/// Ce qui envoie, et le dernier numéro d'objet donné.
struct Envoi {
    prise: UnixStream,
    dernier: u32,
}

impl Envoi {
    fn numero(&mut self) -> u32 {
        self.dernier += 1;
        self.dernier
    }

    fn envoyer(&mut self, d: Demande) -> Result<(), String> {
        self.prise.write_all(&d.octets()).map_err(|e| format!("bureau Wayland : {e}"))
    }

    fn envoyer_fd(&mut self, d: Demande, fd: OwnedFd) -> Result<(), String> {
        let octets = d.octets();
        let mut annexe = [0u64; 4];
        let mut iov = libc::iovec { iov_base: octets.as_ptr().cast_mut().cast(), iov_len: octets.len() };
        // SAFETY : tampons vivants pendant l'appel ; `annexe` a la place d'un en-tête et d'un descripteur.
        let n = unsafe {
            let mut m: libc::msghdr = std::mem::zeroed();
            m.msg_iov = &mut iov;
            m.msg_iovlen = 1;
            m.msg_control = annexe.as_mut_ptr().cast();
            m.msg_controllen = libc::CMSG_SPACE(4) as _;
            let c = libc::CMSG_FIRSTHDR(&m);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(4) as _;
            libc::CMSG_DATA(c).cast::<i32>().write_unaligned(fd.as_raw_fd());
            libc::sendmsg(self.prise.as_raw_fd(), &m, libc::MSG_NOSIGNAL)
        };
        match usize::try_from(n) {
            // Le descripteur part avec le premier octet.
            Ok(n) => self.prise.write_all(&octets[n..]).map_err(|e| format!("bureau Wayland : {e}")),
            Err(_) => Err(format!("bureau Wayland : {}", std::io::Error::last_os_error())),
        }
    }
}

/// Offre d'un programme : son objet, et ses types.
type Offerte = (u32, Vec<String>);

#[derive(Default)]
struct Etat {
    /// Offres annoncées, pas encore attribuées.
    annoncees: HashMap<u32, Vec<String>>,
    /// Presse-papiers d'un autre programme.
    autre: Option<Offerte>,
    /// Le nôtre : son objet, et son contenu.
    a_nous: Option<(u32, Vec<Forme>)>,
    /// Nos contenus remplacés, que le bureau n'a pas encore rendus.
    remplaces: Vec<u32>,
    /// Numéro de la dernière offre.
    offre: u64,
    /// Un collage de cette offre est demandé : sa prochaine lecture en est la preuve.
    armee: bool,
    /// Dernière offre lue après la demande de collage.
    lue: u64,
    /// Offre, ou dernière lecture commencée.
    remuee: Option<Instant>,
    /// Instant du dernier geste. None : l'utilisateur est en train d'en faire.
    geste: Option<Instant>,
    perdue: bool,
}

/// Objets liés à la connexion ; 0 : le bureau ne l'a pas.
#[derive(Default, Clone, Copy)]
struct Objets {
    siege: u32,
    presse: u32,
    appareil: u32,
    inactivite: u32,
}

pub struct Client {
    envoi: Mutex<Envoi>,
    etat: Mutex<Etat>,
    change: Condvar,
    o: Objets,
}

fn adresse() -> Option<PathBuf> {
    let nom = std::env::var_os("WAYLAND_DISPLAY").filter(|v| !v.is_empty()).unwrap_or_else(|| "wayland-0".into());
    // Un chemin absolu remplace le dossier.
    Some(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(nom))
}

/// Connexion de tout le processus. None : ce bureau n'offre aucun des deux protocoles, ou ne répond pas.
pub fn client() -> Option<&'static Client> {
    static CLIENT: OnceLock<Option<Client>> = OnceLock::new();
    static FIL: OnceLock<bool> = OnceLock::new();
    static LECTEUR: Mutex<Option<Lecteur>> = Mutex::new(None);
    let c = CLIENT
        .get_or_init(|| {
            let (c, l) = Client::ouvrir(&adresse()?).ok()??;
            *LECTEUR.lock().unwrap_or_else(|e| e.into_inner()) = Some(l);
            Some(c)
        })
        .as_ref()?;
    let lance = FIL.get_or_init(|| {
        let Some(l) = LECTEUR.lock().unwrap_or_else(|e| e.into_inner()).take() else { return false };
        std::thread::Builder::new().name("sv-wayland".into()).spawn(move || c.suivre(l)).is_ok()
    });
    lance.then_some(c).filter(|c| !c.etat().perdue)
}

impl Client {
    /// Ok(None) : connexion faite, mais rien d'utile ici.
    fn ouvrir(adresse: &std::path::Path) -> Result<Option<(Self, Lecteur)>, String> {
        let prise = UnixStream::connect(adresse).map_err(|e| e.to_string())?;
        prise.set_read_timeout(Some(REPONSE)).map_err(|e| e.to_string())?;
        let mut envoi = Envoi { prise: prise.try_clone().map_err(|e| e.to_string())?, dernier: REGISTRE };
        let mut l = Lecteur { prise, octets: Vec::new(), fds: Default::default() };
        // get_registry, puis sync : sa réponse arrive après la liste.
        envoi.envoyer(Demande::nouvelle(ECRAN, 1).u(REGISTRE))?;
        let fin = envoi.numero();
        envoi.envoyer(Demande::nouvelle(ECRAN, 0).u(fin))?;
        let mut vus: HashMap<String, (u32, u32)> = HashMap::new();
        loop {
            let r = l.suivant()?;
            let mut a = Arguments(&r.corps);
            match (r.objet, r.code) {
                (REGISTRE, 0) => {
                    if let (Some(n), Some(nom), Some(version)) = (a.u(), a.texte(), a.u()) {
                        // Plusieurs sièges : le premier.
                        vus.entry(nom).or_insert((n, version));
                    }
                }
                (ECRAN, 0) => return Err("le bureau a refusé la connexion".into()),
                (o, 0) if o == fin => break,
                _ => {}
            }
        }
        let lier = |envoi: &mut Envoi, nom: &str, max: u32| -> Result<Option<(u32, u32)>, String> {
            let Some(&(n, version)) = vus.get(nom) else { return Ok(None) };
            let (id, version) = (envoi.numero(), version.min(max));
            envoi.envoyer(Demande::nouvelle(REGISTRE, 0).u(n).texte(nom).u(version).u(id))?;
            Ok(Some((id, version)))
        };
        let Some((siege, _)) = lier(&mut envoi, "wl_seat", 1)? else { return Ok(None) };
        let mut o = Objets { siege, ..Default::default() };
        // Mêmes demandes et mêmes événements sous les deux noms.
        let presse = match lier(&mut envoi, "ext_data_control_manager_v1", 1)? {
            None => lier(&mut envoi, "zwlr_data_control_manager_v1", 1)?,
            p => p,
        };
        if let Some((presse, _)) = presse {
            (o.presse, o.appareil) = (presse, envoi.numero());
            envoi.envoyer(Demande::nouvelle(presse, 1).u(o.appareil).u(o.siege))?;
        }
        if let Some((guetteur, version)) = lier(&mut envoi, "ext_idle_notifier_v1", 2)? {
            o.inactivite = envoi.numero();
            // À partir de la version 2, une vidéo qui retient l'écran ne compte pas comme un geste.
            let code = if version >= 2 { 2 } else { 1 };
            envoi.envoyer(Demande::nouvelle(guetteur, code).u(o.inactivite).u(INACTIF_MS).u(o.siege))?;
        }
        if o.appareil == 0 && o.inactivite == 0 {
            return Ok(None);
        }
        let c = Self { envoi: Mutex::new(envoi), etat: Mutex::default(), change: Condvar::new(), o };
        // Le presse-papiers du moment est connu au retour.
        let fin = {
            let mut e = c.envoi();
            let fin = e.numero();
            e.envoyer(Demande::nouvelle(ECRAN, 0).u(fin))?;
            fin
        };
        loop {
            let r = l.suivant()?;
            if (r.objet, r.code) == (fin, 0) {
                break;
            }
            c.recevoir(&r, &mut l.fds)?;
        }
        l.prise.set_read_timeout(None).map_err(|e| e.to_string())?;
        Ok(Some((c, l)))
    }

    fn etat(&self) -> MutexGuard<'_, Etat> {
        self.etat.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// À prendre après `etat`, jamais avant.
    fn envoi(&self) -> MutexGuard<'_, Envoi> {
        self.envoi.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn suivre(&self, mut l: Lecteur) {
        while let Ok(r) = l.suivant() {
            if self.recevoir(&r, &mut l.fds).is_err() {
                break;
            }
        }
        let mut e = self.etat();
        (e.perdue, e.a_nous, e.autre) = (true, None, None);
        self.change.notify_all();
    }

    fn recevoir(&self, r: &Recu, fds: &mut std::collections::VecDeque<OwnedFd>) -> Result<(), String> {
        let abime = || "message abîmé".to_string();
        let mut a = Arguments(&r.corps);
        let mut e = self.etat();
        if r.objet == ECRAN {
            // 0 : erreur du protocole, la connexion est finie.
            return if r.code == 0 { Err("le bureau a refusé une demande".into()) } else { Ok(()) };
        }
        if r.objet == self.o.inactivite {
            e.geste = match r.code {
                0 => Instant::now().checked_sub(Duration::from_millis(INACTIF_MS.into())),
                _ => None,
            };
        } else if r.objet == self.o.appareil {
            match r.code {
                0 => drop(e.annoncees.insert(a.u().ok_or_else(abime)?, Vec::new())),
                1 => {
                    let n = a.u().ok_or_else(abime)?;
                    let types = e.annoncees.remove(&n);
                    let ancienne = std::mem::replace(&mut e.autre, types.map(|t| (n, t)));
                    self.oublier(ancienne.map(|o| o.0))?;
                }
                2 => return Err("presse-papiers retiré par le bureau".into()),
                // Texte surligné : inutile ici.
                _ => {
                    let n = a.u().ok_or_else(abime)?;
                    self.oublier(e.annoncees.remove(&n).map(|_| n))?;
                }
            }
        } else if let Some(types) = e.annoncees.get_mut(&r.objet) {
            types.push(a.texte().ok_or_else(abime)?);
        } else if r.code == 0 && r.objet < 0xff00_0000 && r.corps.len() > 4 {
            // Seul autre événement avec un texte : « send », une lecture de notre contenu.
            let (nom, fd) = (a.texte().ok_or_else(abime)?, fds.pop_front().ok_or_else(abime)?);
            self.donner(&mut e, r.objet, &nom, fd);
        } else if r.code == 1 && e.a_nous.as_ref().is_some_and(|c| c.0 == r.objet) {
            // « cancelled » : un autre programme a copié.
            e.a_nous = None;
            self.change.notify_all();
            self.oublier(Some(r.objet))?;
        } else if let (1, Some(i)) = (r.code, e.remplaces.iter().position(|o| *o == r.objet)) {
            // KWin l'annonce deux fois ; détruire deux fois coupe la connexion.
            e.remplaces.swap_remove(i);
            self.oublier(Some(r.objet))?;
        }
        Ok(())
    }

    /// Détruit une offre ou une de nos sources (même numéro de demande).
    fn oublier(&self, objet: Option<u32>) -> Result<(), String> {
        objet.map_or(Ok(()), |o| self.envoi().envoyer(Demande::nouvelle(o, 1)))
    }

    /// Un programme lit notre contenu.
    fn donner(&self, e: &mut Etat, objet: u32, nom: &str, fd: OwnedFd) {
        let forme = e.a_nous.as_ref().filter(|c| c.0 == objet).and_then(|c| c.1.iter().find(|f| f.0 == nom)).cloned();
        let Some((_, octets)) = forme else { return };
        e.remuee = Some(Instant::now());
        let preuve = (e.armee && est_du_texte(nom)).then_some(e.offre);
        self.change.notify_all();
        // Un fil à part : le programme lit à son rythme. Sans lui, le tube se ferme, vide.
        let _ = std::thread::Builder::new().name("sv-collage".into()).spawn(move || {
            // SAFETY : descripteur vivant ; le programme a pu le rendre non bloquant.
            unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, 0) };
            let entier = File::from(fd).write_all(&octets).is_ok();
            if let (true, Some(offre), Some(c)) = (entier, preuve, client()) {
                let mut e = c.etat();
                e.lue = e.lue.max(offre);
                c.change.notify_all();
            }
        });
    }

    /// Le bureau donne le presse-papiers sans passer par une fenêtre.
    pub fn presse_papiers(&self) -> bool {
        self.o.appareil != 0
    }

    /// None : ce bureau ne le dit pas.
    pub fn inactif_depuis(&self) -> Option<Duration> {
        (self.o.inactivite != 0).then(|| self.etat().geste.map_or(Duration::ZERO, |t| t.elapsed()))
    }

    /// Vide : le presse-papiers est vidé.
    pub fn offrir(&self, formes: Vec<Forme>) -> Result<u64, String> {
        self.prendre(&mut self.etat(), formes)
    }

    fn prendre(&self, e: &mut Etat, formes: Vec<Forme>) -> Result<u64, String> {
        if e.perdue {
            return Err("presse-papiers : bureau Wayland perdu".into());
        }
        let mut v = self.envoi();
        let mut source = 0;
        if !formes.is_empty() {
            source = v.numero();
            v.envoyer(Demande::nouvelle(self.o.presse, 0).u(source))?;
            for (nom, _) in &formes {
                v.envoyer(Demande::nouvelle(source, 0).texte(nom))?;
            }
        }
        v.envoyer(Demande::nouvelle(self.o.appareil, 0).u(source))?;
        e.offre += 1;
        (e.armee, e.remuee) = (false, Some(Instant::now()));
        let ancien = std::mem::replace(&mut e.a_nous, (source != 0).then_some((source, formes)));
        e.remplaces.extend(ancien.map(|a| a.0));
        self.change.notify_all();
        Ok(e.offre)
    }

    /// Remet ces formes à la place de l'offre `n`. Faux : un autre contenu l'a déjà remplacée.
    pub fn remplacer(&self, n: u64, formes: Vec<Forme>) -> Result<bool, String> {
        let mut e = self.etat();
        if e.offre != n || e.a_nous.is_none() {
            return Ok(false);
        }
        self.prendre(&mut e, formes).map(|_| true)
    }

    /// Un collage part. Les gestionnaires de presse-papiers lisent dès la copie : on les laisse finir, pour
    /// ne pas les prendre pour l'application.
    pub fn armer(&self) {
        let mut e = self.etat();
        let debut = Instant::now();
        while let Some(reste) = super::presse_papiers::a_attendre(e.remuee, debut) {
            e = self.change.wait_timeout(e, reste).unwrap_or_else(|e| e.into_inner()).0;
        }
        e.armee = e.a_nous.is_some();
    }

    pub fn attendre_lecture(&self, n: u64, fin: Instant) -> bool {
        let mut e = self.etat();
        loop {
            if e.lue == n {
                return true;
            }
            let reste = fin.saturating_duration_since(Instant::now());
            if reste.is_zero() || e.offre != n || e.a_nous.is_none() {
                return false;
            }
            e = self.change.wait_timeout(e, reste).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// Ok(None) : pas de texte.
    pub fn texte(&self) -> Result<Option<String>, String> {
        const NOMS: [&str; 4] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"];
        if let Some((_, formes)) = &self.etat().a_nous {
            let f = NOMS.iter().find_map(|n| formes.iter().find(|f| f.0 == *n));
            return Ok(f.map(|f| String::from_utf8_lossy(&f.1).into_owned()));
        }
        let types = self.etat().autre.as_ref().map(|a| a.1.clone()).unwrap_or_default();
        let nom = NOMS.iter().find(|n| types.iter().any(|t| t.eq_ignore_ascii_case(n)));
        let Some(nom) = nom.and_then(|n| types.iter().find(|t| t.eq_ignore_ascii_case(n))) else { return Ok(None) };
        self.lire(nom).map(|o| Some(String::from_utf8_lossy(&o).into_owned()))
    }

    /// Toutes les formes utiles. Vide : rien au presse-papiers.
    pub fn tout(&self) -> Result<Vec<Forme>, String> {
        let types = {
            let e = self.etat();
            if let Some((_, formes)) = &e.a_nous {
                return Ok(formes.clone());
            }
            let Some((_, types)) = &e.autre else { return Ok(Vec::new()) };
            types.clone()
        };
        let image = image_gardee(&types);
        let mut formes: Vec<Forme> = Vec::new();
        let mut taille = 0;
        for (i, nom) in types.iter().enumerate() {
            // En majuscules : services de X11, que XWayland laisse parfois passer.
            let service = ["TARGETS", "MULTIPLE", "TIMESTAMP", "SAVE_TARGETS", "DELETE"].contains(&nom.as_str());
            if service || conversion_d_image(nom) && image != Some(i) || formes.iter().any(|f| f.0 == *nom) {
                continue;
            }
            let o = self.lire(nom)?;
            taille += o.len();
            if taille > LIMITE {
                return Err("contenu du presse-papiers trop gros pour être mis de côté".into());
            }
            formes.push((nom.clone(), o.into()));
        }
        // Un programme arrêté laisse des types, mais plus rien dedans.
        if formes.iter().all(|f| f.1.is_empty()) && !types.is_empty() {
            return Err("contenu du presse-papiers illisible".into());
        }
        Ok(formes)
    }

    fn lire(&self, nom: &str) -> Result<Vec<u8>, String> {
        let en_texte = |e: std::io::Error| format!("presse-papiers : {e}");
        let (mut lecture, ecriture) = std::io::pipe().map_err(en_texte)?;
        {
            // Sous le même verrou que sa destruction : l'offre existe encore.
            let e = self.etat();
            let Some((offre, _)) = &e.autre else { return Err("le presse-papiers vient de changer".into()) };
            self.envoi().envoyer_fd(Demande::nouvelle(*offre, 0).texte(nom), ecriture.into())?;
        }
        let mut octets = Vec::new();
        let mut tampon = vec![0u8; 64 * 1024];
        loop {
            let mut p = libc::pollfd { fd: lecture.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY : un seul descripteur, vivant.
            match unsafe { libc::poll(&mut p, 1, LECTURE.as_millis() as libc::c_int) } {
                0 => return Err("le programme qui tient le presse-papiers ne répond pas".into()),
                n if n < 0 => {
                    let e = std::io::Error::last_os_error();
                    if e.kind() != std::io::ErrorKind::Interrupted {
                        return Err(en_texte(e));
                    }
                    continue;
                }
                _ => {}
            }
            match lecture.read(&mut tampon).map_err(en_texte)? {
                0 => return Ok(octets),
                n => octets.extend(&tampon[..n]),
            }
            if octets.len() > LIMITE {
                return Err("contenu du presse-papiers trop gros".into());
            }
        }
    }
}

fn est_du_texte(nom: &str) -> bool {
    nom.starts_with("text/plain") || ["UTF8_STRING", "STRING", "TEXT"].contains(&nom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_des_messages() {
        for t in ["", "abc", "wl_seat", "éà"] {
            let d = Demande::nouvelle(7, 3).u(5).texte(t).u(9);
            let o = d.octets();
            assert_eq!(o.len() % 4, 0, "{t}");
            let (prise, _autre) = UnixStream::pair().unwrap();
            let mut l = Lecteur { prise, octets: o[..o.len() - 1].to_vec(), fds: Default::default() };
            assert!(l.prendre().is_none(), "message incomplet : on attend la suite");
            l.octets = [&o[..], &o[..]].concat();
            for _ in 0..2 {
                let r = l.prendre().unwrap();
                let mut a = Arguments(&r.corps);
                assert_eq!((r.objet, r.code, a.u(), a.texte().as_deref(), a.u(), a.u()), (7, 3, Some(5), Some(t), Some(9), None));
            }
            assert!(l.prendre().is_none());
        }
        assert_eq!(Arguments(&[0; 4]).texte(), None, "texte absent");
        assert_eq!(Arguments(&[200, 0, 0, 0, 65]).texte(), None, "texte plus long que le message");
    }

    #[test]
    fn descripteurs_transmis() {
        let (a, b) = UnixStream::pair().unwrap();
        let (mut lecture, ecriture) = std::io::pipe().unwrap();
        let mut envoi = Envoi { prise: a, dernier: REGISTRE };
        envoi.envoyer_fd(Demande::nouvelle(4, 0).texte("text/plain"), ecriture.into()).unwrap();
        let mut l = Lecteur { prise: b, octets: Vec::new(), fds: Default::default() };
        assert_eq!(Arguments(&l.suivant().unwrap().corps).texte().as_deref(), Some("text/plain"));
        File::from(l.fds.pop_front().unwrap()).write_all(b"lu").unwrap();
        let mut t = String::new();
        lecture.read_to_string(&mut t).unwrap();
        assert_eq!(t, "lu");
    }
}

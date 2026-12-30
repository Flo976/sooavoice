//! Dictée à distance : un PC puissant (le « serveur ») transcrit les phrases d'un autre PC à lui
//! (le « client », sans carte graphique), par le réseau privé (Tailscale ou réseau local).
//!
//! - Le serveur est l'application elle-même, avec son modèle déjà chargé, ou
//!   `sooavoice distant servir` (modèle à elle, pour un essai sans toucher à l'application).
//! - Le client garde son modèle local : dès que le serveur ne répond pas, la phrase est transcrite
//!   sur place, sans être perdue.
//! - Liaison : crate `sooavoice-proto` (secret d'appairage de 128 bits, HMAC, ChaCha20-Poly1305).
//!   Le son n'est écrit sur aucun disque.
//! - Appairage : `%LOCALAPPDATA%\Sooavoice\distant\appareils.json` (serveur) et `serveur.json`
//!   (client), secrets chiffrés par DPAPI. Hors de config.toml, que l'application réécrit.

use std::net::{Ipv4Addr, SocketAddr, TcpListener, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, bail};
use crossbeam_channel::Sender;
use serde::{Deserialize, Serialize};
use sooavoice_proto::msg::Dictee;
use sooavoice_proto::net::{self as pnet, ProtoError, ServerEvent};
use sooavoice_proto::son::Reception;
use sooavoice_proto::{Client, Handler, Outcome, PORT_DICTEE, PeerInfo, Request, Secret};
use tracing::{debug, info, warn};

/// Joindre le serveur, poignée de main comprise.
const DELAI_CONNEXION: Duration = Duration::from_millis(800);
/// Accusé de réception d'un morceau.
const DELAI_ACCUSE: Duration = Duration::from_millis(1500);
/// Texte attendu, en plus d'un quart de la durée de la phrase.
const DELAI_TEXTE: Duration = Duration::from_secs(4);
/// Après un échec, la dictée reste locale pendant ce temps.
const PAUSE_APRES_ECHEC: Duration = Duration::from_secs(20);
/// Connexion inactive au-delà : renouvelée avant usage (PC sorti de veille, Wi-Fi changé).
const CONNEXION_VIEILLE: Duration = Duration::from_secs(20);

// ======================================================================= fichiers

/// Appareil autorisé à dicter sur ce PC.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Appareil {
    pub nom: String,
    pub key: String,
    pub ajoute: String,
}

/// PC qui transcrit pour celui-ci.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Serveur {
    pub nom: String,
    pub host: String,
    pub port: u16,
    pub key: String,
    pub ajoute: String,
}

fn dossier() -> Result<PathBuf> {
    let d = crate::config::local_data_dir()?.join("distant");
    std::fs::create_dir_all(&d).with_context(|| format!("création de {}", d.display()))?;
    Ok(d)
}

fn chemin_appareils() -> Result<PathBuf> {
    Ok(dossier()?.join("appareils.json"))
}

fn chemin_serveur() -> Result<PathBuf> {
    Ok(dossier()?.join("serveur.json"))
}

fn lire<T: serde::de::DeserializeOwned>(p: &Path) -> Result<Option<T>> {
    match std::fs::read_to_string(p) {
        Ok(t) => Ok(Some(serde_json::from_str(&t).with_context(|| format!("{} illisible", p.display()))?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("lecture de {}", p.display())),
    }
}

/// Écriture entière ou rien (fichier voisin, puis remplacement).
fn ecrire<T: Serialize>(p: &Path, v: &T) -> Result<()> {
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(v)?).with_context(|| format!("écriture de {}", tmp.display()))?;
    std::fs::rename(&tmp, p).with_context(|| format!("écriture de {}", p.display()))
}

fn aujourd_hui() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()
}

// ======================================================================= serveur

/// Une phrase à transcrire pour un autre PC. Le moteur l'ignore si `avant` est passé : le client
/// l'a déjà transcrite chez lui.
pub struct Demande {
    pub samples: Vec<f32>,
    pub coupe: bool,
    pub pilote: bool,
    pub avant: Instant,
    pub reponse: Sender<std::result::Result<Dictee, String>>,
}

/// Confie la demande au moteur ; faux s'il est arrêté.
type Confier = Box<dyn Fn(Demande) -> bool + Send + Sync>;

struct Service {
    appareils: PathBuf,
    port: u16,
    reception: Mutex<Reception>,
    confier: Confier,
}

impl Handler for Service {
    fn secrets(&self) -> Vec<Secret> {
        let liste: Vec<Appareil> = lire(&self.appareils).unwrap_or_else(|e| {
            warn!("dictée à distance : {e:#}");
            None
        }).unwrap_or_default();
        liste.iter().filter_map(|a| crate::relay::unprotect(&a.key).ok()).collect()
    }

    fn info(&self) -> PeerInfo {
        PeerInfo {
            host: crate::sys::bureau::nom_machine().unwrap_or_default(),
            port: self.port,
            os: crate::sys::textes::CODE.into(),
            ..Default::default()
        }
    }

    fn handle(&self, req: &Request) -> (Outcome, String) {
        let r = match req {
            Request::Son { voix, rang, pcm, .. } => {
                self.reception.lock().unwrap_or_else(|e| e.into_inner()).morceau(*voix, *rang, pcm).map(|_| String::new())
            }
            Request::Transcrire { voix, echantillons, coupe, pilote, .. } => {
                let recu = self.reception.lock().unwrap_or_else(|e| e.into_inner()).finir(*voix, *echantillons as usize);
                match recu {
                    Some(samples) => self.transcrire(samples, *coupe, *pilote),
                    None => Err("phrase incomplète".into()),
                }
            }
            _ => Err("ce service ne fait que transcrire".into()),
        };
        match r {
            Ok(d) => (Outcome::Transcribed, d),
            Err(e) => (Outcome::Refused, e),
        }
    }

    fn event(&self, ev: ServerEvent) {
        match ev {
            ServerEvent::Connected(a) => info!(adresse = %a, "dictée à distance : appareil connecté"),
            ServerEvent::Disconnected(a, why) => debug!(adresse = %a, "dictée à distance : connexion {why}"),
            ServerEvent::Rejected(a, why) => warn!(adresse = %a, "dictée à distance : refusé, {why}"),
        }
    }
}

impl Service {
    fn transcrire(&self, samples: Vec<f32>, coupe: bool, pilote: bool) -> std::result::Result<String, String> {
        let delai = delai_texte(samples.len());
        let audio_ms = samples.len() / 16;
        let (tx, rx) = crossbeam_channel::bounded(1);
        if !(self.confier)(Demande { samples, coupe, pilote, avant: Instant::now() + delai, reponse: tx }) {
            return Err("moteur arrêté".into());
        }
        let d = rx.recv_timeout(delai).map_err(|_| "moteur occupé".to_string())??;
        // Jamais le texte dans le journal.
        info!(audio_ms, calcul_ms = d.ms, "dictée à distance : phrase transcrite");
        serde_json::to_string(&d).map_err(|e| e.to_string())
    }
}

fn delai_texte(echantillons: usize) -> Duration {
    DELAI_TEXTE + Duration::from_millis((echantillons / 16 / 4) as u64)
}

/// Sert sur `port` ; ne rend la main que sur une erreur d'écoute.
fn servir_sur(ecoute: TcpListener, appareils: PathBuf, confier: Confier) -> std::io::Error {
    let port = ecoute.local_addr().map(|a| a.port()).unwrap_or(PORT_DICTEE);
    pnet::serve(ecoute, Arc::new(Service { appareils, port, reception: Mutex::default(), confier }))
}

/// Service de l'application : n'ouvre le port que si un appareil est autorisé (vérifié toutes les
/// 5 s : pas besoin de relancer Sooavoice après `distant autoriser`).
pub fn lancer_service(moteur: crate::engine::JobSender) {
    let r = std::thread::Builder::new().name("sv-distant".into()).spawn(move || {
        let Ok(appareils) = chemin_appareils() else { return };
        let mut dit = false;
        loop {
            let autorises = lire::<Vec<Appareil>>(&appareils).ok().flatten().is_some_and(|l| !l.is_empty());
            if autorises {
                match TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT_DICTEE)) {
                    Ok(l) => {
                        info!(port = PORT_DICTEE, "dictée à distance : service ouvert");
                        dit = false;
                        let m = moteur.clone();
                        let e = servir_sur(l, appareils.clone(), Box::new(move |d| m.transcrire_distant(d)));
                        warn!("dictée à distance : écoute arrêtée ({e})");
                    }
                    Err(e) if !dit => {
                        dit = true;
                        warn!(port = PORT_DICTEE, "dictée à distance : port indisponible ({e})");
                    }
                    Err(_) => {}
                }
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
    if let Err(e) = r {
        warn!("dictée à distance : {e}");
    }
}

// ======================================================================= client

/// Côté client, tenu par le moteur (un seul fil).
pub struct Distant {
    fichier: PathBuf,
    /// Date du fichier déjà lu (relu s'il change : appairage fait pendant que l'appli tourne).
    lu: Option<SystemTime>,
    reglage: Option<(Serveur, Secret)>,
    connexion: Option<Client>,
    pause: Option<Instant>,
}

impl Distant {
    pub fn nouveau() -> Option<Self> {
        Some(Self::avec(chemin_serveur().ok()?))
    }

    fn avec(fichier: PathBuf) -> Self {
        let mut d = Self { fichier, lu: None, reglage: None, connexion: None, pause: None };
        d.relire();
        d
    }

    fn relire(&mut self) {
        let date = std::fs::metadata(&self.fichier).and_then(|m| m.modified()).ok();
        if date == self.lu {
            return;
        }
        self.lu = date;
        self.connexion = None;
        self.pause = None;
        self.reglage = match lire::<Serveur>(&self.fichier) {
            Ok(Some(s)) => match crate::relay::unprotect(&s.key) {
                Ok(k) => Some((s, k)),
                Err(e) => {
                    warn!("dictée à distance : clé illisible, refaire l'appairage ({e:#})");
                    None
                }
            },
            Ok(None) => None,
            Err(e) => {
                warn!("dictée à distance : {e:#}");
                None
            }
        };
    }

    /// Nom du PC qui transcrit, s'il y en a un.
    pub fn nom(&self) -> Option<&str> {
        self.reglage.as_ref().map(|(s, _)| s.nom.as_str())
    }

    /// Au début de l'écoute : relit l'appairage et ouvre la connexion d'avance. Vrai si le serveur
    /// répond.
    pub fn preparer(&mut self) -> bool {
        self.relire();
        self.pause = None;
        self.reglage.is_some() && self.joindre().map_err(|e| self.echec(&e)).is_ok()
    }

    fn joindre(&mut self) -> std::result::Result<(), ProtoError> {
        if self.connexion.as_ref().is_some_and(|c| c.idle_for() < CONNEXION_VIEILLE) {
            return Ok(());
        }
        self.connexion = None;
        let (s, secret) = self.reglage.as_ref().ok_or(ProtoError::Closed)?;
        let addr = resoudre(&s.host, s.port).ok_or_else(|| ProtoError::Refused(format!("adresse inconnue : {}", s.host)))?;
        self.connexion = Some(Client::connect(addr, secret, DELAI_CONNEXION)?);
        Ok(())
    }

    fn echec(&mut self, e: &ProtoError) {
        self.connexion = None;
        self.pause = Some(Instant::now() + PAUSE_APRES_ECHEC);
        warn!("dictée à distance : {e} ; transcription sur ce PC");
    }

    /// Fait transcrire la phrase au loin. None : à transcrire ici (pas d'appairage, pause après un
    /// échec, ou serveur muet).
    pub fn transcrire(&mut self, samples: &[f32], coupe: bool, pilote: bool) -> Option<Dictee> {
        if self.reglage.is_none() || self.pause.is_some_and(|p| Instant::now() < p) {
            return None;
        }
        self.pause = None;
        let r = self.joindre().and_then(|_| {
            let c = self.connexion.as_mut().ok_or(ProtoError::Closed)?;
            // Le serveur renonce en même temps : sa réponse « occupé » a une seconde pour arriver.
            c.dicter(samples, coupe, pilote, DELAI_ACCUSE, delai_texte(samples.len()) + Duration::from_secs(1))
        });
        r.map_err(|e| self.echec(&e)).ok()
    }
}

fn resoudre(host: &str, port: u16) -> Option<SocketAddr> {
    (host, port).to_socket_addrs().ok()?.find(|a| a.is_ipv4() && pnet::is_private(&a.ip()))
}

// ======================================================================= commandes

#[derive(clap::Subcommand)]
pub enum Action {
    /// Sur le PC puissant : autorise un appareil et affiche la commande à lancer sur lui
    Autoriser { nom: String },
    /// Sur le PC puissant : retire un appareil
    Retirer { nom: String },
    /// Sur l'autre PC : l'appaire au PC puissant (adresse Tailscale ou nom, puis le code affiché)
    Connecter {
        adresse: String,
        code: String,
        #[arg(long, default_value_t = PORT_DICTEE)]
        port: u16,
    },
    /// Sur l'autre PC : revient à la transcription locale seule
    Deconnecter,
    /// Ce qui est en place, et si le PC puissant répond
    Etat,
    /// Fait transcrire des fichiers WAV par le PC puissant, avec les durées
    Essai { fichiers: Vec<PathBuf> },
    /// Sert sans l'application, avec un modèle à soi (essai) ; Ctrl+C pour arrêter
    Servir {
        #[arg(long)]
        cpu: bool,
        #[arg(long, default_value_t = PORT_DICTEE)]
        port: u16,
        /// N'écoute que ce PC lui-même (essai sans réseau)
        #[arg(long)]
        local: bool,
    },
}

pub fn executer(action: Action) -> Result<i32> {
    match action {
        Action::Autoriser { nom } => autoriser(&nom)?,
        Action::Retirer { nom } => {
            let p = chemin_appareils()?;
            let mut l: Vec<Appareil> = lire(&p)?.unwrap_or_default();
            let avant = l.len();
            l.retain(|a| !a.nom.eq_ignore_ascii_case(&nom));
            if l.len() == avant {
                bail!("aucun appareil « {nom} »");
            }
            ecrire(&p, &l)?;
            println!("« {nom} » ne peut plus se connecter. Une connexion déjà ouverte se ferme au plus tard à l'arrêt de Sooavoice.");
        }
        Action::Connecter { adresse, code, port } => connecter(&adresse, &code, port)?,
        Action::Deconnecter => match std::fs::remove_file(chemin_serveur()?) {
            Ok(()) => println!("Transcription sur ce PC seulement."),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => println!("Aucun PC distant n'était enregistré."),
            Err(e) => return Err(e.into()),
        },
        Action::Etat => return etat(),
        Action::Essai { fichiers } => return essai(&fichiers),
        Action::Servir { cpu, port, local } => servir(cpu, port, local)?,
    }
    Ok(0)
}

fn autoriser(nom: &str) -> Result<()> {
    let nom = nom.trim();
    if nom.is_empty() {
        bail!("donner un nom à l'appareil");
    }
    let p = chemin_appareils()?;
    let mut l: Vec<Appareil> = lire(&p)?.unwrap_or_default();
    let secret = Secret::generate()?;
    l.retain(|a| !a.nom.eq_ignore_ascii_case(nom));
    l.push(Appareil { nom: nom.into(), key: crate::relay::protect(&secret)?, ajoute: aujourd_hui() });
    ecrire(&p, &l)?;
    println!("« {nom} » est autorisé. Sur cet appareil, lancer :\n");
    println!("  {} distant connecter {} {}\n", crate::sys::processus::nom_exe("sooavoice"), crate::sys::bureau::nom_machine().unwrap_or_default(), secret.to_code());
    println!("Ce code vaut un mot de passe. Le nom du PC peut être remplacé par son adresse Tailscale.");
    Ok(())
}

fn connecter(adresse: &str, code: &str, port: u16) -> Result<()> {
    let secret = Secret::from_code(code).map_err(|e| anyhow::anyhow!("{e}"))?;
    let addr = resoudre(adresse, port).with_context(|| format!("« {adresse} » : adresse introuvable, ou hors du réseau privé"))?;
    let mut c = Client::connect(addr, &secret, Duration::from_secs(5)).map_err(|e| anyhow::anyhow!("{addr} : {e}"))?;
    let aller_retour = c.ping(Duration::from_secs(2)).map_err(|e| anyhow::anyhow!("{addr} : {e}"))?;
    let nom = if c.peer.host.is_empty() { adresse.to_string() } else { c.peer.host.clone() };
    ecrire(&chemin_serveur()?, &Serveur { nom: nom.clone(), host: adresse.into(), port, key: crate::relay::protect(&secret)?, ajoute: aujourd_hui() })?;
    println!("Appairé à {nom} ({addr}), aller-retour {:.0} ms. Pris en compte à la prochaine mise en route de l'écoute.", aller_retour.as_secs_f64() * 1000.0);
    Ok(())
}

fn etat() -> Result<i32> {
    let l: Vec<Appareil> = lire(&chemin_appareils()?)?.unwrap_or_default();
    println!("Appareils autorisés à dicter sur ce PC : {}", if l.is_empty() { "aucun".into() } else { l.iter().map(|a| format!("{} ({})", a.nom, a.ajoute)).collect::<Vec<_>>().join(", ") });
    let mut d = Distant::nouveau().context("dossier de Sooavoice introuvable")?;
    let Some(nom) = d.nom().map(str::to_string) else {
        println!("PC qui transcrit pour celui-ci : aucun");
        return Ok(0);
    };
    let ok = d.preparer();
    println!("PC qui transcrit pour celui-ci : {nom}, {}", if ok { "il répond" } else { "il ne répond pas (transcription locale)" });
    Ok(if ok { 0 } else { 1 })
}

fn essai(fichiers: &[PathBuf]) -> Result<i32> {
    let mut d = Distant::nouveau().context("dossier de Sooavoice introuvable")?;
    if !d.preparer() {
        bail!("le PC distant n'est pas appairé ou ne répond pas");
    }
    let mut code = 0;
    for f in fichiers {
        let s = crate::audio::load_wav_16k_mono(f)?;
        let t = Instant::now();
        match d.transcrire(&s, false, false) {
            Some(r) => println!(
                "audio {:.2} s, total {} ms (calcul {} ms) : {}",
                s.len() as f64 / 16000.0,
                t.elapsed().as_millis(),
                r.ms,
                r.texte.unwrap_or_else(|| format!("[jetée : {}]", r.motif.unwrap_or_default()))
            ),
            None => {
                code = 1;
                println!("{} : pas de réponse", f.display());
            }
        }
    }
    Ok(code)
}

fn servir(cpu: bool, port: u16, local: bool) -> Result<()> {
    let ip = if local { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
    let ecoute = TcpListener::bind((ip, port)).with_context(|| format!("port {port} indisponible (Sooavoice sert peut-être déjà)"))?;
    let cfg = crate::config::Config::load_or_default(&crate::config::config_path()?).0;
    let mut moteur = crate::engine::OfflineEngine::load(&cfg.engine, &crate::config::models_dir()?, cpu)?;
    let vocab = crate::vocab::VocabStore::load(&crate::vocab::default_data_dir())?.snapshot(cfg.engine.use_prompt, cfg.engine.max_prompt_chars as usize, false);
    let (tx, rx) = crossbeam_channel::unbounded::<Demande>();
    let appareils = chemin_appareils()?;
    println!("Dictée à distance sur le port {port}, avec {}. Ctrl+C pour arrêter.", moteur.describe());
    std::thread::spawn(move || {
        let e = servir_sur(ecoute, appareils, Box::new(move |d| tx.send(d).is_ok()));
        eprintln!("écoute arrêtée : {e}");
    });
    for d in rx {
        moteur.repondre(d, &vocab);
    }
    Ok(())
}

// ======================================================================= tests

#[cfg(test)]
mod tests {
    use super::*;

    fn dossier_essai(nom: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sooavoice-distant-{nom}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Service sur un port libre de 127.0.0.1, avec un faux moteur ; client appairé.
    fn liaison(nom: &str, moteur: impl Fn(Demande) -> bool + Send + Sync + 'static) -> (Distant, PathBuf) {
        let dir = dossier_essai(nom);
        let secret = Secret::generate().unwrap();
        let key = crate::relay::protect(&secret).unwrap();
        ecrire(&dir.join("appareils.json"), &vec![Appareil { nom: "PZ13".into(), key: key.clone(), ajoute: String::new() }]).unwrap();
        let ecoute = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = ecoute.local_addr().unwrap().port();
        let appareils = dir.join("appareils.json");
        std::thread::spawn(move || servir_sur(ecoute, appareils, Box::new(moteur)));
        ecrire(&dir.join("serveur.json"), &Serveur { nom: "FIXE".into(), host: "127.0.0.1".into(), port, key, ajoute: String::new() }).unwrap();
        (Distant::avec(dir.join("serveur.json")), dir)
    }

    fn faux_moteur(d: Demande) -> bool {
        let texte = format!("{} échantillons, coupe {}, pilote {}", d.samples.len(), d.coupe, d.pilote);
        d.reponse.send(Ok(Dictee { texte: Some(texte), ms: 5, ..Default::default() })).is_ok()
    }

    #[test]
    fn phrase_longue_de_bout_en_bout() {
        let (mut d, dir) = liaison("bout", faux_moteur);
        assert_eq!(d.nom(), Some("FIXE"));
        assert!(d.preparer());
        // 18 s : huit morceaux.
        let r = d.transcrire(&vec![0.1; 288_000], true, false).unwrap();
        assert_eq!(r.texte.as_deref(), Some("288000 échantillons, coupe true, pilote false"));
        let r = d.transcrire(&[0.1; 1600], false, true).unwrap();
        assert_eq!(r.texte.as_deref(), Some("1600 échantillons, coupe false, pilote true"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn moteur_arrete_rend_la_main_au_local_puis_reprend() {
        let marche = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let m = marche.clone();
        let (mut d, dir) = liaison("arret", move |x| m.load(std::sync::atomic::Ordering::SeqCst) && faux_moteur(x));
        assert!(d.transcrire(&[0.1; 1600], false, false).is_none());
        marche.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(d.transcrire(&[0.1; 1600], false, false).is_none(), "pause après l'échec");
        assert!(d.preparer(), "nouvelle mise en route de l'écoute");
        assert!(d.transcrire(&[0.1; 1600], false, false).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Le vrai fil du moteur, sans modèle : la phrase dictée part au loin et revient une seule
    /// fois ; une réunion n'est jamais envoyée ; serveur muet : l'état affiché le dit.
    #[test]
    fn fil_du_moteur() {
        use crate::types::*;
        let marche = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let m = marche.clone();
        let (d, dir) = liaison("moteur", move |x| m.load(std::sync::atomic::Ordering::SeqCst) && faux_moteur(x));
        let (ev_tx, ev) = crossbeam_channel::unbounded();
        let (seg_tx, seg_rx) = crossbeam_channel::bounded::<SpeechSegment>(16);
        let (out_tx, out) = crossbeam_channel::unbounded();
        let vocab = VocabSnapshot {
            replacements: vec![Replacement { from: "échantillons".into(), to: "points".into() }],
            ..Default::default()
        };
        let h = crate::engine::EngineHandle::spawn_avec(
            EngineSettings { prefer_gpu: false, ..Default::default() },
            dir.join("models"),
            Arc::new(vocab),
            seg_rx,
            out_tx,
            EventSink::detached(ev_tx),
            Some(d),
        )
        .unwrap();
        let attendre = |ok: &dyn Fn(&EngineEvent) -> bool| loop {
            match ev.recv_timeout(Duration::from_secs(10)).expect("événement attendu") {
                AppEvent::Engine(e) if ok(&e) => return,
                _ => {}
            }
        };
        h.set_listening(true);
        attendre(&|e| matches!(e, EngineEvent::Backend(BackendState::Distant { nom }) if nom == "FIXE"));
        let t = Instant::now();
        let seg = |id, meeting| SpeechSegment {
            id,
            samples: vec![0.1; 16_000],
            origin: AudioOrigin::Microphone,
            speech_start_at: t,
            pause_before_ms: 0,
            speech_end_at: t,
            detected_at: t,
            forced_cut: false,
            meeting,
            pilot: false,
            ptt: false,
        };
        seg_tx.send(seg(u64::MAX - 3, false)).unwrap();
        let r = out.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!((r.text.as_str(), r.backend), ("16000 points, coupe false, pilote false", BackendKind::Distant));
        seg_tx.send(seg(u64::MAX - 2, true)).unwrap();
        attendre(&|e| matches!(e, EngineEvent::Error(_)));
        marche.store(false, std::sync::atomic::Ordering::SeqCst);
        seg_tx.send(seg(u64::MAX - 1, false)).unwrap();
        attendre(&|e| matches!(e, EngineEvent::Backend(BackendState::Unavailable { .. })));
        attendre(&|e| matches!(e, EngineEvent::Error(_)));
        assert!(out.try_recv().is_err(), "aucune phrase en double");
        drop(seg_tx);
        h.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn appareil_retire_refuse() {
        let (mut d, dir) = liaison("retire", faux_moteur);
        ecrire(&dir.join("appareils.json"), &Vec::<Appareil>::new()).unwrap();
        assert!(!d.preparer());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sans_appairage_rien_ne_part() {
        let dir = dossier_essai("rien");
        let mut d = Distant::avec(dir.join("serveur.json"));
        assert!(d.nom().is_none() && !d.preparer() && d.transcrire(&[0.1; 1600], false, false).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn adresse_publique_refusee() {
        assert!(resoudre("8.8.8.8", 1).is_none());
        assert!(resoudre("100.64.0.10", 1).is_some());
    }
}

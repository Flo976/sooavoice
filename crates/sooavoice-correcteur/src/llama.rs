//! Client minimal d'un serveur compatible OpenAI (`/v1/chat/completions`) pour l'étape 2 de
//! la chaîne (contrat §3) : `llama-server` (llama.cpp officiel) lancé en sous-processus, ou un
//! point d'accès déjà en marche (Ollama sur 127.0.0.1:11434/v1).
//!
//! HTTP/1.1 à la main sur `std::net::TcpStream` (pas de crate HTTP) : une requête par connexion,
//! `Connection: close`, corps en `Content-Length` ou `chunked`. Local seulement (127.0.0.1).
//!
//! Température 0, raisonnement coupé (`--reasoning off` côté serveur et
//! `chat_template_kwargs.enable_thinking = false` dans chaque requête), sortie bornée, délai maximal.
//! La réponse n'est jamais crue : [`corriger_texte`] la fait passer par le gardien.

use std::fmt;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::garde::{verifier, Verdict, Vocab};
use crate::lexique::{distance_str, norme};
use crate::{passe, phrases};

/// Délai maximal par défaut d'une phrase (contrat §6 : abandon au-delà de 4 s).
pub const DELAI_PHRASE: Duration = Duration::from_secs(4);
/// Contexte du serveur lancé.
pub const CONTEXTE: u32 = 4096;
/// Entre deux regards sur la demande d'arrêt d'une requête arrêtable.
const PAS_ARRET: Duration = Duration::from_millis(50);
/// Priorité (`nice`) du serveur discret sous Linux et macOS : 0 est la normale, 19 la plus basse.
#[cfg(unix)]
const PRIORITE_REDUITE: libc::c_int = 10;
/// Au-delà de ce nombre d'expressions, seules les plus proches de la phrase sont listées.
const VOCAB_MAX_PROMPT: usize = 40;

#[derive(Debug)]
pub enum Erreur {
    /// Le processus n'a pas pu démarrer, ou s'est arrêté.
    Processus(String),
    /// Connexion, lecture ou écriture.
    Reseau(String),
    /// Délai dépassé.
    Delai,
    /// Réponse HTTP non 200 ou JSON inattendu.
    Reponse(String),
    /// Le modèle a raisonné malgré la consigne (balise `<think>` dans la sortie).
    Raisonnement,
    /// Demande abandonnée par l'appelant (résumé de réunion : la dictée passe devant).
    Interrompue,
}

impl fmt::Display for Erreur {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Erreur::Processus(m) => write!(f, "processus : {m}"),
            Erreur::Reseau(m) => write!(f, "réseau : {m}"),
            Erreur::Delai => write!(f, "délai dépassé"),
            Erreur::Reponse(m) => write!(f, "réponse : {m}"),
            Erreur::Raisonnement => write!(f, "raisonnement dans la sortie"),
            Erreur::Interrompue => write!(f, "demande interrompue"),
        }
    }
}

impl std::error::Error for Erreur {}

pub type Result<T> = std::result::Result<T, Erreur>;

/// Réglages d'un `llama-server` à lancer.
#[derive(Debug, Clone)]
pub struct ConfigServeur {
    pub exe: PathBuf,
    pub modele: PathBuf,
    /// Couches sur le GPU (`-ngl`) ; 0 = processeur seul.
    pub ngl: u32,
    /// Périphérique (`--device`, ex. « Vulkan1 ») ; `None` = choix de llama.cpp.
    pub device: Option<String>,
    pub contexte: u32,
    /// Attente maximale de `/health` au lancement (chargement du modèle).
    pub attente_chargement: Duration,
    /// Journal du serveur (sortie et erreurs) ; `None` = jeté.
    pub journal: Option<PathBuf>,
    /// Priorité sous la normale : le serveur ne prend que le processeur laissé libre.
    pub discret: bool,
    /// Pas de copie des anciennes requêtes en mémoire vive (jusqu'à 8 Go sinon).
    pub sans_cache: bool,
}

impl ConfigServeur {
    pub fn new(exe: impl Into<PathBuf>, modele: impl Into<PathBuf>) -> Self {
        Self {
            exe: exe.into(),
            modele: modele.into(),
            ngl: 99,
            device: None,
            contexte: CONTEXTE,
            attente_chargement: Duration::from_secs(180),
            journal: None,
            discret: false,
            sans_cache: false,
        }
    }
}

/// Un client de serveur compatible OpenAI. S'il a lancé le serveur, il l'arrête en disparaissant.
pub struct Client {
    hote: String,
    port: u16,
    /// Préfixe des chemins, ex. « /v1 ».
    base: String,
    /// Nom du modèle envoyé dans la requête (Ollama en a besoin ; llama-server l'ignore).
    modele: String,
    /// Délai maximal d'une phrase.
    pub delai: Duration,
    enfant: Option<Child>,
    /// Temps entre le lancement et le premier `/health` à 200 (zéro pour un point d'accès existant).
    pub chargement: Duration,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.arreter();
    }
}

/// Sortie d'un appel au modèle, avant le gardien.
#[derive(Debug, Clone)]
pub struct Brut {
    /// Texte nettoyé (espaces, guillemets d'enrobage, première ligne).
    pub texte: String,
    /// Texte exact renvoyé par le serveur.
    pub contenu: String,
    pub duree: Duration,
    /// Jetons produits, si le serveur le dit.
    pub jetons: Option<u64>,
}

impl Client {
    /// Lance `llama-server` sur un port libre de 127.0.0.1 et attend que `/health` réponde 200.
    pub fn lancer(cfg: &ConfigServeur) -> Result<Client> {
        Self::lancer_avec(cfg, |_| {})
    }

    /// Comme [`Client::lancer`], avec `apres_lancement` appelé sur le processus dès sa création,
    /// avant l'attente du chargement (l'appli le lie à elle, sous Windows par un job : il ne survit pas à
    /// une fin brutale, même pendant le chargement du modèle).
    pub fn lancer_avec(cfg: &ConfigServeur, apres_lancement: impl FnOnce(&Child)) -> Result<Client> {
        let port = port_libre()?;
        let mut cmd = Command::new(&cfg.exe);
        cmd.arg("-m")
            .arg(&cfg.modele)
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["-c", &cfg.contexte.to_string(), "-ngl", &cfg.ngl.to_string()])
            // Un seul emplacement : une phrase à la fois, tout le contexte pour elle.
            .args(["-np", "1", "--cache-prompt", "--no-webui"])
            .args(["--reasoning", "off", "--reasoning-budget", "0"])
            .args(["--chat-template-kwargs", r#"{"enable_thinking":false}"#]);
        #[cfg(target_os = "linux")]
        cmd.args(["-t", &fils_du_poste().to_string()]);
        if cfg.sans_cache {
            cmd.args(["--cache-ram", "0", "--ctx-checkpoints", "2"]);
        }
        if let Some(d) = &cfg.device {
            cmd.args(["--device", d]);
        }
        cmd.stdin(Stdio::null());
        match &cfg.journal {
            Some(p) => {
                let f = std::fs::File::create(p).map_err(|e| Erreur::Processus(format!("journal {} : {e}", p.display())))?;
                let f2 = f.try_clone().map_err(|e| Erreur::Processus(e.to_string()))?;
                cmd.stdout(f).stderr(f2);
            }
            None => {
                cmd.stdout(Stdio::null()).stderr(Stdio::null());
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW : aucune console ne s'ouvre ni ne prend le premier plan.
            // BELOW_NORMAL_PRIORITY_CLASS : serveur discret.
            cmd.creation_flags(0x0800_0000 | if cfg.discret { 0x4000 } else { 0 });
        }
        #[cfg(unix)]
        if cfg.discret {
            use std::os::unix::process::CommandExt;
            // SAFETY : entre fork et exec, un seul appel système, sans mémoire ni verrou. Un refus
            // laisse la priorité normale.
            unsafe {
                cmd.pre_exec(|| {
                    libc::setpriority(libc::PRIO_PROCESS, 0, PRIORITE_REDUITE);
                    Ok(())
                });
            }
        }
        let debut = Instant::now();
        let enfant = cmd
            .spawn()
            .map_err(|e| Erreur::Processus(format!("lancement de {} : {e}", cfg.exe.display())))?;
        apres_lancement(&enfant);
        let mut client = Client {
            hote: "127.0.0.1".into(),
            port,
            base: "/v1".into(),
            modele: nom_fichier(&cfg.modele),
            delai: DELAI_PHRASE,
            enfant: Some(enfant),
            chargement: Duration::ZERO,
        };
        loop {
            if let Some(e) = client.enfant.as_mut() {
                if let Ok(Some(statut)) = e.try_wait() {
                    client.enfant = None;
                    return Err(Erreur::Processus(format!("llama-server s'est arrêté au chargement ({statut})")));
                }
            }
            if let Ok((200, _)) = client.requete("GET", "/health", None, Duration::from_secs(2)) {
                break;
            }
            if debut.elapsed() > cfg.attente_chargement {
                client.arreter();
                return Err(Erreur::Processus("chargement du modèle trop long".into()));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        client.chargement = debut.elapsed();
        Ok(client)
    }

    /// Point d'accès existant, ex. `Client::distant("http://127.0.0.1:11434/v1", "qwen3.5:2b")` (Ollama).
    /// Seul `http://` est géré, et seulement sur cette machine (127.0.0.1, localhost, [::1]) :
    /// le texte dicté ne doit jamais partir sur le réseau.
    pub fn distant(url: &str, modele: &str) -> Result<Client> {
        let reste = url
            .strip_prefix("http://")
            .ok_or_else(|| Erreur::Reseau(format!("adresse non gérée (http:// seulement) : {url}")))?;
        let (hote_port, base) = match reste.find('/') {
            Some(i) => (&reste[..i], reste[i..].trim_end_matches('/')),
            None => (reste, ""),
        };
        let (hote, port) = match hote_port.rsplit_once(':') {
            Some((h, p)) => (h, p.parse().map_err(|_| Erreur::Reseau(format!("port invalide : {p}")))?),
            None => (hote_port, 80),
        };
        if !matches!(hote, "127.0.0.1" | "localhost" | "[::1]") {
            return Err(Erreur::Reseau(format!("adresse refusée (cette machine seulement) : {url}")));
        }
        Ok(Client {
            hote: hote.to_string(),
            port,
            base: base.to_string(),
            modele: modele.to_string(),
            delai: DELAI_PHRASE,
            enfant: None,
            chargement: Duration::ZERO,
        })
    }

    /// PID du serveur lancé par ce client.
    pub fn pid(&self) -> Option<u32> {
        self.enfant.as_ref().map(|e| e.id())
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Faux si le serveur lancé par ce client s'est arrêté depuis (plantage, processus tué). Un
    /// point d'accès existant est réputé vivant : rien à surveiller.
    pub fn vivant(&mut self) -> bool {
        match self.enfant.as_mut() {
            Some(e) => !matches!(e.try_wait(), Ok(Some(_))),
            None => true,
        }
    }

    /// Arrête le serveur lancé par ce client (sans effet sur un point d'accès existant).
    pub fn arreter(&mut self) {
        if let Some(mut e) = self.enfant.take() {
            let _ = e.kill();
            let _ = e.wait();
        }
    }

    /// Demande au modèle la correction d'une phrase. Renvoie la sortie brute, non vérifiée.
    pub fn corriger_phrase_brut(&self, phrase: &str, vocab: &Vocab) -> Result<Brut> {
        let debut = Instant::now();
        let mut corps = json!({
            "model": self.modele,
            "messages": [
                {"role": "system", "content": PROMPT_SYSTEME},
                {"role": "user", "content": message_utilisateur(phrase, vocab)},
            ],
            "temperature": 0.0,
            "top_p": 1.0,
            "seed": 0,
            "max_tokens": max_jetons(phrase),
            "stream": false,
            "cache_prompt": true,
            "chat_template_kwargs": {"enable_thinking": false},
            // Ollama (API compatible) : pas de raisonnement.
            "think": false,
        });
        if self.enfant.is_none() {
            // Ollama ignore `think` sur /v1 : seul `reasoning_effort = none` y coupe le raisonnement.
            corps["reasoning_effort"] = json!("none");
        }
        let (code, texte) = self.requete("POST", "/chat/completions", Some(&corps.to_string()), self.delai)?;
        if code != 200 {
            return Err(Erreur::Reponse(format!("HTTP {code} : {}", tronquer(&texte, 200))));
        }
        let v: Value = serde_json::from_str(&texte).map_err(|e| Erreur::Reponse(format!("JSON : {e}")))?;
        let message = &v["choices"][0]["message"];
        let contenu = message["content"]
            .as_str()
            .ok_or_else(|| Erreur::Reponse("pas de choices[0].message.content".into()))?
            .to_string();
        // llama-server : `reasoning_content` ; Ollama : `reasoning`.
        let pense = ["reasoning_content", "reasoning"]
            .iter()
            .any(|k| message[*k].as_str().is_some_and(|r| !r.trim().is_empty()));
        let utile = sans_pensee_vide(&contenu);
        if pense || utile.contains("<think>") || utile.contains("</think>") {
            return Err(Erreur::Raisonnement);
        }
        Ok(Brut {
            texte: nettoyer(phrase, utile),
            contenu,
            duree: debut.elapsed(),
            jetons: v["usage"]["completion_tokens"].as_u64(),
        })
    }

    /// Correction d'une phrase par le modèle, non vérifiée (voir [`corriger_texte`] pour la chaîne gardée).
    pub fn corriger_phrase(&self, phrase: &str, vocab: &Vocab) -> Result<String> {
        self.corriger_phrase_brut(phrase, vocab).map(|b| b.texte)
    }

    /// Une question au modèle, réponse contrainte par un schéma JSON (texte du schéma : l'ordre des
    /// champs y compte). `arret` est relu en permanence : vrai, la connexion est coupée et le
    /// serveur abandonne le calcul.
    pub fn demander(&self, systeme: &str, message: &str, schema: &str, max_jetons: u32, delai: Duration, arret: &dyn Fn() -> bool) -> Result<String> {
        let base = json!({
            "model": self.modele,
            "messages": [{"role": "system", "content": systeme}, {"role": "user", "content": message}],
            "temperature": 0.0,
            "seed": 0,
            "max_tokens": max_jetons,
            "stream": false,
            "cache_prompt": true,
            "chat_template_kwargs": {"enable_thinking": false},
        })
        .to_string();
        let corps = format!(
            "{},\"response_format\":{{\"type\":\"json_schema\",\"json_schema\":{{\"name\":\"reponse\",\"strict\":true,\"schema\":{schema}}}}}}}",
            &base[..base.len() - 1]
        );
        let (code, texte) = self.requete_arretable("POST", "/chat/completions", Some(&corps), delai, Some(arret))?;
        if code != 200 {
            return Err(Erreur::Reponse(format!("HTTP {code} : {}", tronquer(&texte, 200))));
        }
        let v: Value = serde_json::from_str(&texte).map_err(|e| Erreur::Reponse(format!("JSON : {e}")))?;
        let choix = &v["choices"][0];
        if choix["finish_reason"].as_str() == Some("length") {
            return Err(Erreur::Reponse("réponse trop longue".into()));
        }
        let contenu = choix["message"]["content"].as_str().ok_or_else(|| Erreur::Reponse("pas de choices[0].message.content".into()))?;
        Ok(sans_pensee_vide(contenu).trim().to_string())
    }

    /// Une requête HTTP/1.1 ; renvoie le code et le corps. Le délai couvre tout l'échange.
    fn requete(&self, methode: &str, chemin: &str, corps: Option<&str>, delai: Duration) -> Result<(u16, String)> {
        self.requete_arretable(methode, chemin, corps, delai, None)
    }

    fn requete_arretable(&self, methode: &str, chemin: &str, corps: Option<&str>, delai: Duration, arret: Option<&dyn Fn() -> bool>) -> Result<(u16, String)> {
        let fin = Instant::now() + delai;
        let adresse = (self.hote.as_str(), self.port)
            .to_socket_addrs()
            .map_err(|e| Erreur::Reseau(e.to_string()))?
            .next()
            .ok_or_else(|| Erreur::Reseau(format!("adresse introuvable : {}", self.hote)))?;
        let mut flux = TcpStream::connect_timeout(&adresse, delai).map_err(|e| reseau(e, fin))?;
        let _ = flux.set_nodelay(true);
        flux.set_write_timeout(Some(delai)).map_err(|e| Erreur::Reseau(e.to_string()))?;
        let corps = corps.unwrap_or("");
        let mut req = format!(
            "{methode} {}{chemin} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\nAccept: application/json\r\n",
            self.base, self.hote, self.port
        );
        if methode == "POST" {
            req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", corps.len()));
        }
        req.push_str("\r\n");
        req.push_str(corps);
        flux.write_all(req.as_bytes()).map_err(|e| reseau(e, fin))?;
        let mut brut = Vec::new();
        let mut tampon = [0u8; 8192];
        loop {
            let reste = fin.saturating_duration_since(Instant::now());
            if reste.is_zero() {
                return Err(Erreur::Delai);
            }
            if arret.is_some_and(|a| a()) {
                return Err(Erreur::Interrompue);
            }
            // Arrêtable : lecture par petites attentes.
            let attente = if arret.is_some() { reste.min(PAS_ARRET) } else { reste };
            flux.set_read_timeout(Some(attente)).map_err(|e| Erreur::Reseau(e.to_string()))?;
            match flux.read(&mut tampon) {
                Ok(0) => break,
                Ok(n) => {
                    brut.extend_from_slice(&tampon[..n]);
                    if reponse_complete(&brut) {
                        break;
                    }
                }
                Err(e) if arret.is_some() && matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => {}
                Err(e) => return Err(reseau(e, fin)),
            }
        }
        analyser_reponse(&brut)
    }
}

fn reseau(e: std::io::Error, fin: Instant) -> Erreur {
    use std::io::ErrorKind::*;
    if matches!(e.kind(), TimedOut | WouldBlock) || Instant::now() >= fin {
        Erreur::Delai
    } else {
        Erreur::Reseau(e.to_string())
    }
}

/// Fils de calcul sous Linux. llama.cpp en prend un par cœur, et chacun attend tous les autres : un seul
/// cœur pris par un autre programme le rend dix fois plus lent, ou plus (mesuré : 20 fils sur 20 cœurs, moins
/// de 40 jetons en 60 s ; 10 ou 15 fils, 16 à 18 par seconde). On laisse donc des cœurs libres.
#[cfg(any(target_os = "linux", test))]
fn nombre_de_fils(logiques: usize, physiques: Option<usize>) -> usize {
    (logiques * 3 / 4).min(physiques.unwrap_or(logiques)).clamp(1, 8)
}

#[cfg(target_os = "linux")]
fn fils_du_poste() -> usize {
    // Un cœur physique : l'ensemble des processeurs logiques qui le partagent.
    let coeurs: std::collections::HashSet<String> = std::fs::read_dir("/sys/devices/system/cpu")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("topology/thread_siblings_list")).ok())
        .collect();
    let logiques = std::thread::available_parallelism().map_or(4, |n| n.get());
    nombre_de_fils(logiques, Some(coeurs.len()).filter(|n| *n > 0))
}

fn port_libre() -> Result<u16> {
    let l = TcpListener::bind("127.0.0.1:0").map_err(|e| Erreur::Reseau(format!("port libre : {e}")))?;
    l.local_addr().map(|a| a.port()).map_err(|e| Erreur::Reseau(e.to_string()))
}

fn nom_fichier(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn tronquer(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Retire un bloc `<think></think>` vide en tête (certains gabarits le recopient quand le
/// raisonnement est coupé). Un bloc non vide reste : l'appelant le refuse.
fn sans_pensee_vide(contenu: &str) -> &str {
    let t = contenu.trim_start();
    if let Some(reste) = t.strip_prefix("<think>") {
        if let Some(i) = reste.find("</think>") {
            if reste[..i].trim().is_empty() {
                return &reste[i + "</think>".len()..];
            }
        }
    }
    contenu
}

/// Sépare en-têtes et corps ; `None` si les en-têtes ne sont pas encore complets.
fn separer(brut: &[u8]) -> Option<(&[u8], &[u8])> {
    let i = brut.windows(4).position(|w| w == b"\r\n\r\n")?;
    Some((&brut[..i], &brut[i + 4..]))
}

fn entete<'a>(entetes: &'a str, nom: &str) -> Option<&'a str> {
    entetes.lines().skip(1).find_map(|l| {
        let (n, v) = l.split_once(':')?;
        n.trim().eq_ignore_ascii_case(nom).then(|| v.trim())
    })
}

/// La réponse est-elle entière (pour ne pas attendre la fermeture si le serveur garde la connexion) ?
fn reponse_complete(brut: &[u8]) -> bool {
    let Some((tete, corps)) = separer(brut) else { return false };
    let tete = String::from_utf8_lossy(tete);
    if let Some(n) = entete(&tete, "content-length").and_then(|v| v.parse::<usize>().ok()) {
        return corps.len() >= n;
    }
    if entete(&tete, "transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        return corps.ends_with(b"0\r\n\r\n");
    }
    false
}

fn analyser_reponse(brut: &[u8]) -> Result<(u16, String)> {
    let (tete, corps) = separer(brut).ok_or_else(|| Erreur::Reponse("réponse HTTP incomplète".into()))?;
    let tete = String::from_utf8_lossy(tete);
    let code: u16 = tete
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| Erreur::Reponse("ligne de statut illisible".into()))?;
    let corps = if entete(&tete, "transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        dechunker(corps)?
    } else if let Some(n) = entete(&tete, "content-length").and_then(|v| v.parse::<usize>().ok()) {
        corps[..n.min(corps.len())].to_vec()
    } else {
        corps.to_vec()
    };
    let texte = String::from_utf8(corps).map_err(|_| Erreur::Reponse("corps non UTF-8".into()))?;
    Ok((code, texte))
}

fn dechunker(mut c: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let i = c
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| Erreur::Reponse("morceau HTTP tronqué".into()))?;
        let taille = std::str::from_utf8(&c[..i])
            .ok()
            .and_then(|t| usize::from_str_radix(t.split(';').next().unwrap_or("").trim(), 16).ok())
            .ok_or_else(|| Erreur::Reponse("taille de morceau illisible".into()))?;
        c = &c[i + 2..];
        if taille == 0 {
            return Ok(out);
        }
        if c.len() < taille {
            return Err(Erreur::Reponse("morceau HTTP tronqué".into()));
        }
        out.extend_from_slice(&c[..taille]);
        c = c.get(taille + 2..).unwrap_or(&[]);
    }
}

// ---------------------------------------------------------------------------------------------
// Prompt.

/// Consigne fixe (identique d'une phrase à l'autre : le cache de prompt la garde).
pub const PROMPT_SYSTEME: &str = "\
Tu corriges des phrases françaises tapées par une dictée vocale. Correction MINIMALE :
- orthographe, accords (genre, nombre, participes, conjugaison), accents, majuscules et ponctuation ;
- écriture exacte des noms du vocabulaire donné, quand la dictée les a mal transcrits ;
- retire les hésitations (euh, heu, hum, ben, bah) et les mots répétés par erreur.
Interdit : reformuler, remplacer un mot par un autre, ajouter ou retirer une information, changer un \
nombre, une date, une heure, un nom, une négation, ajouter ou retirer un point d'interrogation.
Si la phrase est déjà juste, recopie-la telle quelle.
Réponds seulement par la phrase corrigée, sans guillemets, sans explication.

Exemple : « les fichier que tu m'as envoyer sont dans le dossier » → « Les fichiers que tu m'as envoyés sont dans le dossier. »
Exemple : « euh je pense que cloud code peut le faire » → « Je pense que Claude Code peut le faire. »";

/// Message de l'utilisateur : vocabulaire utile puis la phrase.
pub fn message_utilisateur(phrase: &str, vocab: &Vocab) -> String {
    let liste = vocab_pour(phrase, vocab);
    if liste.is_empty() {
        format!("Phrase : {phrase}")
    } else {
        format!("Vocabulaire : {}\nPhrase : {phrase}", liste.join(", "))
    }
}

/// Le vocabulaire à lister : tout s'il est court, sinon les expressions proches d'un mot de la phrase.
fn vocab_pour(phrase: &str, vocab: &Vocab) -> Vec<String> {
    let exprs: Vec<&str> = vocab.expressions().collect();
    if exprs.len() <= VOCAB_MAX_PROMPT {
        return exprs.iter().map(|s| s.to_string()).collect();
    }
    let mots: Vec<String> = phrase.split_whitespace().map(norme).filter(|m| m.len() >= 3).collect();
    // Mots seuls et paires de mots voisins (« cloud code » → « claudecode »).
    let mut cles = mots.clone();
    cles.extend(mots.windows(2).map(|w| format!("{}{}", w[0], w[1])));
    let mut notes: Vec<(usize, &str)> = exprs
        .iter()
        .filter_map(|e| {
            let n = norme(e);
            if n.len() < 3 {
                return None;
            }
            let seuil = (n.chars().count() / 4).max(1);
            let d = cles.iter().map(|c| distance_str(c, &n)).min()?;
            (d <= seuil).then_some((d, *e))
        })
        .collect();
    notes.sort_by_key(|(d, _)| *d);
    notes.into_iter().take(VOCAB_MAX_PROMPT).map(|(_, e)| e.to_string()).collect()
}

/// Sortie bornée : environ 1,5 fois la source (en jetons estimés) plus 16.
pub fn max_jetons(phrase: &str) -> u32 {
    // Le français fait environ 1 jeton pour 3 caractères ; on arrondit large.
    let estime = phrase.chars().count().div_ceil(3) as u32;
    estime * 3 / 2 + 16
}

/// Nettoie la sortie : espaces, première ligne si la source n'en a qu'une, guillemets d'enrobage
/// absents de la source. Le reste (préambule, etc.) est laissé au gardien.
fn nettoyer(source: &str, sortie: &str) -> String {
    let mut t = sortie.trim();
    if !source.contains('\n') {
        t = t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    }
    for (o, f) in [("« ", " »"), ("«", "»"), ("\"", "\""), ("“", "”")] {
        if !source.trim().starts_with(o.trim()) && t.starts_with(o) && t.ends_with(f) && t.len() > o.len() + f.len() {
            t = t[o.len()..t.len() - f.len()].trim();
        }
    }
    // Rend les blancs de tête et de queue de la source.
    let tete = &source[..source.len() - source.trim_start().len()];
    let queue = &source[source.trim_end().len()..];
    format!("{tete}{t}{queue}")
}

// ---------------------------------------------------------------------------------------------
// Chaîne complète.

/// Ce qui est arrivé à une phrase.
#[derive(Debug, Clone)]
pub enum Issue {
    /// Pas de modèle, ou phrase vide : seule la passe a joué.
    SansModele,
    /// Le modèle a recopié la phrase.
    Inchange,
    /// Proposition du modèle acceptée par le gardien.
    Accepte,
    /// Proposition refusée : la phrase garde la sortie de la passe.
    Refuse(String),
    /// Erreur ou délai : la phrase garde la sortie de la passe.
    Erreur(String),
}

#[derive(Debug, Clone)]
pub struct DetailPhrase {
    pub source: String,
    /// Après la passe sans modèle (déjà gardée).
    pub passe: String,
    /// Sortie du modèle avant le gardien.
    pub brut: Option<String>,
    pub finale: String,
    pub issue: Issue,
    pub duree_modele: Option<Duration>,
}

#[derive(Debug, Clone)]
pub struct Correction {
    pub texte: String,
    pub phrases: Vec<DetailPhrase>,
}

/// La chaîne : passe sans modèle → modèle phrase par phrase → gardien (contre la phrase
/// d'origine) → repli sur la sortie de la passe (elle-même gardée) si refus, erreur ou délai.
/// Le texte est recollé avec ses séparateurs d'origine.
pub fn corriger_texte(texte: &str, vocab: &Vocab, client: Option<&Client>) -> Correction {
    let mut details = Vec::new();
    let mut sortie = String::with_capacity(texte.len());
    for p in phrases::decouper(texte) {
        let d = corriger_une(&p.texte, vocab, client);
        sortie.push_str(&d.finale);
        sortie.push_str(&p.separateur);
        details.push(d);
    }
    Correction { texte: sortie, phrases: details }
}

/// Une phrase : passe sans modèle, puis modèle (délai : `client.delai`), puis gardien contre la
/// phrase d'origine ; repli sur la sortie de la passe si refus, erreur ou délai.
pub fn corriger_une(source: &str, vocab: &Vocab, client: Option<&Client>) -> DetailPhrase {
    let apres_passe = passe::corriger_phrase(source, vocab);
    let mut d = DetailPhrase {
        source: source.to_string(),
        passe: apres_passe.clone(),
        brut: None,
        finale: apres_passe.clone(),
        issue: Issue::SansModele,
        duree_modele: None,
    };
    let Some(client) = client else { return d };
    if source.trim().is_empty() {
        return d;
    }
    match client.corriger_phrase_brut(&apres_passe, vocab) {
        Ok(b) => {
            d.duree_modele = Some(b.duree);
            if b.texte == apres_passe {
                d.issue = Issue::Inchange;
            } else {
                match verifier(source, &b.texte, vocab) {
                    Verdict::Accepte { texte, .. } => {
                        // Le gardien a pu ramener la proposition au texte d'origine (point final
                        // enlevé, typographie) : rien ne change.
                        d.issue = if texte == apres_passe { Issue::Inchange } else { Issue::Accepte };
                        d.finale = texte;
                    }
                    Verdict::Refuse { raison } => d.issue = Issue::Refuse(raison),
                }
            }
            d.brut = Some(b.texte);
        }
        Err(e) => d.issue = Issue::Erreur(e.to_string()),
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn des_coeurs_restent_libres() {
        for (logiques, physiques, fils) in [(20, Some(20), 8), (8, Some(4), 4), (8, Some(8), 6), (4, Some(2), 2), (4, None, 3), (1, Some(1), 1)] {
            assert_eq!(nombre_de_fils(logiques, physiques), fils, "{logiques} {physiques:?}");
        }
    }

    /// Serveur discret : priorité réduite dès son lancement. Serveur ordinaire : celle de l'appelant.
    #[cfg(unix)]
    #[test]
    fn priorite_du_serveur_discret() {
        // SAFETY : lecture seule, d'un processus de ce test.
        let priorite = |pid| unsafe { libc::getpriority(libc::PRIO_PROCESS, pid) };
        let ici = priorite(0);
        for (discret, attendue) in [(true, PRIORITE_REDUITE.max(ici)), (false, ici)] {
            let mut vue = None;
            // N'est pas un serveur : il s'arrête aussitôt et le lancement échoue.
            let cfg = ConfigServeur { discret, ..ConfigServeur::new("/bin/cat", "absent.gguf") };
            assert!(Client::lancer_avec(&cfg, |e| vue = Some(priorite(e.id()))).is_err());
            assert_eq!(vue, Some(attendue));
        }
    }

    #[test]
    fn reponse_longueur_et_morceaux() {
        let r = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        assert!(reponse_complete(r));
        assert_eq!(analyser_reponse(r).unwrap(), (200, "hello".to_string()));
        let c = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nhel\r\n2\r\nlo\r\n0\r\n\r\n";
        assert!(reponse_complete(c));
        assert_eq!(analyser_reponse(c).unwrap(), (200, "hello".to_string()));
        assert!(!reponse_complete(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhel"));
    }

    #[test]
    fn nettoyage() {
        assert_eq!(nettoyer("je viens", "  « Je viens. »\n"), "Je viens.");
        assert_eq!(nettoyer(" je viens", "Je viens.\n\nAutre chose"), " Je viens.");
        assert_eq!(nettoyer("« je viens »", "« Je viens »"), "« Je viens »");
    }

    #[test]
    fn pensee_vide_retiree() {
        assert_eq!(sans_pensee_vide("<think>\n\n</think>\n\nJe viens."), "\n\nJe viens.");
        assert!(sans_pensee_vide("<think>hmm</think>Je viens.").contains("<think>"));
        assert_eq!(sans_pensee_vide("Je viens."), "Je viens.");
    }

    #[test]
    fn bornes() {
        assert_eq!(max_jetons(""), 16);
        assert!(max_jetons(&"a".repeat(90)) >= 60);
    }

    #[test]
    fn adresse_distante() {
        let c = Client::distant("http://127.0.0.1:11434/v1", "qwen").unwrap();
        assert_eq!((c.hote.as_str(), c.port, c.base.as_str()), ("127.0.0.1", 11434, "/v1"));
        assert!(Client::distant("http://exemple.com:11434/v1", "qwen").is_err());
        assert!(Client::distant("http://192.168.1.5:11434/v1", "qwen").is_err());
        assert!(Client::distant("http://localhost:11434/v1", "qwen").is_ok());
        assert!(Client::distant("https://exemple", "x").is_err());
    }

    #[test]
    fn vocab_court_liste_tout_long_filtre() {
        let v = Vocab::mots(["Claude Code", "Sooavoice"]);
        assert_eq!(message_utilisateur("x", &v), "Vocabulaire : Claude Code, Sooavoice\nPhrase : x");
        let mut mots: Vec<String> = (0..100).map(|i| format!("Terme{i:03}xyz")).collect();
        mots.push("Sooavoice".into());
        let v = Vocab::mots(&mots);
        let m = message_utilisateur("je lance soavoice", &v);
        assert!(m.contains("Sooavoice") && !m.contains("Terme000"), "{m}");
    }

    #[test]
    fn sans_modele_la_passe_seule() {
        let v = Vocab::new(["Claude Code"], [("cloud code", "Claude Code")]);
        let c = corriger_texte("Euh je lance cloud code. Tu viens ?", &v, None);
        assert_eq!(c.phrases.len(), 2);
        assert!(c.texte.contains("Claude Code"), "{}", c.texte);
        assert!(c.texte.ends_with("Tu viens ?"));
    }
}

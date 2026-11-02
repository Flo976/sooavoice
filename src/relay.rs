//! Envoi du texte dicté vers le relais d'une autre machine (portable ou Ubuntu atteints par
//! Synergy), côté PC fixe. Protocole et chiffrement : crate `sooavoice-proto`.
//!
//! - Les relais appairés sont dans `[[relays]]` de config.toml (écran Synergy, adresse, port,
//!   secret chiffré par DPAPI : lisible seulement par cette session Windows).
//! - Une connexion par relais, gardée ouverte entre les phrases ; renouvelée si elle a dormi plus
//!   de 20 s (portable en veille, Wi-Fi coupé : mieux vaut 2 ms de poignée de main qu'une phrase
//!   envoyée dans une connexion morte).
//! - Budget : 500 ms pour joindre le relais et obtenir l'accusé de réception ; au-delà, l'appelant
//!   met la phrase dans le presse-papiers. Après l'accusé, le résultat de la frappe est attendu
//!   plus longtemps (frappe d'une longue phrase), sans jamais redonner la phrase ailleurs.
//! - Adresse changée (DHCP) : si le relais ne répond pas à l'adresse connue, une découverte UDP
//!   authentifiée le retrouve sur le réseau local et l'adresse est mise à jour.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sooavoice_proto::net::{self as pnet, ProtoError};
use sooavoice_proto::{Client, Outcome, PeerInfo, Secret, DEFAULT_PORT};
use tracing::{debug, info, warn};

use crate::types::{AppEvent, EventSink, RelayEvent, RelaySettings};

/// Délai total pour joindre le relais et recevoir l'accusé de réception.
pub const ACK_BUDGET: Duration = Duration::from_millis(500);
/// Connexion inactive au-delà : renouvelée avant usage.
const STALE_AFTER: Duration = Duration::from_secs(20);

// ======================================================================= DPAPI

/// Chiffre le secret pour config.toml (« dpapi:<hex> »), lié à l'utilisateur Windows courant.
pub fn protect(secret: &Secret) -> anyhow::Result<String> {
    Ok(format!("dpapi:{}", sooavoice_proto::code::hex(&dpapi::protect(&secret.0)?)))
}

pub fn unprotect(key: &str) -> anyhow::Result<Secret> {
    let hex = key.strip_prefix("dpapi:").ok_or_else(|| anyhow::anyhow!("clé non chiffrée par DPAPI"))?;
    let blob = sooavoice_proto::code::unhex(hex).ok_or_else(|| anyhow::anyhow!("clé illisible"))?;
    let raw = dpapi::unprotect(&blob)?;
    let arr: [u8; 16] = raw.as_slice().try_into().map_err(|_| anyhow::anyhow!("clé de longueur inattendue"))?;
    Ok(Secret(arr))
}

mod dpapi {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    /// Entropie supplémentaire propre à Sooavoice (un autre programme de l'utilisateur qui
    /// appellerait CryptUnprotectData sur ce blob sans la connaître échouerait).
    const ENTROPY: &[u8] = b"Sooavoice/relais/v1";

    fn blob(b: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr() as *mut u8 }
    }

    fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY : tampon alloué par DPAPI (LocalAlloc), copié puis libéré.
        unsafe {
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            let _ = LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
            v
        }
    }

    pub fn protect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY : blobs valides pendant l'appel ; sortie libérée par `take`.
        unsafe {
            CryptProtectData(&input, windows::core::w!("Sooavoice relais"), Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        }
        Ok(take(out))
    }

    pub fn unprotect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY : idem.
        unsafe {
            CryptUnprotectData(&input, None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        }
        Ok(take(out))
    }
}

// ======================================================================= réseau local

/// Adresses IPv4 privées de ce PC (résolution de son propre nom).
pub fn local_ipv4s() -> Vec<Ipv4Addr> {
    let name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "localhost".into());
    let mut out: Vec<Ipv4Addr> = (name.as_str(), 0)
        .to_socket_addrs()
        .map(|it| {
            it.filter_map(|a| match a.ip() {
                IpAddr::V4(v) if v.is_private() => Some(v),
                _ => None,
            })
            .collect()
        })
        .unwrap_or_default();
    out.dedup();
    out
}

/// Cibles de la découverte : diffusion générale et diffusion dirigée de chaque réseau local
/// (supposé en /24, le cas des box et routeurs domestiques).
pub fn broadcast_targets(locals: &[Ipv4Addr], port: u16) -> Vec<SocketAddr> {
    let mut t = vec![SocketAddr::from((Ipv4Addr::BROADCAST, port))];
    for ip in locals {
        let o = ip.octets();
        let b = SocketAddr::from(([o[0], o[1], o[2], 255], port));
        if !t.contains(&b) {
            t.push(b);
        }
    }
    t
}

fn parse_host(host: &str, default_port: u16) -> Option<SocketAddr> {
    let h = host.trim();
    if h.is_empty() {
        return None;
    }
    if let Ok(a) = h.parse::<SocketAddr>() {
        return Some(a);
    }
    if let Ok(ip) = h.parse::<IpAddr>() {
        return Some(SocketAddr::new(ip, default_port));
    }
    (h, default_port).to_socket_addrs().ok()?.find(|a| a.is_ipv4())
}

// ======================================================================= nom d'écran

/// Nom d'écran Synergy à retenir pour un relais trouvé à l'appairage (fonction pure) :
/// 1. celui saisi dans le dialogue ;
/// 2. celui annoncé par le relais s'il existe dans synergy.conf ;
/// 3. l'écran de synergy.conf qui finit par « -<identifiant Synergy du relais> » ;
/// 4. l'écran dont le préfixe est le nom d'hôte du relais ;
/// 5. celui annoncé par le relais, même absent de synergy.conf.
pub fn resolve_screen(manual: &str, peer: &PeerInfo, screens: &[String], local: Option<&str>) -> Option<String> {
    let manual = manual.trim();
    if !manual.is_empty() {
        return Some(manual.to_string());
    }
    let remote: Vec<&String> = screens.iter().filter(|s| Some(s.as_str()) != local).collect();
    if !peer.screen.is_empty() {
        if let Some(s) = remote.iter().find(|s| s.eq_ignore_ascii_case(&peer.screen)) {
            return Some((*s).clone());
        }
    }
    if peer.sid.len() >= 8 {
        let suffix = format!("-{}", peer.sid.to_ascii_lowercase());
        if let Some(s) = remote.iter().find(|s| s.to_ascii_lowercase().ends_with(&suffix)) {
            return Some((*s).clone());
        }
    }
    if !peer.host.is_empty() {
        let host = peer.host.to_ascii_lowercase();
        if let Some(s) = remote.iter().find(|s| s.rsplit_once('-').is_some_and(|(p, _)| p.eq_ignore_ascii_case(&host))) {
            return Some((*s).clone());
        }
    }
    (!peer.screen.is_empty()).then(|| peer.screen.clone())
}

// ======================================================================= hub

/// Résultat d'un envoi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendResult {
    /// Le relais a traité la requête (`Outcome` : tapé, presse-papiers…).
    Done { outcome: Outcome, detail: String, ms: u32 },
    /// Reçu par le relais (accusé), résultat inconnu : NE PAS redonner la phrase ailleurs.
    Received { ms: u32 },
    /// Aucun relais appairé pour cet écran.
    NoRelay,
    /// Relais injoignable ou refus : la phrase n'a PAS été reçue.
    Failed(String),
}

struct Entry {
    cfg: RelaySettings,
    secret: Option<Secret>,
    conn: Option<Client>,
    /// Dernière phrase tapée par ce relais : instant et dernier caractère (espace de jonction).
    last_text: Option<(Instant, Option<char>)>,
}

pub struct RelayHub {
    entries: Mutex<Vec<Entry>>,
    events: Option<EventSink>,
}

impl RelayHub {
    pub fn new(relays: &[RelaySettings], events: Option<EventSink>) -> Arc<Self> {
        let hub = Arc::new(Self { entries: Mutex::new(Vec::new()), events });
        hub.replace(relays);
        hub
    }

    /// Nouvelle liste de relais (après un appairage) ; les connexions des écrans inchangés restent.
    pub fn replace(&self, relays: &[RelaySettings]) {
        let mut g = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut old: Vec<Entry> = std::mem::take(&mut *g);
        for r in relays {
            let secret = match unprotect(&r.key) {
                Ok(s) => Some(s),
                Err(e) => {
                    warn!(ecran = %r.screen, "clé du relais illisible (autre session Windows ?) : {e:#}");
                    None
                }
            };
            let keep = old.iter().position(|e| e.cfg == *r).map(|i| old.remove(i));
            g.push(match keep {
                Some(mut e) => {
                    e.secret = secret;
                    e
                }
                None => Entry { cfg: r.clone(), secret, conn: None, last_text: None },
            });
        }
    }

    pub fn has(&self, screen: &str) -> bool {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|e| e.cfg.screen.eq_ignore_ascii_case(screen))
    }

    /// Envoie une phrase. `joined` reçoit l'instant et le dernier caractère de la phrase
    /// précédente tapée par ce relais, et renvoie la variante avec espace de jonction.
    /// `epoch` : numéro de mise en route de l'écoute (tampon de « Sooaclean » du relais).
    pub fn send_text(
        &self,
        screen: &str,
        text: &str,
        epoch: Option<u64>,
        joined: impl FnOnce(Option<(Instant, Option<char>)>) -> Option<String>,
    ) -> SendResult {
        let chars = text.chars().count() as u64;
        let done = Duration::from_millis(2_500 + chars * 15);
        let prev = {
            let g = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            g.iter().find(|e| e.cfg.screen.eq_ignore_ascii_case(screen)).and_then(|e| e.last_text)
        };
        let j = joined(prev);
        let r = self.with_conn(screen, |c| c.send_text(text, j.as_deref(), epoch, remaining_budget(), done));
        if let SendResult::Done { outcome, .. } = &r {
            let mut g = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(e) = g.iter_mut().find(|e| e.cfg.screen.eq_ignore_ascii_case(screen)) {
                e.last_text = outcome.delivered().then(|| (Instant::now(), text.chars().last()));
            }
        }
        r
    }

    /// « Sooa valide » sur l'autre machine : touche `key` (Entrée). Ligne validée : pas de
    /// jonction avec la phrase suivante.
    pub fn send_key(&self, screen: &str, key: &str) -> SendResult {
        let r = self.with_conn(screen, |c| c.send_key(key, remaining_budget(), Duration::from_secs(3)));
        let mut g = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = g.iter_mut().find(|e| e.cfg.screen.eq_ignore_ascii_case(screen)) {
            e.last_text = None;
        }
        r
    }

    /// « Sooa colle » sur l'autre machine.
    pub fn send_paste(&self, screen: &str) -> SendResult {
        let r = self.with_conn(screen, |c| c.send_paste(remaining_budget(), Duration::from_secs(3)));
        let mut g = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = g.iter_mut().find(|e| e.cfg.screen.eq_ignore_ascii_case(screen)) {
            e.last_text = None;
        }
        r
    }

    /// « Sooaclean » (`words` = Some(n)) ou « Sooaclean full » (None) sur l'autre machine : le relais
    /// efface ce qu'il a tapé lui-même dans son contexte courant (tampon tenu côté Linux).
    pub fn send_erase(&self, screen: &str, words: Option<u32>, epoch: Option<u64>) -> SendResult {
        // Retour arrière par paquets côté relais : jusqu'à quelques secondes pour un long texte.
        self.with_conn(screen, |c| c.send_erase(words, epoch, remaining_budget(), Duration::from_secs(8)))
    }

    /// Mesure d'aller-retour (connexion déjà établie ou nouvelle) : essais et diagnostics.
    #[allow(dead_code)]
    pub fn ping(&self, screen: &str) -> Result<Duration, String> {
        match self.with_conn(screen, |c| c.ping(ACK_BUDGET).map(|d| (Outcome::Simulated, format!("{}", d.as_micros())))) {
            SendResult::Done { detail, .. } => Ok(Duration::from_micros(detail.parse().unwrap_or(0))),
            SendResult::Failed(e) => Err(e),
            other => Err(format!("{other:?}")),
        }
    }

    fn with_conn(
        &self,
        screen: &str,
        call: impl Fn(&mut Client) -> Result<(Outcome, String), ProtoError>,
    ) -> SendResult {
        let start = Instant::now();
        BUDGET_START.with(|b| b.set(Some(start)));
        let ms = |s: Instant| s.elapsed().as_millis().min(u32::MAX as u128) as u32;
        let mut g = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let Some(e) = g.iter_mut().find(|e| e.cfg.screen.eq_ignore_ascii_case(screen)) else {
            return SendResult::NoRelay;
        };
        let Some(secret) = e.secret.clone() else {
            return SendResult::Failed("clé du relais illisible : refaire l'appairage".into());
        };
        // Connexion endormie : renouvelée.
        if e.conn.as_ref().is_some_and(|c| c.idle_for() > STALE_AFTER) {
            e.conn = None;
        }
        let mut reused = e.conn.is_some();
        loop {
            if e.conn.is_none() {
                match self.connect(e, &secret) {
                    Ok(c) => e.conn = Some(c),
                    Err(err) => return SendResult::Failed(err),
                }
            }
            let mut conn = e.conn.take().expect("connexion présente");
            let r = call(&mut conn);
            // Connexion gardée mais fermée entre-temps par l'autre côté (redémarrage du relais) :
            // la requête n'a pas été reçue, un nouvel essai sur une connexion neuve.
            if reused
                && matches!(r, Err(ProtoError::Closed | ProtoError::Io(_)))
                && remaining_budget() > Duration::from_millis(60)
            {
                reused = false;
                continue;
            }
            return match r {
            Ok((outcome, detail)) => {
                e.conn = Some(conn);
                SendResult::Done { outcome, detail, ms: ms(start) }
            }
            Err(ProtoError::NoResult) => {
                // Reçu mais pas de résultat : connexion abandonnée (réponse tardive à ignorer).
                SendResult::Received { ms: ms(start) }
            }
            Err(err) => {
                debug!(ecran = screen, "relais : {err}");
                SendResult::Failed(err.to_string())
            }
            };
        }
    }

    /// Connexion à l'adresse connue ; sinon découverte (adresse changée) dans le budget restant.
    fn connect(&self, e: &mut Entry, secret: &Secret) -> Result<Client, String> {
        let port = if e.cfg.port == 0 { DEFAULT_PORT } else { e.cfg.port };
        let first = match parse_host(&e.cfg.host, port) {
            Some(addr) => match Client::connect(addr, secret, Duration::from_millis(300).min(remaining_budget())) {
                Ok(c) => return Ok(c),
                Err(err) => err.to_string(),
            },
            None => format!("adresse « {} » illisible", e.cfg.host),
        };
        if remaining_budget() < Duration::from_millis(120) {
            return Err(first);
        }
        let found = pnet::discover(secret, &local_ipv4s(), &broadcast_targets(&local_ipv4s(), port), Duration::from_millis(150));
        for (ip, peer) in found {
            let addr = SocketAddr::new(ip, if peer.port == 0 { port } else { peer.port });
            if let Ok(c) = Client::connect(addr, secret, remaining_budget().max(Duration::from_millis(50))) {
                let host = ip.to_string();
                if host != e.cfg.host {
                    info!(ecran = %e.cfg.screen, ancienne = %e.cfg.host, nouvelle = %host, "relais retrouvé à une nouvelle adresse");
                    e.cfg.host = host.clone();
                    if let Some(s) = &self.events {
                        s.send(AppEvent::Relay(RelayEvent::AddressChanged { screen: e.cfg.screen.clone(), host }));
                    }
                }
                return Ok(c);
            }
        }
        Err(first)
    }
}

thread_local! {
    static BUDGET_START: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Temps restant sur le budget de 500 ms de l'envoi en cours (au moins 20 ms).
fn remaining_budget() -> Duration {
    let start = BUDGET_START.with(|b| b.get()).unwrap_or_else(Instant::now);
    ACK_BUDGET.saturating_sub(start.elapsed()).max(Duration::from_millis(20))
}

// ======================================================================= appairage

/// Recherche en cours : un numéro par recherche ; lancer une nouvelle recherche arrête l'ancienne.
pub static PAIR_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Durée maximale d'une recherche.
const PAIR_SEARCH_FOR: Duration = Duration::from_secs(180);

/// Cherche le relais qui connaît `secret` (découverte UDP, adresse saisie, adresses des clients
/// Synergy), l'authentifie, et envoie `RelayEvent::Paired` (ou `PairFailed` au bout de 3 min).
pub fn spawn_pair_search(secret: Secret, host: String, screen: String, sink: EventSink) -> u64 {
    let generation = PAIR_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let r = std::thread::Builder::new().name("sv-appairage".into()).spawn(move || {
        let current = || PAIR_GENERATION.load(Ordering::SeqCst) == generation;
        let progress = |text: String| sink.send(AppEvent::Relay(RelayEvent::PairProgress { generation, text }));
        let start = Instant::now();
        let mut tries = 0u32;
        let mut seen_unpaired: Option<IpAddr> = None;
        while current() && start.elapsed() < PAIR_SEARCH_FOR {
            tries += 1;
            let locals = local_ipv4s();
            let mut candidates: Vec<SocketAddr> = Vec::new();
            if let Some(a) = parse_host(&host, DEFAULT_PORT) {
                candidates.push(a);
            }
            for (ip, peer) in pnet::discover(&secret, &locals, &broadcast_targets(&locals, DEFAULT_PORT), Duration::from_millis(400)) {
                let a = SocketAddr::new(ip, if peer.port == 0 { DEFAULT_PORT } else { peer.port });
                if !candidates.contains(&a) {
                    candidates.push(a);
                }
            }
            for ip in crate::win::synergy::client_ips_from_logs() {
                let a = SocketAddr::from((ip, DEFAULT_PORT));
                if !candidates.contains(&a) && !locals.contains(&ip) {
                    candidates.push(a);
                }
            }
            for addr in candidates {
                if !current() {
                    return;
                }
                match Client::connect(addr, &secret, Duration::from_millis(400)) {
                    Ok(mut c) => {
                        let rtt = c.ping(Duration::from_millis(500)).map(|d| d.as_micros()).unwrap_or(0);
                        let (screens, local) = crate::win::synergy::configured_screens();
                        let Some(name) = resolve_screen(&screen, &c.peer, &screens, local.as_deref()) else {
                            sink.send(AppEvent::Relay(RelayEvent::PairFailed {
                                generation,
                                text: format!(
                                    "Machine {} ({}) trouvée, mais son écran Synergy est inconnu : le saisir dans « Écran Synergy » puis Rechercher.",
                                    c.peer.host, addr.ip()
                                ),
                            }));
                            return;
                        };
                        let key = match protect(&secret) {
                            Ok(k) => k,
                            Err(e) => {
                                sink.send(AppEvent::Relay(RelayEvent::PairFailed { generation, text: format!("Chiffrement DPAPI impossible : {e:#}") }));
                                return;
                            }
                        };
                        let relay = RelaySettings {
                            screen: name.clone(),
                            host: addr.ip().to_string(),
                            port: addr.port(),
                            key,
                            hostname: c.peer.host.clone(),
                            paired_at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
                        };
                        let summary = format!(
                            "Appairé : écran {name} = {} ({}:{}), aller-retour chiffré {:.1} ms.",
                            if c.peer.host.is_empty() { "?" } else { &c.peer.host },
                            addr.ip(),
                            addr.port(),
                            rtt as f64 / 1000.0
                        );
                        sink.send(AppEvent::Relay(RelayEvent::Paired { generation, relay, summary }));
                        return;
                    }
                    Err(ProtoError::UnknownPairing) => {
                        if seen_unpaired != Some(addr.ip()) {
                            seen_unpaired = Some(addr.ip());
                            progress(format!(
                                "Relais trouvé sur {} mais le code n'y est pas encore saisi (sooavoice-relais appairer …).",
                                addr.ip()
                            ));
                        }
                    }
                    Err(e) => debug!(%addr, "appairage : {e}"),
                }
            }
            if seen_unpaired.is_none() {
                progress(format!(
                    "Recherche du relais sur le réseau local… ({} s) Lancez la commande sur la machine Linux.",
                    start.elapsed().as_secs()
                ));
            }
            let _ = tries;
            std::thread::sleep(Duration::from_millis(1200));
        }
        if current() {
            sink.send(AppEvent::Relay(RelayEvent::PairFailed {
                generation,
                text: "Aucun relais trouvé en 3 minutes : vérifier que le service tourne (sooavoice-relais etat), le pare-feu, ou saisir l'adresse de la machine.".into(),
            }));
        }
    });
    if let Err(e) = r {
        warn!("thread d'appairage : {e}");
    }
    generation
}

#[cfg(test)]
mod tests {
    use super::*;
    use sooavoice_proto::{Handler, Request};

    fn peer(screen: &str, host: &str, sid: &str) -> PeerInfo {
        PeerInfo { screen: screen.into(), host: host.into(), sid: sid.into(), port: 47310, os: "linux".into() }
    }

    #[test]
    fn nom_d_ecran_du_relais() {
        let screens: Vec<String> = ["windows-3c8ad9c8", "ubuntu-2823a28e", "laptop1-42e20686"].iter().map(|s| s.to_string()).collect();
        let local = Some("windows-3c8ad9c8");
        // Saisi à la main : prioritaire.
        assert_eq!(resolve_screen(" ubuntu-2823a28e ", &peer("", "Flo976", ""), &screens, local).as_deref(), Some("ubuntu-2823a28e"));
        // Annoncé (casse indifférente).
        assert_eq!(resolve_screen("", &peer("Ubuntu-2823A28E", "Flo976", ""), &screens, local).as_deref(), Some("ubuntu-2823a28e"));
        // Par l'identifiant Synergy.
        assert_eq!(resolve_screen("", &peer("", "Flo976", "2823a28e"), &screens, local).as_deref(), Some("ubuntu-2823a28e"));
        // Par le nom d'hôte (préfixe du nom d'écran).
        assert_eq!(resolve_screen("", &peer("", "LAPTOP1", ""), &screens, local).as_deref(), Some("laptop1-42e20686"));
        // Rien de reconnaissable : inconnu (le dialogue demande de le saisir).
        assert_eq!(resolve_screen("", &peer("", "Flo976", ""), &screens, local), None);
        // Jamais l'écran de ce PC.
        assert_eq!(resolve_screen("", &peer("", "windows", "3c8ad9c8"), &screens, local), None);
    }

    #[test]
    fn adresses() {
        assert_eq!(parse_host("192.168.3.44", 47310), Some("192.168.3.44:47310".parse().unwrap()));
        assert_eq!(parse_host("127.0.0.1:47399", 47310), Some("127.0.0.1:47399".parse().unwrap()));
        assert_eq!(parse_host("  ", 1), None);
        let t = broadcast_targets(&[Ipv4Addr::new(192, 168, 3, 180), Ipv4Addr::new(192, 168, 0, 103)], 47310);
        assert!(t.contains(&"255.255.255.255:47310".parse().unwrap()));
        assert!(t.contains(&"192.168.3.255:47310".parse().unwrap()));
        assert!(t.contains(&"192.168.0.255:47310".parse().unwrap()));
    }

    #[test]
    fn dpapi_aller_retour() {
        let s = Secret::generate().unwrap();
        let k = protect(&s).unwrap();
        assert!(k.starts_with("dpapi:"));
        assert!(!k.contains(&s.to_hex()), "le secret ne doit pas apparaître en clair");
        assert_eq!(unprotect(&k).unwrap(), s);
        assert!(unprotect("dpapi:00").is_err());
        assert!(unprotect(&s.to_hex()).is_err());
    }

    struct Fake(Secret, Mutex<Vec<Request>>);
    impl Handler for Fake {
        fn secrets(&self) -> Vec<Secret> {
            vec![self.0.clone()]
        }
        fn info(&self) -> PeerInfo {
            peer("ubuntu-2823a28e", "Flo976", "")
        }
        fn handle(&self, r: &Request) -> (Outcome, String) {
            self.1.lock().unwrap().push(r.clone());
            (Outcome::Simulated, String::new())
        }
    }

    fn settings(secret: &Secret, addr: SocketAddr) -> RelaySettings {
        RelaySettings {
            screen: "ubuntu-2823a28e".into(),
            host: addr.to_string(),
            port: addr.port(),
            key: protect(secret).unwrap(),
            ..Default::default()
        }
    }

    /// Hub complet contre un relais en mémoire (127.0.0.1) : texte, jonction, collage, latence.
    #[test]
    fn hub_vers_relais_local() {
        let s = Secret::generate().unwrap();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let fake = Arc::new(Fake(s.clone(), Mutex::new(Vec::new())));
        let h: Arc<dyn Handler> = fake.clone();
        std::thread::spawn(move || pnet::serve(l, h));
        let hub = RelayHub::new(&[settings(&s, addr)], None);
        assert!(hub.has("Ubuntu-2823a28e"));
        assert_eq!(hub.send_text("laptop1-42e20686", "x", None, |_| None), SendResult::NoRelay);
        let r = hub.send_text("ubuntu-2823a28e", "Bonjour.", None, |prev| {
            assert!(prev.is_none());
            None
        });
        assert!(matches!(r, SendResult::Done { outcome: Outcome::Simulated, .. }), "{r:?}");
        let r = hub.send_text("ubuntu-2823a28e", "Suite", None, |prev| {
            assert_eq!(prev.map(|p| p.1), Some(Some('.')));
            Some(" Suite".into())
        });
        assert!(matches!(r, SendResult::Done { .. }));
        assert!(matches!(hub.send_paste("ubuntu-2823a28e"), SendResult::Done { .. }));
        let rtt = hub.ping("ubuntu-2823a28e").unwrap();
        assert!(rtt < Duration::from_millis(50), "{rtt:?}");
        assert!(matches!(hub.send_erase("ubuntu-2823a28e", Some(4), Some(2)), SendResult::Done { .. }));
        assert!(matches!(hub.send_erase("ubuntu-2823a28e", None, Some(2)), SendResult::Done { .. }));
        assert_eq!(hub.send_erase("laptop1-42e20686", None, None), SendResult::NoRelay);
        let seen = fake.1.lock().unwrap().clone();
        assert_eq!(seen.len(), 5);
        assert!(matches!(&seen[3], Request::Erase { words: 4, epoch: Some(2), .. }));
        assert!(matches!(&seen[4], Request::EraseAll { epoch: Some(2), .. }));
        assert!(matches!(&seen[1], Request::Text { joined: Some(j), .. } if j == " Suite"));
    }

    /// Relais absent : échec dans le budget de 500 ms (la phrase ira au presse-papiers).
    #[test]
    fn relais_injoignable_dans_le_budget() {
        let s = Secret::generate().unwrap();
        // Port fermé sur la boucle locale : refus immédiat.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        drop(l);
        let hub = RelayHub::new(&[settings(&s, addr)], None);
        let t = Instant::now();
        let r = hub.send_text("ubuntu-2823a28e", "x", None, |_| None);
        assert!(matches!(r, SendResult::Failed(_)), "{r:?}");
        assert!(t.elapsed() < Duration::from_millis(700), "{:?}", t.elapsed());
    }

    /// Test d'intégration avec le VRAI relais Linux lancé dans WSL en mode essai
    /// (scripts/test-relais-wsl.sh) : variables SOOAVOICE_TEST_RELAIS=127.0.0.1:47399 et
    /// SOOAVOICE_TEST_CODE=<code>. Rien n'est tapé nulle part (--dry-run).
    #[test]
    #[ignore]
    fn integration_relais_linux_wsl() {
        let (Ok(addr), Ok(code)) = (std::env::var("SOOAVOICE_TEST_RELAIS"), std::env::var("SOOAVOICE_TEST_CODE")) else {
            eprintln!("SOOAVOICE_TEST_RELAIS / SOOAVOICE_TEST_CODE absents : test ignoré");
            return;
        };
        let s = Secret::from_code(&code).unwrap();
        let addr: SocketAddr = addr.parse().unwrap();
        let t = Instant::now();
        let mut c = Client::connect(addr, &s, Duration::from_secs(2)).unwrap();
        eprintln!("connexion + poignée de main : {:.2} ms ; relais : {:?}", t.elapsed().as_secs_f64() * 1000.0, c.peer);
        let mut rtts: Vec<f64> = (0..200).map(|_| c.ping(Duration::from_secs(1)).unwrap().as_secs_f64() * 1000.0).collect();
        rtts.sort_by(|a, b| a.partial_cmp(b).unwrap());
        eprintln!(
            "ping chiffré (200) : médiane {:.3} ms, p90 {:.3} ms, max {:.3} ms",
            rtts[100], rtts[180], rtts[199]
        );
        let hub = RelayHub::new(&[settings(&s, addr)], None);
        let mut lat = Vec::new();
        for (i, phrase) in ["Bonjour depuis Windows.", "Deuxième phrase, accents : « été », ✓", "Sooatek à Nosy Be"].iter().enumerate() {
            let r = hub.send_text("ubuntu-2823a28e", phrase, None, |prev| prev.map(|_| format!(" {phrase}")));
            eprintln!("phrase {i} : {r:?}");
            match r {
                SendResult::Done { outcome: Outcome::Simulated, ms, .. } => lat.push(ms),
                other => panic!("{other:?}"),
            }
        }
        assert!(matches!(hub.send_paste("ubuntu-2823a28e"), SendResult::Done { outcome: Outcome::Simulated, .. }));
        eprintln!("latence phrase → résultat (ms) : {lat:?}");
        // « Sooaclean » : le tampon vit côté Linux (vidé par le collage ci-dessus).
        let detail = |r: SendResult| match r {
            SendResult::Done { outcome, detail, .. } => (outcome, detail),
            other => panic!("{other:?}"),
        };
        for phrase in ["Une phrase à effacer en partie.", "Encore deux mots"] {
            let r = hub.send_text("ubuntu-2823a28e", phrase, Some(1), |prev| prev.map(|_| format!(" {phrase}")));
            assert!(matches!(r, SendResult::Done { outcome: Outcome::Simulated, .. }), "{r:?}");
        }
        let (o, d) = detail(hub.send_erase("ubuntu-2823a28e", Some(2), Some(1)));
        eprintln!("Sooaclean 2 : {o:?} {d}");
        assert!(o == Outcome::Simulated && d.starts_with("2 mots effacés"), "{d}");
        let (o, d) = detail(hub.send_erase("ubuntu-2823a28e", None, Some(1)));
        eprintln!("Sooaclean full : {o:?} {d}");
        assert!(o == Outcome::Simulated && d.starts_with("7 mots effacés"), "{d}");
        let (o, d) = detail(hub.send_erase("ubuntu-2823a28e", None, Some(1)));
        assert!(o == Outcome::Refused && d.contains("rien à effacer"), "{d}");
        // Écoute relancée sur le PC fixe (autre numéro) : rien de l'écoute précédente n'est effaçable.
        assert!(matches!(hub.send_text("ubuntu-2823a28e", "Avant.", Some(1), |_| None), SendResult::Done { .. }));
        let (o, d) = detail(hub.send_erase("ubuntu-2823a28e", Some(5), Some(2)));
        assert!(o == Outcome::Refused, "{d}");
        // « Sooa valide » : Entrée, puis plus rien d'effaçable d'avant la ligne validée.
        assert!(matches!(hub.send_text("ubuntu-2823a28e", "ls -la", Some(3), |_| None), SendResult::Done { .. }));
        let (o, d) = detail(hub.send_key("ubuntu-2823a28e", sooavoice_proto::KEY_RETURN));
        assert!(o == Outcome::Simulated && d == "Entrée", "{d}");
        let (o, d) = detail(hub.send_erase("ubuntu-2823a28e", Some(5), Some(3)));
        assert!(o == Outcome::Refused && d.contains("rien à effacer"), "{d}");
        let (o, _) = detail(hub.send_key("ubuntu-2823a28e", "Delete"));
        assert_eq!(o, Outcome::Refused, "seule Entrée est autorisée");
        assert!(rtts[100] < 100.0);
        // Appairage comme depuis le dialogue (adresse saisie) : relais trouvé, authentifié, nommé.
        let (tx, rx) = crossbeam_channel::unbounded();
        let t = Instant::now();
        let generation = spawn_pair_search(s.clone(), addr.to_string(), String::new(), EventSink::detached(tx));
        let mut paired = None;
        while t.elapsed() < Duration::from_secs(10) && paired.is_none() {
            if let Ok(AppEvent::Relay(RelayEvent::Paired { generation: g, relay, summary })) = rx.recv_timeout(Duration::from_secs(1)) {
                assert_eq!(g, generation);
                eprintln!("{summary} (en {:.0} ms)", t.elapsed().as_secs_f64() * 1000.0);
                paired = Some(relay);
            }
        }
        PAIR_GENERATION.fetch_add(1, Ordering::SeqCst);
        let r = paired.expect("appairage non abouti");
        assert_eq!(r.screen, "ubuntu-2823a28e");
        assert_eq!(unprotect(&r.key).unwrap(), s);
    }
}

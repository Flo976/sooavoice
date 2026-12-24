//! Réseau : client (PC fixe), serveur (relais), découverte UDP.
//!
//! Tout est bloquant, avec délais explicites (std::net seulement). Une connexion TCP par client,
//! gardée ouverte entre les phrases (TCP_NODELAY) ; le client la renouvelle si elle a dormi.

use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::code::{hex, unhex, Secret};
use crate::crypto::{self, Frame, Session};
use crate::msg::{Dictee, Outcome, PeerInfo, Plain, Reply, Request};
use crate::{son, MAX_LINE, MAX_TEXT_CHARS, PROTO_VERSION};

#[derive(Debug)]
pub enum ProtoError {
    Io(std::io::Error),
    Timeout,
    Closed,
    Format(String),
    Version(u32),
    /// Le relais ne connaît pas cet appairage (code saisi sur une autre machine, ou effacé).
    UnknownPairing,
    /// MAC faux : mauvais secret, ou message modifié.
    BadMac,
    /// Compteur inattendu : trame rejouée, perdue ou réordonnée.
    Replay { expected: u64, got: u64 },
    Decrypt,
    /// Refus explicite de l'autre côté.
    Refused(String),
    /// Le relais a accusé réception mais n'a pas rendu le résultat dans le délai : le texte est
    /// probablement tapé (ou en cours), il ne faut PAS le redonner ailleurs.
    NoResult,
}

impl std::fmt::Display for ProtoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProtoError::Io(e) => write!(f, "réseau : {e}"),
            ProtoError::Timeout => write!(f, "pas de réponse dans le délai"),
            ProtoError::Closed => write!(f, "connexion fermée par l'autre côté"),
            ProtoError::Format(s) => write!(f, "message illisible : {s}"),
            ProtoError::Version(v) => write!(f, "version de protocole {v} (attendu {PROTO_VERSION}) : mettre à jour les deux côtés"),
            ProtoError::UnknownPairing => write!(f, "appairage inconnu du relais (refaire l'appairage)"),
            ProtoError::BadMac => write!(f, "authentification refusée (secret différent ou message modifié)"),
            ProtoError::Replay { expected, got } => write!(f, "message rejoué ou perdu (compteur {got}, attendu {expected})"),
            ProtoError::Decrypt => write!(f, "déchiffrement impossible"),
            ProtoError::Refused(r) => write!(f, "refusé : {r}"),
            ProtoError::NoResult => write!(f, "reçu par le relais, résultat non connu dans le délai"),
        }
    }
}

impl std::error::Error for ProtoError {}

impl From<std::io::Error> for ProtoError {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => ProtoError::Timeout,
            std::io::ErrorKind::UnexpectedEof => ProtoError::Closed,
            _ => ProtoError::Io(e),
        }
    }
}

/// Adresse d'un réseau privé (RFC 1918, lien local, CGNAT/Tailscale) ou de bouclage.
pub fn is_private(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private() || v4.is_loopback() || v4.is_link_local() || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        IpAddr::V6(v6) => v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00 || (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

// ------------------------------------------------------------------ lignes

/// Lit une ligne (sans le \n) d'au plus `MAX_LINE` octets.
fn read_line<R: BufRead>(r: &mut R) -> Result<String, ProtoError> {
    let mut buf = Vec::new();
    loop {
        let avail = match r.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        if avail.is_empty() {
            return Err(ProtoError::Closed);
        }
        if let Some(i) = avail.iter().position(|&b| b == b'\n') {
            buf.extend_from_slice(&avail[..i]);
            r.consume(i + 1);
            break;
        }
        let n = avail.len();
        buf.extend_from_slice(avail);
        r.consume(n);
        if buf.len() > MAX_LINE {
            return Err(ProtoError::Format("ligne trop longue".into()));
        }
    }
    if buf.len() > MAX_LINE {
        return Err(ProtoError::Format("ligne trop longue".into()));
    }
    String::from_utf8(buf).map_err(|_| ProtoError::Format("UTF-8 invalide".into()))
}

fn write_json<T: serde::Serialize>(w: &mut impl Write, v: &T) -> Result<(), ProtoError> {
    let mut s = serde_json::to_string(v).map_err(|e| ProtoError::Format(e.to_string()))?;
    s.push('\n');
    w.write_all(s.as_bytes())?;
    w.flush()?;
    Ok(())
}

fn parse<T: serde::de::DeserializeOwned>(line: &str) -> Result<T, ProtoError> {
    serde_json::from_str(line).map_err(|e| ProtoError::Format(e.to_string()))
}

fn nonce_from_hex(s: &str) -> Result<Vec<u8>, ProtoError> {
    unhex(s)
        .filter(|v| v.len() == crypto::NONCE_LEN)
        .ok_or_else(|| ProtoError::Format("nonce invalide".into()))
}

fn server_mac(secret: &Secret, cn: &[u8], sn: &[u8], info: &PeerInfo) -> [u8; 32] {
    let p = info.mac_parts();
    crypto::hmac(&crypto::handshake_key(secret), &[b"server", cn, sn, &p[0], &p[1], &p[2], &p[3], &p[4]])
}

fn client_mac(secret: &Secret, cn: &[u8], sn: &[u8]) -> [u8; 32] {
    crypto::hmac(&crypto::handshake_key(secret), &[b"client", cn, sn])
}

// ------------------------------------------------------------------ client

/// Connexion authentifiée et chiffrée vers un relais.
pub struct Client {
    stream: TcpStream,
    reader: BufReader<TcpStream>,
    session: Session,
    /// Identité annoncée par le relais (authentifiée).
    pub peer: PeerInfo,
    pub addr: SocketAddr,
    last_ok: Instant,
    next_id: u64,
}

impl Client {
    /// Connexion + poignée de main, en `timeout` au total.
    pub fn connect(addr: SocketAddr, secret: &Secret, timeout: Duration) -> Result<Self, ProtoError> {
        let deadline = Instant::now() + timeout;
        let stream = TcpStream::connect_timeout(&addr, timeout)?;
        stream.set_nodelay(true)?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut w = stream.try_clone()?;
        let cn = crypto::random_nonce();
        stream.set_write_timeout(Some(remaining(deadline)?))?;
        write_json(&mut w, &Plain::Hello { v: PROTO_VERSION, pid: secret.pair_id(), cn: hex(&cn) })?;
        stream.set_read_timeout(Some(remaining(deadline)?))?;
        let (sn, info) = match parse::<Plain>(&read_line(&mut reader)?)? {
            Plain::ServerHello { v, sn, info, mac } => {
                if v != PROTO_VERSION {
                    return Err(ProtoError::Version(v));
                }
                let sn = nonce_from_hex(&sn)?;
                let mac = unhex(&mac).ok_or(ProtoError::BadMac)?;
                let p = info.mac_parts();
                if !crypto::hmac_verify(
                    &crypto::handshake_key(secret),
                    &[b"server", &cn, &sn, &p[0], &p[1], &p[2], &p[3], &p[4]],
                    &mac,
                ) {
                    return Err(ProtoError::BadMac);
                }
                (sn, info)
            }
            Plain::Refuse { reason } if reason == "pairing" => return Err(ProtoError::UnknownPairing),
            Plain::Refuse { reason } => return Err(ProtoError::Refused(reason)),
            other => return Err(ProtoError::Format(format!("réponse inattendue : {other:?}"))),
        };
        write_json(&mut w, &Plain::Auth { mac: hex(&client_mac(secret, &cn, &sn)) })?;
        Ok(Self {
            session: Session::new(secret, &cn, &sn, true),
            stream,
            reader,
            peer: info,
            addr,
            last_ok: Instant::now(),
            next_id: 1,
        })
    }

    /// Temps écoulé depuis le dernier échange réussi.
    pub fn idle_for(&self) -> Duration {
        self.last_ok.elapsed()
    }

    /// Envoie une phrase. `ack` : délai pour l'accusé de réception ; `done` : délai, après l'accusé,
    /// pour le résultat de la frappe.
    pub fn send_text(
        &mut self,
        text: &str,
        joined: Option<&str>,
        epoch: Option<u64>,
        ack: Duration,
        done: Duration,
    ) -> Result<(Outcome, String), ProtoError> {
        let id = self.take_id();
        self.call(Request::Text { id, text: text.to_string(), joined: joined.map(str::to_string), epoch }, ack, done)
    }

    /// « Sooaclean » (`words` = Some(n)) ou « Sooaclean full » (None) au curseur du relais.
    pub fn send_erase(&mut self, words: Option<u32>, epoch: Option<u64>, ack: Duration, done: Duration) -> Result<(Outcome, String), ProtoError> {
        let id = self.take_id();
        let req = match words {
            Some(words) => Request::Erase { id, words, epoch },
            None => Request::EraseAll { id, epoch },
        };
        self.call(req, ack, done)
    }

    /// « Sooa valide » : une touche (`KEY_RETURN`) au curseur du relais.
    pub fn send_key(&mut self, key: &str, ack: Duration, done: Duration) -> Result<(Outcome, String), ProtoError> {
        let id = self.take_id();
        self.call(Request::Key { id, key: key.to_string() }, ack, done)
    }

    pub fn send_paste(&mut self, ack: Duration, done: Duration) -> Result<(Outcome, String), ProtoError> {
        let id = self.take_id();
        self.call(Request::Paste { id }, ack, done)
    }

    /// Fait transcrire une phrase (16 kHz mono) par le PC distant. `ack` vaut pour chaque morceau ;
    /// `done` : délai pour le texte, une fois la phrase envoyée.
    pub fn dicter(&mut self, samples: &[f32], coupe: bool, pilote: bool, ack: Duration, done: Duration) -> Result<Dictee, ProtoError> {
        if samples.is_empty() || samples.len() > son::MAX_ECHANTILLONS {
            return Err(ProtoError::Refused("phrase vide ou trop longue".into()));
        }
        let mut b = [0u8; 8];
        b.copy_from_slice(&crypto::random_nonce()[..8]);
        let voix = u64::from_le_bytes(b);
        for (rang, m) in samples.chunks(son::MORCEAU).enumerate() {
            let id = self.take_id();
            let (o, d) = self.call(Request::Son { id, voix, rang: rang as u32, pcm: son::ecrire(m) }, ack, ack)?;
            if o != Outcome::Transcribed {
                return Err(ProtoError::Refused(d));
            }
        }
        let id = self.take_id();
        let req = Request::Transcrire { id, voix, echantillons: samples.len() as u32, coupe, pilote };
        match self.call(req, ack, done)? {
            (Outcome::Transcribed, d) => parse(&d),
            (_, d) => Err(ProtoError::Refused(d)),
        }
    }

    /// Aller-retour chiffré complet ; renvoie sa durée.
    pub fn ping(&mut self, timeout: Duration) -> Result<Duration, ProtoError> {
        let t = Instant::now();
        let id = self.take_id();
        self.write_req(&Request::Ping { id }, timeout)?;
        match self.read_reply(Instant::now() + timeout)? {
            Reply::Pong { id: r } if r == id => {
                self.last_ok = Instant::now();
                Ok(t.elapsed())
            }
            other => Err(ProtoError::Format(format!("réponse inattendue : {other:?}"))),
        }
    }

    fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn write_req(&mut self, req: &Request, timeout: Duration) -> Result<(), ProtoError> {
        let pt = serde_json::to_vec(req).map_err(|e| ProtoError::Format(e.to_string()))?;
        let frame = self.session.seal(&pt);
        self.stream.set_write_timeout(Some(timeout))?;
        write_json(&mut self.stream, &frame)
    }

    fn read_reply(&mut self, deadline: Instant) -> Result<Reply, ProtoError> {
        self.stream.set_read_timeout(Some(remaining(deadline)?))?;
        let frame: Frame = parse(&read_line(&mut self.reader)?)?;
        let pt = self.session.open(&frame)?;
        serde_json::from_slice(&pt).map_err(|e| ProtoError::Format(e.to_string()))
    }

    fn call(&mut self, req: Request, ack: Duration, done: Duration) -> Result<(Outcome, String), ProtoError> {
        let id = req.id();
        let deadline = Instant::now() + ack;
        self.write_req(&req, ack)?;
        match self.read_reply(deadline)? {
            Reply::Ack { id: r } if r == id => {}
            Reply::Error { message, .. } => return Err(ProtoError::Refused(message)),
            other => return Err(ProtoError::Format(format!("accusé attendu, reçu {other:?}"))),
        }
        self.last_ok = Instant::now();
        match self.read_reply(Instant::now() + done) {
            Ok(Reply::Done { id: r, result, detail }) if r == id => {
                self.last_ok = Instant::now();
                Ok((result, detail))
            }
            Ok(other) => Err(ProtoError::Format(format!("résultat attendu, reçu {other:?}"))),
            Err(ProtoError::Timeout) => Err(ProtoError::NoResult),
            Err(e) => Err(e),
        }
    }
}

fn remaining(deadline: Instant) -> Result<Duration, ProtoError> {
    let r = deadline.saturating_duration_since(Instant::now());
    if r.is_zero() { Err(ProtoError::Timeout) } else { Ok(r) }
}

// ------------------------------------------------------------------ serveur

/// Événements du serveur (journal, état affiché).
#[derive(Debug, Clone)]
pub enum ServerEvent {
    Connected(SocketAddr),
    Disconnected(SocketAddr, String),
    Rejected(SocketAddr, String),
}

/// Ce que le relais fournit au serveur.
pub trait Handler: Send + Sync + 'static {
    /// Secrets appairés (relus à chaque connexion : un appairage fait pendant que le service tourne
    /// est pris en compte sans redémarrage).
    fn secrets(&self) -> Vec<Secret>;
    /// Identité annoncée (nom d'écran Synergy, hôte…).
    fn info(&self) -> PeerInfo;
    /// Exécute une requête authentifiée (frappe, collage). Appelé après l'envoi de l'accusé.
    fn handle(&self, req: &Request) -> (Outcome, String);
    fn event(&self, _ev: ServerEvent) {}
}

/// Boucle d'acceptation (un thread par connexion). Ne rend la main qu'en cas d'erreur d'écoute.
pub fn serve(listener: TcpListener, h: Arc<dyn Handler>) -> std::io::Error {
    loop {
        match listener.accept() {
            Ok((stream, addr)) => {
                if !is_private(&addr.ip()) {
                    h.event(ServerEvent::Rejected(addr, "adresse hors réseau privé".into()));
                    continue;
                }
                let h = h.clone();
                let _ = std::thread::Builder::new().name("relais-conn".into()).spawn(move || {
                    let r = serve_conn(stream, addr, &*h);
                    let why = match r {
                        Ok(()) | Err(ProtoError::Closed) => "fermée".to_string(),
                        Err(e) => e.to_string(),
                    };
                    h.event(ServerEvent::Disconnected(addr, why));
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return e,
        }
    }
}

/// Délai d'inactivité au-delà duquel le relais ferme une connexion.
const IDLE_CLOSE: Duration = Duration::from_secs(600);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

fn serve_conn(stream: TcpStream, addr: SocketAddr, h: &dyn Handler) -> Result<(), ProtoError> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut w = stream.try_clone()?;
    let reject = |w: &mut TcpStream, reason: &str, why: String| -> ProtoError {
        let _ = write_json(w, &Plain::Refuse { reason: reason.into() });
        // Ralentit les essais au hasard.
        std::thread::sleep(Duration::from_millis(200));
        h.event(ServerEvent::Rejected(addr, why.clone()));
        ProtoError::Refused(why)
    };
    let (secret, cn) = match parse::<Plain>(&read_line(&mut reader)?)? {
        Plain::Hello { v, pid, cn } => {
            if v != PROTO_VERSION {
                return Err(reject(&mut w, "version", format!("version {v}")));
            }
            let cn = nonce_from_hex(&cn)?;
            match h.secrets().into_iter().find(|s| s.pair_id() == pid) {
                Some(s) => (s, cn),
                None => return Err(reject(&mut w, "pairing", "appairage inconnu".into())),
            }
        }
        other => return Err(ProtoError::Format(format!("hello attendu : {other:?}"))),
    };
    let sn = crypto::random_nonce();
    let info = h.info();
    write_json(&mut w, &Plain::ServerHello { v: PROTO_VERSION, sn: hex(&sn), mac: hex(&server_mac(&secret, &cn, &sn, &info)), info })?;
    match parse::<Plain>(&read_line(&mut reader)?)? {
        Plain::Auth { mac } => {
            let ok = unhex(&mac).is_some_and(|m| crypto::hmac_verify(&crypto::handshake_key(&secret), &[b"client", &cn, &sn], &m));
            if !ok {
                return Err(reject(&mut w, "auth", "authentification du client refusée".into()));
            }
        }
        other => return Err(ProtoError::Format(format!("auth attendu : {other:?}"))),
    }
    h.event(ServerEvent::Connected(addr));
    let mut session = Session::new(&secret, &cn, &sn, false);
    stream.set_read_timeout(Some(IDLE_CLOSE))?;
    loop {
        let line = match read_line(&mut reader) {
            Ok(l) => l,
            Err(ProtoError::Timeout) => return Ok(()),
            Err(e) => return Err(e),
        };
        let frame: Frame = parse(&line)?;
        // Toute trame non authentique ou rejouée ferme la connexion (rien n'est exécuté).
        let pt = session.open(&frame)?;
        let req: Request = match serde_json::from_slice(&pt) {
            Ok(r) => r,
            Err(e) => {
                let rep = Reply::Error { id: 0, message: format!("requête inconnue : {e}") };
                send_reply(&mut w, &mut session, &rep)?;
                continue;
            }
        };
        let id = req.id();
        match &req {
            Request::Ping { .. } => send_reply(&mut w, &mut session, &Reply::Pong { id })?,
            Request::Text { text, .. } if text.chars().count() > MAX_TEXT_CHARS => {
                send_reply(&mut w, &mut session, &Reply::Error { id, message: "texte trop long".into() })?
            }
            _ => {
                send_reply(&mut w, &mut session, &Reply::Ack { id })?;
                let (result, detail) = h.handle(&req);
                send_reply(&mut w, &mut session, &Reply::Done { id, result, detail })?;
            }
        }
    }
}

fn send_reply(w: &mut TcpStream, s: &mut Session, r: &Reply) -> Result<(), ProtoError> {
    let pt = serde_json::to_vec(r).map_err(|e| ProtoError::Format(e.to_string()))?;
    write_json(w, &s.seal(&pt))
}

// ------------------------------------------------------------------ découverte UDP

fn discover_mac(secret: &Secret, cn: &[u8]) -> [u8; 32] {
    crypto::hmac(&crypto::discovery_key(secret), &[b"discover", cn])
}

fn here_mac(secret: &Secret, cn: &[u8], info: &PeerInfo) -> [u8; 32] {
    let p = info.mac_parts();
    crypto::hmac(&crypto::discovery_key(secret), &[b"here", cn, &p[0], &p[1], &p[2], &p[3], &p[4]])
}

/// Répond aux demandes de découverte authentiques venues du réseau privé (rien n'est révélé à
/// une demande qui ne prouve pas la connaissance du secret).
pub fn serve_discovery(sock: UdpSocket, h: Arc<dyn Handler>) -> std::io::Error {
    let mut buf = [0u8; 2048];
    loop {
        let (n, from) = match sock.recv_from(&mut buf) {
            Ok(x) => x,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::Interrupted | std::io::ErrorKind::ConnectionReset) => continue,
            Err(e) => return e,
        };
        if !is_private(&from.ip()) {
            continue;
        }
        let Ok(Plain::Discover { v, pid, cn, mac }) = serde_json::from_slice::<Plain>(&buf[..n]) else { continue };
        if v != PROTO_VERSION {
            continue;
        }
        let (Some(cn), Some(mac)) = (unhex(&cn).filter(|c| c.len() == crypto::NONCE_LEN), unhex(&mac)) else { continue };
        let Some(secret) = h.secrets().into_iter().find(|s| s.pair_id() == pid) else { continue };
        if !crypto::hmac_verify(&crypto::discovery_key(&secret), &[b"discover", &cn], &mac) {
            continue;
        }
        let info = h.info();
        let rep = Plain::Here { v: PROTO_VERSION, pid, cn: hex(&cn), mac: hex(&here_mac(&secret, &cn, &info)), info };
        if let Ok(b) = serde_json::to_vec(&rep) {
            let _ = sock.send_to(&b, from);
        }
    }
}

/// Cherche le relais appairé avec `secret` : envoie la demande à chaque cible (adresses de
/// diffusion des réseaux locaux, ou adresses connues) depuis chaque adresse locale de `bind`, et
/// renvoie les réponses authentiques reçues dans `timeout` (adresse IP source, identité).
pub fn discover(secret: &Secret, bind: &[Ipv4Addr], targets: &[SocketAddr], timeout: Duration) -> Vec<(IpAddr, PeerInfo)> {
    let cn = crypto::random_nonce();
    let req = Plain::Discover { v: PROTO_VERSION, pid: secret.pair_id(), cn: hex(&cn), mac: hex(&discover_mac(secret, &cn)) };
    let Ok(bytes) = serde_json::to_vec(&req) else { return Vec::new() };
    let binds: Vec<Ipv4Addr> = if bind.is_empty() { vec![Ipv4Addr::UNSPECIFIED] } else { bind.to_vec() };
    let socks: Vec<UdpSocket> = binds
        .iter()
        .filter_map(|ip| UdpSocket::bind((*ip, 0)).ok())
        .inspect(|s| {
            let _ = s.set_broadcast(true);
            let _ = s.set_read_timeout(Some(Duration::from_millis(20)));
            for t in targets {
                let _ = s.send_to(&bytes, t);
            }
        })
        .collect();
    let deadline = Instant::now() + timeout;
    let mut found: Vec<(IpAddr, PeerInfo)> = Vec::new();
    let mut buf = [0u8; 2048];
    while Instant::now() < deadline {
        for s in &socks {
            let Ok((n, from)) = s.recv_from(&mut buf) else { continue };
            let Ok(Plain::Here { v, cn: rcn, info, mac, .. }) = serde_json::from_slice::<Plain>(&buf[..n]) else { continue };
            if v != PROTO_VERSION || unhex(&rcn).as_deref() != Some(&cn[..]) {
                continue;
            }
            let ok = unhex(&mac).is_some_and(|m| {
                let p = info.mac_parts();
                crypto::hmac_verify(&crypto::discovery_key(secret), &[b"here", &cn, &p[0], &p[1], &p[2], &p[3], &p[4]], &m)
            });
            if ok && !found.iter().any(|(ip, _)| *ip == from.ip()) {
                found.push((from.ip(), info));
            }
        }
        if !found.is_empty() {
            // Laisse 50 ms aux autres réponses (relais joignable par deux réseaux), puis rend.
            let until = Instant::now() + Duration::from_millis(50);
            while Instant::now() < until.min(deadline) {
                for s in &socks {
                    let _ = s.recv_from(&mut buf);
                }
            }
            break;
        }
    }
    found
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Fake {
        secrets: Vec<Secret>,
        seen: Mutex<Vec<Request>>,
        events: Mutex<Vec<String>>,
    }

    impl Handler for Fake {
        fn secrets(&self) -> Vec<Secret> {
            self.secrets.clone()
        }
        fn info(&self) -> PeerInfo {
            PeerInfo { screen: "ubuntu-2823a28e".into(), host: "Flo976".into(), sid: "2823a28e".into(), port: 47310, os: "linux".into() }
        }
        fn handle(&self, req: &Request) -> (Outcome, String) {
            self.seen.lock().unwrap().push(req.clone());
            (Outcome::Simulated, String::new())
        }
        fn event(&self, ev: ServerEvent) {
            self.events.lock().unwrap().push(format!("{ev:?}"));
        }
    }

    fn start(secrets: Vec<Secret>) -> (SocketAddr, Arc<Fake>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let f = Arc::new(Fake { secrets, seen: Mutex::new(vec![]), events: Mutex::new(vec![]) });
        let h: Arc<dyn Handler> = f.clone();
        std::thread::spawn(move || serve(l, h));
        (addr, f)
    }

    const T: Duration = Duration::from_secs(2);

    #[test]
    fn bout_en_bout_texte_collage_ping() {
        let s = Secret::generate().unwrap();
        let (addr, f) = start(vec![Secret::generate().unwrap(), s.clone()]);
        let mut c = Client::connect(addr, &s, T).unwrap();
        assert_eq!(c.peer.screen, "ubuntu-2823a28e");
        assert_eq!(c.send_text("Bonjour Nosy Be.", None, None, T, T).unwrap().0, Outcome::Simulated);
        assert_eq!(c.send_text("Suite", Some(" suite"), None, T, T).unwrap().0, Outcome::Simulated);
        assert_eq!(c.send_paste(T, T).unwrap().0, Outcome::Simulated);
        let rtt = c.ping(T).unwrap();
        assert!(rtt < Duration::from_millis(100), "{rtt:?}");
        assert_eq!(c.send_erase(Some(5), Some(1), T, T).unwrap().0, Outcome::Simulated);
        assert_eq!(c.send_erase(None, None, T, T).unwrap().0, Outcome::Simulated);
        let seen = f.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 5);
        assert_eq!(seen[3], Request::Erase { id: 5, words: 5, epoch: Some(1) });
        assert_eq!(seen[4], Request::EraseAll { id: 6, epoch: None });
        assert_eq!(seen[0], Request::Text { id: 1, text: "Bonjour Nosy Be.".into(), joined: None, epoch: None });
        assert_eq!(seen[2], Request::Paste { id: 3 });
    }

    #[test]
    fn mauvais_secret_refuse() {
        let (addr, f) = start(vec![Secret::generate().unwrap()]);
        let r = Client::connect(addr, &Secret::generate().unwrap(), T);
        assert!(matches!(r, Err(ProtoError::UnknownPairing)), "{:?}", r.err());
        assert!(f.seen.lock().unwrap().is_empty());
    }

    /// Un client qui connaît l'identifiant d'appairage (public) mais pas le secret : la poignée de
    /// main échoue, rien n'est exécuté.
    #[test]
    fn imposteur_sans_secret_refuse() {
        let s = Secret::generate().unwrap();
        let (addr, f) = start(vec![s.clone()]);
        let stream = TcpStream::connect(addr).unwrap();
        let mut r = BufReader::new(stream.try_clone().unwrap());
        let mut w = stream.try_clone().unwrap();
        write_json(&mut w, &Plain::Hello { v: 1, pid: s.pair_id(), cn: hex(&crypto::random_nonce()) }).unwrap();
        let _hello = read_line(&mut r).unwrap();
        write_json(&mut w, &Plain::Auth { mac: hex(&[0u8; 32]) }).unwrap();
        let rep = read_line(&mut r).unwrap();
        assert!(rep.contains("refuse"), "{rep}");
        // Trame inventée envoyée quand même : connexion fermée, rien d'exécuté.
        let _ = write_json(&mut w, &Frame { n: 0, ct: "00".repeat(40), mac: "00".repeat(32) });
        std::thread::sleep(Duration::from_millis(300));
        assert!(f.seen.lock().unwrap().is_empty());
    }

    /// Trame rejouée sur une connexion déjà authentifiée : connexion fermée, requête non exécutée.
    #[test]
    fn rejeu_sur_le_reseau_refuse() {
        let s = Secret::generate().unwrap();
        let (addr, f) = start(vec![s.clone()]);
        let mut c = Client::connect(addr, &s, T).unwrap();
        let pt = serde_json::to_vec(&Request::Paste { id: 1 }).unwrap();
        let frame = c.session.seal(&pt);
        write_json(&mut c.stream, &frame).unwrap();
        let _ack = read_line(&mut c.reader).unwrap();
        let _done = read_line(&mut c.reader).unwrap();
        write_json(&mut c.stream, &frame).unwrap();
        assert!(read_line(&mut c.reader).is_err(), "la connexion doit être fermée");
        assert_eq!(f.seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn decouverte_udp() {
        let s = Secret::generate().unwrap();
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = sock.local_addr().unwrap().port();
        let f = Arc::new(Fake { secrets: vec![s.clone()], seen: Mutex::new(vec![]), events: Mutex::new(vec![]) });
        let h: Arc<dyn Handler> = f.clone();
        std::thread::spawn(move || serve_discovery(sock, h));
        let target = SocketAddr::from(([127, 0, 0, 1], port));
        let found = discover(&s, &[Ipv4Addr::LOCALHOST], &[target], Duration::from_millis(500));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1.screen, "ubuntu-2823a28e");
        // Autre secret : aucune réponse.
        let none = discover(&Secret::generate().unwrap(), &[Ipv4Addr::LOCALHOST], &[target], Duration::from_millis(200));
        assert!(none.is_empty());
    }

    #[test]
    fn reseaux_prives() {
        for ip in ["192.168.3.44", "10.0.0.1", "172.20.1.1", "127.0.0.1", "100.121.18.114", "169.254.1.1"] {
            assert!(is_private(&ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "172.32.0.1", "100.128.0.1", "1.1.1.1"] {
            assert!(!is_private(&ip.parse().unwrap()), "{ip}");
        }
    }
}

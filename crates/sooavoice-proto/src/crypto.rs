//! Clés, HMAC-SHA256 et trames chiffrées (ChaCha20-Poly1305) avec compteur anti-rejeu.
//!
//! Le secret d'appairage ne sert jamais directement : chaque usage a sa clé dérivée par HKDF-SHA256
//! (étiquettes distinctes), et chaque connexion a ses propres clés de session (sel = nonce du client
//! ‖ nonce du relais, tous deux aléatoires de 128 bits).

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::code::{hex, unhex, Secret};
use crate::net::ProtoError;

type HmacSha256 = Hmac<Sha256>;

pub const NONCE_LEN: usize = 16;

/// HMAC-SHA256 sur des morceaux préfixés par leur longueur (pas d'ambiguïté de concaténation).
pub fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut m = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC accepte toute longueur de clé");
    for p in parts {
        m.update(&(p.len() as u64).to_be_bytes());
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

/// Vérification en temps constant.
pub fn hmac_verify(key: &[u8], parts: &[&[u8]], tag: &[u8]) -> bool {
    let mut m = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC accepte toute longueur de clé");
    for p in parts {
        m.update(&(p.len() as u64).to_be_bytes());
        m.update(p);
    }
    m.verify_slice(tag).is_ok()
}

/// Clé dérivée du secret (HKDF-SHA256).
pub fn derive(secret: &Secret, salt: &[u8], label: &str) -> [u8; 32] {
    let hk = Hkdf::<Sha256>::new(Some(salt), &secret.0);
    let mut out = [0u8; 32];
    hk.expand(label.as_bytes(), &mut out).expect("32 octets : longueur valide pour HKDF");
    out
}

/// Nonce aléatoire de 128 bits.
pub fn random_nonce() -> [u8; NONCE_LEN] {
    let mut b = [0u8; NONCE_LEN];
    getrandom::getrandom(&mut b).expect("générateur aléatoire du système");
    b
}

/// Clé de la poignée de main (MAC des « hello ») et de la découverte.
pub fn handshake_key(secret: &Secret) -> [u8; 32] {
    derive(secret, b"sooavoice/v1", "handshake")
}

pub fn discovery_key(secret: &Secret) -> [u8; 32] {
    derive(secret, b"sooavoice/v1", "discovery")
}

/// Trame chiffrée telle qu'elle circule (une ligne JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    pub n: u64,
    pub ct: String,
    pub mac: String,
}

struct DirKeys {
    aead: ChaCha20Poly1305,
    mac: [u8; 32],
    dir: u8,
}

impl DirKeys {
    fn new(secret: &Secret, salt: &[u8], dir: &str) -> Self {
        let enc = derive(secret, salt, &format!("sooavoice/v1/{dir}/enc"));
        let mac = derive(secret, salt, &format!("sooavoice/v1/{dir}/mac"));
        Self {
            aead: ChaCha20Poly1305::new(Key::from_slice(&enc)),
            mac,
            dir: if dir == "c2s" { 1 } else { 2 },
        }
    }

    fn nonce(&self, n: u64) -> [u8; 12] {
        let mut b = [0u8; 12];
        b[0] = self.dir;
        b[4..].copy_from_slice(&n.to_be_bytes());
        b
    }
}

/// Clés et compteurs d'une connexion (un sens d'émission, un sens de réception).
pub struct Session {
    send: DirKeys,
    recv: DirKeys,
    n_send: u64,
    n_recv: u64,
}

impl Session {
    pub fn new(secret: &Secret, cn: &[u8], sn: &[u8], is_client: bool) -> Self {
        let salt = [cn, sn].concat();
        let c2s = DirKeys::new(secret, &salt, "c2s");
        let s2c = DirKeys::new(secret, &salt, "s2c");
        let (send, recv) = if is_client { (c2s, s2c) } else { (s2c, c2s) };
        Self { send, recv, n_send: 0, n_recv: 0 }
    }

    /// Chiffre puis authentifie (encrypt-then-MAC ; le tag Poly1305 est inclus dans `ct`).
    pub fn seal(&mut self, plaintext: &[u8]) -> Frame {
        let n = self.n_send;
        self.n_send += 1;
        let nonce = self.send.nonce(n);
        let aad = n.to_be_bytes();
        let ct = self
            .send
            .aead
            .encrypt(Nonce::from_slice(&nonce), Payload { msg: plaintext, aad: &aad })
            .expect("chiffrement ChaCha20-Poly1305");
        let mac = hmac(&self.send.mac, &[&aad, &ct]);
        Frame { n, ct: hex(&ct), mac: hex(&mac) }
    }

    /// Vérifie le HMAC, le compteur (exactement le suivant : anti-rejeu), puis déchiffre.
    pub fn open(&mut self, f: &Frame) -> Result<Vec<u8>, ProtoError> {
        let ct = unhex(&f.ct).ok_or_else(|| ProtoError::Format("chiffré illisible".into()))?;
        let mac = unhex(&f.mac).ok_or_else(|| ProtoError::Format("MAC illisible".into()))?;
        let aad = f.n.to_be_bytes();
        if !hmac_verify(&self.recv.mac, &[&aad, &ct], &mac) {
            return Err(ProtoError::BadMac);
        }
        if f.n != self.n_recv {
            return Err(ProtoError::Replay { expected: self.n_recv, got: f.n });
        }
        let nonce = self.recv.nonce(f.n);
        let pt = self
            .recv
            .aead
            .decrypt(Nonce::from_slice(&nonce), Payload { msg: &ct, aad: &aad })
            .map_err(|_| ProtoError::Decrypt)?;
        self.n_recv += 1;
        Ok(pt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Session, Session, Secret) {
        let s = Secret::generate().unwrap();
        let (cn, sn) = (random_nonce(), random_nonce());
        (Session::new(&s, &cn, &sn, true), Session::new(&s, &cn, &sn, false), s)
    }

    #[test]
    fn aller_retour_et_texte_chiffre() {
        let (mut c, mut s, _) = pair();
        let msg = br#"{"type":"text","id":1,"text":"Rendez-vous chez Sooatek a 9 h"}"#;
        let f = c.seal(msg);
        assert!(!f.ct.contains(&hex(b"Sooatek")), "le texte ne doit pas circuler en clair");
        assert_eq!(s.open(&f).unwrap(), msg);
        let r = s.seal(b"ok");
        assert_eq!(c.open(&r).unwrap(), b"ok");
    }

    #[test]
    fn rejeu_refuse() {
        let (mut c, mut s, _) = pair();
        let f0 = c.seal(b"a");
        let f1 = c.seal(b"b");
        assert_eq!(s.open(&f0).unwrap(), b"a");
        assert!(matches!(s.open(&f0), Err(ProtoError::Replay { expected: 1, got: 0 })));
        assert_eq!(s.open(&f1).unwrap(), b"b");
        // Trame sautée (perdue ou retenue) : refusée aussi.
        let _f2 = c.seal(b"c");
        let f3 = c.seal(b"d");
        assert!(matches!(s.open(&f3), Err(ProtoError::Replay { .. })));
    }

    #[test]
    fn rejeu_dans_une_autre_connexion_refuse() {
        let (mut c, _, secret) = pair();
        let f = c.seal(b"a");
        // Nouvelle connexion, même secret, autres nonces : la trame n'est pas authentique.
        let mut s2 = Session::new(&secret, &random_nonce(), &random_nonce(), false);
        assert!(matches!(s2.open(&f), Err(ProtoError::BadMac)));
    }

    #[test]
    fn falsification_refusee() {
        let (mut c, mut s, _) = pair();
        let mut f = c.seal(b"bonjour");
        let mut ct = unhex(&f.ct).unwrap();
        ct[0] ^= 1;
        f.ct = hex(&ct);
        assert!(matches!(s.open(&f), Err(ProtoError::BadMac)));
        // Mauvais secret.
        let (mut c2, _, _) = pair();
        let f2 = c2.seal(b"x");
        assert!(matches!(s.open(&f2), Err(ProtoError::BadMac)));
        // Sens inversé : le client ne peut pas se faire passer pour le relais avec ses propres trames.
        let (mut c3, _, _) = pair();
        let f3 = c3.seal(b"y");
        assert!(c3.open(&f3).is_err());
    }

    #[test]
    fn hmac_sans_ambiguite() {
        let k = [7u8; 32];
        assert_ne!(hmac(&k, &[b"ab", b"c"]), hmac(&k, &[b"a", b"bc"]));
        assert!(hmac_verify(&k, &[b"x"], &hmac(&k, &[b"x"])));
        assert!(!hmac_verify(&k, &[b"x"], &hmac(&k, &[b"y"])));
    }
}

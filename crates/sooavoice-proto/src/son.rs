//! Dictée à distance : le son d'une phrase, découpé en morceaux qui tiennent dans une ligne.
//!
//! Un morceau est du PCM 16 bits petit-boutiste, mono, 16 kHz, écrit en base64. La phrase est
//! reconnue par `voix`, un nombre tiré au hasard par le client ; les morceaux arrivent dans l'ordre.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Échantillons par morceau (2,5 s) : la trame chiffrée reste sous `MAX_LINE`.
pub const MORCEAU: usize = 40_000;
/// Durée maximale d'une phrase envoyée (2 min) : au-delà, elle est refusée.
pub const MAX_ECHANTILLONS: usize = 120 * 16_000;
/// Phrases reçues en même temps, et délai après lequel une phrase inachevée est oubliée.
const MAX_PHRASES: usize = 4;
const OUBLI: Duration = Duration::from_secs(30);

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    s
}

fn debase64(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if b.len() % 4 != 0 {
        return None;
    }
    let utile = b.len() - b.iter().rev().take(2).take_while(|&&c| c == b'=').count();
    let (mut out, mut acc, mut bits) = (Vec::with_capacity(b.len() / 4 * 3), 0u32, 0u32);
    for &c in &b[..utile] {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Écrit des échantillons [-1 ; 1] pour l'envoi.
pub fn ecrire(samples: &[f32]) -> String {
    let b: Vec<u8> = samples.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes()).collect();
    base64(&b)
}

/// Relit un morceau ; None s'il est abîmé ou trop long.
pub fn lire(pcm: &str) -> Option<Vec<f32>> {
    let b = debase64(pcm)?;
    if b.len() % 2 != 0 || b.len() / 2 > MORCEAU {
        return None;
    }
    Some(b.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32767.0).collect())
}

struct Phrase {
    vue: Instant,
    rang: u32,
    samples: Vec<f32>,
}

/// Phrases en cours de réception.
#[derive(Default)]
pub struct Reception {
    phrases: HashMap<u64, Phrase>,
}

impl Reception {
    /// Range un morceau. Une erreur jette la phrase entière.
    pub fn morceau(&mut self, voix: u64, rang: u32, pcm: &str) -> Result<(), String> {
        self.phrases.retain(|_, p| p.vue.elapsed() < OUBLI);
        if rang == 0 && !self.phrases.contains_key(&voix) {
            if self.phrases.len() >= MAX_PHRASES {
                return Err("trop de phrases en même temps".into());
            }
            self.phrases.insert(voix, Phrase { vue: Instant::now(), rang: 0, samples: Vec::new() });
        }
        let r = match (self.phrases.get_mut(&voix), lire(pcm)) {
            (None, _) => Err("phrase inconnue"),
            (_, None) => Err("morceau illisible"),
            (Some(p), _) if p.rang != rang => Err("morceau hors d'ordre"),
            (Some(p), Some(s)) if p.samples.len() + s.len() > MAX_ECHANTILLONS => Err("phrase trop longue"),
            (Some(p), Some(s)) => {
                p.samples.extend(s);
                p.rang += 1;
                p.vue = Instant::now();
                Ok(())
            }
        };
        r.map_err(|e| {
            self.phrases.remove(&voix);
            e.to_string()
        })
    }

    /// Retire la phrase finie ; None si elle est incomplète ou inconnue.
    pub fn finir(&mut self, voix: u64, echantillons: usize) -> Option<Vec<f32>> {
        self.phrases.remove(&voix).map(|p| p.samples).filter(|s| s.len() == echantillons && echantillons > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_de_reference() {
        for (clair, code) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(clair.as_bytes()), code);
            assert_eq!(debase64(code).unwrap(), clair.as_bytes());
        }
        assert!(debase64("abc").is_none() && debase64("ab*=").is_none());
    }

    #[test]
    fn son_garde_a_un_pas_de_16_bits() {
        let s: Vec<f32> = (0..1000).map(|i| (i as f32 * 0.05).sin()).collect();
        let r = lire(&ecrire(&s)).unwrap();
        assert!(s.iter().zip(&r).all(|(a, b)| (a - b).abs() < 1.0 / 32000.0));
    }

    #[test]
    fn un_morceau_tient_dans_une_ligne() {
        // Hexadécimal du chiffré (JSON + 16 octets), compteur et HMAC compris.
        assert!((ecrire(&vec![0.5; MORCEAU]).len() + 200) * 2 + 200 < crate::MAX_LINE);
    }

    #[test]
    fn reception_dans_l_ordre_seulement() {
        let m = ecrire(&[0.1; 10]);
        let mut r = Reception::default();
        r.morceau(7, 0, &m).unwrap();
        r.morceau(7, 1, &m).unwrap();
        assert_eq!(r.finir(7, 20).unwrap().len(), 20);
        assert!(r.finir(7, 20).is_none(), "déjà rendue");
        r.morceau(8, 0, &m).unwrap();
        assert!(r.morceau(8, 2, &m).is_err());
        assert!(r.finir(8, 10).is_none(), "jetée après l'erreur");
        assert!(r.morceau(9, 1, &m).is_err(), "le début manque");
        r.morceau(10, 0, &m).unwrap();
        assert!(r.finir(10, 11).is_none(), "incomplète");
    }

    #[test]
    fn limites() {
        let m = ecrire(&[0.0; 1]);
        let mut r = Reception::default();
        for v in 0..MAX_PHRASES as u64 {
            r.morceau(v, 0, &m).unwrap();
        }
        assert!(r.morceau(99, 0, &m).is_err());
        assert!(lire(&ecrire(&vec![0.0; MORCEAU + 1])).is_none());
    }
}

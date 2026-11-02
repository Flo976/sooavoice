//! Secret d'appairage (128 bits aléatoires) et son code lisible.
//!
//! Le code s'écrit en base 32 de Crockford (chiffres et majuscules sans I, L, O, U : pas de
//! confusion 0/O ni 1/I/L) : 26 caractères pour les 128 bits, plus 2 caractères de contrôle (une
//! faute de frappe est signalée au lieu de produire un mauvais secret), par groupes de 4 :
//! `7K3Q-M9XD-…` (7 groupes). La saisie tolère minuscules, espaces, tirets, O pour 0, I et L pour 1.

use sha2::{Digest, Sha256};

pub const SECRET_LEN: usize = 16;
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const DATA_CHARS: usize = 26;
const CHECK_CHARS: usize = 2;
const CODE_CHARS: usize = DATA_CHARS + CHECK_CHARS;

/// Secret partagé entre le PC fixe et un relais.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub [u8; SECRET_LEN]);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Jamais le secret dans un journal : seulement l'identifiant d'appairage.
        write!(f, "Secret(pid={})", self.pair_id())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeError {
    Length(usize),
    BadChar(char),
    Checksum,
}

impl std::fmt::Display for CodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CodeError::Length(n) => write!(f, "le code doit compter {CODE_CHARS} caractères (hors tirets), trouvé {n}"),
            CodeError::BadChar(c) => write!(f, "caractère « {c} » impossible dans un code"),
            CodeError::Checksum => write!(f, "code mal recopié (contrôle faux) : vérifiez chaque caractère"),
        }
    }
}

impl std::error::Error for CodeError {}

impl Secret {
    /// Nouveau secret tiré du générateur aléatoire du système.
    pub fn generate() -> std::io::Result<Self> {
        let mut b = [0u8; SECRET_LEN];
        getrandom::getrandom(&mut b).map_err(|e| std::io::Error::other(format!("générateur aléatoire : {e}")))?;
        Ok(Secret(b))
    }

    /// Code lisible à recopier sur l'autre machine.
    pub fn to_code(&self) -> String {
        let mut chars = encode_bits(&self.0, DATA_CHARS);
        let check = checksum(&self.0);
        chars.push(ALPHABET[(check >> 5) as usize & 31] as char);
        chars.push(ALPHABET[check as usize & 31] as char);
        chars
            .as_bytes()
            .chunks(4)
            .map(|c| std::str::from_utf8(c).unwrap_or(""))
            .collect::<Vec<_>>()
            .join("-")
    }

    /// Relit un code saisi (tolérant sur la présentation, strict sur le contenu).
    pub fn from_code(input: &str) -> Result<Self, CodeError> {
        let mut vals = Vec::with_capacity(CODE_CHARS);
        for c in input.chars() {
            if c == '-' || c.is_whitespace() {
                continue;
            }
            let c = c.to_ascii_uppercase();
            let c = match c {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            let v = ALPHABET.iter().position(|&a| a as char == c).ok_or(CodeError::BadChar(c))?;
            vals.push(v as u8);
        }
        if vals.len() != CODE_CHARS {
            return Err(CodeError::Length(vals.len()));
        }
        let bytes = decode_bits(&vals[..DATA_CHARS]).ok_or(CodeError::Checksum)?;
        let mut secret = [0u8; SECRET_LEN];
        secret.copy_from_slice(&bytes);
        let check = ((vals[DATA_CHARS] as u16) << 5) | vals[DATA_CHARS + 1] as u16;
        if check != checksum(&secret) {
            return Err(CodeError::Checksum);
        }
        Ok(Secret(secret))
    }

    pub fn to_hex(&self) -> String {
        hex(&self.0)
    }

    pub fn from_hex(s: &str) -> Option<Self> {
        let v = unhex(s.trim())?;
        (v.len() == SECRET_LEN).then(|| {
            let mut b = [0u8; SECRET_LEN];
            b.copy_from_slice(&v);
            Secret(b)
        })
    }

    /// Identifiant public de l'appairage (16 caractères hexadécimaux) : permet au relais de choisir
    /// le bon secret sans que le secret circule. Ne révèle rien du secret (HMAC).
    pub fn pair_id(&self) -> String {
        let tag = crate::crypto::hmac(&self.0, &[b"sooavoice/v1/pair-id"]);
        hex(&tag[..8])
    }
}

/// 10 bits de contrôle (SHA-256 du secret).
fn checksum(secret: &[u8]) -> u16 {
    let h = Sha256::digest([b"sooavoice/v1/code-check".as_slice(), secret].concat());
    (((h[0] as u16) << 8) | h[1] as u16) >> 6
}

fn encode_bits(bytes: &[u8], n_chars: usize) -> String {
    let mut out = String::with_capacity(n_chars);
    let bit = |i: usize| -> u8 {
        let (byte, off) = (i / 8, 7 - i % 8);
        bytes.get(byte).map_or(0, |b| (b >> off) & 1)
    };
    for c in 0..n_chars {
        let mut v = 0u8;
        for k in 0..5 {
            v = (v << 1) | bit(c * 5 + k);
        }
        out.push(ALPHABET[v as usize] as char);
    }
    out
}

/// 26 caractères → 16 octets ; les 2 bits de bourrage doivent être nuls.
fn decode_bits(vals: &[u8]) -> Option<Vec<u8>> {
    let mut bits: Vec<u8> = Vec::with_capacity(vals.len() * 5);
    for v in vals {
        for k in (0..5).rev() {
            bits.push((v >> k) & 1);
        }
    }
    if bits[SECRET_LEN * 8..].iter().any(|&b| b != 0) {
        return None;
    }
    Some(bits[..SECRET_LEN * 8].chunks(8).map(|c| c.iter().fold(0u8, |a, b| (a << 1) | b)).collect())
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_aller_retour() {
        for _ in 0..200 {
            let s = Secret::generate().unwrap();
            let c = s.to_code();
            assert_eq!(c.len(), 28 + 6, "{c}");
            assert_eq!(Secret::from_code(&c).unwrap(), s);
            // Saisie négligée : minuscules, espaces, sans tirets.
            let sloppy = c.to_lowercase().replace('-', " ");
            assert_eq!(Secret::from_code(&sloppy).unwrap(), s);
        }
    }

    #[test]
    fn code_confusions_et_erreurs() {
        let s = Secret([0u8; 16]);
        let c = s.to_code();
        assert!(c.starts_with("0000-"));
        assert_eq!(Secret::from_code(&c.replace('0', "O")).unwrap(), s);
        // Un caractère changé : contrôle faux (ou bourrage non nul), jamais un autre secret.
        let s = Secret::generate().unwrap();
        let c: Vec<char> = s.to_code().chars().collect();
        let mut wrong = 0;
        for i in (0..c.len()).filter(|&i| c[i] != '-') {
            let mut d = c.clone();
            d[i] = if d[i] == 'Z' { 'Y' } else { 'Z' };
            let r = Secret::from_code(&d.iter().collect::<String>());
            if r.is_err() {
                wrong += 1;
            } else {
                assert_ne!(r.unwrap(), s);
            }
        }
        // 10 bits de contrôle : au plus un ou deux passages par hasard.
        assert!(wrong >= 25, "{wrong}");
        assert_eq!(Secret::from_code("ABC"), Err(CodeError::Length(3)));
        assert!(matches!(Secret::from_code(&"U".repeat(28)), Err(CodeError::BadChar('U'))));
    }

    #[test]
    fn hexa_et_identifiant() {
        let s = Secret::generate().unwrap();
        assert_eq!(Secret::from_hex(&s.to_hex()).unwrap(), s);
        assert_eq!(Secret::from_hex("abc"), None);
        assert_eq!(s.pair_id().len(), 16);
        assert_ne!(s.pair_id(), Secret([1u8; 16]).pair_id());
        assert!(!format!("{s:?}").contains(&s.to_hex()));
    }
}

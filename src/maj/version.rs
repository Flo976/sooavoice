//! Numéros de version « X.Y.Z », avec un suffixe pour les versions d'essai (« 1.1.3-essai »).

use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    nombres: [u32; 3],
    /// Vide : version finale.
    essai: String,
}

impl Version {
    /// Celle de ce programme.
    pub fn actuelle() -> Self {
        Self::lire(env!("CARGO_PKG_VERSION")).unwrap_or(Self { nombres: [0; 3], essai: String::new() })
    }

    /// « 1.2.3 » ou « 1.2.3-suffixe ». Tout le reste est refusé.
    pub fn lire(s: &str) -> Option<Self> {
        let s = s.split('+').next()?;
        let (n, essai) = match s.split_once('-') {
            Some((_, "")) => return None,
            Some((n, e)) => (n, e),
            None => (s, ""),
        };
        let mut parts = n.split('.');
        let mut nombres = [0; 3];
        for x in &mut nombres {
            let p = parts.next()?;
            if p.is_empty() || p.len() > 6 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *x = p.parse().ok()?;
        }
        if parts.next().is_some() || essai.len() > 40 || !essai.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
            return None;
        }
        Some(Self { nombres, essai: essai.to_string() })
    }

    pub fn est_finale(&self) -> bool {
        self.essai.is_empty()
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [a, b, c] = self.nombres;
        write!(f, "{a}.{b}.{c}")?;
        if self.essai.is_empty() { Ok(()) } else { write!(f, "-{}", self.essai) }
    }
}

impl Ord for Version {
    fn cmp(&self, o: &Self) -> Ordering {
        // Une version d'essai précède la version finale du même numéro.
        self.nombres.cmp(&o.nombres).then(self.est_finale().cmp(&o.est_finale())).then_with(|| self.essai.cmp(&o.essai))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::lire(s).unwrap()
    }

    #[test]
    fn ordre_des_versions() {
        let croissant = ["0.9.9", "1.1.2", "1.1.3-essai", "1.1.3", "1.1.10", "1.2.0", "2.0.0"];
        for (i, a) in croissant.iter().enumerate() {
            for (j, b) in croissant.iter().enumerate() {
                assert_eq!(v(a).cmp(&v(b)), i.cmp(&j), "{a} et {b}");
            }
        }
        assert_eq!(v("1.2.3-essai").to_string(), "1.2.3-essai");
    }

    #[test]
    fn numeros_refuses() {
        for s in ["", "1", "1.2", "1.2.3.4", "v1.2.3", "1.2.x", "1..3", "1.2.3-", "1.2.-3", " 1.2.3", "1.2.3/../x", "1.2.3-a b", "1.2.9999999", "+1.2.3"] {
            assert_eq!(Version::lire(s), None, "{s}");
        }
    }

    #[test]
    fn version_de_ce_programme_lisible() {
        assert_eq!(Version::actuelle().to_string(), env!("CARGO_PKG_VERSION"));
    }
}

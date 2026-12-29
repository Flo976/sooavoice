//! Découpe d'un texte en jetons : mots, ponctuation, apostrophes et traits d'union séparés.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Genre {
    /// Suite de lettres ou de chiffres (« 3,5 » et « 12.5 » restent un seul jeton).
    Mot,
    /// Signe de ponctuation (« ... » regroupé).
    Ponct,
    /// Apostrophe (droite ou typographique).
    Apos,
    /// Trait d'union entre deux mots.
    Trait,
}

#[derive(Debug, Clone)]
pub struct Jeton {
    pub texte: String,
    pub genre: Genre,
    /// Position en octets dans le texte d'origine.
    pub debut: usize,
    pub fin: usize,
    /// Vrai pour un jeton en tête de phrase (début du texte, après . ! ? … ou un saut de ligne).
    pub debut_phrase: bool,
}

impl Jeton {
    /// Clé d'alignement : les apostrophes se valent toutes.
    pub fn cle(&self) -> &str {
        match self.genre {
            Genre::Apos => "'",
            _ => &self.texte,
        }
    }

    pub fn bas(&self) -> String {
        self.texte.to_lowercase()
    }

    pub fn est_mot(&self) -> bool {
        self.genre == Genre::Mot
    }
}

pub fn decouper(texte: &str) -> Vec<Jeton> {
    let cs: Vec<(usize, char)> = texte.char_indices().collect();
    let n = cs.len();
    let pos = |k: usize| if k < n { cs[k].0 } else { texte.len() };
    let mut out = Vec::new();
    let mut debut_phrase = true;
    let mut i = 0;
    while i < n {
        let c = cs[i].1;
        if c.is_whitespace() {
            if c == '\n' {
                debut_phrase = true;
            }
            i += 1;
            continue;
        }
        let (j, genre) = if c.is_alphanumeric() {
            let mut j = i + 1;
            while j < n {
                let cj = cs[j].1;
                if cj.is_alphanumeric() {
                    j += 1;
                } else if (cj == '.' || cj == ',')
                    && cs[j - 1].1.is_ascii_digit()
                    && j + 1 < n
                    && cs[j + 1].1.is_ascii_digit()
                {
                    j += 2;
                } else {
                    break;
                }
            }
            (j, Genre::Mot)
        } else if matches!(c, '\'' | '’' | 'ʼ') {
            (i + 1, Genre::Apos)
        } else if c == '-' && i > 0 && cs[i - 1].1.is_alphanumeric() && i + 1 < n && cs[i + 1].1.is_alphanumeric() {
            (i + 1, Genre::Trait)
        } else if c == '.' {
            let mut j = i;
            while j < n && cs[j].1 == '.' {
                j += 1;
            }
            (j, Genre::Ponct)
        } else {
            (i + 1, Genre::Ponct)
        };
        out.push(Jeton { texte: texte[pos(i)..pos(j)].to_string(), genre, debut: pos(i), fin: pos(j), debut_phrase });
        match genre {
            Genre::Mot => debut_phrase = false,
            // « M. Bah », « Dr. Martin » : le point d'un titre ne finit pas la phrase.
            Genre::Ponct if c == '.' && j == i + 1 && (titre_avant(&out) || initiale_avant(&out)) => {}
            Genre::Ponct if matches!(c, '.' | '!' | '?' | '…') => debut_phrase = true,
            _ => {}
        }
        i = j;
    }
    out
}

/// Titres abrégés suivis d'un point (« M. », « Mme. », « Dr. »).
const TITRES: &[&str] = &["M", "MM", "Mme", "Mmes", "Mlle", "Mlles", "Dr", "Pr", "Me", "Mgr"];

/// Le point qui vient d'être ajouté suit-il, collé, un titre abrégé ?
fn titre_avant(out: &[Jeton]) -> bool {
    let n = out.len();
    n >= 2 && out[n - 2].genre == Genre::Mot && out[n - 2].fin == out[n - 1].debut && TITRES.contains(&out[n - 2].texte.as_str())
}

/// Le point qui vient d'être ajouté suit-il, collé, une initiale (« A. Bah », « J. Martin ») ?
/// Comme la découpe en phrases (phrases.rs), il ne finit pas la phrase.
fn initiale_avant(out: &[Jeton]) -> bool {
    let n = out.len();
    n >= 2 && out[n - 2].genre == Genre::Mot && out[n - 2].fin == out[n - 1].debut && {
        let mut cs = out[n - 2].texte.chars();
        cs.next().is_some_and(|c| c.is_alphabetic() && c.is_uppercase()) && cs.next().is_none()
    }
}

/// Le jeton k est-il une initiale suivie de son point collé (« A. », « J. ») ? On ne sait pas si
/// la phrase finit là (« l'option A. », « A. Bah »).
pub fn est_initiale(js: &[Jeton], k: usize) -> bool {
    k + 1 < js.len() && initiale_avant(&js[..k + 2]) && js[k + 1].texte == "."
}

/// Le jeton k est-il un titre abrégé suivi de son point (« M. », « Dr. ») ?
pub fn est_titre(js: &[Jeton], k: usize) -> bool {
    js[k].genre == Genre::Mot && TITRES.contains(&js[k].texte.as_str()) && js.get(k + 1).is_some_and(|p| p.texte == "." && p.debut == js[k].fin)
}

/// Recompose des jetons : une espace entre deux jetons, sauf autour des apostrophes et traits d'union.
pub fn joindre(js: &[Jeton]) -> String {
    let mut s = String::new();
    for (k, j) in js.iter().enumerate() {
        if k > 0 {
            let colle = |g: Genre| matches!(g, Genre::Apos | Genre::Trait);
            if !colle(js[k - 1].genre) && !colle(j.genre) {
                s.push(' ');
            }
        }
        s.push_str(j.cle());
    }
    s
}

/// Clé de comparaison d'une suite de jetons (recomposée, en minuscules).
pub fn cle(js: &[Jeton]) -> String {
    joindre(js).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn textes(s: &str) -> Vec<String> {
        decouper(s).into_iter().map(|j| j.texte).collect()
    }

    #[test]
    fn apostrophes_traits_et_nombres() {
        assert_eq!(textes("L'ami, est-ce 3,5 kg ?"), ["L", "'", "ami", ",", "est", "-", "ce", "3,5", "kg", "?"]);
        assert_eq!(textes("Bon... fin"), ["Bon", "...", "fin"]);
        let js = decouper("Il vient. Paul aussi");
        assert!(js[0].debut_phrase && !js[1].debut_phrase && js[3].debut_phrase && !js[4].debut_phrase);
        // Contre-relecture : le point d'un titre ne finit pas la phrase.
        let js = decouper("J'ai vu M. Bah hier. Dr. Martin aussi");
        assert!(!js[6].debut_phrase && js[9].debut_phrase && !js[11].debut_phrase);
    }
}

//! Découpe d'un texte en phrases, séparateurs gardés : on corrige phrase par phrase et on
//! recolle à l'identique (recoller(decouper(t)) == t).

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phrase {
    /// La phrase, sans blanc autour.
    pub texte: String,
    /// Les blancs qui la suivent (espaces, sauts de ligne).
    pub separateur: String,
}

/// Abréviations suivies d'un point qui ne finissent pas une phrase.
const ABREVIATIONS: &[&str] = &["M", "MM", "Mme", "Mmes", "Mlle", "Mlles", "Dr", "Pr", "Me", "St", "Ste", "cf", "ex", "p", "n", "vol", "chap", "av", "bd", "env", "réf", "tél", "fig"];

/// Découpe après . ! ? … suivis d'un blanc, et à chaque saut de ligne. Des blancs en tête
/// donnent une première phrase vide.
pub fn decouper(texte: &str) -> Vec<Phrase> {
    let cs: Vec<(usize, char)> = texte.char_indices().collect();
    let n = cs.len();
    let pos = |k: usize| if k < n { cs[k].0 } else { texte.len() };
    let mut out = Vec::new();
    let mut i = 0;
    while i < n && cs[i].1.is_whitespace() {
        i += 1;
    }
    if i > 0 {
        out.push(Phrase { texte: String::new(), separateur: texte[..pos(i)].to_string() });
    }
    let mut debut = i;
    while i < n {
        if !cs[i].1.is_whitespace() {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && cs[j].1.is_whitespace() {
            j += 1;
        }
        let blanc = &texte[pos(i)..pos(j)];
        if j == n || blanc.contains('\n') || fin_de_phrase(&cs, debut, i) {
            out.push(Phrase { texte: texte[pos(debut)..pos(i)].to_string(), separateur: blanc.to_string() });
            debut = j;
        }
        i = j;
    }
    if debut < n {
        out.push(Phrase { texte: texte[pos(debut)..].to_string(), separateur: String::new() });
    }
    out
}

/// Recolle les phrases (et leurs séparateurs) telles quelles.
pub fn recoller(phrases: &[Phrase]) -> String {
    phrases.iter().map(|p| format!("{}{}", p.texte, p.separateur)).collect()
}

fn fin_de_phrase(cs: &[(usize, char)], debut: usize, i: usize) -> bool {
    let mut k = i;
    while k > debut && matches!(cs[k - 1].1, '»' | '"' | '”' | ')' | '’' | '\'') {
        k -= 1;
    }
    if k == debut {
        return false;
    }
    let c = cs[k - 1].1;
    if !matches!(c, '.' | '!' | '?' | '…') {
        return false;
    }
    if c == '.' && (k < 2 || cs[k - 2].1 != '.') {
        let mut m = k - 1;
        while m > debut && cs[m - 1].1.is_alphabetic() {
            m -= 1;
        }
        let mot: String = cs[m..k - 1].iter().map(|x| x.1).collect();
        let initiale = mot.chars().count() == 1 && mot.chars().all(char::is_uppercase);
        if initiale || ABREVIATIONS.contains(&mot.as_str()) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn textes(t: &str) -> Vec<String> {
        decouper(t).into_iter().map(|p| p.texte).collect()
    }

    #[test]
    fn recolle_a_l_identique() {
        for t in [
            "",
            "   ",
            "Bonjour.",
            "  Bonjour. Comment ça va ?  Bien !\n\nEt toi… oui  ",
            "Il pèse 3.5 kg. M. Dupont arrive.\r\nFin",
            "« Bonjour. » dit-il. Puis rien",
        ] {
            assert_eq!(recoller(&decouper(t)), t, "texte : {t:?}");
        }
    }

    #[test]
    fn coupe_sur_la_ponctuation_finale() {
        assert_eq!(textes("Bonjour. Comment ça va ? Bien !"), ["Bonjour.", "Comment ça va ?", "Bien !"]);
        let p = decouper("Un.  Deux");
        assert_eq!(p[0].separateur, "  ");
        assert_eq!(p[1].separateur, "");
    }

    #[test]
    fn ne_coupe_pas_les_abreviations_ni_les_nombres() {
        assert_eq!(textes("M. Dupont pèse 3.5 kg. Il part."), ["M. Dupont pèse 3.5 kg.", "Il part."]);
        assert_eq!(textes("J. Martin arrive"), ["J. Martin arrive"]);
    }

    #[test]
    fn coupe_aux_sauts_de_ligne() {
        assert_eq!(textes("une ligne\nune autre"), ["une ligne", "une autre"]);
        let p = decouper("  tête");
        assert_eq!(p[0], Phrase { texte: String::new(), separateur: "  ".into() });
    }
}

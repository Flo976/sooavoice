//! Taux d'erreur de mots (WER) pour le banc d'essai.
//!
//! Normalisation volontairement simple et documentée : minuscules, apostrophes
//! typographiques unifiées, ponctuation retirée, tirets et apostrophes traités comme
//! des séparateurs de mots. Les accents sont CONSERVÉS (une faute d'accent compte).

/// Normalise un texte en liste de mots comparables.
pub fn normalize(text: &str) -> Vec<String> {
    let lowered = text.to_lowercase();
    let mut cleaned = String::with_capacity(lowered.len());
    for c in lowered.chars() {
        match c {
            // séparateurs : apostrophes (droite et typographique), tirets
            '\'' | '’' | '‘' | '-' | '‐' | '–' | '—' => cleaned.push(' '),
            c if c.is_alphanumeric() => cleaned.push(c),
            c if c.is_whitespace() => cleaned.push(' '),
            // autre ponctuation supprimée
            _ => cleaned.push(' '),
        }
    }
    cleaned.split_whitespace().map(str::to_owned).collect()
}

/// Nombre d'erreurs (substitutions + insertions + suppressions) entre deux listes de mots.
pub fn word_errors(reference: &[String], hypothesis: &[String]) -> usize {
    let n = hypothesis.len();
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut cur = vec![0; n + 1];
    for (i, r) in reference.iter().enumerate() {
        cur[0] = i + 1;
        for (j, h) in hypothesis.iter().enumerate() {
            let sub = prev[j] + usize::from(r != h);
            cur[j + 1] = sub.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[n]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization() {
        assert_eq!(
            normalize("Peux-tu m’envoyer le devis ?"),
            vec!["peux", "tu", "m", "envoyer", "le", "devis"]
        );
    }

    #[test]
    fn errors() {
        let r = normalize("le chat est noir");
        assert_eq!(word_errors(&r, &normalize("le chat est noir")), 0);
        assert_eq!(word_errors(&r, &normalize("le chien est noir")), 1);
        assert_eq!(word_errors(&r, &normalize("le chat noir")), 1);
        assert_eq!(word_errors(&r, &normalize("le gros chat est noir")), 1);
    }
}

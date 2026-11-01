//! Taux d'erreur de mots (WER) pour le banc d'essai. Trois variantes :
//!
//! - `normalize` (WER « normalisé ») : minuscules, apostrophes typographiques unifiées,
//!   ponctuation retirée, tirets et apostrophes traités comme des séparateurs de mots. Les accents
//!   sont CONSERVÉS (une faute d'accent compte).
//! - `normalize_numbers` (WER « chiffres rapprochés », celui du verdict < 5 %) : comme ci-dessus,
//!   et en plus les nombres écrits en lettres deviennent des chiffres (« neuf heures » = « 9h »),
//!   les espaces de milliers sont retirés (« 3 500 » = « 3500 »), « heure(s) » = « h » et
//!   « % » = « pour cent ». Écrire 9h ou neuf heures n'est pas une erreur de dictée.
//! - `punct_tokens` (WER « avec ponctuation et casse ») : mots avec leur casse et signes de
//!   ponctuation comme mots à part ; mesure les points parasites (« Je pense que. Il faudrait »).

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

/// Sépare chiffres et lettres collés (« 9h30 » → « 9 h 30 ») et remplace « % » par « pour cent ».
fn split_digits_letters(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if c == '%' {
            out.push_str(" pour cent ");
            prev = Some(' ');
            continue;
        }
        if let Some(p) = prev
            && ((p.is_ascii_digit() && c.is_alphabetic()) || (p.is_alphabetic() && c.is_ascii_digit()))
        {
            out.push(' ');
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

/// Valeur d'un mot-nombre français (après découpage sur les tirets), ou None.
fn number_word(w: &str) -> Option<u64> {
    Some(match w {
        "zéro" => 0,
        "un" | "une" => 1,
        "deux" => 2,
        "trois" => 3,
        "quatre" => 4,
        "cinq" => 5,
        "six" => 6,
        "sept" => 7,
        "huit" => 8,
        "neuf" => 9,
        "dix" => 10,
        "onze" => 11,
        "douze" => 12,
        "treize" => 13,
        "quatorze" => 14,
        "quinze" => 15,
        "seize" => 16,
        "vingt" | "vingts" => 20,
        "trente" => 30,
        "quarante" => 40,
        "cinquante" => 50,
        "soixante" => 60,
        "cent" | "cents" => 100,
        "mille" => 1000,
        _ => return None,
    })
}

/// Comme `normalize`, avec les nombres rapprochés (voir l'en-tête du module).
pub fn normalize_numbers(text: &str) -> Vec<String> {
    let words = normalize(&split_digits_letters(text));
    // 1. Mots-nombres → chiffres (« quatre vingt dix » → 90, « deux mille » → 2000).
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        // « pour cent » (venu de « % ») reste tel quel.
        let pour_cent = words[i] == "cent" && out.last().is_some_and(|w| w == "pour");
        if pour_cent || number_word(&words[i]).is_none() {
            let w = match words[i].as_str() {
                "heure" | "heures" => "h".to_string(),
                other => other.to_string(),
            };
            out.push(w);
            i += 1;
            continue;
        }
        let (mut total, mut current) = (0u64, 0u64);
        let mut prev_word = "";
        while i < words.len() {
            let w = words[i].as_str();
            // « et » seulement entre deux mots-nombres (« vingt et un »).
            if w == "et" && !prev_word.is_empty() && words.get(i + 1).is_some_and(|n| number_word(n).is_some()) {
                i += 1;
                continue;
            }
            let Some(v) = number_word(w) else { break };
            match v {
                100 => current = current.max(1) * 100,
                1000 => {
                    total += current.max(1) * 1000;
                    current = 0;
                }
                20 if prev_word == "quatre" => current = current - 4 + 80,
                _ => current += v,
            }
            prev_word = w;
            i += 1;
        }
        out.push((total + current).to_string());
    }
    // 2. Espaces de milliers : « 3 500 » → « 3500 », « 1 234 567 » → « 1234567 ».
    let mut merged: Vec<String> = Vec::with_capacity(out.len());
    for w in out {
        let is_group = w.len() == 3 && w.bytes().all(|b| b.is_ascii_digit());
        if is_group
            && let Some(last) = merged.last_mut()
            && !last.is_empty()
            && last.bytes().all(|b| b.is_ascii_digit())
        {
            last.push_str(&w);
            continue;
        }
        merged.push(w);
    }
    merged
}

/// Mots avec leur casse, et signes de ponctuation (. , ; : ! ? …) comme mots à part.
/// Apostrophes typographiques unifiées ; tirets et apostrophes restent dans les mots.
pub fn punct_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let flush = |cur: &mut String, out: &mut Vec<String>| {
        if !cur.is_empty() {
            out.push(std::mem::take(cur));
        }
    };
    for c in text.chars() {
        match c {
            '’' | '‘' => cur.push('\''),
            c if c.is_whitespace() => flush(&mut cur, &mut out),
            '.' | ',' | ';' | ':' | '!' | '?' | '…' => {
                // « 2,5 » ou « 6.000 » : séparateur décimal, pas ponctuation.
                if (c == ',' || c == '.') && cur.chars().last().is_some_and(|p| p.is_ascii_digit()) {
                    cur.push(c);
                    continue;
                }
                flush(&mut cur, &mut out);
                out.push(c.to_string());
            }
            '«' | '»' | '"' | '(' | ')' => flush(&mut cur, &mut out),
            c => cur.push(c),
        }
    }
    flush(&mut cur, &mut out);
    // Un séparateur décimal en fin de mot était en fait une ponctuation (« 2024. »).
    let mut fixed = Vec::with_capacity(out.len());
    for t in out {
        if t.len() > 1 && (t.ends_with('.') || t.ends_with(',')) {
            let (a, b) = t.split_at(t.len() - 1);
            fixed.push(a.to_string());
            fixed.push(b.to_string());
        } else {
            fixed.push(t);
        }
    }
    fixed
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
    fn nombres_rapproches() {
        let n = |s: &str| normalize_numbers(s).join(" ");
        assert_eq!(n("à neuf heures précises"), "à 9 h précises");
        assert_eq!(n("à 9h précises"), "à 9 h précises");
        assert_eq!(n("3 500 euros"), "3500 euros");
        assert_eq!(n("trois mille cinq cents euros"), "3500 euros");
        assert_eq!(n("145 000 euros"), "145000 euros");
        assert_eq!(n("cent quarante-cinq mille"), "145000");
        assert_eq!(n("quatre-vingt-dix jours"), "90 jours");
        assert_eq!(n("soixante et onze"), "71");
        assert_eq!(n("14 %"), "14 pour cent");
        assert_eq!(n("quatorze pour cent"), "14 pour cent");
        assert_eq!(n("le 1er décembre 2027"), "le 1 er décembre 2027");
        // « un » / « une » deviennent 1 des deux côtés : la comparaison reste juste.
        assert_eq!(n("une réunion et un point"), "1 réunion et 1 point");
        let r = normalize_numbers("Rendez-vous à neuf heures, 3 500 euros");
        assert_eq!(word_errors(&r, &normalize_numbers("Rendez-vous à 9h, trois mille cinq cents euros")), 0);
    }

    #[test]
    fn ponctuation_et_casse() {
        assert_eq!(punct_tokens("Je pense que. Il faudrait…"), vec!["Je", "pense", "que", ".", "Il", "faudrait", "…"]);
        assert_eq!(punct_tokens("l’été, 2,5 % en 2024."), vec!["l'été", ",", "2,5", "%", "en", "2024", "."]);
        let r = punct_tokens("Je pense qu'il faudrait partir.");
        let h = punct_tokens("Je pense que. Il faudrait partir.");
        assert!(word_errors(&r, &h) >= 2);
        assert_eq!(word_errors(&r, &punct_tokens("Je pense qu'il faudrait partir.")), 0);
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

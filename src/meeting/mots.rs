//! « Mots à vérifier », après une réunion : la liste facultative des noms dont Sooavoice doute, la
//! correction du compte rendu, et ce qui en est retenu pour la suite (conception :
//! docs/superpowers/specs/2026-12-29-interface-design.md, partie 6).
//!
//! - [`trouver`] : les mots douteux d'un compte rendu (pur ; le dictionnaire est un paramètre) ;
//! - [`regle_permise`], [`Lexique::retenable`] : ce qui peut être appris sans gêner la dictée ;
//! - [`Verification`] : l'étape en cours (liste, son gardé un moment, décisions). L'App ne fait que
//!   lui passer les [`ActionMots`] et jouer le son qu'elle demande.
//!
//! Le journal ne contient que des nombres, jamais un mot.

use crate::vocab::is_word_char;
use std::ops::Range;

// ======================================================================= mots d'un texte

/// Un mot du texte : sans élision (« l'Ikopa » → « Ikopa ») ni ponctuation de bord.
#[derive(Debug, Clone, PartialEq)]
struct Jeton<'a> {
    texte: &'a str,
    place: Range<usize>,
    /// Premier mot d'une phrase : sa majuscule ne dit rien.
    debut_phrase: bool,
    /// Séparé du mot précédent par des espaces seulement.
    lie: bool,
}

const ELISIONS: &[&str] = &["l", "d", "j", "m", "n", "s", "t", "c", "qu", "jusqu", "lorsqu", "puisqu", "quoiqu"];
/// Abréviations dont le point ne finit pas la phrase (« M. Roze »).
const TITRES: &[&str] = &["m", "mr", "mm", "mme", "mlle", "dr", "me", "pr", "st", "ste"];

fn est_fin_de_phrase(entre: &str, precedent: &str) -> bool {
    if entre.contains(['!', '?', '…', ':', '\n']) {
        return true;
    }
    let abreviation = entre.starts_with('.') && TITRES.contains(&precedent.to_lowercase().as_str());
    entre.contains('.') && !abreviation
}

fn jetons(texte: &str) -> Vec<Jeton<'_>> {
    let mut out: Vec<Jeton<'_>> = Vec::new();
    let mut fin_precedente = 0;
    let mut it = texte.char_indices().peekable();
    while let Some((debut, c)) = it.next() {
        if !is_word_char(c) {
            continue;
        }
        let mut fin = debut + c.len_utf8();
        while let Some(&(i, c)) = it.peek() {
            if !is_word_char(c) {
                break;
            }
            fin = i + c.len_utf8();
            it.next();
        }
        // Tirets et apostrophes de bord, puis élisions.
        let brut = &texte[debut..fin];
        let sans = brut.trim_start_matches(|c: char| !c.is_alphanumeric());
        let mut d = fin - sans.len();
        let f = d + sans.trim_end_matches(|c: char| !c.is_alphanumeric()).len();
        if d >= f {
            continue;
        }
        let mut elide = false;
        while let Some(i) = texte[d..f].find(['\'', '’']) {
            if !ELISIONS.contains(&texte[d..d + i].to_lowercase().as_str()) {
                break;
            }
            d += i + texte[d + i..].chars().next().map_or(1, char::len_utf8);
            elide = true;
        }
        if d >= f {
            continue;
        }
        let entre = &texte[fin_precedente..debut];
        let precedent = out.last();
        out.push(Jeton {
            texte: &texte[d..f],
            place: d..f,
            debut_phrase: !elide && precedent.is_none_or(|p| est_fin_de_phrase(entre, p.texte)),
            lie: precedent.is_some() && !elide && !entre.is_empty() && entre.chars().all(|c| c.is_whitespace() && c != '\n'),
        });
        // Fin du mot brut, tirets et apostrophes de bord compris : « Kervadec' Nord » n'est pas lié.
        fin_precedente = f;
    }
    out
}

/// Endroits où `entendu` (un ou plusieurs mots) apparaît en mots entiers, sans chevauchement.
/// `exact` : même casse aussi.
pub(super) fn occurrences(texte: &str, entendu: &str, exact: bool) -> Vec<Range<usize>> {
    let cherches: Vec<&str> = entendu.split_whitespace().collect();
    if cherches.is_empty() {
        return Vec::new();
    }
    let pareil = |a: &str, b: &str| a == b || (!exact && a.to_lowercase() == b.to_lowercase());
    let js = jetons(texte);
    let mut out = Vec::new();
    let mut i = 0;
    while i + cherches.len() <= js.len() {
        let w = &js[i..i + cherches.len()];
        if w.iter().zip(&cherches).enumerate().all(|(k, (j, c))| pareil(j.texte, c) && (k == 0 || j.lie)) {
            out.push(w[0].place.start..w[w.len() - 1].place.end);
            i += cherches.len();
        } else {
            i += 1;
        }
    }
    out
}

fn majuscule(s: &str) -> bool {
    s.chars().next().is_some_and(char::is_uppercase)
}

fn tout_en_capitales(s: &str) -> bool {
    s.chars().filter(|c| c.is_alphabetic()).count() > 1 && s.chars().all(|c| !c.is_lowercase())
}

/// La bonne forme, dans la casse de ce qui était écrit à cet endroit.
fn selon_casse(vu: &str, entendu: &str, bon: &str) -> String {
    if vu != entendu && tout_en_capitales(vu) && !tout_en_capitales(entendu) {
        bon.to_uppercase()
    } else if vu != entendu && majuscule(vu) && !majuscule(bon) {
        crate::vocab::upper_first(bon)
    } else {
        bon.to_string()
    }
}

/// Remplace `entendu` partout, en mots entiers, en suivant la casse. Renvoie le nombre de passages.
/// (`vocab::apply_replacements` ignore la casse : il ne convient pas à un compte rendu.)
pub(super) fn remplacer_partout(texte: &str, entendu: &str, bon: &str) -> (String, usize) {
    let places = occurrences(texte, entendu, false);
    let mut out = String::with_capacity(texte.len());
    let mut i = 0;
    for p in &places {
        out.push_str(&texte[i..p.start]);
        out.push_str(&selon_casse(&texte[p.clone()], entendu, bon));
        i = p.end;
    }
    out.push_str(&texte[i..]);
    (out, places.len())
}

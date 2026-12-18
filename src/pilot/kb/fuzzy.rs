//! Correspondance floue entre un nom dit (transcrit par Whisper) et les noms connus de la base.
//!
//! Tout est comparé normalisé (`voicecmd::normalize` : minuscules, sans accents ni ponctuation).
//! Barème (1 = identique) :
//! - identique : 1,0 ; identique sans espaces (« vs code » ~ « vscode ») : 0,98 ; mêmes mots dans
//!   un autre ordre (« google docs » ~ « docs google ») : 0,95 ;
//! - mots entiers en tête du nom (« affinity » ~ « affinity photo ») ou suite de mots entiers du
//!   nom (« acrobat » ~ « adobe acrobat »), seulement si le nom dit couvre au moins la moitié des
//!   lettres du nom connu (« star » ne désigne pas « Star Wars Outlaws ») : 0,8 à 0,95 ;
//! - distance d'édition faible, même première lettre, noms assez longs : 0,85 (une lettre, noms
//!   de 6 lettres et plus, « affiniti » ~ « affinity »), 0,8 (deux lettres, noms de 9 lettres et
//!   plus). À 5 lettres, seulement une lettre en plus ou en moins à la fin (« malte » ~ « malt ») :
//!   « point » n'est pas « paint », « canal » n'est pas « canva », « slack » n'est pas « stack ».
//!
//! Le seuil (`[pilot] seuil_correspondance`, 0,8 par défaut) et la règle d'ambiguïté de
//! `Index::resolve` font le reste : dans le doute, rien n'est lancé (recherche Google).

/// Score de ressemblance entre le nom dit `q` et un nom connu `k`, tous deux normalisés.
pub fn score(q: &str, k: &str) -> f64 {
    if q.is_empty() || k.is_empty() {
        return 0.0;
    }
    if q == k {
        return 1.0;
    }
    let qc: String = q.chars().filter(|c| *c != ' ').collect();
    let kc: String = k.chars().filter(|c| *c != ' ').collect();
    if qc == kc {
        return 0.98;
    }
    let qw: Vec<&str> = q.split(' ').collect();
    let kw: Vec<&str> = k.split(' ').collect();
    if qw.len() > 1 && qw.len() == kw.len() {
        let mut a = qw.clone();
        let mut b = kw.clone();
        a.sort_unstable();
        b.sort_unstable();
        if a == b {
            return 0.95;
        }
    }
    let qlen = qc.chars().count();
    let klen = kc.chars().count();
    let mut best: f64 = 0.0;
    if qlen >= 3 && qw.len() < kw.len() {
        let coverage = qlen as f64 / klen as f64;
        if coverage >= 0.5 {
            if kw.starts_with(&qw) {
                best = best.max(0.8 + 0.15 * coverage);
            } else if kw.windows(qw.len()).any(|w| w == qw.as_slice()) {
                best = best.max(0.78 + 0.15 * coverage);
            }
        }
    }
    if qlen >= 4 && qc.chars().next() == kc.chars().next() {
        let longest = qlen.max(klen);
        // À 5 lettres : une lettre ajoutée ou retirée en fin de mot seulement.
        let end_only = longest == 5 && (qc.starts_with(kc.as_str()) || kc.starts_with(qc.as_str()));
        let allowed = if longest >= 9 {
            2
        } else if longest >= 6 || end_only {
            1
        } else {
            0
        };
        if allowed > 0 && qlen.abs_diff(klen) <= allowed {
            let d = levenshtein(&qc, &kc);
            if d <= allowed {
                best = best.max(0.9 - 0.05 * d as f64);
            }
        }
    }
    best
}

/// Distance d'édition (insertions, suppressions, substitutions), par caractères.
pub fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() {
        return b.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Mots qui ne font pas partie du nom d'une application (versions, architecture).
fn is_version_word(w: &str) -> bool {
    w.chars().all(|c| c.is_ascii_digit())
        || matches!(w, "x64" | "x86" | "64" | "32" | "bit" | "bits" | "beta" | "preview")
        || (w.len() >= 2 && w.starts_with('v') && w[1..].chars().all(|c| c.is_ascii_digit()))
}

/// Noms de correspondance (normalisés) d'un nom affiché : le nom, le nom sans parenthèses, le
/// nom sans numéro de version final (« Affinity Photo 2 » → « affinity photo »).
pub fn name_keys(display: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    let mut push = |k: String| {
        if !k.is_empty() && !keys.contains(&k) {
            keys.push(k);
        }
    };
    let full = crate::voicecmd::normalize(display);
    push(full);
    // Sans le texte entre parenthèses (« Zoom (64 bits) »).
    let mut bare = String::new();
    let mut depth = 0u32;
    for c in display.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => bare.push(c),
            _ => {}
        }
    }
    let bare = crate::voicecmd::normalize(&bare);
    push(bare.clone());
    let mut words: Vec<&str> = bare.split(' ').filter(|w| !w.is_empty()).collect();
    while words.len() > 1 && words.last().is_some_and(|w| is_version_word(w)) {
        words.pop();
    }
    push(words.join(" "));
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_d_edition() {
        assert_eq!(levenshtein("malte", "malt"), 1);
        assert_eq!(levenshtein("", "abc"), 3);
        assert_eq!(levenshtein("chat", "chut"), 1);
        assert_eq!(levenshtein("éte", "ete"), 1);
        assert_eq!(levenshtein("kitten", "sitting"), 3);
    }

    #[test]
    fn scores() {
        assert_eq!(score("malt", "malt"), 1.0);
        assert_eq!(score("vs code", "vscode"), 0.98);
        assert_eq!(score("google docs", "docs google"), 0.95);
        // Transcription : « Malte » pour « Malt », « Vintedd »…
        assert!(score("malte", "malt") >= 0.85);
        assert!(score("affiniti", "affinity") >= 0.85);
        // Mots entiers en tête, au moins la moitié du nom.
        assert!(score("affinity", "affinity photo") >= 0.85);
        assert!(score("acrobat", "adobe acrobat") >= 0.8);
        // Trop partiel : jamais « Star Wars Outlaws » pour « star ».
        assert!(score("star", "star wars outlaws") < 0.8);
        assert!(score("microsoft", "microsoft edge webview runtime") < 0.8);
        // Mots courts : pas de flou (« paint » / « point », « word » / « ward »), sauf une lettre
        // en fin de mot à 5 lettres (« malte » / « malt »).
        assert_eq!(score("word", "ward"), 0.0);
        assert!(score("point", "paint") < 0.8);
        assert!(score("canal", "canva") < 0.8);
        assert!(score("slack", "stack") < 0.8);
        assert!(score("canva", "canvas") >= 0.85);
        assert!(score("note", "notion") < 0.8);
        // Première lettre différente : pas de flou.
        assert_eq!(score("steam", "teams"), 0.0);
        assert_eq!(score("", "x"), 0.0);
        // Sous-chaîne d'un mot : rien (« photo » dans « photoshop »).
        assert_eq!(score("photo", "photoshop"), 0.0);
    }

    #[test]
    fn noms_de_correspondance() {
        assert_eq!(name_keys("Affinity Photo 2"), vec!["affinity photo 2".to_string(), "affinity photo".into()]);
        assert_eq!(name_keys("Zoom (64 bits)"), vec!["zoom 64 bits".to_string(), "zoom".into()]);
        assert_eq!(name_keys("Notepad++"), vec!["notepad".to_string()]);
        assert_eq!(name_keys("7-Zip"), vec!["7 zip".to_string()]);
        assert!(name_keys("").is_empty());
    }
}

//! Phrases d'apprentissage du pilote (pures, testées sans base) :
//! - « Retiens : mon CRM, c'est app.exemple.fr », « Retiens que mon CRM c'est app.exemple.fr »,
//!   « Retiens : développeur, c'est le profil Dexyu » → alias ;
//! - « Oublie mon CRM » → alias supprimé.
//!
//! La cible (Y) est résolue par le pilote avec la base (`quick::learn_target`) : adresse, appli,
//! dossier ou site connus, ou profil Chrome. Rien n'est appris si Y est introuvable.

use crate::voicecmd::normalize;

/// Ordre d'apprentissage reconnu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LearnOrder {
    /// Ajoute (ou remplace) l'alias `name` → `value`.
    Remember {
        /// Nom tel que dit (« mon CRM »).
        name: String,
        /// Clé normalisée (« crm »).
        key: String,
        /// Cible telle que dite (« app.exemple.fr », « le profil Dexyu »).
        value: String,
    },
    /// Supprime l'alias.
    Forget { name: String, key: String },
}

/// Mots retirés en tête d'un nom d'alias : « mon CRM » et « le CRM » sont « crm » (« ouvre mon
/// CRM » retire aussi le possessif).
const ALIAS_FILLERS: &[&str] = &["le", "la", "les", "l", "mon", "ma", "mes", "un", "une", "notre", "nos", "ton", "ta", "tes"];

/// Clé d'alias : nom normalisé sans article ni possessif en tête.
pub fn alias_key(spoken: &str) -> String {
    let n = normalize(spoken);
    let mut words: Vec<&str> = n.split(' ').filter(|w| !w.is_empty()).collect();
    while words.len() > 1 && ALIAS_FILLERS.contains(&words[0]) {
        words.remove(0);
    }
    words.join(" ")
}

/// Mots de la phrase d'origine (suites de lettres et chiffres) avec leur position, normalisés.
fn tokens(original: &str) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut push = |s: usize, e: usize, out: &mut Vec<(String, usize, usize)>| {
        for w in normalize(&original[s..e]).split(' ').filter(|w| !w.is_empty()) {
            out.push((w.to_string(), s, e));
        }
    };
    for (i, c) in original.char_indices() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                push(s, i, &mut out);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        push(s, original.len(), &mut out);
    }
    out
}

/// Texte d'origine couvert par les mots `toks` (avec ce qui les sépare : « app.exemple.fr »).
fn span(original: &str, toks: &[(String, usize, usize)]) -> String {
    match (toks.first(), toks.last()) {
        (Some(a), Some(b)) => original[a.1..b.2].trim().to_string(),
        _ => String::new(),
    }
}

/// Verbes d'apprentissage en tête de phrase (mots normalisés).
const REMEMBER: &[&[&str]] = &[&["retiens"], &["retenir"], &["retient"], &["memorise"], &["memoriser"], &["souviens", "toi"], &["rappelle", "toi"]];
const FORGET: &[&[&str]] = &[&["oublie"], &["oublier"], &["oublies"]];
/// Mots après le verbe ignorés (« retiens bien que… »).
const REMEMBER_FILLERS: &[&str] = &["bien", "que", "qu", "ceci", "cela", "ca", "de", "d"];
/// Séparateurs entre le nom et la cible : « c'est », « correspond à », « veut dire », « égale ».
const SEPARATORS: &[&[&str]] = &[&["c", "est"], &["cest"], &["correspond", "a"], &["veut", "dire"], &["egale"], &["egal"], &["signifie"]];

/// Longueurs maximales (mots) d'un nom et d'une cible : au-delà, c'est une tâche, pas un alias.
const MAX_NAME_WORDS: usize = 6;
const MAX_VALUE_WORDS: usize = 8;

fn starts_with(words: &[(String, usize, usize)], seq: &[&str]) -> bool {
    words.len() >= seq.len() && words.iter().zip(seq).all(|(w, s)| w.0 == *s)
}

/// Phrase d'apprentissage, si la phrase ENTIÈRE en est une.
pub fn parse(text: &str) -> Option<LearnOrder> {
    let toks = tokens(text);
    if toks.is_empty() {
        return None;
    }
    if let Some(verb) = FORGET.iter().find(|v| starts_with(&toks, v)) {
        let mut rest = &toks[verb.len()..];
        // « oublie l'alias X ».
        while rest.first().is_some_and(|t| matches!(t.0.as_str(), "l" | "alias" | "le" | "nom")) && rest.len() > 1 {
            rest = &rest[1..];
        }
        if rest.is_empty() || rest.len() > MAX_NAME_WORDS {
            return None;
        }
        let name = span(text, rest);
        let key = alias_key(&name);
        if key.is_empty() {
            return None;
        }
        return Some(LearnOrder::Forget { name, key });
    }
    let verb = REMEMBER.iter().find(|v| starts_with(&toks, v))?;
    let mut rest = &toks[verb.len()..];
    while rest.first().is_some_and(|t| REMEMBER_FILLERS.contains(&t.0.as_str())) {
        rest = &rest[1..];
    }
    // Premier séparateur après au moins un mot de nom.
    let (at, sep_len) = (1..rest.len()).find_map(|i| SEPARATORS.iter().find(|s| starts_with(&rest[i..], s)).map(|s| (i, s.len())))?;
    let name_toks = &rest[..at];
    let value_toks = &rest[at + sep_len..];
    if value_toks.is_empty() || name_toks.len() > MAX_NAME_WORDS || value_toks.len() > MAX_VALUE_WORDS {
        return None;
    }
    let name = span(text, name_toks);
    let value = span(text, value_toks);
    let key = alias_key(&name);
    if key.is_empty() || value.is_empty() {
        return None;
    }
    Some(LearnOrder::Remember { name, key, value })
}

/// Bulle de confirmation (« Retenu : mon CRM → app.exemple.fr »).
pub fn remembered_message(name: &str, label: &str) -> String {
    format!("Retenu : {name} → {label}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remember(t: &str) -> Option<(String, String, String)> {
        match parse(t)? {
            LearnOrder::Remember { name, key, value } => Some((name, key, value)),
            _ => None,
        }
    }

    #[test]
    fn phrases_retiens() {
        assert_eq!(
            remember("Retiens : mon CRM, c'est app.exemple.fr"),
            Some(("mon CRM".into(), "crm".into(), "app.exemple.fr".into()))
        );
        assert_eq!(
            remember("Retiens que mon CRM c'est app.exemple.fr."),
            Some(("mon CRM".into(), "crm".into(), "app.exemple.fr".into()))
        );
        assert_eq!(
            remember("retiens : développeur, c’est le profil Dexyu"),
            Some(("développeur".into(), "developpeur".into(), "le profil Dexyu".into()))
        );
        assert_eq!(
            remember("Souviens-toi que la compta, c'est le dossier Factures"),
            Some(("la compta".into(), "compta".into(), "le dossier Factures".into()))
        );
        assert_eq!(remember("Mémorise : Musique correspond à Spotify"), Some(("Musique".into(), "musique".into(), "Spotify".into())));
        // Pas un ordre d'apprentissage.
        for t in [
            "Retiens ça",
            "Retiens : c'est important",
            "Retiens mon CRM",
            "Ouvre mon CRM, c'est urgent",
            "Retiens que le rendez-vous de demain avec le client de Lyon à dix heures c'est important",
            "",
        ] {
            assert_eq!(parse(t), None, "« {t} »");
        }
    }

    #[test]
    fn phrases_oublie() {
        assert_eq!(parse("Oublie mon CRM."), Some(LearnOrder::Forget { name: "mon CRM".into(), key: "crm".into() }));
        assert_eq!(parse("Oublie l'alias développeur"), Some(LearnOrder::Forget { name: "développeur".into(), key: "developpeur".into() }));
        assert_eq!(parse("Oublie"), None);
        assert_eq!(parse("Oublie tout ce que je t'ai dit hier soir sur le projet"), None);
    }

    #[test]
    fn cles_d_alias() {
        assert_eq!(alias_key("Mon CRM"), "crm");
        assert_eq!(alias_key("le"), "le");
        assert_eq!(alias_key("  "), "");
        assert_eq!(alias_key("L'Équipe"), "equipe");
        assert_eq!(remembered_message("mon CRM", "app.exemple.fr"), "Retenu : mon CRM → app.exemple.fr");
    }
}

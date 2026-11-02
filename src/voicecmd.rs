//! Commandes vocales : reconnaissance de « Sooa colle », « Sooaclean » et « Sooaclean full » dans
//! un segment transcrit.
//!
//! Un segment n'est une commande que s'il ne contient QUE la commande (prononcée seule, entre deux
//! pauses ; ponctuation, casse et accents ignorés). Une phrase normale qui contient « colle »,
//! « Sooatek »… n'est jamais une commande : on préfère rater une commande (elle est alors tapée
//! telle quelle, visible et effaçable) que coller par surprise au milieu d'une dictée.
//!
//! Méthode : normalisation (minuscules, sans accents, ponctuation → espaces), au plus 3 mots, puis
//! forme compacte (sans espaces) = <appel> + <verbe>, où :
//! - <verbe> est une transcription connue de « colle » (colle, colles, col, coll, cole, kolle…) ;
//! - <appel> est une transcription connue de « Sooa » (sooa, soa, soua, swa, sowa, soha…), ou à
//!   une lettre près (distance d'édition 1) d'une transcription connue, s'il commence par « s », a
//!   au moins 3 lettres et n'est pas un mot français courant (« soi », « son », « sous »…).
//!
//! S'y ajoutent les variantes de `config.toml` (`[commands] paste_variants`), comparées à
//! l'identique après normalisation.
//!
//! « Sooaclean » / « Sooaclean full » (`CleanCommand`) : même méthode, au plus 4 mots, forme
//! compacte = <appel> + <clean> [+ <full>], où <clean> est une transcription connue de « clean »
//! (clean, cline, clin, kleen…) et <full> de « full » (full, ful, foule, fool…). « client » n'est
//! accepté qu'avec un appel EXACT (sooa, soa, swa…, jamais à une lettre près) : « Sooa client »
//! oui, « Sooi client » non. Variantes de la configuration : `clean_variants`, `clean_all_variants`.

use serde::{Deserialize, Serialize};

/// Commande vocale reconnue, sous une forme transportable : c'est ce que le relais vers une autre
/// machine devra transmettre (docs/NOTES-MODULES.md, « Sooaclean et le relais »).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// « Sooa colle » : Ctrl+V.
    Paste,
    /// « Sooaclean » : efface les `words` derniers mots tapés par Sooavoice.
    Clean { words: u32 },
    /// « Sooaclean full » : efface tout ce que Sooavoice a tapé dans le contexte courant.
    CleanAll,
}

/// Transcriptions connues de « Sooa » (forme compacte, normalisée).
const CALL_FORMS: &[&str] = &["sooa", "soa", "soua", "swa", "sowa", "soha", "sooha", "soah", "sooah", "zooa", "zoa"];

/// Transcriptions connues de « colle » (dernier élément de la forme compacte).
const VERB_FORMS: &[&str] = &["colle", "colles", "coll", "col", "cole", "coles", "kolle", "kole", "kol"];

/// Mots français (ou fréquents dans les transcriptions) à une lettre d'un appel connu, qui ne
/// doivent jamais être pris pour « Sooa » : « Sa colle. », « Son col. », « Soi, colle… ».
const CALL_STOPWORDS: &[&str] = &[
    "sa", "ca", "se", "si", "so", "soi", "soit", "son", "sol", "sot", "sou", "sous", "sur", "sus", "sea", "spa",
    "ska", "sma", "sna", "sla", "seau", "saut", "sale", "sera", "serai", "sofa", "soja", "soda", "sosa", "soap",
    "sona", "sora", "sola", "soya", "swap", "swat", "sway", "sows", "zoo", "zoe", "zola", "zora", "soif", "sioa",
];

/// Transcriptions connues de « clean » (Whisper en français).
const CLEAN_FORMS: &[&str] = &[
    "clean", "cleane", "cleen", "cleans", "clin", "clins", "cline", "clines", "kleen", "klean", "klin", "kline", "clyne",
];
/// « client » : accepté seulement avec un appel exact (risque de confusion avec une vraie phrase).
const CLIENT_FORMS: &[&str] = &["client"];
/// Transcriptions connues de « full ».
const FULL_FORMS: &[&str] = &["full", "ful", "fulle", "foule", "fool", "foul"];

/// Au-delà, ce n'est pas une commande seule (« So a colle » = 3 mots).
const MAX_WORDS: usize = 3;
/// « Sou a clean full » = 4 mots.
const CLEAN_MAX_WORDS: usize = 4;
const CLEAN_MAX_COMPACT_CHARS: usize = 20;
/// Longueur maximale de la forme compacte (évite tout calcul sur une longue phrase).
const MAX_COMPACT_CHARS: usize = 16;

/// Reconnaisseur de la commande « Sooa colle » (variantes de la configuration comprises).
#[derive(Debug, Clone, Default)]
pub struct PasteCommand {
    /// Variantes supplémentaires, en forme compacte normalisée.
    extra: Vec<String>,
}

impl PasteCommand {
    /// `extra_variants` : phrases supplémentaires de `config.toml` (ex. « Sois colle »).
    pub fn new(extra_variants: &[String]) -> Self {
        let mut extra: Vec<String> = extra_variants
            .iter()
            .map(|v| compact(&normalize(v)))
            .filter(|c| !c.is_empty())
            .collect();
        extra.sort();
        extra.dedup();
        Self { extra }
    }

    /// Vrai si le segment entier est la commande « Sooa colle ».
    pub fn matches(&self, text: &str) -> bool {
        let norm = normalize(text);
        let words = norm.split(' ').filter(|w| !w.is_empty()).count();
        if words == 0 || words > MAX_WORDS {
            return false;
        }
        let c = compact(&norm);
        if c.chars().count() > MAX_COMPACT_CHARS {
            return false;
        }
        if self.extra.iter().any(|e| *e == c) {
            return true;
        }
        VERB_FORMS
            .iter()
            .filter_map(|v| c.strip_suffix(v))
            .any(call_ok)
    }
}

/// Forme de « Sooaclean » reconnue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanKind {
    /// « Sooaclean » : les N derniers mots.
    Words,
    /// « Sooaclean full » : tout ce que Sooavoice a tapé dans le contexte courant.
    All,
}

/// Reconnaisseur de « Sooaclean » et « Sooaclean full » (variantes de la configuration comprises).
#[derive(Debug, Clone, Default)]
pub struct CleanCommand {
    extra_words: Vec<String>,
    extra_all: Vec<String>,
}

impl CleanCommand {
    pub fn new(words_variants: &[String], all_variants: &[String]) -> Self {
        let prep = |v: &[String]| {
            let mut out: Vec<String> =
                v.iter().map(|x| compact(&normalize(x))).filter(|c| !c.is_empty()).collect();
            out.sort();
            out.dedup();
            out
        };
        Self { extra_words: prep(words_variants), extra_all: prep(all_variants) }
    }

    /// `Some` si le segment entier est « Sooaclean » ou « Sooaclean full ». En cas de doute : `None`
    /// (le texte est alors tapé tel quel, visible et effaçable à la main).
    pub fn matches(&self, text: &str) -> Option<CleanKind> {
        let norm = normalize(text);
        let words = norm.split(' ').filter(|w| !w.is_empty()).count();
        if words == 0 || words > CLEAN_MAX_WORDS {
            return None;
        }
        let c = compact(&norm);
        if c.chars().count() > CLEAN_MAX_COMPACT_CHARS {
            return None;
        }
        // Variantes de la configuration d'abord (« full » avant « mots » : plus spécifique).
        if self.extra_all.iter().any(|e| *e == c) {
            return Some(CleanKind::All);
        }
        if self.extra_words.iter().any(|e| *e == c) {
            return Some(CleanKind::Words);
        }
        let full_rest = FULL_FORMS.iter().filter_map(|f| c.strip_suffix(f)).map(|r| (r, CleanKind::All));
        for (rest, kind) in full_rest.chain(std::iter::once((c.as_str(), CleanKind::Words))) {
            if CLEAN_FORMS.iter().filter_map(|v| rest.strip_suffix(v)).any(call_ok) {
                return Some(kind);
            }
            if CLIENT_FORMS.iter().filter_map(|v| rest.strip_suffix(v)).any(|call| CALL_FORMS.contains(&call)) {
                return Some(kind);
            }
        }
        None
    }
}

/// L'« appel » (ce qui précède le verbe, forme compacte) est-il une transcription de « Sooa » ?
fn call_ok(call: &str) -> bool {
    if call.is_empty() {
        return false;
    }
    if CALL_FORMS.contains(&call) {
        return true;
    }
    if CALL_STOPWORDS.contains(&call) {
        return false;
    }
    let n = call.chars().count();
    (3..=6).contains(&n) && call.starts_with('s') && CALL_FORMS.iter().any(|f| levenshtein(call, f) <= 1)
}

/// Minuscules, sans accents (é → e, œ → oe…), tout ce qui n'est ni lettre ni chiffre → espace,
/// espaces fusionnés.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = true;
    for ch in text.chars().flat_map(char::to_lowercase) {
        let folded = fold_accent(ch);
        for c in folded.chars() {
            if c.is_alphanumeric() {
                out.push(c);
                space = false;
            } else if !space {
                out.push(' ');
                space = true;
            }
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Forme compacte : sans espaces (« so a colle » → « soacolle »).
fn compact(norm: &str) -> String {
    norm.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Lettres latines accentuées courantes → lettre de base (minuscules).
fn fold_accent(c: char) -> std::borrow::Cow<'static, str> {
    use std::borrow::Cow;
    let base = match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        'œ' => return Cow::Borrowed("oe"),
        'æ' => return Cow::Borrowed("ae"),
        c => return Cow::Owned(c.to_string()),
    };
    Cow::Owned(base.to_string())
}

/// Distance d'édition (Levenshtein) sur les caractères ; chaînes courtes uniquement.
fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != cb);
            cur[j + 1] = sub.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd() -> PasteCommand {
        PasteCommand::new(&[])
    }

    #[test]
    fn normalisation() {
        assert_eq!(normalize("  Sooa, COLLE ! "), "sooa colle");
        assert_eq!(normalize("Sooà-collé…"), "sooa colle");
        assert_eq!(normalize("Œuvre"), "oeuvre");
        assert_eq!(normalize("« »"), "");
    }

    #[test]
    fn distance() {
        assert_eq!(levenshtein("soa", "soa"), 0);
        assert_eq!(levenshtein("sooa", "soa"), 1);
        assert_eq!(levenshtein("soia", "soa"), 1);
        assert_eq!(levenshtein("abc", ""), 3);
    }

    #[test]
    fn vrais_positifs() {
        let c = cmd();
        for t in [
            "Sooa colle",
            "Sooa colle.",
            "Sooa, colle.",
            "sooa colle",
            "SOOA COLLE !",
            "Soa colle.",
            "Sou a colle.",
            "Swa colle.",
            "So a colle.",
            "Sooa colle…",
            " Sooa  colle . ",
            "Sooà collé.",
            "Soacolle.",
            "Sooa-colle.",
            "Soua colle.",
            "Sowa colle.",
            "Sooa colles.",
            "Sooa col.",
            "Sooa, colle !",
            "Swa, colle.",
            "Soha colle.",
            // À une lettre d'une transcription connue (commence par « s », pas un mot courant).
            "Sooia colle.",
            "Shoa colle.",
            "Soaa colle.",
        ] {
            assert!(c.matches(t), "devrait être la commande : {t:?}");
        }
    }

    #[test]
    fn faux_positifs_phrases_normales() {
        let c = cmd();
        for t in [
            // Phrases contenant « colle ».
            "Colle.",
            "colle",
            "Je colle le texte ici.",
            "Colle-le dans le document.",
            "La colle est sèche.",
            "Ça colle.",
            "Ça colle bien.",
            "Sa colle.",
            "Sa colle est sèche.",
            "Ce colle.",
            "Si, colle.",
            "Ça ne colle pas.",
            "Il colle.",
            "Elle colle.",
            "Tu colles ?",
            "On colle.",
            "Son col.",
            "Sous colle.",
            "Soit, colle.",
            "Soi colle.",
            "Sol colle.",
            "Sur colle.",
            "Super colle.",
            "Scotch colle.",
            "Sooa, colle ça ici.",
            "Sooa colle le texte.",
            "Alors Sooa colle.",
            "Euh, Sooa, colle.",
            "Coller.",
            "Collé.",
            "École.",
            "Sooa collègue.",
            "Sooa collabore.",
            // Sooatek et noms proches.
            "Sooatek.",
            "Sooatek colle.",
            "Chez Sooatek, on colle les étiquettes.",
            "Sooatek, colle.",
            "Sooa.",
            "Sooa",
            "Soa.",
            "Sooa tech.",
            "Sooavoice colle.",
            "Swann colle.",
            "Sauf colle.",
            "Sofa colle.",
            "Soja colle.",
            "Zoo colle.",
            "Zola colle.",
            // Divers.
            "",
            "   ",
            ".",
            "…",
            "Merci.",
            "Bonjour à tous.",
            "Sous-titres réalisés par la communauté d'Amara.org",
        ] {
            assert!(!c.matches(t), "ne doit PAS être la commande : {t:?}");
        }
    }

    #[test]
    fn variantes_de_la_configuration() {
        let c = PasteCommand::new(&["Sois colle".into(), "  ".into(), "Zwa, colle !".into()]);
        assert!(c.matches("Sois colle."));
        assert!(c.matches("sois, colle"));
        assert!(c.matches("Zwa colle"));
        assert!(!c.matches("Sois"));
        assert!(!c.matches("Sois colle le texte."));
        // Une variante vide n'a pas d'effet.
        assert!(!c.matches(""));
        // Sans variantes supplémentaires, « Sois colle » n'est pas reconnu (« soi » est un mot).
        assert!(!cmd().matches("Sois colle."));
    }

    #[test]
    fn longue_phrase_rejetee_sans_calcul() {
        let long = "Sooa ".repeat(200) + "colle";
        assert!(!cmd().matches(&long));
    }

    // ------------------------------------------------------------ « Sooaclean »

    fn clean() -> CleanCommand {
        CleanCommand::new(&[], &[])
    }

    #[test]
    fn sooaclean_vrais_positifs() {
        let c = clean();
        for t in [
            "Sooaclean",
            "Sooaclean.",
            "Sooa clean",
            "Sooa clean.",
            "Sooa, clean.",
            "SOOA CLEAN !",
            "Soa clean.",
            "Sou a clean.",
            "Swa clean.",
            "So a clean.",
            "Soua clean.",
            "Sooa cline.",
            "Sooa clin.",
            "Sooa kleen.",
            "Sooa-clean.",
            "Sooa clean…",
            "Sooa client.",
            "Soa client.",
            "Sooia clean.",
            "Sua clean.",
        ] {
            assert_eq!(c.matches(t), Some(CleanKind::Words), "devrait être « Sooaclean » : {t:?}");
        }
        for t in [
            "Sooaclean full",
            "Sooa clean full.",
            "Sooa, clean full.",
            "Sooa clean, full.",
            "Sooa clean foule.",
            "Sooa clean fool.",
            "Sooa clean ful.",
            "Sooa clean foul.",
            "Soa clean full.",
            "Swa clean full.",
            "Sou a clean full.",
            "Sooa cline full.",
            "Sooa client full.",
            "Sooacleanfull",
            "Sooa clean-full !",
        ] {
            assert_eq!(c.matches(t), Some(CleanKind::All), "devrait être « Sooaclean full » : {t:?}");
        }
    }

    #[test]
    fn sooaclean_faux_positifs() {
        let c = clean();
        for t in [
            // « clean » dans une phrase.
            "Clean.",
            "clean",
            "C'est clean.",
            "Le code est clean.",
            "Ça, c'est clean.",
            "So clean.",
            "Sa clean.",
            "Ça clean.",
            "Si clean.",
            "Soit clean.",
            "Soi clean.",
            "Sous clean.",
            "Sur clean.",
            "Super clean.",
            "Sea clean.",
            "Spa clean.",
            "Sofa clean.",
            "Show clean.",
            "Snow clean.",
            "Slow clean.",
            "Swann clean.",
            "Sooa clean le code.",
            "Sooa, clean ça.",
            "Sooa clean, merci.",
            "Alors Sooa clean.",
            "Euh, Sooa, clean.",
            "Sooa clean-up.",
            "Sooa cleaner.",
            "Sooa clean full stack.",
            "Clean full.",
            "Clean code.",
            "Sooa, clin d'œil.",
            // « client ».
            "Client.",
            "Un client.",
            "Le client est parti.",
            "Sooa, le client.",
            "Sooa clients.",
            "Sooia client.",
            "Sa client.",
            "Son client.",
            "Sooa client satisfait.",
            "Mon client Sooatek.",
            // Sooatek et noms proches.
            "Sooatek.",
            "Sooatek clean.",
            "Sooatek, client.",
            "Sooatek clean full.",
            "Sooavoice clean.",
            "Sooa.",
            "Sooa tech.",
            // « full », « foule ».
            "Full.",
            "La foule.",
            "Sooa full.",
            "Sooa foule.",
            "Sooa, full.",
            "Une foule de clients.",
            "Full clean.",
            "Sooa full clean.",
            // Autres commandes.
            "Sooa colle.",
            "Sooa colle full.",
            // Divers.
            "",
            "  ",
            "…",
            "Merci.",
        ] {
            assert_eq!(c.matches(t), None, "ne doit PAS être « Sooaclean » : {t:?}");
        }
        // Et « Sooa colle » ne prend pas « Sooaclean ».
        let p = cmd();
        for t in ["Sooa clean.", "Sooa clean full.", "Sooa cline.", "Sooa client."] {
            assert!(!p.matches(t), "{t:?} n'est pas « Sooa colle »");
        }
    }

    #[test]
    fn sooaclean_variantes_de_la_configuration() {
        let c = CleanCommand::new(&["Sois clean".into(), " ".into()], &["Sois clean tout".into()]);
        assert_eq!(c.matches("Sois, clean."), Some(CleanKind::Words));
        assert_eq!(c.matches("Sois clean tout !"), Some(CleanKind::All));
        assert_eq!(c.matches("Sois clean le texte."), None);
        assert_eq!(c.matches(""), None);
        assert_eq!(clean().matches("Sois clean."), None);
    }

    #[test]
    fn sooaclean_longue_phrase_rejetee() {
        let long = "Sooa ".repeat(200) + "clean";
        assert_eq!(clean().matches(&long), None);
    }

    #[test]
    fn commande_transportable() {
        let j = serde_json::to_string(&Command::Clean { words: 5 }).unwrap();
        assert_eq!(j, r#"{"type":"clean","words":5}"#);
        assert_eq!(serde_json::to_string(&Command::CleanAll).unwrap(), r#"{"type":"clean_all"}"#);
        assert_eq!(serde_json::to_string(&Command::Paste).unwrap(), r#"{"type":"paste"}"#);
        let back: Command = serde_json::from_str(r#"{"type":"clean","words":4}"#).unwrap();
        assert_eq!(back, Command::Clean { words: 4 });
    }
}

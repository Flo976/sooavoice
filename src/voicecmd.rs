//! Commandes vocales : reconnaissance de « Sooa colle », « Sooaclean », « Sooaclean full » et
//! « Sooa valide » dans un segment transcrit.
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
//!
//! « Sooa valide » (`EnterCommand`, touche Entrée) : même méthode, au plus 3 mots, <appel> +
//! <valide> (valide, valider, valid, validee… ; « validé » après normalisation). Entrée exécute la
//! ligne dans un terminal : la commande passe en plus par des garde-fous de pauses
//! ([`check_enter`]) ; « Soit valide » n'est accepté qu'entre deux vraies pauses.
//!
//! « Soit » (et « sois », « soie », « soi ») : Whisper transcrit souvent « Sooa » ainsi (« Soit
//! clean. », « Soit col. »). Ces mots sont courants : ils ne valent « Sooa » que s'ils forment le
//! PREMIER mot d'un segment de 2 ou 3 mots dont le reste est exactement la commande (« Soit
//! clean full. » oui ; « Soit, d'accord », « Soit tu valides », « soit le client », « Ainsi
//! soit-il », « soit colle soit agrafe » non). Jamais avec « client ».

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
    /// « Sooa valide » : touche Entrée.
    Enter,
}

/// Transcriptions connues de « Sooa » (forme compacte, normalisée).
const CALL_FORMS: &[&str] = &["sooa", "soa", "soua", "swa", "sowa", "soha", "sooha", "soah", "sooah", "zooa", "zoa"];

/// Transcriptions connues de « colle » (dernier élément de la forme compacte).
const VERB_FORMS: &[&str] = &["colle", "colles", "coll", "col", "cole", "coles", "kolle", "kole", "kol", "colla"];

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
/// Transcriptions connues de « valide » (accents retirés : « validé » → « valide »).
const VALID_FORMS: &[&str] = &["valide", "valider", "valid", "validee", "valides", "validez"];
/// « Soit » et ses homophones : appel accepté seulement en premier mot, segment de 2-3 mots.
const SOIT_FORMS: &[&str] = &["soit", "sois", "soie", "soi"];

/// Le segment normalisé commence-t-il par un mot « soit » (2 ou 3 mots en tout ; 4 si le
/// deuxième est « a ») ? Renvoie la forme compacte de la suite (« soit clean full » → « cleanfull »).
/// « Sooa » prononcé en deux syllabes donne aussi « Soit à colle », « Sois avalide » : un « a »
/// collé ou isolé en tête de la suite est retiré, mais alors les infinitifs (« Soit à valider »,
/// « Soit à coller », du français courant) ne comptent pas.
fn soit_rest(norm: &str) -> Option<String> {
    let words: Vec<&str> = norm.split(' ').filter(|w| !w.is_empty()).collect();
    let max = if words.get(1) == Some(&"a") { 4 } else { 3 };
    if !(2..=max).contains(&words.len()) || !SOIT_FORMS.contains(&words[0]) {
        return None;
    }
    let rest = words[1..].concat();
    match rest.strip_prefix('a') {
        Some(r) if r.len() > 2 && !r.ends_with("er") => Some(r.to_string()),
        _ => Some(rest),
    }
}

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
        if soit_rest(&norm).is_some_and(|rest| VERB_FORMS.contains(&rest.as_str())) {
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
        // « Soit clean », « Soit clean full » (2-3 mots, « soit » en premier).
        if let Some(rest) = soit_rest(&norm) {
            if CLEAN_FORMS.contains(&rest.as_str()) {
                return Some(CleanKind::Words);
            }
            if FULL_FORMS.iter().filter_map(|f| rest.strip_suffix(f)).any(|r| CLEAN_FORMS.contains(&r)) {
                return Some(CleanKind::All);
            }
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

/// Reconnaisseur de « Sooa valide » (touche Entrée), variantes de la configuration comprises.
#[derive(Debug, Clone, Default)]
pub struct EnterCommand {
    extra: Vec<String>,
}

impl EnterCommand {
    pub fn new(extra_variants: &[String]) -> Self {
        let mut extra: Vec<String> = extra_variants.iter().map(|v| compact(&normalize(v))).filter(|c| !c.is_empty()).collect();
        extra.sort();
        extra.dedup();
        Self { extra }
    }

    /// Vrai si le segment entier est la commande « Sooa valide » (quelle que soit sa forme).
    #[cfg(test)]
    pub fn matches(&self, text: &str) -> bool {
        self.form(text).is_some()
    }

    /// Forme de « Sooa valide » reconnue : `Call` (« Sooa », « Soa », « Swa »… ou variante de la
    /// configuration) ou `Soit` (« Soit valide », « Sois valide »…), à soumettre à
    /// [`check_enter`] avant d'envoyer Entrée.
    pub fn form(&self, text: &str) -> Option<EnterForm> {
        let norm = normalize(text);
        let words = norm.split(' ').filter(|w| !w.is_empty()).count();
        if words == 0 || words > MAX_WORDS {
            return None;
        }
        let c = compact(&norm);
        if c.chars().count() > MAX_COMPACT_CHARS + 2 {
            return None;
        }
        if self.extra.iter().any(|e| *e == c) {
            return Some(EnterForm::Call);
        }
        if soit_rest(&norm).is_some_and(|rest| VALID_FORMS.contains(&rest.as_str())) {
            return Some(EnterForm::Soit);
        }
        VALID_FORMS.iter().filter_map(|v| c.strip_suffix(v)).any(call_ok).then_some(EnterForm::Call)
    }
}

// ------------------------------------------------------------ garde-fous de la touche Entrée

/// Forme sous laquelle « Sooa valide » a été reconnu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnterForm {
    /// Appel « Sooa » (sooa, soa, swa…, à une lettre près, ou variante de la configuration).
    Call,
    /// « Soit / Sois / Soie / Soi valide » : du français courant (« il faut que ce | soit
    /// valide »), accepté seulement entre deux vraies pauses.
    Soit,
}

/// Silence minimal APRÈS un « Soit valide » (segment clos par une vraie pause).
pub const ENTER_MIN_PAUSE_AFTER_MS: u32 = 600;
/// Phrase précédente finie par un mot de liaison : Entrée refusée pendant ce délai.
pub const ENTER_LINKING_WORD_MS: u32 = 3_000;

/// Mots qui ne terminent pas une phrase (« il faut que ce | soit valide »).
const LINKING_WORDS: &[&str] = &[
    "que", "qu", "de", "a", "le", "la", "les", "un", "une", "ce", "qui", "et", "ou", "mais", "pour", "sur", "dans",
    "avec", "en", "si",
];

/// Ce qu'on sait du segment « … valide » et de ce qui l'entoure (mesures de la détection de voix).
#[derive(Debug, Clone, Copy)]
pub struct EnterContext<'a> {
    pub form: EnterForm,
    /// `[commands] enter_min_pause_ms`.
    pub min_pause_ms: u32,
    /// `[commands] enter_accept_soit`.
    pub accept_soit: bool,
    /// Silence avant le segment mesuré par la détection de voix : depuis la fin de la parole
    /// précédente, ou depuis le début de l'écoute.
    pub vad_pause_before_ms: u32,
    /// Phrase précédente transcrite : texte et silence (ms) entre sa fin et le début de ce segment.
    pub previous: Option<(&'a str, u32)>,
    /// Segment clos par une coupe forcée (parole continue), pas par une pause.
    pub forced_cut: bool,
    /// Silence observé après le segment (ms) ; `None` = pas encore mesuré.
    pub silence_after_ms: Option<u32>,
}

/// Motif de refus de la touche Entrée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnterRefusal {
    /// « Soit valide » alors que `enter_accept_soit = false` (le segment reste du texte).
    SoitDisabled,
    /// Pause avant le segment trop courte.
    PauseBefore { ms: u32 },
    /// Phrase précédente sans ponctuation finale, il y a moins de `enter_min_pause_ms`.
    Unfinished { ms: u32 },
    /// Phrase précédente terminée par un mot de liaison, il y a moins de 3 s.
    LinkingWord { word: String, ms: u32 },
    /// « Soit valide » non suivi d'une vraie pause.
    PauseAfter { ms: u32 },
}

impl EnterRefusal {
    pub fn describe(&self) -> String {
        match self {
            Self::SoitDisabled => "« soit » non accepté (enter_accept_soit = false)".into(),
            Self::PauseBefore { ms } => format!("pause insuffisante avant ({ms} ms)"),
            Self::Unfinished { ms } => format!("pause insuffisante, phrase précédente inachevée ({ms} ms)"),
            Self::LinkingWord { word, ms } => format!("pause insuffisante, phrase précédente finie par « {word} » ({ms} ms)"),
            Self::PauseAfter { ms } => format!("pause insuffisante après ({ms} ms)"),
        }
    }
}

/// La phrase se termine-t-elle par une ponctuation finale (guillemets et parenthèses ignorés) ?
fn ends_with_final_punctuation(text: &str) -> bool {
    text.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '»' | '"' | '\'' | ')' | ']' | '”' | '’'))
        .ends_with(['.', '!', '?', '…'])
}

/// Dernier mot (normalisé) de la phrase s'il s'agit d'un mot de liaison.
fn trailing_linking_word(text: &str) -> Option<String> {
    let norm = normalize(text);
    let last = norm.rsplit(' ').next().filter(|w| !w.is_empty())?;
    LINKING_WORDS.contains(&last).then(|| last.to_string())
}

/// Garde-fous de « Sooa valide » (Entrée exécute la ligne dans un terminal) :
/// - toutes formes : refus si la phrase précédente s'est terminée il y a moins de
///   `min_pause_ms` (inachevée sans ponctuation finale, ou simplement trop proche), ou si elle
///   finit par un mot de liaison il y a moins de 3 s ;
/// - « Soit valide » : seulement si `accept_soit`, avec au moins `min_pause_ms` de silence avant
///   (mesuré par la détection de voix, début d'écoute compris) et au moins 0,6 s après (segment
///   clos par une vraie pause).
///
/// `silence_after_ms = None` : la vérification « après » est laissée à l'appelant (qui attend
/// alors la fin des 0,6 s puis rappelle avec la mesure).
pub fn check_enter(c: &EnterContext<'_>) -> Result<(), EnterRefusal> {
    if c.form == EnterForm::Soit && !c.accept_soit {
        return Err(EnterRefusal::SoitDisabled);
    }
    if let Some((text, ms)) = c.previous {
        if ms < c.min_pause_ms {
            return Err(if ends_with_final_punctuation(text) {
                EnterRefusal::PauseBefore { ms }
            } else {
                EnterRefusal::Unfinished { ms }
            });
        }
        if ms < ENTER_LINKING_WORD_MS
            && let Some(word) = trailing_linking_word(text)
        {
            return Err(EnterRefusal::LinkingWord { word, ms });
        }
    }
    if c.form == EnterForm::Soit {
        if c.vad_pause_before_ms < c.min_pause_ms {
            return Err(EnterRefusal::PauseBefore { ms: c.vad_pause_before_ms });
        }
        if c.forced_cut {
            return Err(EnterRefusal::PauseAfter { ms: 0 });
        }
        if let Some(ms) = c.silence_after_ms
            && ms < ENTER_MIN_PAUSE_AFTER_MS
        {
            return Err(EnterRefusal::PauseAfter { ms });
        }
    }
    Ok(())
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
        // « Sois colle » est aussi reconnu sans variante (homophone « soit », segment de 2 mots).
        assert!(cmd().matches("Sois colle."));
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
    }

    #[test]
    fn sooaclean_longue_phrase_rejetee() {
        let long = "Sooa ".repeat(200) + "clean";
        assert_eq!(clean().matches(&long), None);
    }

    // ------------------------------------------------------------ « Soit » (Whisper pour « Sooa »)

    #[test]
    fn soit_vrais_positifs() {
        let (p, c, e) = (cmd(), clean(), enter());
        // Historique réel de Florent, puis variantes.
        for t in ["Soit col.", "Soit colle.", "Soit, colle.", "Soit cole.", "Soit collé.", "Sois colle.", "Soie colle.", "Soi col."] {
            assert!(p.matches(t), "« Sooa colle » : {t:?}");
        }
        for t in ["Soit clean.", "Soit cline.", "Soit clin.", "Sois clean.", "Soi clean !"] {
            assert_eq!(c.matches(t), Some(CleanKind::Words), "« Sooaclean » : {t:?}");
        }
        for t in ["Soit Clean Full.", "Soit clean foule.", "Soit clean fool.", "Soit clean ful.", "Soit cleanfull."] {
            assert_eq!(c.matches(t), Some(CleanKind::All), "« Sooaclean full » : {t:?}");
        }
        // « Sooa » en deux syllabes (transcriptions réelles de voix de synthèse).
        for t in ["Soit à colle.", "Sois à colle.", "Soit à col.", "Soi a colle"] {
            assert!(p.matches(t), "« Sooa colle » : {t:?}");
        }
        for t in ["Sois avalide.", "Soit A valide.", "Soit Avalide."] {
            assert!(e.matches(t), "« Sooa valide » : {t:?}");
        }
        assert_eq!(c.matches("Soit à clean full."), Some(CleanKind::All));
        for t in ["Soit valide.", "Soit valider.", "Soit validé.", "Soit valid.", "Sois valide !"] {
            assert!(e.matches(t), "« Sooa valide » : {t:?}");
        }
    }

    #[test]
    fn soit_faux_positifs() {
        let (p, c, e) = (cmd(), clean(), enter());
        for t in [
            "Soit.",
            "Soit",
            "Soit dit en passant",
            "Soit dit en passant, c'est clean.",
            "Soit, d'accord",
            "Soit tu valides",
            "Soit tu valides, soit tu refuses.",
            "soit le client",
            "Soit le client.",
            "soit colle soit agrafe",
            "Ainsi soit-il",
            "Ainsi soit-il.",
            "soit 10 euros",
            "Soit dix euros.",
            "Soit clean le code.",
            "Soit valide le devis.",
            "Soit colle le texte.",
            "Soit, valide-le.",
            "Qu'il soit valide.",
            "Il faut que ce soit clean.",
            "Que ce soit collé.",
            "Soit client.",
            "Soit full.",
            "Soit foule.",
            "Soit à valider.",
            "Soit à coller.",
            "Soit à colle le texte.",
            "Soit avalide le devis.",
            "Soit à vous.",
            "Soit a.",
        ] {
            assert!(!p.matches(t), "pas « Sooa colle » : {t:?}");
            assert_eq!(c.matches(t), None, "pas « Sooaclean » : {t:?}");
            assert!(!e.matches(t), "pas « Sooa valide » : {t:?}");
        }
    }

    // ------------------------------------------------------------ « Sooa valide »

    fn enter() -> EnterCommand {
        EnterCommand::new(&[])
    }

    #[test]
    fn sooa_valide_vrais_positifs() {
        let e = enter();
        for t in [
            "Sooa valide",
            "Sooa valide.",
            "Sooa, valide.",
            "SOOA VALIDE !",
            "Soa valide.",
            "Swa valide.",
            "Sou a valide.",
            "So a valide.",
            "Sooa valider.",
            "Sooa validé.",
            "Sooa valid.",
            "Sooavalide.",
            "Sooa-valide.",
            "Sooia valide.",
        ] {
            assert!(e.matches(t), "devrait être « Sooa valide » : {t:?}");
        }
    }

    #[test]
    fn sooa_valide_faux_positifs() {
        let e = enter();
        for t in [
            "Valide.",
            "valide",
            "Je valide.",
            "Je valide le devis.",
            "On valide ?",
            "C'est valide.",
            "Ça valide.",
            "Sa valide.",
            "Si valide.",
            "Sooatek valide.",
            "Sooatek, valide.",
            "Sooavoice valide.",
            "Sooa valide le devis.",
            "Sooa, valide ça.",
            "Alors Sooa valide.",
            "Le ticket est valide.",
            "Valider la commande.",
            "Sooa validation.",
            "Sooa.",
            "Sooa colle.",
            "Sooa clean.",
            "",
            "…",
        ] {
            assert!(!e.matches(t), "ne doit PAS être « Sooa valide » : {t:?}");
        }
        // Et les autres commandes ne prennent pas « Sooa valide ».
        for t in ["Sooa valide.", "Soit valide."] {
            assert!(!cmd().matches(t) && clean().matches(t).is_none(), "{t:?}");
        }
        let v = EnterCommand::new(&["Zwa, entrée !".into()]);
        assert!(v.matches("zwa entree"));
        assert!(!v.matches("zwa"));
    }

    // ------------------------------------------------------------ garde-fous de la touche Entrée

    /// Contexte : forme lue dans `text`, phrase précédente et pause (ms) avant le segment.
    fn ctx<'a>(text: &str, previous: Option<(&'a str, u32)>, pause_ms: u32) -> EnterContext<'a> {
        EnterContext {
            form: enter().form(text).expect("forme de « Sooa valide »"),
            min_pause_ms: 1_200,
            accept_soit: true,
            vad_pause_before_ms: pause_ms,
            previous,
            forced_cut: false,
            silence_after_ms: Some(800),
        }
    }

    #[test]
    fn formes_de_sooa_valide() {
        let e = enter();
        for t in ["Sooa valide.", "Soa valide", "Swa, valide !", "Sou a valide.", "Sooia valide."] {
            assert_eq!(e.form(t), Some(EnterForm::Call), "{t:?}");
        }
        for t in ["Soit valide.", "Sois valide !", "Soie valide", "Soi valide.", "Sois avalide."] {
            assert_eq!(e.form(t), Some(EnterForm::Soit), "{t:?}");
        }
        assert_eq!(EnterCommand::new(&["Zwa entrée".into()]).form("Zwa, entrée."), Some(EnterForm::Call));
    }

    #[test]
    fn entree_phrase_coupee_par_une_hesitation() {
        // « il faut que ce | soit valide » coupé en deux segments par une hésitation de 0,4 s.
        let r = check_enter(&ctx("soit valide", Some(("il faut que ce", 400)), 400));
        assert_eq!(r, Err(EnterRefusal::Unfinished { ms: 400 }));
        // Même avec 1,5 s : la phrase précédente finit par un mot de liaison (< 3 s).
        let r = check_enter(&ctx("soit valide", Some(("il faut que ce", 1_500)), 1_500));
        assert_eq!(r, Err(EnterRefusal::LinkingWord { word: "ce".into(), ms: 1_500 }));
        // Whisper met parfois un point à un fragment : le mot de liaison compte quand même.
        assert!(check_enter(&ctx("Sooa valide", Some(("Il faut que.", 2_000)), 2_000)).is_err());
        // Au-delà de 3 s, le mot de liaison ne bloque plus.
        assert!(check_enter(&ctx("soit valide", Some(("il faut que ce", 3_200)), 3_200)).is_ok());
    }

    #[test]
    fn entree_apres_une_phrase_complete() {
        assert_eq!(check_enter(&ctx("soit valide", Some(("C'est bon.", 1_500)), 1_500)), Ok(()));
        // « Sooa valide » 0,5 s après une phrase complète : pause trop courte.
        assert_eq!(
            check_enter(&ctx("Sooa valide", Some(("C'est bon.", 500)), 500)),
            Err(EnterRefusal::PauseBefore { ms: 500 })
        );
        assert_eq!(check_enter(&ctx("Sooa valide", Some(("C'est bon !", 1_300)), 1_300)), Ok(()));
        assert_eq!(check_enter(&ctx("Sooa valide", Some(("« C'est bon. »", 1_300)), 1_300)), Ok(()));
    }

    #[test]
    fn entree_en_debut_d_ecoute() {
        // « Sooa valide » dès le début de l'écoute : aucune phrase précédente, accepté.
        assert_eq!(check_enter(&ctx("Sooa valide", None, 200)), Ok(()));
        // « Soit valide » exige 1,2 s de silence depuis le début de l'écoute.
        assert_eq!(check_enter(&ctx("soit valide", None, 200)), Err(EnterRefusal::PauseBefore { ms: 200 }));
        assert_eq!(check_enter(&ctx("soit valide", None, 2_000)), Ok(()));
    }

    #[test]
    fn entree_soit_pause_avant_mesuree_par_la_detection_de_voix() {
        // Phrase précédente lointaine, mais une voix (toux, segment jeté) 0,3 s avant : refusé.
        let r = check_enter(&ctx("soit valide", Some(("C'est bon.", 5_000)), 300));
        assert_eq!(r, Err(EnterRefusal::PauseBefore { ms: 300 }));
        // « Sooa valide » n'est pas soumis à cette mesure.
        assert_eq!(check_enter(&ctx("Sooa valide", Some(("C'est bon.", 5_000)), 300)), Ok(()));
    }

    #[test]
    fn entree_soit_pause_apres() {
        let mut c = ctx("soit valide", Some(("C'est bon.", 1_500)), 1_500);
        c.silence_after_ms = Some(300);
        assert_eq!(check_enter(&c), Err(EnterRefusal::PauseAfter { ms: 300 }));
        c.silence_after_ms = None;
        assert_eq!(check_enter(&c), Ok(()), "mesure « après » laissée à l'appelant");
        c.forced_cut = true;
        assert!(check_enter(&c).is_err(), "coupe forcée : pas une vraie pause");
        // « Sooa valide » : pas d'exigence de pause après.
        let mut c = ctx("Sooa valide", None, 0);
        c.silence_after_ms = Some(100);
        assert_eq!(check_enter(&c), Ok(()));
    }

    #[test]
    fn entree_soit_desactive() {
        let mut c = ctx("soit valide", Some(("C'est bon.", 5_000)), 5_000);
        c.accept_soit = false;
        assert_eq!(check_enter(&c), Err(EnterRefusal::SoitDisabled));
        let mut c = ctx("Sooa valide", Some(("C'est bon.", 5_000)), 5_000);
        c.accept_soit = false;
        assert_eq!(check_enter(&c), Ok(()));
    }

    /// Mesure : transcriptions de commandes synthétisées (testdata/commandes/res-<réglage>.txt, une
    /// ligne par fichier de liste.tsv) passées aux reconnaisseurs. Hors dépôt (docs/MESURES.md).
    #[test]
    #[ignore = "nécessite testdata/commandes (hors dépôt)"]
    fn mesure_commandes_transcrites() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join("commandes");
        let liste = std::fs::read_to_string(dir.join("liste.tsv")).unwrap();
        let attendu: Vec<String> = liste.lines().map(|l| l.split('\t').nth(2).unwrap_or("").to_string()).collect();
        let (p, c, e) = (cmd(), clean(), enter());
        for reglage in ["sans", "A", "B"] {
            let Ok(t) = std::fs::read_to_string(dir.join(format!("res-{reglage}.txt"))) else { continue };
            let (mut ok, mut soit) = (0, 0);
            for (got, want) in t.lines().zip(&attendu) {
                let reconnu = if want.ends_with("clean full") {
                    c.matches(got) == Some(CleanKind::All)
                } else if want.ends_with("clean") {
                    c.matches(got) == Some(CleanKind::Words)
                } else if want.ends_with("valide") {
                    e.matches(got)
                } else {
                    p.matches(got)
                };
                ok += usize::from(reconnu);
                soit += usize::from(normalize(got).starts_with("soi"));
                if !reconnu {
                    println!("{reglage} : non reconnu {got:?} (dit : {want:?})");
                }
            }
            println!("RÉGLAGE {reglage} : {ok}/{} reconnues, {soit} commencent par « soi(t/s) »", attendu.len());
        }
    }

    #[test]
    fn commande_transportable() {
        let j = serde_json::to_string(&Command::Clean { words: 5 }).unwrap();
        assert_eq!(j, r#"{"type":"clean","words":5}"#);
        assert_eq!(serde_json::to_string(&Command::CleanAll).unwrap(), r#"{"type":"clean_all"}"#);
        assert_eq!(serde_json::to_string(&Command::Paste).unwrap(), r#"{"type":"paste"}"#);
        assert_eq!(serde_json::to_string(&Command::Enter).unwrap(), r#"{"type":"enter"}"#);
        let back: Command = serde_json::from_str(r#"{"type":"clean","words":4}"#).unwrap();
        assert_eq!(back, Command::Clean { words: 4 });
    }
}

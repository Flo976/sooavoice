//! Commandes vocales : mots-clés MALGACHES prononcés seuls entre deux pauses (un verbe par action) :
//! - « Apetaho » (« colle-le », ~ « apétaou ») : Ctrl+V ;
//! - « Fafao » (« efface-le », ~ « fafaou ») : efface les 5 derniers mots tapés par Sooavoice ;
//! - « Fafao daholo » (« efface tout », ~ « fafaou daoulou ») : efface tout ce qu'il a tapé ici ;
//! - « Alefa » (« envoie », ~ « aléf ») : touche Entrée, avec les garde-fous de pauses
//!   ([`check_enter`]) pour TOUTES ses formes (« Alpha » est un mot technique courant) ;
//! - « Amboary » (« répare-le », ~ « am-bou-ari ») : corrige ce que Sooavoice vient de taper
//!   (correcteur local, `crates/sooavoice-correcteur`).
//!
//! Pourquoi le malgache : l'ancien préfixe « Sooa » était transcrit « Soit », « So », « sous »…
//! (mots français courants) ; ces mots n'ont pas d'équivalent français plausible.
//!
//! MODE MALGACHE (segment transcrit par le modèle malgache, `Transcript::malagasy`) : ces mots
//! malgaches y sont du texte ordinaire, ils sont coupés (anciennes commandes « Sooa » aussi) et
//! remplacés par des mots FRANÇAIS : « Colle », « Efface », « Efface tout », « Envoie » (mêmes
//! règles, mêmes cases du menu, mêmes garde-fous de pauses pour « Envoie », mots de liaison
//! malgaches). Formes et contrôles dans `malgache.rs` ; variantes `colle_variants`,
//! `efface_variants`, `efface_tout_variants`, `envoie_variants`. Les méthodes `*_in(texte,
//! malagasy)` choisissent ; avec `malagasy = false` elles valent exactement les méthodes françaises.
//!
//! Un segment n'est une commande que s'il ne contient QUE la commande (prononcée seule, entre deux
//! pauses ; ponctuation, casse et accents ignorés). Une phrase normale n'est jamais une commande :
//! on préfère rater une commande (elle est alors tapée telle quelle, visible et effaçable) que
//! coller ou valider par surprise au milieu d'une dictée.
//!
//! Méthode (mots malgaches) : normalisation (minuscules, sans accents, ponctuation → espaces), 1 à
//! 3 mots (4 pour « Fafao daholo »), forme compacte (sans espaces) comparée aux transcriptions
//! connues (« Apetao », « Apétaho », « A petaho », « Appétaux »… ; Whisper est forcé en français),
//! ou à une lettre près (distance d'édition 1) si elle est assez longue, commence par la même
//! lettre et n'est pas une forme française exclue (« à pétaux », « fa fa », « à l'effet »…).
//! S'y ajoutent les variantes de `config.toml` (`apetaho_variants`, `fafao_variants`,
//! `fafao_daholo_variants`, `alefa_variants`, `amboary_variants`), comparées à l'identique après normalisation ; le
//! mode apprentissage (`sooavoice.exe apprendre-commandes`) les remplit.
//!
//! ANCIENNES COMMANDES (`[commands] legacy_sooa = true`, désactivées par défaut) : « Sooa colle »,
//! « Sooaclean », « Sooaclean full », « Sooa valide », et « Soit » pour « Sooa ».
//!
//! Méthode (anciennes) : forme compacte = <appel> + <verbe>, où :
//! - <verbe> est une transcription connue de « colle » (colle, colles, col, coll, cole, kolle…) ;
//! - <appel> est une transcription connue de « Sooa » (sooa, soa, soua, swa, sowa, soha…), ou à
//!   une lettre près (distance d'édition 1) d'une transcription connue, s'il commence par « s », a
//!   au moins 3 lettres et n'est pas un mot français courant (« soi », « son », « sous »…).
//!
//! Variantes : `paste_variants`, `clean_variants`, `clean_all_variants`, `enter_variants`
//! (actives seulement avec `legacy_sooa = true`).
//!
//! « Sooaclean » / « Sooaclean full » (`CleanCommand`) : même méthode, au plus 4 mots, forme
//! compacte = <appel> + <clean> [+ <full>], où <clean> est une transcription connue de « clean »
//! (clean, cline, clin, kleen…) et <full> de « full » (full, ful, foule, fool…). « client » n'est
//! accepté qu'avec un appel EXACT (sooa, soa, swa…, jamais à une lettre près).
//!
//! « Sooa valide » (`EnterCommand`, touche Entrée) : même méthode, au plus 3 mots, <appel> +
//! <valide> (valide, valider, valid, validee…). « Soit valide » n'est accepté qu'entre deux vraies
//! pauses.
//!
//! « Soit » (et « sois », « soie », « soi ») ne valent « Sooa » que s'ils forment le PREMIER mot
//! d'un segment de 2 ou 3 mots dont le reste est exactement la commande. Jamais avec « client ».

use crate::types::{CommandSettings, PilotSettings};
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
    /// « Amboary » : corrige ce que Sooavoice vient de taper dans le champ.
    Correct,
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

// ------------------------------------------------------------ mots-clés malgaches

/// Mot-clé malgache : transcriptions connues (forme compacte normalisée), formes exclues (du
/// français plausible à une lettre près) et longueur minimale pour la tolérance d'une lettre.
struct Keyword {
    forms: &'static [&'static str],
    excluded: &'static [&'static str],
    first: char,
    fuzzy_min_chars: usize,
}

impl Keyword {
    /// La forme compacte `c` est-elle une transcription de ce mot ?
    fn accepts(&self, c: &str) -> bool {
        if c.is_empty() {
            return false;
        }
        if self.forms.contains(&c) {
            return true;
        }
        if self.excluded.contains(&c) {
            return false;
        }
        let n = c.chars().count();
        n >= self.fuzzy_min_chars
            && n <= 12
            && c.starts_with(self.first)
            && self.forms.iter().filter(|f| f.chars().count() >= self.fuzzy_min_chars - 1).any(|f| levenshtein(c, f) <= 1)
    }
}

/// « Apetaho » (« colle-le » en malgache, ~ « apétaou ») : Ctrl+V.
const APETAHO: Keyword = Keyword {
    forms: &[
        "apetaho", "apetao", "apetaou", "apetahou", "apetau", "apetaw", "apetahaut", "apetaut", "apetahau",
        "appetaux", "appetao", "appetaou", "appetaho", "appetau", "apetahoo", "apetahot", "apetaot",
    ],
    excluded: &["apetaux", "apeter", "apetit", "apetits", "appetit"],
    first: 'a',
    fuzzy_min_chars: 6,
};

/// « Fafao » (« efface-le », ~ « fafaou ») : efface les N derniers mots tapés par Sooavoice.
const FAFAO: Keyword = Keyword {
    forms: &[
        "fafao", "fafaho", "fafaou", "fafaux", "fafau", "fafahou", "fafaw", "fafaot", "fafaut", "faffao", "fafahaut", "fafou",
        "fafow",
    ],
    excluded: &["fafa", "fafas", "fafah", "fafal", "fafan", "fafat"],
    first: 'f',
    fuzzy_min_chars: 5,
};

/// « daholo » (« tout », ~ « daoulou ») : second mot de « Fafao daholo ».
const DAHOLO: Keyword = Keyword {
    forms: &[
        "daholo", "daolo", "dahoulou", "daoulou", "dahol", "daol", "daholou", "daolou", "dahollo", "daoulo",
        "dahoulo", "daholl", "daulo", "daoulous", "dahlo",
    ],
    excluded: &["dalot", "dalle", "dahlia", "diablo", "dallo", "dolo"],
    first: 'd',
    fuzzy_min_chars: 5,
};

/// « Alefa » (« envoie », ~ « aléf ») : touche Entrée. « Alpha » en fait partie, mais toutes les
/// formes passent par les garde-fous de pauses ([`check_enter`]).
const ALEFA: Keyword = Keyword {
    forms: &[
        "alefa", "alef", "aleph", "alepha", "alpha", "aleffa", "alefe", "alefah", "alefas", "allefa", "aleffe", "alif",
        "alifa", "aliff",
    ],
    excluded: &["aleffet", "alefet", "alerta", "alerte", "alfa", "allez", "allais"],
    first: 'a',
    fuzzy_min_chars: 5,
};

/// « Amboary » (« répare-le », de *amboatra*, ~ « am-bou-ari ») : corrige ce que Sooavoice vient
/// de taper. Loin des autres mots-clés en « a » (Apetaho, Alefa, Ajanony : plus de 3 lettres
/// d'écart). « amboarny » : première graphie relevée en dictée réelle (Whisper, sans le mot dans
/// le prompt). Exclus : « Amboise », « Ambroise » (noms propres français proches).
const AMBOARY: Keyword = Keyword {
    forms: &[
        "amboary", "amboarny", "amboari", "amboarie", "amboarri", "amboarni", "ambouari", "ambouary", "ambouarie",
        "amboaris",
    ],
    excluded: &["amboise", "ambroise", "amboire", "ambiance"],
    first: 'a',
    fuzzy_min_chars: 6,
};

// ------------------------------------------------------------ mots de contrôle du pilote

/// « Ajanony » (« arrête », ~ « adjanouni ») : arrête la tâche du pilote en cours. Plusieurs mots
/// possibles (« À jeanne honni »), forme compacte comparée.
const AJANONY: Keyword = Keyword {
    forms: &[
        "ajanony", "ajanoni", "ajanonie", "ajanonis", "ajanonni", "ajanonnie", "ajanouni", "ajanounie", "ajanoun",
        "adjanoni", "adjanony", "adjanouni", "ajjanoni", "ajannoni", "ajeanoni", "ajeannoni", "ajeanneoni",
        "ajeannehonni", "ajeanne", "ajanonee", "ajanone", "ajanoy", "ajanauni", "agenoni", "ajanonit",
        // Banc TTS fr-FR (Hortense, Julie, Paul) passé dans Whisper :
        "ajanuni", "achanouni", "achenouni", "achanuni", "achenoni", "achanoni", "alshanoni", "ajani", "adjani",
        "asanoi", "asanoy", "asani", "asenny", "ageni", "ageny",
    ],
    excluded: &["ajonc", "ajoncs", "ajoute", "ajouter", "ajourne", "ajanta"],
    first: 'a',
    fuzzy_min_chars: 6,
};

/// « Eny » (« oui », ~ « éni ») : approuve la confirmation demandée. Mot court : formes connues
/// seulement, jamais à une lettre près (« ni », « nie », « en » sont du français). Pas les
/// formes anglaises « Any », « Annie » (relevées au banc TTS) : un oui de trop enverrait ou
/// paierait ; un bruit ou une phrase de télévision transcrits ainsi ne doivent rien approuver
/// (à ajouter dans `[pilot] eny_variants` pour qui les veut malgré tout).
const ENY: Keyword = Keyword {
    forms: &[
        "eny", "eni", "enie", "enni", "ennie", "enny", "heni", "henni", "heny", "henie", "eeni", "einy", "eniy",
        // Banc TTS : « Eny » seul transcrit « E2 ».
        "e2",
    ],
    excluded: &[],
    first: 'e',
    fuzzy_min_chars: 99,
};

/// « Tsia » (« non », ~ « tsi-a ») : refuse la confirmation demandée. Formes connues seulement.
const TSIA: Keyword = Keyword {
    forms: &[
        "tsia", "tsya", "tsiya", "tsiah", "tsiaa", "tsiha", "tchia", "tchya", "tia", "tya", "sia", "tsi", "chia",
        // Banc TTS (un non de trop ne fait que refuser) :
        "tja", "tsja", "siah", "ciao", "diesia", "diasaia", "diesaya", "diezaya", "tiesaya",
    ],
    excluded: &[],
    first: 't',
    fuzzy_min_chars: 99,
};

/// Mot de contrôle du mode pilote, prononcé seul entre deux pauses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PilotControl {
    /// « Ajanony » : arrêter la tâche en cours.
    Stop,
    /// « Eny » : oui à la confirmation demandée.
    Yes,
    /// « Tsia » : non à la confirmation demandée.
    No,
}

/// Reconnaisseur des mots de contrôle du pilote (variantes de `[pilot]` comprises).
#[derive(Debug, Clone, Default)]
pub struct PilotWords {
    stop: Vec<String>,
    yes: Vec<String>,
    no: Vec<String>,
}

impl PilotWords {
    pub fn from_settings(s: &PilotSettings) -> Self {
        Self { stop: prep_variants(&s.ajanony_variants), yes: prep_variants(&s.eny_variants), no: prep_variants(&s.tsia_variants) }
    }

    /// Le mot de contrôle, si le segment entier en est un (jamais au milieu d'une phrase).
    pub fn matches(&self, text: &str) -> Option<PilotControl> {
        let (_, c) = short_segment(text, MG_ALL_MAX_WORDS, MG_ALL_MAX_COMPACT_CHARS)?;
        if self.stop.contains(&c) || AJANONY.accepts(&c) {
            return Some(PilotControl::Stop);
        }
        // Mots courts : 2 mots au plus (« Hé ni », « Tsi a »).
        let words = normalize(text).split(' ').filter(|w| !w.is_empty()).count();
        if self.yes.contains(&c) || (words <= 2 && ENY.accepts(&c)) {
            return Some(PilotControl::Yes);
        }
        if self.no.contains(&c) || (words <= 2 && TSIA.accepts(&c)) {
            return Some(PilotControl::No);
        }
        None
    }
}

/// Mots malgaches : au plus 3 mots (« À pétaou », « À l'effa »), 4 pour « Fafao daholo »
/// (« Fafa o da olo ») et « Alefa » (« A.L.I.F. »).
const MG_MAX_WORDS: usize = 3;
const MG_ALL_MAX_WORDS: usize = 4;
const MG_MAX_COMPACT_CHARS: usize = 14;
const MG_ALL_MAX_COMPACT_CHARS: usize = 22;

/// Segment normalisé et sa forme compacte, si le nombre de mots et la longueur sont acceptables.
fn short_segment(text: &str, max_words: usize, max_chars: usize) -> Option<(String, String)> {
    let norm = normalize(text);
    let words = norm.split(' ').filter(|w| !w.is_empty()).count();
    if words == 0 || words > max_words {
        return None;
    }
    let c = compact(&norm);
    (c.chars().count() <= max_chars).then_some((norm, c))
}

/// Variantes de la configuration en forme compacte normalisée, sans vide ni doublon.
fn prep_variants(v: &[String]) -> Vec<String> {
    let mut out: Vec<String> = v.iter().map(|x| compact(&normalize(x))).filter(|c| !c.is_empty()).collect();
    out.sort();
    out.dedup();
    out
}

/// « Fafao daholo » : un découpage de la forme compacte en <fafao> + <daholo>.
fn is_fafao_daholo(c: &str) -> bool {
    c.char_indices().skip(1).any(|(i, _)| FAFAO.accepts(&c[..i]) && DAHOLO.accepts(&c[i..]))
}

// ------------------------------------------------------------ reconnaisseurs

/// Reconnaisseur de la commande « coller » : « Apetaho » (et, si `legacy_sooa`, « Sooa colle »),
/// variantes de la configuration comprises.
#[derive(Debug, Clone, Default)]
pub struct PasteCommand {
    /// Anciennes commandes « Sooa » actives.
    legacy: bool,
    /// Variantes « Sooa colle » (`paste_variants`), forme compacte normalisée.
    extra: Vec<String>,
    /// Variantes « Apetaho » (`apetaho_variants`).
    extra_mg: Vec<String>,
    /// Mode malgache : variantes « Colle » (`colle_variants`).
    extra_fr: Vec<String>,
}

impl PasteCommand {
    /// Depuis la section `[commands]`.
    pub fn from_settings(s: &CommandSettings) -> Self {
        Self {
            legacy: s.legacy_sooa,
            extra: prep_variants(&s.paste_variants),
            extra_mg: prep_variants(&s.apetaho_variants),
            extra_fr: prep_variants(&s.colle_variants),
        }
    }

    /// Anciennes commandes actives, avec ces variantes « Sooa colle » (tests).
    #[cfg(test)]
    pub fn new(extra_variants: &[String]) -> Self {
        Self { legacy: true, extra: prep_variants(extra_variants), ..Default::default() }
    }

    /// Commande « coller » dans la langue du segment : en malgache, « Colle » seulement
    /// (`malgache::is_colle` ; Apetaho et les anciennes commandes sont coupés) ; en français,
    /// exactement [`Self::matches`].
    pub fn matches_in(&self, text: &str, malagasy: bool) -> bool {
        if malagasy { crate::malgache::is_colle(text, &self.extra_fr) } else { self.matches(text) }
    }

    /// Vrai si le segment entier est la commande « coller ».
    pub fn matches(&self, text: &str) -> bool {
        if let Some((_, c)) = short_segment(text, MG_MAX_WORDS, MG_MAX_COMPACT_CHARS)
            && (self.extra_mg.contains(&c) || APETAHO.accepts(&c))
        {
            return true;
        }
        self.legacy && self.matches_legacy(text)
    }

    fn matches_legacy(&self, text: &str) -> bool {
        let Some((norm, c)) = short_segment(text, MAX_WORDS, MAX_COMPACT_CHARS) else { return false };
        if self.extra.iter().any(|e| *e == c) {
            return true;
        }
        if soit_rest(&norm).is_some_and(|rest| VERB_FORMS.contains(&rest.as_str())) {
            return true;
        }
        VERB_FORMS.iter().filter_map(|v| c.strip_suffix(v)).any(call_ok)
    }
}

/// Forme de la commande « effacer » reconnue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanKind {
    /// « Fafao » (« Sooaclean ») : les N derniers mots.
    Words,
    /// « Fafao daholo » (« Sooaclean full ») : tout ce que Sooavoice a tapé dans le contexte courant.
    All,
}

/// Reconnaisseur de « Fafao » et « Fafao daholo » (et, si `legacy_sooa`, « Sooaclean » et
/// « Sooaclean full »), variantes de la configuration comprises.
#[derive(Debug, Clone, Default)]
pub struct CleanCommand {
    legacy: bool,
    extra_words: Vec<String>,
    extra_all: Vec<String>,
    extra_mg_words: Vec<String>,
    extra_mg_all: Vec<String>,
    /// Mode malgache : variantes « Efface » et « Efface tout ».
    extra_fr_words: Vec<String>,
    extra_fr_all: Vec<String>,
}

impl CleanCommand {
    /// Depuis la section `[commands]`.
    pub fn from_settings(s: &CommandSettings) -> Self {
        Self {
            legacy: s.legacy_sooa,
            extra_words: prep_variants(&s.clean_variants),
            extra_all: prep_variants(&s.clean_all_variants),
            extra_mg_words: prep_variants(&s.fafao_variants),
            extra_mg_all: prep_variants(&s.fafao_daholo_variants),
            extra_fr_words: prep_variants(&s.efface_variants),
            extra_fr_all: prep_variants(&s.efface_tout_variants),
        }
    }

    /// Commande « effacer » dans la langue du segment : en malgache, « Efface » et « Efface
    /// tout » seulement (Fafao et les anciennes commandes sont coupés) ; en français, exactement
    /// [`Self::matches`].
    pub fn matches_in(&self, text: &str, malagasy: bool) -> Option<CleanKind> {
        if malagasy {
            crate::malgache::efface_kind(text, &self.extra_fr_words, &self.extra_fr_all)
        } else {
            self.matches(text)
        }
    }

    /// Anciennes commandes actives, avec ces variantes « Sooaclean » (tests).
    #[cfg(test)]
    pub fn new(words_variants: &[String], all_variants: &[String]) -> Self {
        Self { legacy: true, extra_words: prep_variants(words_variants), extra_all: prep_variants(all_variants), ..Default::default() }
    }

    /// `Some` si le segment entier est une commande « effacer ». En cas de doute : `None` (le
    /// texte est alors tapé tel quel, visible et effaçable à la main).
    pub fn matches(&self, text: &str) -> Option<CleanKind> {
        if let Some((_, c)) = short_segment(text, MG_ALL_MAX_WORDS, MG_ALL_MAX_COMPACT_CHARS) {
            // « Fafao daholo » avant « Fafao » : plus spécifique.
            if self.extra_mg_all.contains(&c) || is_fafao_daholo(&c) {
                return Some(CleanKind::All);
            }
            if self.extra_mg_words.contains(&c) {
                return Some(CleanKind::Words);
            }
        }
        if let Some((_, c)) = short_segment(text, MG_MAX_WORDS, MG_MAX_COMPACT_CHARS)
            && FAFAO.accepts(&c)
        {
            return Some(CleanKind::Words);
        }
        if self.legacy { self.matches_legacy(text) } else { None }
    }

    fn matches_legacy(&self, text: &str) -> Option<CleanKind> {
        let (norm, c) = short_segment(text, CLEAN_MAX_WORDS, CLEAN_MAX_COMPACT_CHARS)?;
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

/// Reconnaisseur de « Alefa » (touche Entrée ; et, si `legacy_sooa`, « Sooa valide »), variantes
/// de la configuration comprises.
#[derive(Debug, Clone, Default)]
pub struct EnterCommand {
    legacy: bool,
    extra: Vec<String>,
    extra_mg: Vec<String>,
    /// Mode malgache : variantes « Envoie » (`envoie_variants`).
    extra_fr: Vec<String>,
}

impl EnterCommand {
    /// Depuis la section `[commands]`.
    pub fn from_settings(s: &CommandSettings) -> Self {
        Self {
            legacy: s.legacy_sooa,
            extra: prep_variants(&s.enter_variants),
            extra_mg: prep_variants(&s.alefa_variants),
            extra_fr: prep_variants(&s.envoie_variants),
        }
    }

    /// Anciennes commandes actives, avec ces variantes « Sooa valide » (tests).
    #[cfg(test)]
    pub fn new(extra_variants: &[String]) -> Self {
        Self { legacy: true, extra: prep_variants(extra_variants), ..Default::default() }
    }

    /// Forme de la commande Entrée dans la langue du segment : en malgache, `Envoie` seulement
    /// (Alefa et les anciennes commandes sont coupés) ; en français, exactement [`Self::form`].
    pub fn form_in(&self, text: &str, malagasy: bool) -> Option<EnterForm> {
        if malagasy {
            crate::malgache::is_envoie(text, &self.extra_fr).then_some(EnterForm::Envoie)
        } else {
            self.form(text)
        }
    }

    /// Vrai si le segment entier est la commande Entrée (quelle que soit sa forme).
    #[cfg(test)]
    pub fn matches(&self, text: &str) -> bool {
        self.form(text).is_some()
    }

    /// Forme reconnue, à soumettre à [`check_enter`] avant d'envoyer Entrée : `Alefa` (toutes
    /// ses transcriptions, « Alpha » compris, et `alefa_variants`), `Call` (« Sooa valide »…) ou
    /// `Soit` (« Soit valide »…).
    pub fn form(&self, text: &str) -> Option<EnterForm> {
        // 4 mots : « A.L.I.F. » (Whisper épelle parfois « Aléf »).
        if let Some((_, c)) = short_segment(text, MG_ALL_MAX_WORDS, MG_MAX_COMPACT_CHARS)
            && (self.extra_mg.contains(&c) || ALEFA.accepts(&c))
        {
            return Some(EnterForm::Alefa);
        }
        if !self.legacy {
            return None;
        }
        let (norm, c) = short_segment(text, MAX_WORDS, MAX_COMPACT_CHARS + 2)?;
        if self.extra.iter().any(|e| *e == c) {
            return Some(EnterForm::Call);
        }
        if soit_rest(&norm).is_some_and(|rest| VALID_FORMS.contains(&rest.as_str())) {
            return Some(EnterForm::Soit);
        }
        VALID_FORMS.iter().filter_map(|v| c.strip_suffix(v)).any(call_ok).then_some(EnterForm::Call)
    }
}

/// Reconnaisseur de « Amboary » (corriger ce que Sooavoice vient de taper), variantes de la
/// configuration comprises. Pas d'ancienne forme « Sooa ».
#[derive(Debug, Clone, Default)]
pub struct CorrectCommand {
    /// Variantes « Amboary » (`amboary_variants`).
    extra_mg: Vec<String>,
}

impl CorrectCommand {
    /// Depuis la section `[commands]`.
    pub fn from_settings(s: &CommandSettings) -> Self {
        Self { extra_mg: prep_variants(&s.amboary_variants) }
    }

    /// Vrai si le segment entier est la commande « corriger ».
    pub fn matches(&self, text: &str) -> bool {
        short_segment(text, MG_MAX_WORDS, MG_MAX_COMPACT_CHARS)
            .is_some_and(|(_, c)| self.extra_mg.contains(&c) || AMBOARY.accepts(&c))
    }

    /// Comme [`Self::matches`], dans la langue du segment : jamais pour un segment transcrit par le
    /// modèle malgache (« amboary » y est un mot ordinaire, et le correcteur est français).
    pub fn matches_in(&self, text: &str, malagasy: bool) -> bool {
        !malagasy && self.matches(text)
    }
}

// ------------------------------------------------------------ mode apprentissage

/// Mots et expressions français (ou techniques) courants : une forme apprise qui n'est faite que
/// de ces mots ressemble à une phrase normale (« la version alpha », « à l'effet »…) et ne doit
/// être ajoutée aux variantes qu'en connaissance de cause.
const FRENCH_GUARD: &[&str] = &[
    "a", "au", "aux", "ai", "as", "avait", "avec", "alors", "aller", "allez", "alpha", "alfa", "apres", "appel", "appeler",
    "appelle", "beta", "bon", "ca", "ce", "c", "ces", "cette", "da", "dans", "de", "des", "deux", "d", "du", "eau",
    "effet", "effets", "elle", "en", "est", "et", "eh", "euh", "fa", "fafa", "faire", "fait", "faut", "haut", "hein",
    "il", "j", "je", "l", "la", "le", "les", "lot", "lo", "ma", "mais", "me", "mes", "moi", "mon", "ne", "nous", "o",
    "oh", "on", "ou", "oui", "par", "pas", "papa", "peu", "peut", "pour", "qu", "que", "qui", "sa", "se", "si", "son",
    "sont", "sous", "sur", "t", "ta", "te", "tes", "toi", "ton", "tout", "tu", "un", "une", "va", "vous", "y", "version",
    "tete", "pete", "peter", "petale", "eta", "etat", "faux", "fau", "dalle",
];

/// Une forme transcrite est-elle risquée comme variante ? `Some(motif)` si elle n'est faite que
/// de mots français courants (« Alpha », « à l'effet », « fa fa »…), ou si elle est trop longue.
pub fn french_risk(text: &str) -> Option<String> {
    let norm = normalize(text);
    let words: Vec<&str> = norm.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return Some("rien de transcrit".into());
    }
    if words.len() > MG_ALL_MAX_WORDS {
        return Some(format!("{} mots (une commande en a 4 au plus)", words.len()));
    }
    if words.iter().all(|w| FRENCH_GUARD.contains(w)) {
        return Some(format!("« {norm} » est du français courant"));
    }
    None
}

/// `texte`, dit seul, est-il une commande vocale (en français ou en malgache) ou un mot du pilote ?
pub fn est_une_commande(texte: &str, c: &CommandSettings, p: &PilotSettings) -> bool {
    [false, true].into_iter().any(|mg| {
        PasteCommand::from_settings(c).matches_in(texte, mg)
            || CleanCommand::from_settings(c).matches_in(texte, mg).is_some()
            || EnterCommand::from_settings(c).form_in(texte, mg).is_some()
            || CorrectCommand::from_settings(c).matches_in(texte, mg)
    }) || PilotWords::from_settings(p).matches(texte).is_some()
}

/// Une règle de remplacement qui partirait de `texte` casserait-elle une commande ? Les
/// remplacements passent AVANT la reconnaissance des commandes : une forme de commande, ou un bout
/// d'une de ces formes (« daholo », « petaho »), ne doit jamais être remplacée.
pub fn gene_une_commande(texte: &str, c: &CommandSettings, p: &PilotSettings) -> bool {
    if est_une_commande(texte, c, p) {
        return true;
    }
    let forme = compact_form(texte);
    if forme.is_empty() || DAHOLO.accepts(&forme) {
        return true;
    }
    let mots_cles = [&APETAHO, &FAFAO, &DAHOLO, &ALEFA, &AMBOARY, &AJANONY, &ENY, &TSIA];
    let variantes = [
        &c.apetaho_variants, &c.fafao_variants, &c.fafao_daholo_variants, &c.alefa_variants, &c.amboary_variants,
        &c.colle_variants, &c.efface_variants, &c.efface_tout_variants, &c.envoie_variants,
        &p.ajanony_variants, &p.eny_variants, &p.tsia_variants,
    ];
    let anciennes: [&[&str]; 5] = [CALL_FORMS, VERB_FORMS, CLEAN_FORMS, FULL_FORMS, VALID_FORMS];
    let variantes_anciennes = [&c.paste_variants, &c.clean_variants, &c.clean_all_variants, &c.enter_variants];
    mots_cles.iter().flat_map(|k| k.forms).any(|f| f.contains(&forme))
        || crate::malgache::formes_des_commandes().any(|f| f.contains(&forme))
        || variantes.iter().any(|v| prep_variants(v).iter().any(|f| f.contains(&forme)))
        || (c.legacy_sooa
            && (anciennes.iter().any(|v| v.iter().any(|f| f.contains(&forme)))
                || variantes_anciennes.iter().any(|v| prep_variants(v).iter().any(|f| f.contains(&forme)))))
}

/// Forme compacte normalisée d'une phrase (« À pétaou. » → « apetaou ») : comparaison des
/// variantes apprises.
pub fn compact_form(text: &str) -> String {
    compact(&normalize(text))
}

// ------------------------------------------------------------ garde-fous de la touche Entrée

/// Forme sous laquelle la commande Entrée a été reconnue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnterForm {
    /// « Alefa » (aléfa, alef, aleph, alpha…, ou `alefa_variants`) : garde-fous complets, comme
    /// `Soit` (« Alpha » est un mot technique courant).
    Alefa,
    /// Appel « Sooa » (sooa, soa, swa…, à une lettre près, ou variante de la configuration).
    Call,
    /// « Soit / Sois / Soie / Soi valide » : du français courant (« il faut que ce | soit
    /// valide »), accepté seulement entre deux vraies pauses.
    Soit,
    /// « Envoie » du mode malgache (`envoie_variants` comprises) : garde-fous complets, mots de
    /// liaison malgaches (`malgache::LINKING_WORDS`) pour la phrase précédente.
    Envoie,
}

impl EnterForm {
    /// Garde-fous complets : pause avant mesurée par la détection de voix et vraie pause après.
    pub fn strict(self) -> bool {
        matches!(self, Self::Alefa | Self::Soit | Self::Envoie)
    }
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

/// Ce qu'on sait du segment « Alefa » / « … valide » et de ce qui l'entoure (mesures de la détection de voix).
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
    /// « Alefa » / « Soit valide » non suivi d'une vraie pause.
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

/// Dernier mot (normalisé) de la phrase s'il s'agit d'un mot de liaison (malgache pour « Envoie »).
fn trailing_linking_word(text: &str, form: EnterForm) -> Option<String> {
    let norm = normalize(text);
    let last = norm.rsplit(' ').next().filter(|w| !w.is_empty())?;
    let list = if form == EnterForm::Envoie { crate::malgache::LINKING_WORDS } else { LINKING_WORDS };
    list.contains(&last).then(|| last.to_string())
}

/// Garde-fous de la touche Entrée (elle exécute la ligne dans un terminal) :
/// - toutes formes : refus si la phrase précédente s'est terminée il y a moins de
///   `min_pause_ms` (inachevée sans ponctuation finale, ou simplement trop proche), ou si elle
///   finit par un mot de liaison il y a moins de 3 s ;
/// - « Alefa » (toutes ses formes, « Alpha » compris) et « Soit valide » (seulement si
///   `accept_soit`) : en plus, au moins `min_pause_ms` de silence avant (mesuré par la détection
///   de voix, début d'écoute compris) et au moins 0,6 s après (segment clos par une vraie pause).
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
            && let Some(word) = trailing_linking_word(text, c.form)
        {
            return Err(EnterRefusal::LinkingWord { word, ms });
        }
    }
    if c.form.strict() {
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
pub(crate) fn fold_accent(c: char) -> std::borrow::Cow<'static, str> {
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
        'š' | 'ș' | 'ş' => 's',
        'č' | 'ć' => 'c',
        'ž' => 'z',
        'œ' => return Cow::Borrowed("oe"),
        'æ' => return Cow::Borrowed("ae"),
        c => return Cow::Owned(c.to_string()),
    };
    Cow::Owned(base.to_string())
}

/// Distance d'édition (Levenshtein) sur les caractères ; chaînes courtes uniquement.
pub(crate) fn levenshtein(a: &str, b: &str) -> usize {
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
    fn remplacement_qui_generait_une_commande() {
        let c = CommandSettings { fafao_variants: vec!["fa faout lent".into()], efface_variants: vec!["efaka ilay".into()], ..Default::default() };
        let p = PilotSettings { eny_variants: vec!["Aini".into()], ..Default::default() };
        for t in ["Fafao", "fafaou", "Fafao daholo", "daholo", "Apetaho", "petaho", "Alefa", "Amboary", "Ajanony", "Eny", "Tsia", "Aini", "faout lent", "kaola", "Efaka ilay"] {
            assert!(gene_une_commande(t, &c, &p), "{t}");
        }
        for t in ["Kervadeck", "Tikéo", "Solenne Brian", "Ambohimangue", "Maisonlune"] {
            assert!(!gene_une_commande(t, &c, &p), "{t}");
            assert!(!est_une_commande(t, &c, &p), "{t}");
        }
        assert!(est_une_commande("Eny", &c, &p) && est_une_commande("kaola", &c, &p) && !est_une_commande("daholo", &c, &p));
        // Anciennes commandes « Sooa » : seulement si elles sont activées.
        assert!(!gene_une_commande("sowa", &c, &p));
        assert!(gene_une_commande("sowa", &CommandSettings { legacy_sooa: true, ..Default::default() }, &p));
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

    // ------------------------------------------------------------ mots-clés malgaches

    /// Tous les reconnaisseurs : commandes de la dictée, puis mots de contrôle du pilote.
    type Tous = (PasteCommand, CleanCommand, EnterCommand, CorrectCommand, PilotWords);

    fn tous(s: &CommandSettings, pilote: &PilotSettings) -> Tous {
        (
            PasteCommand::from_settings(s),
            CleanCommand::from_settings(s),
            EnterCommand::from_settings(s),
            CorrectCommand::from_settings(s),
            PilotWords::from_settings(pilote),
        )
    }

    /// Réglages par défaut : mots malgaches seuls (anciennes commandes « Sooa » désactivées).
    fn mg() -> Tous {
        tous(&CommandSettings::default(), &PilotSettings::default())
    }

    /// Ce que le segment déclenche : "coller", "fafao", "daholo", "entree", "corriger",
    /// "ajanony", "eny", "tsia" ou "". Plusieurs à la fois : échec (collision).
    fn what(t: &str, (p, c, e, k, w): &Tous) -> &'static str {
        let mut found = Vec::new();
        if p.matches(t) {
            found.push("coller");
        }
        match c.matches(t) {
            Some(CleanKind::Words) => found.push("fafao"),
            Some(CleanKind::All) => found.push("daholo"),
            None => {}
        }
        if e.form(t).is_some() {
            found.push("entree");
        }
        if k.matches(t) {
            found.push("corriger");
        }
        match w.matches(t) {
            Some(PilotControl::Stop) => found.push("ajanony"),
            Some(PilotControl::Yes) => found.push("eny"),
            Some(PilotControl::No) => found.push("tsia"),
            None => {}
        }
        assert!(found.len() <= 1, "{t:?} déclenche plusieurs commandes : {found:?}");
        found.first().copied().unwrap_or("")
    }

    #[test]
    fn apetaho_vrais_positifs() {
        let m = mg();
        for t in [
            "Apetaho", "Apetaho.", "apetaho !", "APETAHO", "Apetao.", "Apétaho.", "A petaho.", "Appétaux.", "Apetaou.",
            "À pétaou.", "Apeta haut.", "Apetahou.", "Apetau.", "À pétao !", "Apétao…", "A-petaho.", "Apeta, ho.",
            // À une lettre près (assez long, commence par « a »).
            "Apetaha.", "Apétaxo.", "Apetaoh.",
        ] {
            assert_eq!(what(t, &m), "coller", "devrait être « Apetaho » : {t:?}");
        }
    }

    #[test]
    fn fafao_vrais_positifs() {
        let m = mg();
        for t in ["Fafao", "Fafao.", "Fafa o.", "Fafaho.", "Fafaou.", "Fafaux.", "FAFAO !", "Fafau.", "Fa fa ou.", "Fafahou."] {
            assert_eq!(what(t, &m), "fafao", "devrait être « Fafao » : {t:?}");
        }
        for t in [
            "Fafao daholo", "Fafao daholo.", "Fafao, daholo !", "Fafao daolo.", "Fafao da olo.", "Fafaou dahoulou.",
            "Fafao d'ahol.", "Fafao daho lo.", "Fafa o da olo.", "Fafaho daolo.", "Fafaux daoulou.", "Fafaodaholo",
        ] {
            assert_eq!(what(t, &m), "daholo", "devrait être « Fafao daholo » : {t:?}");
        }
    }

    #[test]
    fn alefa_vrais_positifs() {
        let m = mg();
        for t in ["Alefa", "Alefa.", "Aléfa.", "Alépha.", "Alef.", "Aleph.", "Alpha.", "alpha", "À l'effa.", "Aléfa !", "Alefe.", "Alif.", "ALIF", "A.L.I.F.", "Alifa."] {
            assert_eq!(what(t, &m), "entree", "devrait être « Alefa » : {t:?}");
            assert_eq!(m.2.form(t), Some(EnterForm::Alefa), "garde-fous complets : {t:?}");
        }
    }

    #[test]
    fn mots_malgaches_faux_positifs_francais() {
        let m = mg();
        for t in [
            // Demandés par Florent.
            "alpha bêta", "la version alpha", "La version alpha.", "En version alpha.", "à l'effet", "À l'effet de.",
            "à pétaux", "À pétaux.", "fa fa", "Fa, fa.", "le fafa", "Le fafa.", "da olo", "Da olo.", "daholo",
            // Phrases normales.
            "Appelle-le.", "À peu près.", "Après tout.", "Apéro.", "Appétit.", "Bon appétit.", "Il a pété.", "À peter.",
            "Faux.", "Fa.", "Fado.", "Fafa.", "Fanfare.", "Il fait faux.", "La fable.", "Fais-le.",
            "Alors.", "Allez.", "Alfa Romeo.", "Alerte.", "À l'aide.", "Elle a fait.", "À la fin.", "Allez, fais-le.",
            "Alpha, bêta, gamma.", "Le code alpha.", "Alphabet.", "Alphanumérique.",
            "D'accord.", "Dalle.", "Diablo.", "Tout.", "Merci.", "Bonjour à tous.", "", "  ", "…",
            // Le mot-clé dans une phrase.
            "Apetaho le texte.", "Alors apetaho.", "Fafao le mot.", "Fafao tout de suite.", "Alefa maintenant.",
            "Il faut alefa.", "Fafao daholo merci.",
            // Anciennes commandes, désactivées par défaut.
            "Sooa colle.", "Soit col.", "Sooa clean.", "Sooaclean full.", "Sooa valide.", "Soit valide.",
        ] {
            assert_eq!(what(t, &m), "", "ne doit PAS être une commande : {t:?}");
        }
    }

    #[test]
    fn amboary_vrais_positifs() {
        let m = mg();
        for t in [
            "Amboary", "Amboary.", "amboary !", "AMBOARY", "Amboarny.", "Amboari.", "Ambouari.", "Ambo ari.",
            "Ambo, ary.", "Am bou ari.", "Amboarie !", "Ambouary…",
            // À une lettre près (assez long, commence par « a »).
            "Amboiry.", "Ambhoari.", "Amboarry.",
        ] {
            assert_eq!(what(t, &m), "corriger", "devrait être « Amboary » : {t:?}");
        }
    }

    #[test]
    fn amboary_jamais_en_malgache() {
        let k = CorrectCommand::from_settings(&CommandSettings::default());
        assert!(k.matches_in("Amboary.", false));
        assert!(!k.matches_in("Amboary.", true));
    }

    #[test]
    fn amboary_faux_positifs() {
        let m = mg();
        for t in [
            "Amboise.", "Ambroise.", "Ambiance.", "En bois rit.", "Un bois rit.", "Ambre.", "Embarquer.", "Ambulance.",
            "Amboary le texte.", "Il faut amboary.", "Amboary tout de suite.", "Amboarny maintenant.", "Amour.",
            "Ah bon, ah oui.", "À bord.",
        ] {
            assert_eq!(what(t, &m), "", "ne doit PAS être une commande : {t:?}");
        }
    }

    /// Chaque mot-clé ne déclenche que sa commande, mots du pilote compris (Ajanony, Eny, Tsia) :
    /// `what` échoue dès qu'un segment en déclenche deux.
    #[test]
    fn aucune_collision_entre_commandes() {
        let m = mg();
        let cas: &[(&str, &[&str])] = &[
            ("coller", &["Apetaho.", "À pétaou.", "Appétaux.", "Apetaha."]),
            ("fafao", &["Fafao.", "Fafaou.", "Fa fa ou."]),
            ("daholo", &["Fafao daholo.", "Fafa o da olo."]),
            ("entree", &["Alefa.", "Alpha.", "A.L.I.F.", "Alif."]),
            ("corriger", &["Amboary.", "Amboarny.", "Ambouari.", "Amboari."]),
            ("ajanony", &["Ajanony.", "À jeanne honni.", "Adjanouni", "Ajani.", "Achanuni."]),
            ("eny", &["Eny.", "Éni !", "Hé ni.", "E2"]),
            ("tsia", &["Tsia.", "Tia.", "Tsi a", "Ciao."]),
        ];
        for (attendu, textes) in cas {
            for t in *textes {
                assert_eq!(what(t, &m), *attendu, "{t:?}");
            }
        }
        // Les formes connues d'Amboary ne sont à une lettre d'aucune forme des autres mots-clés.
        for f in AMBOARY.forms {
            for k in [&APETAHO, &FAFAO, &DAHOLO, &ALEFA, &AJANONY, &ENY, &TSIA] {
                assert!(!k.accepts(f), "« {f} » est aussi un autre mot-clé");
                assert!(k.forms.iter().all(|g| levenshtein(f, g) > 2), "« {f} » trop proche d'un autre mot-clé");
            }
        }
    }

    #[test]
    fn legacy_sooa_on_off() {
        let off = CommandSettings { paste_variants: vec!["so colle".into()], enter_variants: vec!["zwa entree".into()], ..Default::default() };
        let on = CommandSettings { legacy_sooa: true, ..off.clone() };
        let (p0, c0, e0) = (PasteCommand::from_settings(&off), CleanCommand::from_settings(&off), EnterCommand::from_settings(&off));
        let (p1, c1, e1) = (PasteCommand::from_settings(&on), CleanCommand::from_settings(&on), EnterCommand::from_settings(&on));
        for t in ["Sooa colle.", "Soit col.", "So colle."] {
            assert!(!p0.matches(t) && p1.matches(t), "{t:?}");
        }
        for t in ["Sooa clean.", "Soit clean full."] {
            assert!(c0.matches(t).is_none() && c1.matches(t).is_some(), "{t:?}");
        }
        assert_eq!(e0.form("Sooa valide."), None);
        assert_eq!(e1.form("Sooa valide."), Some(EnterForm::Call));
        assert_eq!(e1.form("Soit valide."), Some(EnterForm::Soit));
        assert_eq!(e0.form("Zwa, entrée."), None);
        assert_eq!(e1.form("Zwa, entrée."), Some(EnterForm::Call));
        // Les mots malgaches restent actifs dans les deux cas.
        for p in [&p0, &p1] {
            assert!(p.matches("Apetaho."));
        }
        assert_eq!(c1.matches("Fafao daholo."), Some(CleanKind::All));
        assert_eq!(e1.form("Alpha."), Some(EnterForm::Alefa));
    }

    #[test]
    fn variantes_malgaches_de_la_configuration() {
        let s = CommandSettings {
            apetaho_variants: vec!["Pétaou".into()],
            fafao_variants: vec!["Faf ah".into()],
            fafao_daholo_variants: vec!["Fafa hou dolo".into()],
            alefa_variants: vec!["Halefa".into()],
            amboary_variants: vec!["En bois rit".into()],
            ..Default::default()
        };
        let m = tous(&s, &PilotSettings::default());
        assert_eq!(what("Pétaou !", &m), "coller");
        assert_eq!(what("En bois, rit.", &m), "corriger");
        assert_eq!(what("En bois rit fort.", &m), "");
        assert_eq!(what("Faf, ah.", &m), "fafao");
        assert_eq!(what("Fafa hou dolo.", &m), "daholo");
        assert_eq!(what("Halefa.", &m), "entree");
        assert_eq!(m.2.form("Halefa"), Some(EnterForm::Alefa));
        assert_eq!(what("Pétaou le texte.", &m), "");
    }

    #[test]
    fn alefa_garde_fous_comme_soit() {
        let e = EnterCommand::from_settings(&CommandSettings::default());
        let c = |text: &str, previous: Option<(&'static str, u32)>, pause: u32| EnterContext {
            form: e.form(text).expect("Alefa"),
            min_pause_ms: 1_200,
            accept_soit: false,
            vad_pause_before_ms: pause,
            previous,
            forced_cut: false,
            silence_after_ms: Some(800),
        };
        // Phrase inachevée juste avant (« la version | alpha ») : refusé.
        assert_eq!(check_enter(&c("Alpha.", Some(("on passe en version", 400)), 400)), Err(EnterRefusal::Unfinished { ms: 400 }));
        // « C'est la | alpha » : mot de liaison à moins de 3 s, refusé.
        assert!(matches!(check_enter(&c("alpha", Some(("C'est la", 1_500)), 1_500)), Err(EnterRefusal::LinkingWord { .. })));
        // Pause avant mesurée par la détection de voix, début d'écoute compris.
        assert_eq!(check_enter(&c("Alefa.", None, 300)), Err(EnterRefusal::PauseBefore { ms: 300 }));
        assert_eq!(check_enter(&c("Alefa.", None, 1_500)), Ok(()));
        assert_eq!(check_enter(&c("Alefa.", Some(("C'est bon.", 5_000)), 300)), Err(EnterRefusal::PauseBefore { ms: 300 }));
        // Vraie pause après.
        let mut x = c("Alpha", Some(("C'est bon.", 2_000)), 2_000);
        x.silence_after_ms = Some(200);
        assert_eq!(check_enter(&x), Err(EnterRefusal::PauseAfter { ms: 200 }));
        x.silence_after_ms = Some(700);
        assert_eq!(check_enter(&x), Ok(()));
        x.forced_cut = true;
        assert!(check_enter(&x).is_err());
        // accept_soit = false ne concerne pas « Alefa ».
        assert_eq!(check_enter(&c("Alefa", Some(("C'est bon.", 2_000)), 2_000)), Ok(()));
    }

    /// Mode français strictement inchangé : `*_in(…, false)` donne exactement la même réponse que
    /// les méthodes d'avant, réglages par défaut, anciennes commandes et variantes comprises.
    #[test]
    fn mode_francais_inchange_par_le_mode_malgache() {
        let base = CommandSettings {
            apetaho_variants: vec!["Pétaou".into()],
            alefa_variants: vec!["Halefa".into()],
            // Variantes du mode malgache : sans effet en français.
            colle_variants: vec!["Apéro".into()],
            envoie_variants: vec!["Allez".into()],
            efface_variants: vec!["Fafa".into()],
            ..Default::default()
        };
        let textes = [
            "Apetaho.", "Pétaou !", "Fafao.", "Fafao daholo.", "Alefa.", "Alpha.", "Halefa.", "Sooa colle.", "Soit valide.",
            "Sooaclean full.", "Colle.", "Efface.", "Efface tout.", "Envoie.", "Kaola.", "Efasa.", "Efa stoa.", "Aovoa.",
            "Apéro.", "Allez.", "Fafa.", "Bonjour à tous.", "", "Je colle le texte ici.",
        ];
        for s in [base.clone(), CommandSettings { legacy_sooa: true, ..base }] {
            let (p, c, e) = (PasteCommand::from_settings(&s), CleanCommand::from_settings(&s), EnterCommand::from_settings(&s));
            for t in textes {
                assert_eq!(p.matches_in(t, false), p.matches(t), "{t:?}");
                assert_eq!(c.matches_in(t, false), c.matches(t), "{t:?}");
                assert_eq!(e.form_in(t, false), e.form(t), "{t:?}");
            }
            // Les formes du mode malgache ne sont pas des commandes en français.
            for t in ["Kaola.", "Efasa.", "Efa stoa.", "Aovoa.", "Apéro.", "Allez."] {
                assert!(!p.matches(t) && c.matches(t).is_none() && e.form(t).is_none(), "{t:?}");
            }
        }
    }

    /// Mode malgache : mots malgaches et anciennes commandes coupés, commandes françaises actives.
    #[test]
    fn mode_malgache_commandes_francaises() {
        let s = CommandSettings { legacy_sooa: true, ..Default::default() };
        let (p, c, e) = (PasteCommand::from_settings(&s), CleanCommand::from_settings(&s), EnterCommand::from_settings(&s));
        for t in ["Apetaho.", "Fafao.", "Fafao daholo.", "Alefa.", "Alpha.", "Sooa colle.", "Sooaclean.", "Sooa valide.", "Soit valide."] {
            assert!(!p.matches_in(t, true), "{t:?}");
            assert_eq!(c.matches_in(t, true), None, "{t:?}");
            assert_eq!(e.form_in(t, true), None, "{t:?}");
        }
        assert!(p.matches_in("Kaola.", true));
        assert_eq!(c.matches_in("Efasa.", true), Some(CleanKind::Words));
        assert_eq!(c.matches_in("Efa stoa.", true), Some(CleanKind::All));
        assert_eq!(e.form_in("Aovoa.", true), Some(EnterForm::Envoie));
        assert!(EnterForm::Envoie.strict());
        // Variantes apprises en mode malgache, à part des variantes malgaches.
        let s = CommandSettings {
            colle_variants: vec!["Kala".into()],
            efface_variants: vec!["Efa sa".into()],
            efface_tout_variants: vec!["Efa so".into()],
            envoie_variants: vec!["Avoy".into()],
            apetaho_variants: vec!["Petahou".into()],
            ..Default::default()
        };
        let (p, c, e) = (PasteCommand::from_settings(&s), CleanCommand::from_settings(&s), EnterCommand::from_settings(&s));
        assert!(p.matches_in("Kala.", true) && !p.matches_in("Kala.", false));
        assert!(!p.matches_in("Petahou.", true) && p.matches_in("Petahou.", false));
        assert_eq!(c.matches_in("Efa sa.", true), Some(CleanKind::Words));
        assert_eq!(c.matches_in("Efa so.", true), Some(CleanKind::All));
        assert_eq!(e.form_in("Avoy.", true), Some(EnterForm::Envoie));
        assert_eq!(e.form_in("Avoy.", false), None);
    }

    /// « Envoie » : mêmes garde-fous que « Alefa », mots de liaison malgaches.
    #[test]
    fn envoie_garde_fous_et_mots_de_liaison_malgaches() {
        let c = |previous: Option<(&'static str, u32)>, pause: u32, after: u32| EnterContext {
            form: EnterForm::Envoie,
            min_pause_ms: 1_200,
            accept_soit: false,
            vad_pause_before_ms: pause,
            previous,
            forced_cut: false,
            silence_after_ms: Some(after),
        };
        assert_eq!(check_enter(&c(None, 1_500, 800)), Ok(()));
        assert_eq!(check_enter(&c(None, 300, 800)), Err(EnterRefusal::PauseBefore { ms: 300 }));
        assert_eq!(check_enter(&c(None, 1_500, 200)), Err(EnterRefusal::PauseAfter { ms: 200 }));
        assert_eq!(check_enter(&c(Some(("Tonga eto izahay.", 600)), 600, 800)), Err(EnterRefusal::PauseBefore { ms: 600 }));
        // « … sy. » (le modèle malgache ajoute toujours le point) : la phrase continuait.
        assert_eq!(
            check_enter(&c(Some(("Nividy mofo sy.", 2_000)), 2_000, 800)),
            Err(EnterRefusal::LinkingWord { word: "sy".into(), ms: 2_000 })
        );
        assert!(matches!(check_enter(&c(Some(("Mandeha any amin'ny.", 1_500)), 1_500, 800)), Err(EnterRefusal::LinkingWord { .. })));
        assert_eq!(check_enter(&c(Some(("Nividy mofo sy.", 3_500)), 3_500, 800)), Ok(()));
        // Les mots de liaison français ne valent pas pour « Envoie » (« la » n'est pas malgache), et
        // inversement pour « Alefa ».
        assert_eq!(check_enter(&c(Some(("Tsara la.", 2_000)), 2_000, 800)), Ok(()));
        let alefa = EnterContext { form: EnterForm::Alefa, ..c(Some(("Nividy mofo sy.", 2_000)), 2_000, 800) };
        assert_eq!(check_enter(&alefa), Ok(()));
    }

    #[test]
    fn risque_francais_des_formes_apprises() {
        assert!(french_risk("Alpha.").is_some());
        assert!(french_risk("à l'effet").is_some());
        assert!(french_risk("Fa fa.").is_some());
        assert!(french_risk("Le fafa").is_some());
        assert!(french_risk("La version alpha").is_some());
        assert!(french_risk("").is_some());
        assert!(french_risk("une phrase de plus de quatre mots").is_some());
        assert_eq!(french_risk("Apetahou"), None);
        assert_eq!(french_risk("Fafa ho"), None);
        assert_eq!(french_risk("Da olo"), None, "« olo » n'est pas du français… mais « da olo » seul n'est pas une commande");
    }

    /// Mesure : mots-clés malgaches lus par les voix françaises de Windows (graphies phonétiques,
    /// testdata/commandes-mg/make.ps1), transcrits avec trois prompts (res-sans, res-ancien,
    /// res-nouveau.txt, une ligne par fichier de liste.tsv). Hors dépôt (docs/MESURES.md).
    #[test]
    #[ignore = "nécessite testdata/commandes-mg (hors dépôt)"]
    fn mesure_mots_malgaches_transcrits() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join("commandes-mg");
        let liste = std::fs::read_to_string(dir.join("liste.tsv")).unwrap();
        let attendu: Vec<String> = liste.lines().map(|l| l.split('\t').nth(2).unwrap_or("").to_string()).collect();
        let m = mg();
        for reglage in ["sans", "ancien", "nouveau"] {
            let Ok(t) = std::fs::read_to_string(dir.join(format!("res-{reglage}.txt"))) else { continue };
            let mut ok = 0;
            for (got, want) in t.lines().zip(&attendu) {
                let w = match want.as_str() {
                    "apetaho" => "coller",
                    "alefa" => "entree",
                    other => other,
                };
                if what(got, &m) == w {
                    ok += 1;
                } else {
                    println!("{reglage} : non reconnu {got:?} (dit : {want})");
                }
            }
            println!("PROMPT {reglage} : {ok}/{} reconnus", attendu.len());
        }
    }

    #[test]
    fn mots_de_controle_du_pilote() {
        let w = PilotWords::from_settings(&PilotSettings::default());
        for t in ["Ajanony.", "Ajanoni !", "À jeanne honni.", "A janoni", "Adjanouni", "ajanoni", "À Jeanne."] {
            assert_eq!(w.matches(t), Some(PilotControl::Stop), "{t}");
        }
        for t in ["Eny.", "Éni !", "Hé ni.", "Énie", "Henni"] {
            assert_eq!(w.matches(t), Some(PilotControl::Yes), "{t}");
        }
        for t in ["Tsia.", "Tsya", "Tia.", "Tchia !", "Tsi a"] {
            assert_eq!(w.matches(t), Some(PilotControl::No), "{t}");
        }
        // Transcriptions du banc TTS (voix fr-FR de Windows, Whisper large-v3-turbo).
        for t in ["Ajanuni.", "Achenouni.", "Achanuni.", "Aja noni.", "Așanoi.", "Ajani.", "Ašenny.", "Alshanoni."] {
            assert_eq!(w.matches(t), Some(PilotControl::Stop), "{t}");
        }
        for t in ["Eny?", "E.ni.", "E2"] {
            assert_eq!(w.matches(t), Some(PilotControl::Yes), "{t}");
        }
        // Formes anglaises : jamais un oui (bruit, télévision).
        for t in ["Annie?", "Any?", "Any.", "Annie"] {
            assert_ne!(w.matches(t), Some(PilotControl::Yes), "{t}");
        }
        for t in ["Sia.", "Tja.", "Tsja.", "Siah.", "Ciao.", "Die Sia!", "Tiesa, ya?", "Diasaia."] {
            assert_eq!(w.matches(t), Some(PilotControl::No), "{t}");
        }
        // Jamais au milieu d'une phrase, ni pour du français proche.
        for t in [
            "Ajanony la tâche en cours",
            "Dis à Jeanne de venir",
            "Il le nie.",
            "Ni oui ni non",
            "Ça",
            "Oui",
            "Non",
            "Tiens",
            "Ennui",
            "Ajoute",
            "Ajonc",
            "Eny et Tsia",
            "",
        ] {
            assert_eq!(w.matches(t), None, "{t}");
        }
        // Variantes de la configuration.
        let s = PilotSettings {
            ajanony_variants: vec!["Arrête tout".into()],
            eny_variants: vec!["Ah ni".into()],
            tsia_variants: vec!["Si ya".into()],
            ..Default::default()
        };
        let w = PilotWords::from_settings(&s);
        assert_eq!(w.matches("Arrête tout !"), Some(PilotControl::Stop));
        assert_eq!(w.matches("Ah, ni."), Some(PilotControl::Yes));
        assert_eq!(w.matches("Si ya"), Some(PilotControl::No));
    }

    #[test]
    fn commande_transportable() {
        let j = serde_json::to_string(&Command::Clean { words: 5 }).unwrap();
        assert_eq!(j, r#"{"type":"clean","words":5}"#);
        assert_eq!(serde_json::to_string(&Command::CleanAll).unwrap(), r#"{"type":"clean_all"}"#);
        assert_eq!(serde_json::to_string(&Command::Paste).unwrap(), r#"{"type":"paste"}"#);
        assert_eq!(serde_json::to_string(&Command::Enter).unwrap(), r#"{"type":"enter"}"#);
        assert_eq!(serde_json::to_string(&Command::Correct).unwrap(), r#"{"type":"correct"}"#);
        let back: Command = serde_json::from_str(r#"{"type":"clean","words":4}"#).unwrap();
        assert_eq!(back, Command::Clean { words: 4 });
    }
}

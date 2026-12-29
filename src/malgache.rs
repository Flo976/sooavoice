//! Mode malgache de la dictée : w2v-BERT 2.0 CTC (Flo976/w2v-bert-malagasy, CC-BY-4.0),
//! exporté en int8 au format sherpa-onnx (contrat : docs/superpowers/specs/2026-12-21-mode-malgache-design.md).
//!
//! - Le modèle vit dans %LOCALAPPDATA%\Sooavoice\models\w2v-bert-malagasy-int8 (pas dans l'installateur).
//! - sherpa-onnx TERMINE le processus sur un modèle invalide : taille et SHA-256 sont vérifiées
//!   AVANT de lui passer le fichier, et `sherpa_status` (DLL chargée en différé) avant tout appel.
//! - Pas d'indice « pas de parole » ni de prompt : rejet du bruit par le débit de lettres
//!   ([`reject_reason`]), puis post-traitement minimal ([`postprocess`]) : remplacements de
//!   l'utilisateur, majuscule initiale, point final. Aucun nettoyage français.
//! - Seule la dictée passe par ce moteur ; réunions, pilote et banc restent en Whisper français
//!   (choix explicite de l'appelant, voir `engine::Voie`).

use crate::types::{BackendState, Replacement, SAMPLE_RATE, ToastKind};
use anyhow::{Context, Result, anyhow, bail};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Dossier du modèle, dans le dossier des modèles.
pub const MODEL_DIR: &str = "w2v-bert-malagasy-int8";
/// Réseau (export sherpa-onnx : model_type=w2v-bert-ctc, entrées input_features/input_lengths).
pub const MODEL_FILE: &str = "model.int8.onnx";
pub const MODEL_SIZE: u64 = 876_165_252;
pub const MODEL_SHA256: &str = "a34ddffccea47a18f773fccd70d4f968e2837ae022bca077d5bea826e6cc8625";
/// Vocabulaire CTC (blank = id 40 « <blk> », séparateur de mots U+2581).
pub const TOKENS_FILE: &str = "tokens.txt";
pub const TOKENS_SIZE: u64 = 220;
pub const TOKENS_SHA256: &str = "08ab7faea9e4c0c3b644db851d78eeeebfc60e990c1ccfbdc02efbff5430ee46";

/// Rejet du bruit (ce modèle n'a pas d'indice « pas de parole ») : un segment sans aucune lettre
/// est jeté ; un segment de moins de `NOISE_MAX_WORDS` mots l'est aussi si son débit est sous
/// `MIN_LETTERS_PER_S` lettres par seconde d'audio (souffle, clic ou toux transcrits en une ou
/// deux lettres isolées). Mesure sur 200 phrases dictées : voir docs/MESURES.md (mode malgache).
pub const MIN_LETTERS_PER_S: f32 = 2.0;
pub const NOISE_MAX_WORDS: usize = 3;
/// Audio plus court complété par du silence (l'extracteur de caractéristiques veut quelques trames).
const MIN_AUDIO_MS: usize = 1000;

/// Dictée en malgache EFFECTIVE (mode choisi ET modèle chargé) ; posé par le thread moteur.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Vrai si la dictée sort en malgache en ce moment (lu par app.rs et voicecmd.rs). Faux tant que
/// le modèle n'est pas chargé, et après un échec de chargement (la dictée reste en français).
#[allow(dead_code)] // tests seulement : la case du menu suit le réglage (`MenuSwitch`), les commandes la langue du segment (`Transcript::malagasy`)
pub fn dictation_is_malagasy() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

/// Réservé au thread moteur.
pub(crate) fn set_active(on: bool) {
    ACTIVE.store(on, Ordering::SeqCst);
}

/// Valeur de `EngineSettings::dictation_language` pour ce mode (l'autre est "fr").
pub const LANG_CODE: &str = "mg";

/// Vrai si le réglage demande la dictée en malgache.
pub fn wants_malagasy(dictation_language: &str) -> bool {
    dictation_language.trim().eq_ignore_ascii_case(LANG_CODE)
}

/// Fils d'onnxruntime : la moitié des cœurs logiques, de 2 à 8. Mesuré (Python, Core Ultra 7
/// 265K) : 0,36 s par phrase de 4,8 s sur 8 fils, 0,65 s sur 4 ; au-delà de 8 le gain est faible
/// et la machine perd en réactivité (le modèle tourne pendant que l'utilisateur travaille).
pub fn default_threads() -> i32 {
    let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    (n / 2).clamp(2, 8) as i32
}

/// Dossier du modèle malgache dans ce dossier de modèles.
pub fn model_dir(models_dir: &Path) -> PathBuf {
    models_dir.join(MODEL_DIR)
}

// ------------------------------------------------------------------ empreinte

/// SHA-256 d'un fichier (CNG de Windows, pas de dépendance en plus), en hexadécimal minuscule.
pub fn sha256_file(path: &Path) -> Result<String> {
    use windows::Win32::Security::Cryptography::{
        BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData,
    };
    let mut f = std::fs::File::open(path).with_context(|| format!("ouverture de {}", path.display()))?;
    let mut h = BCRYPT_HASH_HANDLE::default();
    // SAFETY : pseudo-poignée d'algorithme (Windows 10+), objet de hachage alloué par CNG et
    // détruit avant de sortir ; les tampons vivent pendant chaque appel.
    let st = unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut h, None, None, 0) };
    if st.is_err() {
        bail!("SHA-256 indisponible (BCryptCreateHash : {:#x})", st.0);
    }
    let mut buf = vec![0u8; 1 << 20];
    let r = (|| -> Result<[u8; 32]> {
        loop {
            let n = f.read(&mut buf).with_context(|| format!("lecture de {}", path.display()))?;
            if n == 0 {
                break;
            }
            let st = unsafe { BCryptHashData(h, &buf[..n], 0) };
            if st.is_err() {
                bail!("BCryptHashData : {:#x}", st.0);
            }
        }
        let mut out = [0u8; 32];
        let st = unsafe { BCryptFinishHash(h, &mut out, 0) };
        if st.is_err() {
            bail!("BCryptFinishHash : {:#x}", st.0);
        }
        Ok(out)
    })();
    let _ = unsafe { BCryptDestroyHash(h) };
    Ok(r?.iter().map(|b| format!("{b:02x}")).collect())
}

/// Vérifie taille puis SHA-256 d'un fichier attendu (message clair si absent ou abîmé).
pub fn verify_file(path: &Path, size: u64, sha256: &str) -> Result<()> {
    let meta = std::fs::metadata(path).map_err(|_| anyhow!("fichier introuvable : {}", path.display()))?;
    if !meta.is_file() {
        bail!("fichier introuvable : {}", path.display());
    }
    if meta.len() != size {
        bail!("fichier abîmé ou d'une autre version : {} ({} octets au lieu de {size})", path.display(), meta.len());
    }
    let got = sha256_file(path)?;
    if !got.eq_ignore_ascii_case(sha256) {
        bail!("fichier abîmé ou d'une autre version : {} (empreinte SHA-256 différente)", path.display());
    }
    Ok(())
}

/// Vérifie les deux fichiers du modèle (le petit d'abord).
pub fn verify_model(dir: &Path) -> Result<()> {
    verify_file(&dir.join(TOKENS_FILE), TOKENS_SIZE, TOKENS_SHA256)?;
    verify_file(&dir.join(MODEL_FILE), MODEL_SIZE, MODEL_SHA256)
}

// ------------------------------------------------------------------ moteur

/// Version de la DLL sherpa-onnx attendue (celle du crate). Une DLL plus ancienne (2.0.1, celle
/// de la version 0.1.3, restée après une copie incomplète) n'a pas les mêmes structures de
/// configuration (`w2v_bert_ctc` ajouté au milieu de `OfflineModelConfig`) : elle lirait une
/// configuration décalée et TERMINERAIT le processus. Le réglage "mg" étant rechargé à chaque
/// démarrage, l'appli ne démarrerait plus.
pub const SHERPA_VERSION: &str = "2.0.4";

/// Refuse une DLL sherpa-onnx d'une autre version (erreur propre : la dictée reste en français).
fn check_sherpa_version(found: &str) -> Result<()> {
    if found.trim() != SHERPA_VERSION {
        bail!("sherpa-onnx-c-api.dll en version {found} au lieu de {SHERPA_VERSION} (installation incomplète : réinstallez Sooavoice)");
    }
    Ok(())
}

/// Reconnaisseur malgache chargé (environ 1,6 Go de mémoire), gardé d'une phrase à l'autre.
pub struct Malagasy {
    rec: sherpa_onnx::OfflineRecognizer,
    pub dir: PathBuf,
    pub threads: i32,
    /// Durée totale du chargement, dont la vérification des empreintes (`verify_time`).
    pub load_time: Duration,
    pub verify_time: Duration,
}

impl Malagasy {
    /// Charge `models_dir`\w2v-bert-malagasy-int8, après `sherpa_status` et la vérification des
    /// empreintes. Ne plante jamais sur un fichier absent ou abîmé : l'anomalie revient en erreur.
    pub fn load(models_dir: &Path, threads: i32) -> Result<Self> {
        let t0 = Instant::now();
        let dir = model_dir(models_dir);
        verify_model(&dir).context("modèle malgache inutilisable")?;
        let verify_time = t0.elapsed();
        crate::meeting::diarize::sherpa_status().map_err(|e| anyhow!("sherpa-onnx indisponible : {e}"))?;
        check_sherpa_version(sherpa_onnx::version())?;
        let mut cfg = sherpa_onnx::OfflineRecognizerConfig::default();
        // sherpa-onnx ouvre les fichiers avec la page de code ANSI : nom court 8.3 si accents.
        cfg.model_config.w2v_bert_ctc.model = Some(crate::win::ansi_safe_path(&dir.join(MODEL_FILE))?);
        cfg.model_config.tokens = Some(crate::win::ansi_safe_path(&dir.join(TOKENS_FILE))?);
        cfg.model_config.num_threads = threads.max(1);
        cfg.model_config.provider = Some("cpu".into());
        cfg.model_config.debug = false;
        cfg.decoding_method = Some("greedy_search".into());
        let rec = sherpa_onnx::OfflineRecognizer::create(&cfg)
            .ok_or_else(|| anyhow!("modèle malgache refusé par sherpa-onnx ({})", dir.display()))?;
        Ok(Self { rec, dir, threads: threads.max(1), load_time: t0.elapsed(), verify_time })
    }

    /// Texte brut d'un segment 16 kHz mono (minuscules, sans ponctuation).
    pub fn transcribe(&self, samples: &[f32]) -> Result<String> {
        let min = SAMPLE_RATE as usize * MIN_AUDIO_MS / 1000;
        let padded;
        let input = if samples.len() < min {
            let mut v = samples.to_vec();
            v.resize(min, 0.0);
            padded = v;
            &padded[..]
        } else {
            samples
        };
        let stream = self.rec.create_stream();
        stream.accept_waveform(SAMPLE_RATE as i32, input);
        self.rec.decode(&stream);
        let r = stream.get_result().ok_or_else(|| anyhow!("pas de résultat du modèle malgache"))?;
        Ok(normalize_spaces(&r.text.replace('\u{2581}', " ")))
    }
}

// ------------------------------------------------------------------ post-traitement

fn normalize_spaces(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Raison de jeter un segment (bruit), ou None. `audio_ms` : durée du segment AVANT complément.
pub fn reject_reason(raw: &str, audio_ms: u32) -> Option<String> {
    let letters = raw.chars().filter(|c| c.is_alphabetic()).count();
    if letters == 0 {
        return Some("pas de parole (texte vide)".into());
    }
    let words = raw.split_whitespace().count();
    let rate = letters as f32 * 1000.0 / audio_ms.max(1) as f32;
    if words < NOISE_MAX_WORDS && rate < MIN_LETTERS_PER_S {
        return Some(format!("pas de parole (débit {rate:.1} lettres/s)"));
    }
    None
}

/// Majuscule initiale si le texte commence par une lettre (« 10 taona » reste tel quel).
fn upper_first_letter(s: &str) -> String {
    let mut it = s.chars();
    match it.next() {
        Some(c) if c.is_alphabetic() => c.to_uppercase().chain(it).collect(),
        _ => s.to_string(),
    }
}

/// Post-traitement malgache : rejet du bruit, remplacements de l'utilisateur, majuscule
/// initiale, point final. Renvoie (texte final, raison du rejet). Pas de nettoyage français
/// (`clean_transcript_ex`, `soften_unfinished_end`), pas de prompt. Coupes forcées en pleine
/// phrase : `forced_cut` (ce segment est coupé) retire le point final ; `after_cut` (le segment
/// d'avant l'était) retire la majuscule initiale, la phrase continue (la casse « intelligente »
/// de l'App est coupée en malgache : c'est ici que la jonction se fait).
pub fn postprocess(raw: &str, audio_ms: u32, replacements: &[Replacement], forced_cut: bool, after_cut: bool) -> (Option<String>, Option<String>) {
    let raw = normalize_spaces(raw);
    if let Some(why) = reject_reason(&raw, audio_ms) {
        return (None, Some(why));
    }
    let text = normalize_spaces(&crate::vocab::apply_replacements(&raw, replacements));
    if text.is_empty() {
        return (None, Some("vide après remplacements".into()));
    }
    let mut text = if after_cut { text } else { upper_first_letter(&text) };
    if !forced_cut && !text.ends_with(['.', '!', '?', '…']) {
        text.push('.');
    }
    (Some(text), None)
}

// ------------------------------------------------------------------ commandes vocales (D2)
//
// En mode malgache, les mots-clés malgaches (Apetaho, Fafao, Fafao daholo, Alefa) sont du
// malgache ordinaire : ils sont coupés, et remplacés par des commandes FRANÇAISES (« Colle »,
// « Efface », « Efface tout », « Envoie »), qu'aucune phrase malgache ne contient. Ce modèle les
// écrit à sa façon (alphabet malgache, minuscules, sans accents) : formes relevées au banc
// `malgache_commandes_tts` (voix Supertonic F1-M5 et voix de Windows, vitesses 0,8 / 1 / 1,25,
// passées dans ce modèle ; docs/MESURES.md), puis contrôlées contre un corpus malgache de
// 50 millions de mots (aucune forme acceptée n'y dépasse 1 occurrence par million comme mot,
// ses voisins à une lettre fréquents sont exclus).
//
// Règles (en plus de celles de l'appelant : segment isolé, jamais après une coupe forcée) :
// - un segment fait uniquement de mots malgaches courants ([`MG_COMMON`]) n'est jamais une
//   commande (« Ao voa. » s'écrit comme « aovoa », « Efa sa » comme « efasa ») ;
// - forme compacte (sans espaces) égale à une forme connue, ou à une variante apprise ;
// - tolérance d'une lettre seulement pour un segment d'UN mot, assez long (6 lettres, 7 pour
//   « Efface tout » ; forme et segment), de même première lettre qu'une forme connue, et absent
//   des formes exclues (sur 5 lettres, la tolérance prenait des mots malgaches rares : « kaoba »,
//   « efana », « angoa »… dans 32 millions de morceaux de phrases).

/// Mots malgaches courants (les plus fréquents d'un corpus de 50 millions de mots, plus des mots
/// de la conversation et les voisins des formes acceptées) : un segment qui n'est fait que de ces
/// mots n'est jamais une commande, et le mode apprentissage avertit avant de l'apprendre.
pub const MG_COMMON: &[&str] = &[
    "ny", "amin", "dia", "ao", "tsy", "na", "ireo", "sy", "ary", "taona", "no", "ho", "izany", "an", "izay",
    "tamin", "fa", "andro", "izy", "koa", "eo", "ity", "ilay", "tao", "misy", "azy", "ka", "hoe", "ara",
    "avy", "any", "indrindra", "io", "olona", "raha", "teny", "tany", "kaominina", "izao", "iray", "ihany",
    "toerana", "mba", "teo", "hita", "tena", "efa", "araka", "zavatra", "rehetra", "noho", "ivelany", "maro",
    "asa", "manana", "momba", "mponina", "aza", "toy", "malagasy", "teraka", "tsara", "mbola", "eto", "fomba",
    "ora", "rehefa", "natao", "azo", "hafa", "mety", "satria", "atao", "aho", "mpanao", "fotoana", "maty",
    "jeografia", "firenena", "nisy", "andriamanitra", "mpanoratra", "tokony", "kosa", "indray", "ireny",
    "lehibe", "soratra", "be", "roa", "hoy", "eny", "ahitana", "faritany", "hatramin", "voalohany", "afaka",
    "am", "manao", "ambany", "vaovao", "lasa", "kevitra", "hatrany", "faritra", "ianao", "mampiasa",
    "mpikambana", "avo", "toa", "anefa", "masoandro", "madagasikara", "tantara", "sady", "tahaka", "sary",
    "trano", "fiteny", "ry", "tonga", "inona", "manokana", "vao", "maha", "mpianatra", "aminy", "anjara",
    "endrika", "kely", "kokoa", "farany", "vehivavy", "hevitra", "tokoa", "nanao", "samy", "toe",
    "ankehitriny", "anao", "vahoaka", "mihitsy", "ireto", "isika", "faha", "nandritra", "javatra", "boky",
    "ohatra", "anaty", "mandritry", "karazana", "maso", "aloha", "sasany", "volana", "anarana", "nefa",
    "frantsay", "ankamaroan", "marina", "fanjakana", "maintsy", "saingy", "alalan", "nataon", "vola", "miasa",
    "olana", "vita", "fotsiny", "miaraka", "ambony", "ahy", "potoana", "te", "manodidina", "mikasika", "moa",
    "faharoa", "ve", "intsony", "telo", "olombelona", "manaraka", "izahay", "avokoa", "ady", "sehatra",
    "hetsika", "lehilahy", "fitaovana", "iny", "matetika", "maneho", "fiangonana", "atsimo", "ratsy",
    "nanomboka", "milaza", "tanteraka", "antony", "manome", "samihafa", "fiainana", "tsirairay", "rano",
    "mila", "bola", "nahazo", "nilaza", "fantatra", "filoha", "ray", "fampianarana", "orinasa", "hanao",
    "tanora", "janoary", "antsika", "monina", "loatra", "akaiky", "lavitra", "tsiahy", "mitovy", "foana",
    "andraikitra", "re", "mpampianatra", "mafy", "ampy", "masina", "ataon", "ampiasaina", "mitondra", "feno",
    "fiarahamonina", "antsoina", "fikambanana", "akory", "mazava", "mpanjaka", "afa", "tsaina", "ankizy",
    "resaka", "antananarivo", "fitsarana", "sekoly", "avaratra", "tsia", "ajanony", "apetaho", "fafao",
    "daholo", "alefa", "veloma", "misaotra", "azafady", "tompoko", "salama", "manahoana", "ahoana", "kaiza",
    "aiza", "oviana", "nahoana", "iza", "mandeha", "mankany", "avia", "mipetraka", "mihinana", "sakafo", "ok",
    "okay", "kaly", "kalo", "kala", "kolo", "kol", "voa", "avoaka", "efatra", "sa", "za", "izaho", "ianareo",
    "rahampitso", "omaly", "androany", "anio", "tiako", "tia", "fantatro", "aty", "e", "a", "i", "zany",
    "faly", "miverina", "mandry", "matory", "miresaka", "mihaino", "mijery", "mamaky", "manoratra", "alefaso",
    "apetraho", "fafana", "sasao", "esory", "esorina", "alaivo", "omeo", "ento", "avelao", "andao", "aleo",
    "tsotra", "sarotra",
];

/// Mots malgaches qui ne terminent pas une phrase : garde-fou de « Envoie » (comme les mots de
/// liaison français pour « Alefa ») : conjonctions, articles, prépositions et particules qui
/// annoncent une suite (« … sy | Envoie » : la phrase continuait).
pub const LINKING_WORDS: &[&str] = &[
    "sy", "ary", "fa", "ka", "na", "dia", "ny", "ilay", "i", "an", "amin", "tamin", "ho", "izay", "satria", "raha",
    "nefa", "kanefa", "mba", "tsy", "no", "sady", "noho", "hoe", "ireo",
];

/// Commande française dite en mode malgache, telle que ce modèle l'écrit.
struct FrWord {
    /// Formes compactes connues (normalisées, sans espaces).
    forms: &'static [&'static str],
    /// Mots malgaches à une lettre d'une forme connue : jamais pris par la tolérance.
    excluded: &'static [&'static str],
    max_words: usize,
    /// Longueur minimale (forme et segment) pour la tolérance d'une lettre.
    fuzzy_min_chars: usize,
    /// Formes acceptées bien que faites de mots courants : suite de mots absente du corpus
    /// (« efa sa » : 0 occurrence sur 50 millions de mots).
    common_ok: &'static [&'static str],
    /// Débuts de forme compacte qui autorisent la tolérance sur plusieurs mots (« efa stoha » pour
    /// « Efface tout ») ; sinon tolérance sur un seul mot.
    fuzzy_lead: &'static [&'static str],
}

/// Longueur maximale de la forme compacte (aucun calcul sur une longue phrase).
const FR_MAX_COMPACT_CHARS: usize = 16;
/// Mots au plus d'une variante apprise (bornes de `config::sanitize` : 3, ou 4 pour « Efface tout »).
const VARIANT_MAX_WORDS: usize = 4;

impl FrWord {
    fn accepts(&self, text: &str, extra: &[String]) -> bool {
        let norm = crate::voicecmd::normalize(text);
        let words: Vec<&str> = norm.split(' ').filter(|w| !w.is_empty()).collect();
        if words.is_empty() || words.len() > VARIANT_MAX_WORDS {
            return false;
        }
        let c: String = words.concat();
        // Variantes apprises : à l'identique (l'apprentissage a averti si c'était du malgache
        // courant), AVANT les bornes des formes connues : l'apprentissage accepte jusqu'à 3 mots et
        // 24 caractères (4 et 28 pour « Efface tout », `config::sanitize`).
        if extra.contains(&c) {
            return true;
        }
        if words.len() > self.max_words || c.chars().count() > FR_MAX_COMPACT_CHARS {
            return false;
        }
        if words.iter().all(|w| MG_COMMON.contains(w)) && !self.common_ok.contains(&c.as_str()) {
            return false;
        }
        if self.forms.contains(&c.as_str()) {
            return true;
        }
        let n = c.chars().count();
        (words.len() == 1 || self.fuzzy_lead.iter().any(|p| c.starts_with(p)))
            && !self.excluded.contains(&c.as_str())
            && (self.fuzzy_min_chars..=12).contains(&n)
            && self.forms.iter().any(|f| {
                f.chars().count() >= self.fuzzy_min_chars
                    && f.chars().next() == c.chars().next()
                    && crate::voicecmd::levenshtein(&c, f) <= 1
            })
    }
}

/// « Colle » (Ctrl+V) : surtout « kaola » au banc ; « kala », « kalo », « kaly » (mots malgaches)
/// et « kaa » (trop court) ne sont pas pris.
const COLLE: FrWord = FrWord {
    forms: &["kaola", "skaola", "raola", "kaole", "kaolo", "kolle", "kaol"],
    excluded: &[
        "saola", "ravola", "kamla", "ramla", "kaoka", "koller", "raoka", "kahlo", "kalla", "kolbe", "raila", "karla",
        "kaoma", "kalle", "kabola", "katla", "kollek", "karlo", "kabla", "kolo", "kala", "kalo", "kaly", "raona",
    ],
    max_words: 2,
    fuzzy_min_chars: 6,
    common_ok: &[],
    fuzzy_lead: &[],
};

/// « Efface » (les N derniers mots) : « efasa », « efa sa », « efasy »… ; « efa » (« déjà »),
/// « efa asa », « efa azy » (mots courants) ne sont pas pris, ni « efas » (« efa s » est aussi un
/// « Efface tout » écourté).
const EFFACE: FrWord = FrWord {
    forms: &["efasa", "efasy", "efazy", "evasa", "efvasa", "efase", "evaza", "efaze"],
    excluded: &["efaha", "efezy", "efany", "efatsy", "elasa", "evasan", "epasa", "efesa", "efatra"],
    max_words: 2,
    fuzzy_min_chars: 6,
    common_ok: &["efasa"],
    fuzzy_lead: &[],
};

/// « Efface tout » : « efa stoa », « efa sydoa », « efa zy doha »…, à une lettre près derrière
/// « efa s », « efa z » (« efa stoha » ; pas « efa boto ») ; « efa toa », « efatra » (« quatre »), « efa zato », « efa fito »
/// (« déjà cent », « déjà sept ») exclus.
const EFFACE_TOUT: FrWord = FrWord {
    forms: &[
        "efastoa", "efasitoa", "efasitoha", "efasitoto", "efasodoa", "efasdoa", "efasydoa", "efasydoha", "efazoto",
        "efazito", "efazotoa", "efazydoa", "efazydoha", "efazytoa", "efazodoha", "afastoa", "efasytoa", "efazitoa",
        "efastou", "efasytou",
    ],
    excluded: &["efatra", "efatoa", "efazoro", "efazato", "efafito"],
    max_words: 4,
    fuzzy_min_chars: 7,
    common_ok: &[],
    fuzzy_lead: &["efas", "efaz", "afas"],
};

/// « Envoie » (Entrée, garde-fous de pauses) : « aovoa », « avoa », « anvoa »… ; « avoaka »
/// (« sortir »), « voa », « mavo » et les formes proches de mots courants ne sont pas pris.
const ENVOIE: FrWord = FrWord {
    forms: &[
        "aovoa", "anvoa", "anvoay", "anvoao", "aovoaa", "avoasa", "avoa", "avoaa", "avoao", "envoa", "envoy", "anvoy",
        "anvoi", "anvoie", "envoi", "envoie",
    ],
    excluded: &[
        "avoaka", "aviavy", "avoahy", "avoavo", "aloavy", "ankoay", "avoaky", "avavy", "enjoy", "envoya", "afovoa",
        "avoana", "avoavy", "avoazy", "antoy", "avoay", "envie",
    ],
    max_words: 2,
    fuzzy_min_chars: 6,
    common_ok: &[],
    fuzzy_lead: &[],
};

/// Formes connues de ces commandes (forme compacte) : jamais la gauche d'un remplacement.
pub fn formes_des_commandes() -> impl Iterator<Item = &'static str> {
    [&COLLE, &EFFACE, &EFFACE_TOUT, &ENVOIE].into_iter().flat_map(|m| m.forms.iter().copied())
}

/// « Colle » seul (mode malgache), ou une variante `colle_variants` (forme compacte).
pub fn is_colle(text: &str, extra: &[String]) -> bool {
    COLLE.accepts(text, extra)
}

/// « Efface tout » (plus spécifique, d'abord) ou « Efface » seul (mode malgache).
pub fn efface_kind(text: &str, extra_words: &[String], extra_all: &[String]) -> Option<crate::voicecmd::CleanKind> {
    use crate::voicecmd::CleanKind;
    if EFFACE_TOUT.accepts(text, extra_all) {
        return Some(CleanKind::All);
    }
    EFFACE.accepts(text, extra_words).then_some(CleanKind::Words)
}

/// « Envoie » seul (mode malgache), à soumettre aux garde-fous de `voicecmd::check_enter`.
pub fn is_envoie(text: &str, extra: &[String]) -> bool {
    ENVOIE.accepts(text, extra)
}

/// Une forme apprise en mode malgache est-elle risquée comme variante ? `Some(motif)` si elle
/// n'est faite que de mots malgaches courants (« Efa sa », « Kala »…) ou si elle est trop longue.
pub fn malagasy_risk(text: &str) -> Option<String> {
    let norm = crate::voicecmd::normalize(text);
    let words: Vec<&str> = norm.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return Some("rien de transcrit".into());
    }
    if words.len() > EFFACE_TOUT.max_words {
        return Some(format!("{} mots (une commande en a 4 au plus)", words.len()));
    }
    if words.iter().all(|w| MG_COMMON.contains(w)) {
        return Some(format!("« {norm} » est du malgache courant"));
    }
    None
}

// ------------------------------------------------------------------ tests

// ------------------------------------------------------------------ menu (D4)
//
// Case « Dictée en malgache » du menu de l'icône. La case suit le réglage
// `[engine] dictation_language` ; le réglage suit le moteur : un échec de chargement le ramène à
// "fr" (case décochée). Réunions et pilote restent en Whisper français quel que soit le mode.

/// Bulles affichées à la bascule.
pub const MSG_LOADING: &str = "Chargement du modèle malgache…";
pub const MSG_MALAGASY: &str = "Dictée en malgache.";
pub const MSG_FRENCH: &str = "Dictée en français.";
pub const MSG_PILOT_BUSY: &str =
    "Tâche ou accord du pilote en cours : la langue de la dictée se change après.";
pub const MSG_MEETING: &str =
    "Réunion en cours : la langue de la dictée se change après la réunion (la réunion reste en français).";

/// Message d'un échec de chargement (modèle absent ou abîmé, sherpa-onnx indisponible).
pub fn load_error_message(e: &str) -> String {
    format!("Dictée en malgache impossible : {}. La dictée reste en français.", e.trim().trim_end_matches('.'))
}

/// Suivi de la bascule côté App : bulles, réglage, et pas de bulle répétée pour l'état du
/// moteur renvoyé après le chargement (`Backend(Loading)`, `DictationMode`, puis état final).
#[derive(Debug, Default)]
pub struct MenuSwitch {
    /// Modèle malgache chargé au moins une fois (gardé en mémoire : plus de bulle de chargement).
    loaded: bool,
    /// Bascules demandées par le menu, sans réponse du moteur encore.
    pending: u32,
    /// Chargement du modèle malgache attendu (menu ou démarrage), jusqu'à `DictationMode`.
    loading: bool,
    /// État du moteur avant le dernier `Backend(Loading)` d'un chargement malgache.
    before: Option<BackendState>,
}

impl MenuSwitch {
    /// Vrai pendant un chargement du modèle malgache (menu ou démarrage), jusqu'à la réponse du
    /// moteur : config.toml ne doit pas recevoir "mg" pendant ce temps (`App::save_config`).
    pub fn awaiting_load(&self) -> bool {
        self.loading
    }

    /// Au lancement : le moteur charge le modèle malgache tout seul si le réglage le demande.
    pub fn at_startup(dictation_language: &str) -> Self {
        Self { loading: wants_malagasy(dictation_language), ..Default::default() }
    }

    /// Clic sur la case : nouvelle valeur du réglage (`on` = malgache) et bulle immédiate.
    /// L'appelant envoie `SetDictationMode(on)` au moteur et enregistre la configuration.
    pub fn request(&mut self, on: bool, dictation_language: &mut String) -> Option<(&'static str, ToastKind)> {
        *dictation_language = if on { LANG_CODE } else { "fr" }.into();
        self.pending += 1;
        if !on {
            // Retour au français : immédiat (le modèle malgache reste en mémoire, rien à charger).
            Some((MSG_FRENCH, ToastKind::Info))
        } else if !self.loaded {
            self.loading = true;
            Some((MSG_LOADING, ToastKind::Info))
        } else {
            None
        }
    }

    /// Événement `Backend` : faux s'il ne faut pas refaire sa bulle (même état qu'avant le
    /// chargement du modèle malgache, renvoyé par le moteur après celui-ci).
    pub fn backend_toast(&mut self, previous: &BackendState, new: &BackendState) -> bool {
        if *new == BackendState::Loading {
            if self.loading {
                self.before = Some(previous.clone());
            }
            return true;
        }
        if self.loading {
            // Whisper finit de se charger avant le modèle malgache (démarrage) : bulle normale.
            return true;
        }
        self.before.take().is_none_or(|b| b != *new)
    }

    /// Réponse du moteur (`EngineEvent::DictationMode`) : bulle à afficher, et vrai si le réglage
    /// a changé (échec : retour à "fr", la case se décoche ; à enregistrer).
    pub fn on_engine(
        &mut self,
        malagasy: bool,
        error: Option<&str>,
        dictation_language: &mut String,
    ) -> (Option<(String, ToastKind)>, bool) {
        self.loading = false;
        let asked = self.pending > 0;
        self.pending = self.pending.saturating_sub(1);
        if malagasy {
            self.loaded = true;
        }
        if let Some(e) = error {
            let changed = wants_malagasy(dictation_language);
            *dictation_language = "fr".into();
            return (Some((load_error_message(e), ToastKind::Error)), changed);
        }
        // Bulle « Dictée en malgache » seulement pour une demande du menu encore voulue (deux clics
        // rapides : la dernière décide) ; au démarrage, rien.
        let toast = (asked && malagasy && wants_malagasy(dictation_language)).then(|| (MSG_MALAGASY.to_string(), ToastKind::Info));
        (toast, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_du_menu_premier_chargement_puis_bascules() {
        let mut lang = "fr".to_string();
        let mut s = MenuSwitch::at_startup(&lang);
        let gpu = BackendState::Gpu { device_name: "RTX".into() };
        // Démarrage en français : bulles du moteur normales.
        assert!(s.backend_toast(&BackendState::Loading, &gpu));
        // Cochée : bulle de chargement, réglage "mg".
        assert_eq!(s.request(true, &mut lang), Some((MSG_LOADING, ToastKind::Info)));
        assert_eq!(lang, "mg");
        assert!(s.backend_toast(&gpu, &BackendState::Loading));
        let (t, changed) = s.on_engine(true, None, &mut lang);
        assert_eq!(t, Some((MSG_MALAGASY.to_string(), ToastKind::Info)));
        assert!(!changed);
        // État final renvoyé après le chargement : pas de bulle répétée, une seule fois.
        assert!(!s.backend_toast(&BackendState::Loading, &gpu));
        let cpu = BackendState::CpuFallback { reason: "lent".into() };
        assert!(s.backend_toast(&gpu, &cpu));
        // Décochée : français tout de suite, rien à la réponse.
        assert_eq!(s.request(false, &mut lang), Some((MSG_FRENCH, ToastKind::Info)));
        assert_eq!(lang, "fr");
        assert_eq!(s.on_engine(false, None, &mut lang), (None, false));
        // Recochée : modèle déjà en mémoire, pas de bulle de chargement.
        assert_eq!(s.request(true, &mut lang), None);
        assert_eq!(s.on_engine(true, None, &mut lang).0, Some((MSG_MALAGASY.to_string(), ToastKind::Info)));
    }

    #[test]
    fn case_du_menu_echec_et_demarrage() {
        // Modèle absent au démarrage : erreur claire, réglage ramené à "fr" (case décochée).
        let mut lang = "mg".to_string();
        let mut s = MenuSwitch::at_startup(&lang);
        let cpu = BackendState::CpuFallback { reason: "VRAM".into() };
        assert!(s.backend_toast(&BackendState::Loading, &BackendState::Loading));
        assert!(s.backend_toast(&BackendState::Loading, &cpu), "état de Whisper : bulle normale");
        assert!(s.backend_toast(&cpu, &BackendState::Loading));
        let (t, changed) = s.on_engine(false, Some("modèle malgache inutilisable: fichier introuvable : x"), &mut lang);
        let (msg, kind) = t.unwrap();
        assert_eq!(kind, ToastKind::Error);
        assert!(msg.contains("fichier introuvable") && msg.ends_with("La dictée reste en français."), "{msg}");
        assert!(changed);
        assert_eq!(lang, "fr");
        assert!(!s.backend_toast(&BackendState::Loading, &cpu), "« CPU de secours » pas répété");
        // Démarrage réussi en malgache : pas de bulle.
        let mut lang = "mg".to_string();
        let mut s = MenuSwitch::at_startup(&lang);
        assert_eq!(s.on_engine(true, None, &mut lang), (None, false));
        assert_eq!(lang, "mg");
        // Deux clics rapides (cochée puis décochée) : pas de « Dictée en malgache » au final.
        let mut lang = "fr".to_string();
        let mut s = MenuSwitch::default();
        s.request(true, &mut lang);
        s.request(false, &mut lang);
        assert_eq!(s.on_engine(true, None, &mut lang).0, None);
        assert_eq!(s.on_engine(false, None, &mut lang).0, None);
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sooavoice-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn post_traitement_majuscule_point_remplacements() {
        let rep = vec![Replacement { from: "madagasikara".into(), to: "Madagasikara".into() }];
        let (t, r) = postprocess("  tonga  eto  madagasikara izahay ", 2500, &rep, false, false);
        assert_eq!(t.as_deref(), Some("Tonga eto Madagasikara izahay."));
        assert!(r.is_none());
        let (t, _) = postprocess("manao ahoana", 1200, &[], false, false);
        assert_eq!(t.as_deref(), Some("Manao ahoana."));
        // Chiffre en tête : pas de majuscule ; point déjà présent gardé, pas doublé.
        let (t, _) = postprocess("10 taona", 1500, &[], false, false);
        assert_eq!(t.as_deref(), Some("10 taona."));
        let (t, _) = postprocess("veloma.", 900, &[], false, false);
        assert_eq!(t.as_deref(), Some("Veloma."));
        // Pas de nettoyage français : un mot de fin « inachevé » garde son point.
        let (t, _) = postprocess("hoy aho fa", 1500, &[], false, false);
        // Phrase coupée de force en deux segments : pas de point au premier, pas de majuscule au
        // second (« Hoy aho fa tonga izy. », jamais « Hoy aho fa Tonga izy. ») ; un segment du
        // milieu (coupé, après une coupe) n'a ni l'un ni l'autre.
        let un = postprocess("hoy aho fa", 1500, &[], true, false).0.unwrap();
        let deux = postprocess("tonga izy", 1500, &[], false, true).0.unwrap();
        assert_eq!(format!("{un} {deux}"), "Hoy aho fa tonga izy.");
        assert_eq!(postprocess("ary koa", 1500, &[], true, true).0.as_deref(), Some("ary koa"));
        assert_eq!(t.as_deref(), Some("Hoy aho fa."));
        // Un remplacement qui vide le texte : jeté, avec un motif.
        let vide = vec![Replacement { from: "eny".into(), to: " ".into() }];
        let (t, r) = postprocess("eny", 900, &vide, false, false);
        assert!(t.is_none() && r.is_some());
    }

    #[test]
    fn rejet_du_bruit() {
        assert!(reject_reason("", 3000).unwrap().contains("vide"));
        assert!(reject_reason("  ", 3000).is_some());
        assert!(reject_reason("123", 1000).is_some());
        // Une lettre isolée sur 3 s de souffle : 0,3 lettre/s.
        assert!(reject_reason("a", 3000).unwrap().contains("débit"));
        assert!(reject_reason("e o", 4000).is_some());
        // Un mot court bien prononcé passe (« Eny » en 0,8 s : 3,75 lettres/s).
        assert!(reject_reason("eny", 800).is_none());
        // Trois mots ou plus : jamais jetés pour le débit.
        assert!(reject_reason("a b d", 9000).is_none());
        assert!(reject_reason("tsara ny andro anio", 1800).is_none());
        let (t, r) = postprocess("a", 3000, &[], false, false);
        assert!(t.is_none() && r.unwrap().starts_with("pas de parole"));
    }

    #[test]
    fn langue_de_dictee() {
        assert!(wants_malagasy("mg") && wants_malagasy(" MG "));
        assert!(!wants_malagasy("fr") && !wants_malagasy(""));
        assert!((2..=8).contains(&default_threads()));
    }

    #[test]
    fn empreinte_sha256_et_taille() {
        let dir = tmp("malgache-sha");
        let f = dir.join("faux.onnx");
        std::fs::write(&f, b"abc").unwrap();
        // Vecteurs de test FIPS 180-2.
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256_file(&f).unwrap(), abc);
        assert!(verify_file(&f, 3, abc).is_ok());
        let e = verify_file(&f, 4, abc).unwrap_err().to_string();
        assert!(e.contains("abîmé") && e.contains("octets"), "{e}");
        let e = verify_file(&f, 3, &"0".repeat(64)).unwrap_err().to_string();
        assert!(e.contains("SHA-256"), "{e}");
        let e = verify_file(&dir.join("absent"), 3, abc).unwrap_err().to_string();
        assert!(e.contains("introuvable"), "{e}");
        std::fs::write(&f, b"").unwrap();
        assert_eq!(sha256_file(&f).unwrap(), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        // Lecture en plusieurs blocs (plus de 1 Mio) : un million de « a ».
        std::fs::write(&f, vec![b'a'; 1_000_000]).unwrap();
        assert_eq!(sha256_file(&f).unwrap(), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
        // Un faux modèle n'arrive jamais jusqu'à sherpa : erreur claire, pas de plantage.
        let models = dir.join("models");
        std::fs::create_dir_all(model_dir(&models)).unwrap();
        std::fs::write(model_dir(&models).join(TOKENS_FILE), b"<blk> 40\n").unwrap();
        std::fs::write(model_dir(&models).join(MODEL_FILE), b"pas un onnx").unwrap();
        let e = verify_model(&model_dir(&models)).unwrap_err().to_string();
        assert!(e.contains("tokens.txt"), "{e}");
        let e = format!("{:#}", Malagasy::load(&models, 2).err().expect("doit échouer"));
        assert!(e.contains("inutilisable") && e.contains("abîmé"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn modele_absent_donne_une_erreur() {
        let dir = tmp("malgache-absent");
        let e = format!("{:#}", Malagasy::load(&dir, 2).err().expect("doit échouer"));
        assert!(e.contains("introuvable"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn quelle_commande(t: &str) -> &'static str {
        use crate::voicecmd::CleanKind;
        let c = is_colle(t, &[]);
        let e = efface_kind(t, &[], &[]);
        let v = is_envoie(t, &[]);
        assert!(u8::from(c) + u8::from(e.is_some()) + u8::from(v) <= 1, "deux commandes à la fois : {t:?}");
        match (c, e, v) {
            (true, _, _) => "colle",
            (_, Some(CleanKind::Words), _) => "efface",
            (_, Some(CleanKind::All), _) => "efface tout",
            (_, _, true) => "envoie",
            _ => "",
        }
    }

    /// Transcriptions relevées au banc `malgache_commandes_tts` (voix de synthèse françaises passées
    /// dans le vrai modèle) : chacune est reconnue, comme SA commande seulement.
    #[test]
    fn commandes_francaises_formes_du_banc() {
        for (attendu, formes) in [
            ("colle", &["kaola", "skaola", "raola", "Kaola.", "KAOLA !"][..]),
            ("efface", &["efasa", "efa sa", "efasy", "efazy", "efvasa", "evasa", "Efasa.", "Efa sa."]),
            (
                "efface tout",
                &[
                    "efa sydoha", "efa sitoto", "efa stoa", "efa zy doa", "efasdoa", "afa stoa", "efa sydoa", "efa sitoa",
                    "efa sodoa", "efa zoto", "efa sdoa", "efa zy toa", "efa zy doha", "efa zotoa", "efa zodoha", "efa zytoa",
                    "efa zito", "efa sitoha", "efasitoa", "efa sytoa", "efa sy tok", "efa ztoa", "efa zitoa", "efa zyto",
                    "efa stoha", "efa zo toa", "Efa stoa.",
                ],
            ),
            ("envoie", &["aovoa", "avoasa", "avoa", "anvoa", "anvoay", "avoaa", "aovoaa", "avoao", "anvoao", "anvoary", "Aovoa."]),
        ] {
            for t in formes {
                assert_eq!(quelle_commande(t), attendu, "{t:?}");
            }
        }
    }

    /// Jamais de commande sur du malgache courant : mots fréquents, voisins à une lettre des formes
    /// acceptées et suites de mots qui s'écrivent comme elles (« ao voa » = « aovoa »), relevés
    /// dans un corpus malgache de 50 millions de mots ; phrases et mots de la conversation.
    #[test]
    fn commandes_francaises_jamais_sur_du_malgache_courant() {
        for w in MG_COMMON {
            assert_eq!(quelle_commande(w), "", "mot courant : {w:?}");
        }
        for t in [
            // Voisins à une lettre (occurrences par million entre parenthèses).
            "koa", "kala", "kalo", "kaly", "kolo", "kol", "saola", "taola", "ravola", "kaoka", "kalla",
            "efa", "nefa", "efatra", "efaha", "efezy", "efany", "efatsy", "elasa", "epasa", "efesa", "evasan",
            "avoaka", "aviavy", "avoahy", "avoavo", "aloavy", "ankoay", "avoaky", "avona", "avoana", "voa", "mavo",
            "avy", "avo", "amboary",
            // Suites de mots dont la forme compacte est une forme acceptée ou en est voisine.
            "ao voa", "an voa", "a voa", "avo asa", "avo a", "avo ao", "avo avy", "avo azy", "avy ao", "ao koa",
            "efa sy", "efa za", "efa ny", "efa s", "efas", "efa tsy", "fa tsy", "efa asa", "efa azy", "efa aza", "efa toa",
            "fa toa", "nefa toa", "efa tia", "efa zato", "efa fito", "eo aza", "kol e", "ka ny",
            // Phrases et mots seuls de la conversation.
            "Eny.", "Tsia.", "Eny tompoko.", "Misaotra.", "Veloma.", "Azafady.", "Manao ahoana.", "Tsara.", "Efa.",
            "Efa vita.", "Avy aho.", "Avoaka.", "Alefa.", "Apetaho.", "Fafao.", "Fafao daholo.", "Ajanony.", "Kalo.",
            "Ao.", "Voa.", "Efatra.", "Efa ela.", "Mandehana.", "Andao.", "Aiza ?", "Inona ?",
        ] {
            assert_eq!(quelle_commande(t), "", "malgache courant : {t:?}");
        }
        // Le mot dans une phrase n'est jamais une commande.
        for t in ["Kaola ny varavarana.", "Efasa tsara.", "Aovoa izy.", "Efa stoa ve ianao ?"] {
            assert_eq!(quelle_commande(t), "", "{t:?}");
        }
        // Aucune forme connue n'est un mot courant (sinon elle ne servirait jamais).
        for w in [&COLLE, &EFFACE, &EFFACE_TOUT, &ENVOIE] {
            for f in w.forms {
                assert!(!MG_COMMON.contains(f), "{f:?}");
            }
        }
    }

    #[test]
    fn commandes_francaises_variantes_et_risque() {
        // Variante apprise : à l'identique (forme compacte), même si c'est du malgache courant.
        let v = vec!["efaasa".to_string(), "kala".to_string()];
        assert!(is_colle("Kala.", &v[1..]));
        assert!(!is_colle("Kala.", &[]));
        assert!(!is_colle("Kala tsara.", &v[1..]));
        assert_eq!(efface_kind("Efa asa.", &v[..1], &[]), Some(crate::voicecmd::CleanKind::Words));
        assert_eq!(efface_kind("Efa asa.", &[], &[]), None);
        assert!(malagasy_risk("Efa sa.").is_some());
        assert!(malagasy_risk("Kala").is_some());
        assert!(malagasy_risk("Kaulah").is_none());
        assert!(malagasy_risk("").is_some());
        assert!(malagasy_risk("efa sy doha ve izao").is_some());
        // Tolérance d'une lettre : un seul mot, même première lettre, assez long.
        assert_eq!(quelle_commande("skaolah"), "colle");
        assert_eq!(quelle_commande("kaolah"), "", "forme de 5 lettres : à l'identique seulement");
        assert_eq!(quelle_commande("kaul"), "");
        assert_eq!(quelle_commande("efasitoaa"), "efface tout");
        assert_eq!(quelle_commande("efa stoha"), "efface tout");
        assert_eq!(quelle_commande("efa zato"), "");
        assert_eq!(quelle_commande("efa boto"), "");
        assert_eq!(quelle_commande("efa hoto"), "");
        assert_eq!(quelle_commande("efa sy tokoa"), "");
        assert_eq!(quelle_commande("anvoaa"), "envoie");
        // Jamais sur une longue phrase.
        assert_eq!(quelle_commande(&"kaola ".repeat(50)), "");
    }

    /// Variante apprise au-delà des bornes des formes connues (3 mots pour « Colle », forme compacte
    /// de plus de 16 lettres pour « Efface tout ») : acceptée par l'apprentissage, donc reconnue.
    #[test]
    fn variantes_apprises_longues_reconnues() {
        let colle = crate::voicecmd::compact_form("ka o la");
        assert!(is_colle("Ka o la.", std::slice::from_ref(&colle)));
        assert!(!is_colle("Ka o la.", &[]));
        let tout = crate::voicecmd::compact_form("efa sitoha zydoahaa");
        assert!(tout.chars().count() > FR_MAX_COMPACT_CHARS);
        assert_eq!(efface_kind("Efa sitoha zydoahaa.", &[], std::slice::from_ref(&tout)), Some(crate::voicecmd::CleanKind::All));
        let envoie = crate::voicecmd::compact_form("a vo a");
        assert!(is_envoie("A vo a.", std::slice::from_ref(&envoie)));
        // Toujours à l'identique, jamais dans une phrase plus longue.
        assert!(!is_colle("Ka o la tsara izy.", std::slice::from_ref(&colle)));
        // Passée par la configuration (`prep_variants`) comme dans l'appli.
        let c = crate::types::CommandSettings { colle_variants: vec!["ka o la".into()], ..Default::default() };
        assert!(crate::voicecmd::PasteCommand::from_settings(&c).matches_in("Ka o la.", true));
    }

    #[test]
    fn version_de_sherpa_controlee() {
        assert!(check_sherpa_version(SHERPA_VERSION).is_ok());
        let e = check_sherpa_version("2.0.1").unwrap_err().to_string();
        assert!(e.contains("2.0.1") && e.contains(SHERPA_VERSION), "{e}");
    }

    /// Contrôle sur un corpus malgache (aucune commande dans aucun morceau de 1 à 4 mots de ses
    /// phrases) : `SOOAVOICE_TEST_REFS_MG` = refs.tsv (« fichier<TAB>référence ») ou texte brut
    /// (une phrase par ligne).
    #[test]
    #[ignore]
    fn commandes_francaises_corpus_malgache() {
        let Some(p) = std::env::var_os("SOOAVOICE_TEST_REFS_MG") else { return };
        let text = std::fs::read_to_string(&p).unwrap();
        let (mut phrases, mut morceaux) = (0, 0);
        let mut trouves: std::collections::BTreeMap<String, u32> = Default::default();
        for line in text.lines() {
            let r = line.split('\t').nth(1).unwrap_or(line);
            phrases += 1;
            let w: Vec<&str> = r.split_whitespace().collect();
            for n in 1..=4 {
                for m in w.windows(n) {
                    morceaux += 1;
                    let t = m.join(" ");
                    let c = quelle_commande(&t);
                    if !c.is_empty() {
                        *trouves.entry(format!("{c} : {t}")).or_default() += 1;
                    }
                }
            }
        }
        eprintln!("{phrases} phrases, {morceaux} morceaux de 1 à 4 mots, {} commandes : {trouves:?}", trouves.len());
        assert!(phrases > 0);
        assert!(trouves.is_empty());
    }

    /// Banc des commandes françaises du mode malgache (D2) : chaque commande synthétisée par les
    /// voix françaises installées (Supertonic F1..M5, voix de Windows), à plusieurs vitesses, puis
    /// transcrite par le vrai modèle malgache. Rien n'est joué. Formes relevées → `COLLE`, `EFFACE`,
    /// `EFFACE_TOUT`, `ENVOIE`. `cargo test --release -- --ignored --nocapture malgache_commandes_tts`.
    #[test]
    #[ignore]
    fn malgache_commandes_tts() {
        use crate::voix::{Reglage, Synthetiseur, VOIX};
        let m = Malagasy::load(&crate::engine::models_dir(), default_threads()).unwrap();
        let mut synth = Synthetiseur::default();
        let phrases = [("Colle.", "colle"), ("Efface.", "efface"), ("Efface tout.", "efface tout"), ("Envoie.", "envoie")];
        let mut lignes = Vec::new();
        for (p, attendu) in phrases {
            let mut formes: std::collections::BTreeMap<String, u32> = Default::default();
            let (mut n, mut ok, mut autre) = (0, 0, 0);
            for nom in VOIX {
                for vitesse in [0.8f32, 1.0, 1.25] {
                    let r = Reglage::new(nom, vitesse);
                    let Ok(a) = synth.synthetiser(&r, p) else { continue };
                    let Ok(mut s) = crate::audio::resample(&a.echantillons, a.frequence, SAMPLE_RATE) else { continue };
                    // Marges de silence comme un segment de la détection de voix.
                    let marge = vec![0.0f32; SAMPLE_RATE as usize * 3 / 10];
                    s = [marge.clone(), s, marge].concat();
                    let raw = m.transcribe(&s).unwrap();
                    let ms = (s.len() as u64 * 1000 / SAMPLE_RATE as u64) as u32;
                    let rejet = reject_reason(&raw, ms).map(|r| format!(" [jeté : {r}]")).unwrap_or_default();
                    let vu = quelle_commande(&raw);
                    eprintln!("{p} | {nom} x{vitesse} | {ms} ms | « {raw} »{rejet} → {vu:?}");
                    n += 1;
                    ok += u32::from(vu == attendu);
                    autre += u32::from(!vu.is_empty() && vu != attendu);
                    *formes.entry(raw).or_default() += 1;
                }
            }
            assert_eq!(autre, 0, "{p} pris pour une autre commande");
            lignes.push(format!("{p} : reconnu {ok}/{n} ; {formes:?}"));
        }
        for l in lignes {
            eprintln!("{l}");
        }
    }

    /// Test d'intégration avec le vrai modèle (%LOCALAPPDATA%\Sooavoice\models) :
    /// `cargo test --release -- --ignored malgache_vrai_modele`. `SOOAVOICE_TEST_WAV_MG` : un WAV malgache.
    #[test]
    #[ignore]
    fn malgache_vrai_modele() {
        let m = Malagasy::load(&crate::engine::models_dir(), default_threads()).unwrap();
        eprintln!("chargé en {:.2} s, {} fils", m.load_time.as_secs_f64(), m.threads);
        // Silence et bruit blanc faible : rien ne doit sortir après le rejet.
        let silence = vec![0.0f32; SAMPLE_RATE as usize * 2];
        let raw = m.transcribe(&silence).unwrap();
        eprintln!("silence : « {raw} »");
        assert!(postprocess(&raw, 2000, &[], false, false).0.is_none(), "silence transcrit : {raw}");
        let mut x: u32 = 12345;
        let noise: Vec<f32> = (0..SAMPLE_RATE as usize * 2)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((x >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.02
            })
            .collect();
        let raw = m.transcribe(&noise).unwrap();
        eprintln!("bruit : « {raw} »");
        assert!(postprocess(&raw, 2000, &[], false, false).0.is_none(), "bruit transcrit : {raw}");
        if let Some(wav) = std::env::var_os("SOOAVOICE_TEST_WAV_MG") {
            let s = crate::audio::load_wav_16k_mono(Path::new(&wav)).unwrap();
            let t = Instant::now();
            let raw = m.transcribe(&s).unwrap();
            eprintln!("{} ms : {raw}", t.elapsed().as_millis());
            assert!(!raw.is_empty());
        }
    }
}

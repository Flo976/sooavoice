//! Voix du pilote : un texte français dit dans les haut-parleurs.
//!
//! - **Synthèse locale** Supertonic-3 par sherpa-onnx, sur CPU (Whisper garde la carte graphique).
//!   Secours, ou choix « Windows » : la voix française de Windows (SAPI).
//! - **Lecture** séparée de la synthèse : un flux cpal sur la sortie par défaut, fermé deux
//!   secondes après la dernière phrase (un flux ouvert empêche la mise en veille du PC).
//! - **Coupure nette** : [`Poignee::couper`] n'envoie aucun message, il avance un compteur
//!   atomique lu par le rappel audio à chaque bloc (fondu de 5 ms, puis silence).
//!
//! Le texte dit n'est jamais écrit dans le journal.

use anyhow::{Context, Result, anyhow, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use sherpa_onnx::{GenerationConfig, OfflineTts, OfflineTtsConfig, OfflineTtsModelConfig, OfflineTtsSupertonicModelConfig};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tracing::{info, warn};

/// Voix proposées. Les dix premières sont celles de Supertonic-3, dans l'ordre de ses locuteurs
/// (`voice.bin` comparé aux styles publiés par l'éditeur : F1 à F5 = 0 à 4, M1 à M5 = 5 à 9).
pub const VOIX: [&str; 11] = ["F1", "F2", "F3", "F4", "F5", "M1", "M2", "M3", "M4", "M5", "Windows"];
const SUPERTONIC_DOSSIER: &str = "sherpa-onnx-supertonic-3-tts-int8-2026-05-11";
/// Pas de débruitage (5 = défaut de sherpa).
const SUPERTONIC_PAS: i32 = 5;
/// Laisse de la marge à Whisper.
const THREADS_SYNTHESE: i32 = 2;
/// Au-delà, une phrase est coupée à une virgule : la première partie sort plus vite.
const PHRASE_MAX: usize = 160;
/// Respiration entre deux phrases.
const PAUSE_MS: u32 = 200;
const FONDU_MS: u32 = 5;
/// La voix est dite « en cours » encore un peu après le dernier son (écho de la pièce).
const TRAINE: Duration = Duration::from_millis(300);
/// Flux fermé ce temps après la fin prévue (aussi quand la sortie est bloquée).
const FERMETURE: Duration = Duration::from_secs(2);
/// Attente au plus que l'utilisateur ait fini de parler ; au-delà, le texte n'est pas dit.
const ATTENTE_MAX: Duration = Duration::from_secs(10);
/// Le même délai pour une lecture demandée (réponse de ChatGPT, bloc `[lire]`) : elle est attendue,
/// et la bulle n'en montre qu'un extrait.
const ATTENTE_LECTURE: Duration = Duration::from_secs(60);
/// Texte long : son préparé d'avance au plus (mémoire bornée, presque rien à jeter à la coupure).
const AVANCE_MAX: Duration = Duration::from_secs(15);
/// Sans appel de la sortie audio depuis ce temps, plus rien ne sort : la voix ne parle plus.
const SORTIE_MUETTE: Duration = Duration::from_millis(500);
/// Textes suivis à la fois ([`Poignee::suivi`]) ; un texte plus ancien est rendu « perdu ».
const SUIVIS: usize = 8;

// =========================================================================== texte

/// Phrases prêtes à synthétiser : une par fin de phrase ou de ligne, caractères imprononçables
/// retirés, nombres en lettres. Vide s'il n'y a rien à dire.
pub fn phrases(texte: &str) -> Vec<String> {
    let mut out = Vec::new();
    for ligne in texte.lines() {
        for p in decouper(&nettoyer(ligne)) {
            let p = en_lettres(&p);
            let p = p.trim_matches(|c: char| matches!(c, ',' | ';' | ':' | '-') || c.is_whitespace());
            if p.chars().any(char::is_alphanumeric) {
                out.push(p.to_string());
            }
        }
    }
    out
}

/// Ne garde que ce que la voix sait lire (surtout pas de NUL : il ferait paniquer sherpa).
fn nettoyer(ligne: &str) -> String {
    let mut s = String::with_capacity(ligne.len());
    for c in ligne.chars() {
        match c {
            '’' => s.push('\''),
            '–' | '—' => s.push_str(", "),
            '&' => s.push_str(" et "),
            '@' => s.push_str(" arobase "),
            c if c.is_alphanumeric() => s.push(c),
            '.' | ',' | ';' | ':' | '!' | '?' | '…' | '\'' | '"' | '«' | '»' | '(' | ')' | '-' | '/' | '+' | '=' | '%' | '€'
            | '$' | '°' => s.push(c),
            _ => s.push(' '),
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ").replace(" ,", ",").replace(" .", ".")
}

/// Coupe aux fins de phrase, et à une virgule (à défaut une espace) au-delà de [`PHRASE_MAX`].
fn decouper(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for mot in s.split(' ') {
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(mot);
        let nu = mot.trim_end_matches(['»', '"', ')']);
        let abrege = matches!(nu, "M." | "MM." | "Mr." | "Dr." | "Me." | "St." | "n°.");
        if nu.ends_with(['.', '!', '?', '…']) && !abrege {
            out.push(std::mem::take(&mut cur));
        } else if cur.chars().count() > PHRASE_MAX {
            let fin = cur.rfind([',', ';', ':']).or_else(|| cur.rfind(' ')).map_or(cur.len(), |i| i + 1);
            let suite = cur.split_off(fin).trim_start().to_string();
            out.push(std::mem::replace(&mut cur, suite));
        }
    }
    out.push(cur);
    out
}

/// Nombres en lettres, morceaux séparés par une espace réunis d'abord (« 12 500 € », « 14 h 30 »).
fn en_lettres(s: &str) -> String {
    let sans_suite = |r: &str| !r.starts_with(char::is_alphanumeric);
    let mut mots: Vec<String> = Vec::new();
    // Le dernier mot peut recevoir un groupe de milliers / des minutes.
    let (mut milliers, mut minutes) = (false, false);
    for m in s.split_whitespace() {
        let n = m.chars().take_while(char::is_ascii_digit).count();
        let reste = &m[n..];
        let avant = mots.last().map(String::as_str).unwrap_or("");
        let avant_nombre = !avant.is_empty() && avant.chars().all(|c| c.is_ascii_digit());
        let signe = ["%", "€", "$", "k€", "M€"].iter().any(|x| m.strip_prefix(x).is_some_and(sans_suite));
        let heure = avant_nombre && avant.len() <= 2 && m.strip_prefix('h').is_some_and(sans_suite);
        let colle = (milliers && n == 3 && sans_suite(reste))
            || (minutes && n == 2 && sans_suite(reste))
            || (signe && avant.ends_with(|c: char| c.is_ascii_digit()))
            || heure;
        if colle {
            mots.last_mut().expect("mot précédent").push_str(m);
            milliers = milliers && n == 3 && reste.is_empty();
            minutes = heure && m == "h";
            continue;
        }
        // Après un autre nombre ou avec un zéro en tête : un numéro de téléphone, pas des milliers.
        milliers = (1..=3).contains(&n) && reste.is_empty() && !m.starts_with('0') && !avant_nombre;
        minutes = false;
        mots.push(m.to_string());
    }
    mots.iter().map(|m| lettres_du_mot(m)).collect::<Vec<_>>().join(" ")
}

fn lettres_du_mot(m: &str) -> String {
    if !m.contains(|c: char| c.is_ascii_digit()) {
        return m.to_string();
    }
    let utile = |c: char| c.is_alphanumeric() || matches!(c, '%' | '€' | '$' | '°');
    let debut = m.find(utile).unwrap_or(0);
    let fin = debut + m[debut..].trim_end_matches(|c| !utile(c)).len();
    let (avant, coeur, apres) = (&m[..debut], &m[debut..fin], &m[fin..]);
    let avant = avant.strip_suffix('-').map_or(avant.to_string(), |a| format!("{a}moins "));
    let dit = heure(coeur)
        .or_else(|| date(coeur))
        .or_else(|| montant(coeur))
        .or_else(|| ordinal(coeur))
        .unwrap_or_else(|| nombres_du_mot(coeur));
    format!("{avant}{dit}{apres}")
}

/// Chiffres seuls, `max` au plus.
fn chiffres(s: &str, max: usize) -> Option<u64> {
    if s.is_empty() || s.len() > max || !s.bytes().all(|b| b.is_ascii_digit()) { None } else { s.parse().ok() }
}

/// « 14h30 », « 9h », « 14:30 ».
fn heure(s: &str) -> Option<String> {
    let (h, min) = s.split_once(['h', 'H']).or_else(|| s.split_once(':').filter(|(_, m)| m.len() == 2))?;
    let h = chiffres(h, 2)?;
    let mut t = nombre_en_lettres(h);
    if matches!(h, 1 | 21) {
        t.push('e');
    }
    t.push_str(if h > 1 { " heures" } else { " heure" });
    if !min.is_empty() {
        let min = chiffres(min, 2).filter(|&m| m < 60)?;
        if min > 0 {
            t.push(' ');
            t.push_str(&nombre_en_lettres(min));
        }
    }
    Some(t)
}

/// « 18/12/2026 », « 18/12 » (mois sur deux chiffres : « 7/7 » et « 1/2 » n'en sont pas).
fn date(s: &str) -> Option<String> {
    const MOIS: [&str; 12] =
        ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];
    let p: Vec<&str> = s.split('/').collect();
    let jour = chiffres(p[0], 2).filter(|j| (1..=31).contains(j))?;
    let mois = p.get(1).filter(|m| m.len() == 2).and_then(|m| chiffres(m, 2)).filter(|m| (1..=12).contains(m))?;
    let jour = if jour == 1 { "premier".into() } else { nombre_en_lettres(jour) };
    let t = format!("{jour} {}", MOIS[mois as usize - 1]);
    match p.len() {
        2 => Some(t),
        3 if p[2].len() == 4 => Some(format!("{t} {}", nombre_en_lettres(chiffres(p[2], 4)?))),
        _ => None,
    }
}

/// « 12,50€ » : « douze euros cinquante ».
fn montant(s: &str) -> Option<String> {
    let (euros, cents) = s.strip_suffix('€')?.split_once(',').filter(|(_, c)| c.len() == 2)?;
    let (euros, cents) = (chiffres(euros, 12)?, chiffres(cents, 2)?);
    let t = format!("{} {}", nombre_en_lettres(euros), if euros > 1 { "euros" } else { "euro" });
    Some(if cents == 0 { t } else { format!("{t} {}", nombre_en_lettres(cents)) })
}

/// « 1er », « 1re », « 2e », « 3ème ».
fn ordinal(s: &str) -> Option<String> {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    match (chiffres(&s[..n], 4)?, &s[n..]) {
        (1, "er") => Some("premier".into()),
        (1, "re" | "ère") => Some("première".into()),
        (v @ 2.., "e" | "ème" | "eme") => {
            let mut t = sans_s_final(nombre_en_lettres(v));
            if t.ends_with('e') {
                t.pop();
            } else if t.ends_with("cinq") {
                t.push('u');
            } else if t.ends_with("neuf") {
                t.pop();
                t.push('v');
            }
            Some(t + "ième")
        }
        _ => None,
    }
}

/// Remplace chaque nombre du mot, et les signes qui suivent (« 40k€ », « 3,5% », « F1 »).
fn nombres_du_mot(m: &str) -> String {
    let mut out = String::new();
    let mut r = m;
    let mut apres_nombre = false;
    while let Some(c) = r.chars().next() {
        let n = r.bytes().take_while(u8::is_ascii_digit).count();
        if n > 0 {
            if out.ends_with(|c: char| c.is_alphanumeric() || c == '°') {
                out.push(' ');
            }
            out.push_str(&chaine_en_lettres(&r[..n]));
            r = &r[n..];
            apres_nombre = true;
            continue;
        }
        let suivi_chiffre = r[c.len_utf8()..].starts_with(|c: char| c.is_ascii_digit());
        let (mot, saut) = match c {
            ',' if apres_nombre && suivi_chiffre => (" virgule ", 1),
            '.' if apres_nombre && suivi_chiffre => (" point ", 1),
            _ if apres_nombre && r.starts_with("k€") => (" mille euros", "k€".len()),
            _ if apres_nombre && r.starts_with("M€") => (" millions d'euros", "M€".len()),
            '%' => (" pour cent", 1),
            '€' => (" euros", c.len_utf8()),
            '$' => (" dollars", 1),
            '°' if apres_nombre => (" degrés", c.len_utf8()),
            _ => ("", 0),
        };
        if saut > 0 {
            out.push_str(mot);
            r = &r[saut..];
        } else {
            if apres_nombre && c.is_alphabetic() {
                out.push(' ');
            }
            out.push(c);
            r = &r[c.len_utf8()..];
        }
        apres_nombre = false;
    }
    out.replace("n°", "numéro").replace("N°", "numéro")
}

/// Zéros de tête dits un par un (« 06 », « 0,05 ») ; au-delà de 999 milliards, chiffre par chiffre.
fn chaine_en_lettres(s: &str) -> String {
    let reste = s.trim_start_matches('0');
    let mut mots = vec!["zéro".to_string(); s.len() - reste.len()];
    match reste.parse::<u64>() {
        Ok(n) if n < 1_000_000_000_000 => mots.push(nombre_en_lettres(n)),
        _ => mots.extend(reste.bytes().map(|b| nombre_en_lettres((b - b'0') as u64))),
    }
    mots.join(" ")
}

/// Entier en lettres (« vingt et un », « quatre-vingts », « deux cent mille »).
fn nombre_en_lettres(n: u64) -> String {
    const UNITES: [&str; 17] = [
        "zéro", "un", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf", "dix", "onze", "douze", "treize",
        "quatorze", "quinze", "seize",
    ];
    const DIZAINES: [&str; 7] = ["", "dix", "vingt", "trente", "quarante", "cinquante", "soixante"];
    fn moins_de_cent(n: u64) -> String {
        match n {
            0..=16 => UNITES[n as usize].into(),
            17..=19 => format!("dix-{}", UNITES[n as usize - 10]),
            71 => "soixante et onze".into(),
            70..=79 => format!("soixante-{}", moins_de_cent(n - 60)),
            80 => "quatre-vingts".into(),
            81.. => format!("quatre-vingt-{}", moins_de_cent(n - 80)),
            _ => {
                let d = DIZAINES[n as usize / 10];
                match n % 10 {
                    0 => d.into(),
                    1 => format!("{d} et un"),
                    u => format!("{d}-{}", UNITES[u as usize]),
                }
            }
        }
    }
    fn moins_de_mille(n: u64) -> String {
        match (n / 100, n % 100) {
            (0, r) => moins_de_cent(r),
            (1, 0) => "cent".into(),
            (1, r) => format!("cent {}", moins_de_cent(r)),
            (c, 0) => format!("{} cents", UNITES[c as usize]),
            (c, r) => format!("{} cent {}", UNITES[c as usize], moins_de_cent(r)),
        }
    }
    if n == 0 {
        return UNITES[0].into();
    }
    let mut parts: Vec<String> = Vec::new();
    for (taille, nom) in [(1_000_000_000, "milliard"), (1_000_000, "million")] {
        let v = n / taille % 1000;
        if v > 0 {
            parts.push(format!("{} {nom}{}", moins_de_mille(v), if v > 1 { "s" } else { "" }));
        }
    }
    match n / 1000 % 1000 {
        0 => {}
        1 => parts.push("mille".into()),
        v => parts.push(format!("{} mille", sans_s_final(moins_de_mille(v)))),
    }
    if n % 1000 > 0 {
        parts.push(moins_de_mille(n % 1000));
    }
    parts.join(" ")
}

/// « deux cents », « quatre-vingts » : sans s devant « mille » ou « ième ».
fn sans_s_final(mut s: String) -> String {
    if s.ends_with("cents") || s.ends_with("vingts") {
        s.pop();
    }
    s
}

// =========================================================================== synthèse

/// Voix choisie. `locuteur` : `None` = voix de Windows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reglage {
    locuteur: Option<i32>,
    vitesse: f32,
}

impl Reglage {
    /// Nom inconnu : F1. Vitesse ramenée entre 0,7 et 1,5.
    pub fn new(nom: &str, vitesse: f32) -> Self {
        let i = VOIX.iter().position(|v| v.eq_ignore_ascii_case(nom.trim())).unwrap_or(0);
        Self {
            locuteur: (i < VOIX.len() - 1).then_some(i as i32),
            vitesse: if vitesse.is_finite() { vitesse.clamp(0.7, 1.5) } else { 1.0 },
        }
    }
}

/// Son synthétisé (mono).
pub struct Audio {
    pub echantillons: Vec<f32>,
    pub frequence: u32,
}

impl Audio {
    pub fn duree(&self) -> Duration {
        Duration::from_secs_f64(self.echantillons.len() as f64 / self.frequence.max(1) as f64)
    }
}

/// Synthèse sans lecture. Supertonic est chargé au premier besoin, une seule fois.
#[derive(Default)]
pub struct Synthetiseur {
    /// `Some(None)` : chargement essayé, en échec.
    supertonic: Option<Option<OfflineTts>>,
}

impl Synthetiseur {
    /// Charge ce que demande `r`.
    pub fn preparer(&mut self, r: &Reglage) {
        if r.locuteur.is_some() && self.supertonic.is_none() {
            let t0 = Instant::now();
            let tts = charger_supertonic();
            match &tts {
                Ok(_) => info!("voix : Supertonic chargé en {} ms", t0.elapsed().as_millis()),
                Err(e) => warn!("voix : Supertonic indisponible, voix de Windows à la place : {e:#}"),
            }
            self.supertonic = Some(tts.ok());
        }
    }

    /// Une phrase rendue par [`phrases`].
    pub fn synthetiser(&mut self, r: &Reglage, phrase: &str) -> Result<Audio> {
        self.preparer(r);
        let brut = match (r.locuteur, &self.supertonic) {
            (Some(sid), Some(Some(tts))) => supertonic(tts, sid, r.vitesse, phrase).or_else(|e| {
                warn!("voix : {e:#}, voix de Windows à la place");
                windows_sapi(r.vitesse, phrase)
            }),
            _ => windows_sapi(r.vitesse, phrase),
        }?;
        let echantillons = rogner_silences(&brut.echantillons, brut.frequence);
        if echantillons.is_empty() {
            bail!("synthèse vide");
        }
        Ok(Audio { echantillons, ..brut })
    }
}

fn charger_supertonic() -> Result<OfflineTts> {
    // Sans ses DLL, tout appel à sherpa arrêterait le processus ; un fichier manquant aussi.
    crate::meeting::diarize::sherpa_status().map_err(|e| anyhow!("sherpa-onnx indisponible : {e}"))?;
    let dossier = crate::config::models_dir()?.join(SUPERTONIC_DOSSIER);
    let f = |n: &str| -> Result<Option<String>> {
        let p = dossier.join(n);
        if !p.is_file() {
            bail!("{} manque (scripts\\fetch-models.ps1)", p.display());
        }
        Ok(Some(crate::win::ansi_safe_path(&p)?))
    };
    let model = OfflineTtsModelConfig {
        num_threads: THREADS_SYNTHESE,
        provider: Some("cpu".into()),
        supertonic: OfflineTtsSupertonicModelConfig {
            duration_predictor: f("duration_predictor.int8.onnx")?,
            text_encoder: f("text_encoder.int8.onnx")?,
            vector_estimator: f("vector_estimator.int8.onnx")?,
            vocoder: f("vocoder.int8.onnx")?,
            tts_json: f("tts.json")?,
            unicode_indexer: f("unicode_indexer.bin")?,
            voice_style: f("voice.bin")?,
        },
        ..Default::default()
    };
    let config = OfflineTtsConfig { model, max_num_sentences: 1, silence_scale: 0.2, ..Default::default() };
    OfflineTts::create(&config).ok_or_else(|| anyhow!("modèle refusé par sherpa-onnx"))
}

fn supertonic(tts: &OfflineTts, sid: i32, vitesse: f32, phrase: &str) -> Result<Audio> {
    if phrase.contains('\0') {
        bail!("texte invalide");
    }
    let g = GenerationConfig {
        sid,
        speed: vitesse,
        num_steps: SUPERTONIC_PAS,
        extra: Some(HashMap::from([("lang".to_string(), serde_json::Value::from("fr"))])),
        ..Default::default()
    };
    let a = tts
        .generate_with_config(phrase, &g, None::<fn(&[f32], f32) -> bool>)
        .ok_or_else(|| anyhow!("synthèse Supertonic en échec"))?;
    Ok(Audio { echantillons: a.samples().to_vec(), frequence: a.sample_rate().max(1) as u32 })
}

/// Pas de voix du système hors de Windows : le message que donnerait un poste sans voix.
#[cfg(not(windows))]
fn windows_sapi(_vitesse: f32, _phrase: &str) -> Result<Audio> {
    Err(anyhow!(crate::sys::pas_encore("voix du système")))
}

/// Voix française de Windows, rendue en mémoire : même lecture et même coupure que l'autre.
#[cfg(windows)]
fn windows_sapi(vitesse: f32, phrase: &str) -> Result<Audio> {
    use windows::Win32::Media::Audio::{WAVE_FORMAT_PCM, WAVEFORMATEX};
    use windows::Win32::Media::Speech::{
        ISpObjectToken, ISpObjectTokenCategory, ISpStream, ISpVoice, SPF_IS_NOT_XML, SpObjectTokenCategory, SpStream, SpVoice,
    };
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, STREAM_SEEK_SET};
    use windows::Win32::UI::Shell::SHCreateMemStream;
    use windows::core::{GUID, HSTRING, PCWSTR, w};
    const SPDFID_WAVEFORMATEX: GUID = GUID::from_u128(0xc31adbae_527f_4ff5_a230_f62bb61ff70c);
    const FREQUENCE: u32 = 22_050;
    // Voix de bureau d'abord, puis celles des réglages de Windows.
    const CATEGORIES: [PCWSTR; 2] = [
        w!("HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Speech\\Voices"),
        w!("HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Speech_OneCore\\Voices"),
    ];
    // SAFETY : COM initialisé sur ce fil (déjà fait, même autrement : sans effet) ; chaînes,
    // format et tampons locaux valides pendant chaque appel, flux en mémoire compté par COM.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let francaise = |id: PCWSTR| -> windows::core::Result<ISpObjectToken> {
            let c: ISpObjectTokenCategory = CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL)?;
            c.SetId(id, false)?;
            c.EnumTokens(w!("Language=40C"), None)?.Item(0)
        };
        let jeton =
            CATEGORIES.into_iter().find_map(|c| francaise(c).ok()).ok_or_else(|| anyhow!("aucune voix française dans Windows"))?;
        let memoire = SHCreateMemStream(None).ok_or_else(|| anyhow!("mémoire insuffisante"))?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: FREQUENCE,
            nAvgBytesPerSec: FREQUENCE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let flux: ISpStream = CoCreateInstance(&SpStream, None, CLSCTX_ALL)?;
        flux.SetBaseStream(&memoire, &SPDFID_WAVEFORMATEX, &format)?;
        let voix: ISpVoice = CoCreateInstance(&SpVoice, None, CLSCTX_ALL)?;
        voix.SetVoice(&jeton)?;
        voix.SetOutput(&flux, false)?;
        // Échelle de SAPI : −10 à 10, soit du tiers au triple de la vitesse.
        voix.SetRate((10.0 * vitesse.ln() / 3f32.ln()).round() as i32)?;
        voix.Speak(&HSTRING::from(phrase), SPF_IS_NOT_XML.0 as u32, None)?;
        memoire.Seek(0, STREAM_SEEK_SET, None)?;
        let mut octets = Vec::new();
        let mut bloc = [0u8; 16 * 1024];
        loop {
            let mut lus = 0u32;
            memoire.Read(bloc.as_mut_ptr().cast(), bloc.len() as u32, Some(&mut lus)).ok()?;
            if lus == 0 {
                break;
            }
            octets.extend_from_slice(&bloc[..lus as usize]);
        }
        let echantillons = octets.chunks_exact(2).map(|o| i16::from_le_bytes([o[0], o[1]]) as f32 / 32_768.0).collect();
        Ok(Audio { echantillons, frequence: FREQUENCE })
    }
}

/// Retire le silence de tête et de queue (Supertonic en met plus d'une demi-seconde de chaque
/// côté) : seuil à 2 % de la crête, 20 ms gardées avant, 60 ms après.
fn rogner_silences(ech: &[f32], frequence: u32) -> Vec<f32> {
    let crete = ech.iter().fold(0f32, |m, v| m.max(v.abs()));
    let seuil = (crete * 0.02).max(0.005);
    let (Some(debut), Some(fin)) = (ech.iter().position(|v| v.abs() > seuil), ech.iter().rposition(|v| v.abs() > seuil)) else {
        return Vec::new();
    };
    let ms = |n: usize| frequence as usize * n / 1000;
    ech[debut.saturating_sub(ms(20))..(fin + 1 + ms(60)).min(ech.len())].to_vec()
}

// =========================================================================== lecture

struct Partage {
    /// Numéro du dernier texte demandé.
    seq: AtomicU64,
    /// Tout texte de numéro ≤ `coupe` est coupé, ou ne commence pas.
    coupe: AtomicU64,
    /// Une phrase est confiée à la sortie, ou la suivante du même texte se prépare.
    suite: AtomicBool,
    /// Fin du son audible, traîne comprise (ms depuis `origine`).
    jusqua: AtomicU64,
    /// Dernier appel de la sortie audio (ms depuis `origine`). Sans lui, une sortie débranchée ou un
    /// fil mort laisseraient `suite` à vrai, donc le micro sourd.
    battement: AtomicU64,
    /// Un texte n'a pas pu être dit (sous-commande d'essai).
    echec: AtomicBool,
    /// Suivi des derniers textes, par numéro modulo [`SUIVIS`] : écrit sans verrou par le rappel audio.
    suivis: [Case; SUIVIS],
    origine: Instant,
}

/// Suivi d'un texte. Instants en ms depuis `origine`, plus un (0 : pas encore).
#[derive(Default)]
struct Case {
    n: AtomicU64,
    debut: AtomicU64,
    fin: AtomicU64,
    perdu: AtomicBool,
}

/// Où en est un texte demandé à la voix (numéro rendu par [`Voix::dire`]) : ce qui est réellement
/// sorti, pas ce qui a été demandé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suivi {
    /// Demandé, aucun son encore.
    Attente,
    /// Son en cours depuis `debut`.
    EnCours { debut: Instant },
    /// Dit jusqu'au bout, sans coupure.
    Dit { debut: Instant, fin: Instant },
    /// Ne sera pas, ou plus, dit en entier : abandonné, en échec, coupé avant la fin, sans rien de
    /// prononçable, ou numéro qui n'est plus suivi.
    Perdu,
}

/// Coupure et état de la voix, sans verrou : à donner aux fils du micro et du clavier. Peut
/// exister avant la voix, et lui survivre.
#[derive(Clone)]
pub struct Poignee(Arc<Partage>);

impl Default for Poignee {
    fn default() -> Self {
        Self(Arc::new(Partage {
            seq: AtomicU64::new(0),
            coupe: AtomicU64::new(0),
            suite: AtomicBool::new(false),
            jusqua: AtomicU64::new(0),
            battement: AtomicU64::new(0),
            echec: AtomicBool::new(false),
            suivis: Default::default(),
            origine: Instant::now(),
        }))
    }
}

impl Poignee {
    /// Fait taire la voix au prochain bloc audio (≈ 10 ms) et vide la file. Ce qui est coupé
    /// n'est jamais repris ; ce qui est demandé ensuite est dit.
    pub fn couper(&self) {
        self.0.coupe.fetch_max(self.0.seq.load(Ordering::SeqCst), Ordering::SeqCst);
    }

    /// Vrai de la première à la dernière donnée audible, plus 300 ms. Faux si la sortie ne répond
    /// plus : le micro ne doit jamais rester sourd derrière une voix muette.
    pub fn parle(&self) -> bool {
        let vivante = || self.maintenant() < self.0.battement.load(Ordering::SeqCst) + SORTIE_MUETTE.as_millis() as u64;
        (self.0.suite.load(Ordering::SeqCst) && vivante()) || self.maintenant() < self.0.jusqua.load(Ordering::SeqCst)
    }

    /// Où en est le texte `n` : rien entendu, en cours, dit en entier, ou perdu.
    pub fn suivi(&self, n: u64) -> Suivi {
        let c = self.case(n);
        if c.n.load(Ordering::SeqCst) != n {
            return Suivi::Perdu;
        }
        let instant = |ms: u64| self.0.origine + Duration::from_millis(ms - 1);
        match (c.debut.load(Ordering::SeqCst), c.fin.load(Ordering::SeqCst)) {
            (d, f) if d > 0 && f > 0 => Suivi::Dit { debut: instant(d), fin: instant(f) },
            _ if c.perdu.load(Ordering::SeqCst) => Suivi::Perdu,
            (0, _) => Suivi::Attente,
            (d, _) => Suivi::EnCours { debut: instant(d) },
        }
    }

    fn case(&self, n: u64) -> &Case {
        &self.0.suivis[(n % SUIVIS as u64) as usize]
    }

    /// Nouveau texte : son numéro, suivi dès maintenant.
    fn numeroter(&self) -> u64 {
        let n = self.0.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let c = self.case(n);
        // Numéro en dernier : jusque-là, la case est encore celle d'un texte plus ancien.
        c.debut.store(0, Ordering::SeqCst);
        c.fin.store(0, Ordering::SeqCst);
        c.perdu.store(false, Ordering::SeqCst);
        c.n.store(n, Ordering::SeqCst);
        n
    }

    /// Le premier son du texte `n` sort.
    fn commence(&self, n: u64) {
        let c = self.case(n);
        if c.n.load(Ordering::SeqCst) == n && c.debut.load(Ordering::SeqCst) == 0 {
            c.debut.store(self.maintenant() + 1, Ordering::SeqCst);
        }
    }

    /// Fin du texte `n` atteinte par la sortie : dit en entier si rien n'en a été perdu.
    fn acheve(&self, n: u64) {
        let c = self.case(n);
        if c.n.load(Ordering::SeqCst) != n {
            return;
        }
        if c.debut.load(Ordering::SeqCst) == 0 || c.perdu.load(Ordering::SeqCst) {
            c.perdu.store(true, Ordering::SeqCst);
        } else if c.fin.load(Ordering::SeqCst) == 0 {
            c.fin.store(self.maintenant() + 1, Ordering::SeqCst);
        }
    }

    /// Le texte `n` ne sera pas dit en entier. Sans effet s'il l'a déjà été.
    fn perd(&self, n: u64) {
        let c = self.case(n);
        if c.n.load(Ordering::SeqCst) == n && c.fin.load(Ordering::SeqCst) == 0 {
            c.perdu.store(true, Ordering::SeqCst);
        }
    }

    fn battre(&self) {
        self.0.battement.store(self.maintenant(), Ordering::SeqCst);
    }

    fn maintenant(&self) -> u64 {
        self.0.origine.elapsed().as_millis() as u64
    }

    pub(crate) fn coupee(&self, n: u64) -> bool {
        self.0.coupe.load(Ordering::SeqCst) >= n
    }

    /// Numéro d'un texte fictif, pour les essais des autres modules (rien n'est dit).
    #[cfg(test)]
    pub(crate) fn numero_d_essai(&self) -> u64 {
        self.numeroter()
    }

    fn poser_suite(&self, oui: bool) {
        if oui {
            self.battre();
        }
        self.0.suite.store(oui, Ordering::SeqCst);
    }

    /// Du son sort, entendu jusque dans `retard`.
    fn son(&self, retard: Duration) {
        self.0.jusqua.store(self.maintenant() + (retard + TRAINE).as_millis() as u64, Ordering::SeqCst);
    }
}

/// Poignée de la voix de l'application : lue par le micro, coupée par la touche du pilote.
pub fn poignee() -> &'static Poignee {
    static VOIX_DE_L_APPLI: LazyLock<Poignee> = LazyLock::new(Poignee::default);
    &VOIX_DE_L_APPLI
}

enum Ordre {
    /// `lecture` : texte long demandé, qui attend plus longtemps la fin de la parole.
    Dire { n: u64, texte: String, demande: Instant, lecture: bool },
    Regler(Reglage),
    Arreter,
}

/// Appelé quand une lecture demandée est abandonnée (l'utilisateur parlait encore).
pub type Abandon = Box<dyn Fn() + Send>;

/// Temps laissé à l'utilisateur pour finir de parler avant qu'un texte soit abandonné.
fn attente_de(lecture: bool) -> Duration {
    if lecture { ATTENTE_LECTURE } else { ATTENTE_MAX }
}

/// Ce que devient un texte après l'attente du silence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attente {
    /// Il part, ou il a été coupé exprès : rien à signaler.
    Normale,
    /// Trop attendu : abandonné, noté au journal (la bulle de la réponse suffit).
    Abandon,
    /// Lecture demandée abandonnée : notée au journal ET signalée à l'utilisateur.
    AbandonSignale,
}

/// `ok` : le texte peut partir ; `coupee` : coupé exprès pendant l'attente (jamais signalé comme
/// un abandon) ; `lecture` : lecture demandée.
fn issue_de_l_attente(ok: bool, coupee: bool, lecture: bool) -> Attente {
    match (ok || coupee, lecture) {
        (true, _) => Attente::Normale,
        (false, false) => Attente::Abandon,
        (false, true) => Attente::AbandonSignale,
    }
}

/// Fil `sv-voix` : synthèse phrase par phrase, lecture sur la sortie par défaut.
pub struct Voix {
    ordres: Sender<Ordre>,
    poignee: Poignee,
    /// Dernier texte entièrement synthétisé et confié à la sortie.
    traite: Arc<AtomicU64>,
    fil: Option<JoinHandle<()>>,
}

impl Voix {
    /// Rien de bloquant : le modèle est chargé dans le fil. `occupe` : l'utilisateur est en train
    /// de parler, un texte ne commence pas.
    pub fn demarrer(reglage: Reglage, poignee: Poignee, occupe: fn() -> bool) -> Result<Self> {
        Self::demarrer_avec(reglage, poignee, occupe, occupe, None)
    }

    /// Le même ; `occupe_lecture` remplace `occupe` pour une lecture demandée (elle peut exiger un
    /// silence plus long, pour ne pas partir à la première respiration d'une dictée) ;
    /// `sur_abandon` est appelé (depuis le fil de la voix) quand une lecture demandée est
    /// abandonnée parce que l'utilisateur parlait encore : à lui de le dire, la voix se tait.
    pub fn demarrer_avec(
        reglage: Reglage,
        poignee: Poignee,
        occupe: fn() -> bool,
        occupe_lecture: fn() -> bool,
        sur_abandon: Option<Abandon>,
    ) -> Result<Self> {
        let (ordres, rx) = unbounded();
        let traite = Arc::new(AtomicU64::new(0));
        let (p, t) = (poignee.clone(), traite.clone());
        let fil = std::thread::Builder::new()
            .name("sv-voix".into())
            .spawn(move || boucle(reglage, rx, p, t, occupe, occupe_lecture, sur_abandon))
            .context("création du fil sv-voix")?;
        Ok(Self { ordres, poignee, traite, fil: Some(fil) })
    }

    /// Dit `texte` après ce qui est déjà en file. Non bloquant. Rend le numéro du texte, pour
    /// savoir ensuite s'il a réellement été dit ([`Poignee::suivi`]).
    pub fn dire(&self, texte: &str) -> u64 {
        self.confier(texte, false)
    }

    /// Comme [`Voix::dire`], pour une lecture demandée (réponse de ChatGPT, bloc `[lire]`) : elle
    /// attend plus longtemps que l'utilisateur se taise, et son abandon est signalé.
    pub fn lire(&self, texte: &str) -> u64 {
        self.confier(texte, true)
    }

    fn confier(&self, texte: &str, lecture: bool) -> u64 {
        let n = self.poignee.numeroter();
        if self.ordres.send(Ordre::Dire { n, texte: texte.into(), demande: Instant::now(), lecture }).is_err() {
            self.poignee.perd(n);
        }
        n
    }

    /// Change de voix et de vitesse pour les textes demandés ensuite.
    pub fn regler(&self, reglage: Reglage) {
        let _ = self.ordres.send(Ordre::Regler(reglage));
    }

    /// Arrêt sans attendre le fil, qui peut être en train de charger le modèle ou de préparer une
    /// phrase : il se tait tout de suite et finit seul.
    pub fn arreter(mut self) {
        self.demander_arret();
        self.fil = None;
    }

    fn demander_arret(&self) {
        self.poignee.couper();
        let _ = self.ordres.send(Ordre::Arreter);
    }

    /// Attend que tout soit dit (sous-commande d'essai).
    pub fn attendre(&self) {
        let vivant = || self.fil.as_ref().is_some_and(|f| !f.is_finished());
        let demande = self.poignee.0.seq.load(Ordering::SeqCst);
        while vivant() && (self.traite.load(Ordering::SeqCst) < demande || self.poignee.parle()) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Voix {
    fn drop(&mut self) {
        if let Some(f) = self.fil.take() {
            self.demander_arret();
            let _ = f.join();
        }
    }
}

/// Phrase confiée au rappel, à la fréquence de la sortie. Vide = fin du texte `n`.
struct Lecture {
    n: u64,
    echantillons: Vec<f32>,
}

struct Sortie {
    _flux: cpal::Stream,
    vers_rappel: Sender<Lecture>,
    erreur: Arc<AtomicBool>,
    frequence: u32,
    /// Fin prévue de tout ce qui a été confié.
    fin: Instant,
    /// Dernière coupure connue quand `fin` a été calculée : une coupure plus récente a jeté ce qui
    /// était confié.
    coupe: u64,
}

fn boucle(
    mut reglage: Reglage,
    ordres: Receiver<Ordre>,
    poignee: Poignee,
    traite: Arc<AtomicU64>,
    occupe: fn() -> bool,
    occupe_lecture: fn() -> bool,
    sur_abandon: Option<Abandon>,
) {
    let mut synth = Synthetiseur::default();
    synth.preparer(&reglage);
    let mut sortie: Option<Sortie> = None;
    // Dernier texte traité : s'il n'est pas fini quand la sortie se ferme, il ne le sera jamais.
    let mut dernier = 0;
    loop {
        let attente = sortie
            .as_ref()
            .map_or(Duration::from_secs(3600), |s| (s.fin + FERMETURE).saturating_duration_since(Instant::now()));
        match ordres.recv_timeout(attente) {
            Ok(Ordre::Dire { n, texte, demande, lecture }) => {
                let attente = attente_de(lecture);
                // Une lecture n'interrompt pas une dictée : elle attend son vrai silence.
                let occupe = occupe_pour(lecture, occupe, occupe_lecture);
                // Trop attendu (et non coupé) : le texte est abandonné.
                let issue = std::cell::Cell::new(Attente::Normale);
                let libre = || {
                    let ok = attendre_silence(n, demande + attente, &poignee, occupe);
                    issue.set(issue_de_l_attente(ok, poignee.coupee(n), lecture));
                    ok
                };
                let r = sans_panique(|| dire(n, &texte, demande, &mut synth, &reglage, &mut sortie, &poignee, libre));
                if issue.get() != Attente::Normale {
                    // Jamais le texte : sa longueur seulement.
                    info!(
                        texte = n,
                        lecture,
                        caracteres = texte.chars().count(),
                        "voix : texte abandonné, l'utilisateur parlait encore {} s après la demande",
                        attente.as_secs()
                    );
                    // Une lecture demandée ne disparaît pas sans un mot.
                    if issue.get() == Attente::AbandonSignale && let Some(f) = &sur_abandon {
                        f();
                    }
                }
                match r {
                    // Rien n'a été confié à la sortie (abandonné, coupé avant, rien à dire).
                    Ok(false) => poignee.perd(n),
                    Ok(true) => {}
                    Err(e) => {
                        warn!("voix : {e:#}");
                        poignee.0.echec.store(true, Ordering::SeqCst);
                        poignee.perd(n);
                        sortie = None;
                        poignee.poser_suite(false);
                    }
                }
                dernier = n;
                traite.store(n, Ordering::SeqCst);
            }
            Ok(Ordre::Regler(r)) => {
                reglage = r;
                synth.preparer(&reglage);
            }
            Err(RecvTimeoutError::Timeout) => {
                sortie = None;
                poignee.poser_suite(false);
                poignee.perd(dernier);
            }
            Ok(Ordre::Arreter) | Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    drop(sortie);
    poignee.poser_suite(false);
    poignee.perd(dernier);
}

/// Le test « l'utilisateur parle » d'un texte : celui des lectures pour une lecture demandée.
fn occupe_pour(lecture: bool, occupe: fn() -> bool, occupe_lecture: fn() -> bool) -> fn() -> bool {
    if lecture { occupe_lecture } else { occupe }
}

/// Une panique ne perd que le texte en cours : la voix continue avec le suivant.
fn sans_panique<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err(anyhow!("erreur interne (panique)")))
}

/// Attend que l'utilisateur ait fini de parler. Vrai : la voix est déjà marquée « en cours » (micro
/// sourd), le texte `n` peut partir ; faux : coupé, ou trop attendu (la bulle suffit).
fn attendre_silence(n: u64, limite: Instant, poignee: &Poignee, occupe: impl Fn() -> bool) -> bool {
    loop {
        if poignee.coupee(n) {
            return false;
        }
        if !occupe() {
            poignee.poser_suite(true);
            // Parole commencée entre les deux : elle passe d'abord.
            if !occupe() {
                return true;
            }
            poignee.poser_suite(false);
        }
        if Instant::now() >= limite {
            return false;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Vrai si au moins une phrase a été confiée à la sortie.
#[allow(clippy::too_many_arguments)]
fn dire(
    n: u64,
    texte: &str,
    demande: Instant,
    synth: &mut Synthetiseur,
    reglage: &Reglage,
    sortie: &mut Option<Sortie>,
    poignee: &Poignee,
    libre: impl Fn() -> bool,
) -> Result<bool> {
    let t0 = Instant::now();
    let mut confie = false;
    for (i, phrase) in phrases(texte).iter().enumerate() {
        if poignee.coupee(n) {
            break;
        }
        if sortie.as_ref().is_none_or(|s| s.erreur.load(Ordering::SeqCst)) {
            // Sortie perdue en cours de texte : ce qui lui était confié ne sortira pas.
            if confie {
                poignee.perd(n);
            }
            *sortie = None;
            *sortie = Some(ouvrir_sortie(poignee.clone())?);
        }
        let s = sortie.as_mut().expect("sortie ouverte");
        let a = synth.synthetiser(reglage, phrase)?;
        let mut ech = vec![0.0; if i > 0 { (s.frequence * PAUSE_MS / 1000) as usize } else { 0 }];
        ech.extend(crate::audio::resample(&a.echantillons, a.frequence, s.frequence)?);
        if i == 0 {
            info!(texte = n, "voix : première phrase prête en {} ms", t0.elapsed().as_millis());
            // Coupé, ou trop attendu (journalisé par l'appelant, qui connaît le délai).
            if !libre() {
                break;
            }
        }
        let coupe = poignee.0.coupe.load(Ordering::SeqCst);
        let duree = Duration::from_secs_f64(ech.len() as f64 / s.frequence as f64);
        s.fin = fin_apres(s.fin, s.coupe < coupe, Instant::now(), duree);
        s.coupe = coupe;
        if i == 0 {
            // Mesure : demande → son confié à la sortie (file d'attente, synthèse, silence attendu),
            // et premier son PRÉVU (après ce que la sortie a encore à dire ; non constaté ici : le
            // début réel est dans `Poignee::suivi`). `texte` : numéro rendu par `Voix::dire`.
            info!(
                texte = n,
                file_ms = t0.saturating_duration_since(demande).as_millis() as u64,
                depuis_demande_ms = demande.elapsed().as_millis() as u64,
                premier_son_prevu_ms = s.fin.checked_sub(duree).unwrap_or(s.fin).saturating_duration_since(demande).as_millis() as u64,
                "voix : première phrase confiée à la sortie"
            );
        }
        poignee.poser_suite(true);
        let _ = s.vers_rappel.send(Lecture { n, echantillons: ech });
        confie = true;
        // Lecture longue : la synthèse va plus vite que la parole ; elle attend ici, et une coupure
        // arrête tout de suite.
        while trop_d_avance(s.fin, Instant::now()) && !poignee.coupee(n) && !s.erreur.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    if let Some(s) = sortie {
        if poignee.coupee(n) {
            // Ce qui restait à sortir est jeté : plus rien n'est prévu.
            s.fin = Instant::now();
            s.coupe = poignee.0.coupe.load(Ordering::SeqCst);
        }
        let _ = s.vers_rappel.send(Lecture { n, echantillons: Vec::new() });
    }
    Ok(confie)
}

/// Fin prévue de la sortie une fois confiée une phrase de `duree`. Après une coupure (`coupee`),
/// l'avance prise par le texte coupé ne compte plus : sans cela le texte suivant attendrait, micro
/// sourd, un son qui ne sortira jamais.
fn fin_apres(fin: Instant, coupee: bool, maintenant: Instant, duree: Duration) -> Instant {
    if coupee { maintenant + duree } else { fin.max(maintenant) + duree }
}

/// Vrai si plus d'[`AVANCE_MAX`] de son attend déjà la sortie (`fin` : fin prévue de ce qui est confié).
fn trop_d_avance(fin: Instant, maintenant: Instant) -> bool {
    fin.saturating_duration_since(maintenant) > AVANCE_MAX
}

/// Sortie par défaut, à son format ; blocs de 10 ms si le pilote audio les accepte.
fn ouvrir_sortie(poignee: Poignee) -> Result<Sortie> {
    use cpal::SampleFormat as F;
    let device = cpal::default_host().default_output_device().ok_or_else(|| anyhow!("aucune sortie audio"))?;
    let defaut = device.default_output_config().context("configuration de la sortie audio")?;
    let (format, base): (_, cpal::StreamConfig) = (defaut.sample_format(), defaut.config());
    let frequence = base.sample_rate;
    let erreur = Arc::new(AtomicBool::new(false));
    let mut echec: Option<cpal::Error> = None;
    for taille in [cpal::BufferSize::Fixed(frequence / 100), cpal::BufferSize::Default] {
        let config = cpal::StreamConfig { buffer_size: taille, ..base.clone() };
        let (vers_rappel, rx) = unbounded();
        let rappel = Rappel::new(rx, poignee.clone(), frequence);
        let e = erreur.clone();
        let flux = match format {
            F::F32 => flux::<f32>(&device, &config, rappel, e),
            F::I16 => flux::<i16>(&device, &config, rappel, e),
            F::I32 => flux::<i32>(&device, &config, rappel, e),
            F::U8 => flux::<u8>(&device, &config, rappel, e),
            autre => bail!("format de sortie non pris en charge : {autre}"),
        };
        match flux {
            Ok(f) => {
                f.play().context("démarrage de la sortie audio")?;
                return Ok(Sortie { _flux: f, vers_rappel, erreur, frequence, fin: Instant::now(), coupe: poignee.0.coupe.load(Ordering::SeqCst) });
            }
            Err(e) => echec = Some(e),
        }
    }
    Err(anyhow!("ouverture de la sortie audio : {}", echec.map(|e| e.to_string()).unwrap_or_default()))
}

fn flux<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut rappel: Rappel,
    erreur: Arc<AtomicBool>,
) -> std::result::Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let canaux = config.channels.max(1) as usize;
    let poignee = rappel.poignee.clone();
    device.build_output_stream::<T, _, _>(
        config.clone(),
        move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
            let t = info.timestamp();
            let bloc = Duration::from_secs_f64((data.len() / canaux) as f64 / rappel.frequence as f64);
            rappel.debut_de_bloc(t.playback.duration_since(t.callback) + bloc);
            for trame in data.chunks_mut(canaux) {
                trame.fill(T::from_sample(rappel.suivant()));
            }
        },
        move |e| {
            // Le flux continue malgré ces trois-là.
            if !matches!(e.kind(), cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::DeviceChanged) {
                warn!("voix : erreur de la sortie audio : {e}");
                erreur.store(true, Ordering::SeqCst);
                poignee.0.echec.store(true, Ordering::SeqCst);
            }
        },
        Some(Duration::from_secs(2)),
    )
}

/// État du rappel audio : ni verrou ni attente.
struct Rappel {
    rx: Receiver<Lecture>,
    poignee: Poignee,
    frequence: u32,
    cur: Option<Lecture>,
    pos: usize,
    /// Échantillons de fondu restants, une fois la coupure vue.
    fondu: Option<u32>,
}

impl Rappel {
    fn new(rx: Receiver<Lecture>, poignee: Poignee, frequence: u32) -> Self {
        Self { rx, poignee, frequence, cur: None, pos: 0, fondu: None }
    }

    fn fondu_total(&self) -> u32 {
        (self.frequence * FONDU_MS / 1000).max(1)
    }

    /// Voit les coupures et prend la phrase suivante. `retard` : délai avant que la fin de ce
    /// bloc soit entendue.
    fn debut_de_bloc(&mut self, retard: Duration) {
        self.poignee.battre();
        if self.fondu.is_none()
            && let Some(l) = self.cur.as_ref().filter(|l| self.poignee.coupee(l.n))
        {
            self.fondu = Some(self.fondu_total());
            self.poignee.perd(l.n);
        }
        while self.cur.is_none() {
            let Ok(l) = self.rx.try_recv() else { break };
            let jouer = !l.echantillons.is_empty() && !self.poignee.coupee(l.n);
            self.poignee.poser_suite(jouer);
            if jouer {
                self.poignee.commence(l.n);
                (self.cur, self.pos, self.fondu) = (Some(l), 0, None);
            } else if l.echantillons.is_empty() {
                // Fin du texte : dit en entier si aucune de ses phrases n'a été coupée ni sautée.
                self.poignee.acheve(l.n);
            } else {
                self.poignee.perd(l.n);
            }
        }
        if self.cur.is_some() {
            self.poignee.son(retard);
        }
    }

    fn suivant(&mut self) -> f32 {
        let Some(v) = self.cur.as_ref().and_then(|l| l.echantillons.get(self.pos)).copied() else {
            self.cur = None;
            return 0.0;
        };
        self.pos += 1;
        match self.fondu {
            None => v,
            Some(0) => {
                self.cur = None;
                self.poignee.poser_suite(false);
                0.0
            }
            Some(r) => {
                self.fondu = Some(r - 1);
                v * r as f32 / self.fondu_total() as f32
            }
        }
    }
}

// =========================================================================== essai

/// `sooavoice voix-essai` : dit le texte, ou l'écrit dans `wav` sans rien jouer.
pub fn essai(texte: &str, nom: &str, vitesse: f32, wav: Option<&Path>) -> Result<()> {
    if !VOIX.iter().any(|v| v.eq_ignore_ascii_case(nom.trim())) {
        bail!("voix inconnue : {nom} (au choix : {})", VOIX.join(", "));
    }
    let reglage = Reglage::new(nom, vitesse);
    let phrases = phrases(texte);
    if phrases.is_empty() {
        bail!("rien à dire");
    }
    let Some(wav) = wav else {
        // Voix de Windows prise en secours, sortie absente… : sans journal ici, dit à l'écran.
        let _ = tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_max_level(tracing::Level::WARN)
            .with_target(false)
            .without_time()
            .try_init();
        let poignee = Poignee::default();
        let voix = Voix::demarrer(reglage, poignee.clone(), || false)?;
        voix.dire(texte);
        voix.attendre();
        if poignee.0.echec.load(Ordering::SeqCst) {
            bail!("le texte n'a pas été dit en entier (motif ci-dessus)");
        }
        return Ok(());
    };
    let mut synth = Synthetiseur::default();
    let t0 = Instant::now();
    synth.preparer(&reglage);
    println!("Chargement : {} ms", t0.elapsed().as_millis());
    if matches!(synth.supertonic, Some(None)) {
        eprintln!("Supertonic indisponible : voix de Windows à la place (scripts\\fetch-models.ps1)");
    }
    let mut tout = Audio { echantillons: Vec::new(), frequence: 0 };
    for p in &phrases {
        let t = Instant::now();
        let a = synth.synthetiser(&reglage, p)?;
        println!("{} ms pour {:.2} s : {p}", t.elapsed().as_millis(), a.duree().as_secs_f64());
        if tout.frequence == 0 {
            tout.frequence = a.frequence;
        } else {
            tout.echantillons.resize(tout.echantillons.len() + (tout.frequence * PAUSE_MS / 1000) as usize, 0.0);
        }
        // Une phrase passée au secours n'a pas la même fréquence.
        tout.echantillons.extend(crate::audio::resample(&a.echantillons, a.frequence, tout.frequence)?);
    }
    let e = &tout.echantillons;
    let crete = e.iter().fold(0f32, |m, v| m.max(v.abs()));
    let rms = (e.iter().map(|v| (v * v) as f64).sum::<f64>() / e.len() as f64).sqrt();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: tout.frequence,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(wav, spec).with_context(|| format!("création de {}", wav.display()))?;
    for v in e {
        w.write_sample((v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
    }
    w.finalize()?;
    println!(
        "{:.2} s à {} Hz, crête {crete:.2}, niveau moyen {:.0} dBFS : {}",
        tout.duree().as_secs_f64(),
        tout.frequence,
        20.0 * rms.log10(),
        wav.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dit(s: &str) -> String {
        phrases(s).join(" | ")
    }

    #[test]
    fn decoupage_et_nettoyage() {
        assert_eq!(dit("C'est fait. Je l'envoie ?\nOui"), "C'est fait. | Je l'envoie ? | Oui");
        assert_eq!(dit("M. Dupont a répondu."), "M. Dupont a répondu.");
        assert_eq!(dit("Atten\0tion\u{7}, le **devis** change 🙂."), "Atten tion, le devis change.");
        assert_eq!(dit("Word — l’autre"), "Word, l'autre");
        assert!(phrases("\0 \n ... \u{7}").is_empty());
        assert!(phrases("a\0b").iter().all(|p| !p.contains('\0')));
        let p = phrases(&"un morceau de phrase assez long, ".repeat(12));
        assert!(p.len() > 1 && p.iter().all(|p| p.chars().count() <= PHRASE_MAX + 10), "{p:?}");
        assert_eq!(p.join(", ").matches("morceau").count(), 12);
        assert_eq!(phrases(&"x".repeat(500)).len(), 1);
    }

    #[test]
    fn nombres_en_lettres() {
        for (n, attendu) in [
            (0, "zéro"),
            (17, "dix-sept"),
            (21, "vingt et un"),
            (70, "soixante-dix"),
            (71, "soixante et onze"),
            (75, "soixante-quinze"),
            (80, "quatre-vingts"),
            (81, "quatre-vingt-un"),
            (99, "quatre-vingt-dix-neuf"),
            (200, "deux cents"),
            (201, "deux cent un"),
            (1999, "mille neuf cent quatre-vingt-dix-neuf"),
            (80_000, "quatre-vingt mille"),
            (200_000, "deux cent mille"),
            (2_300_000, "deux millions trois cent mille"),
            (200_000_000, "deux cents millions"),
            (3_000_000_000, "trois milliards"),
        ] {
            assert_eq!(nombre_en_lettres(n), attendu, "{n}");
        }
    }

    #[test]
    fn nombres_dans_le_texte() {
        for (brut, attendu) in [
            ("Le devis de 12 500 €.", "Le devis de douze mille cinq cents euros."),
            ("Soit 1 234,50 €, net", "Soit mille deux cent trente-quatre euros cinquante, net"),
            ("Marge à 3,5 % seulement", "Marge à trois virgule cinq pour cent seulement"),
            ("Budget 40k€", "Budget quarante mille euros"),
            ("à 14h30.", "à quatorze heures trente."),
            ("à 14 h 05, ou 9 h", "à quatorze heures cinq, ou neuf heures"),
            ("vers 21:00 ou 1h", "vers vingt et une heures ou une heure"),
            ("le 18/12/2026", "le dix-huit décembre deux mille vingt-six"),
            ("le 01/03.", "le premier mars."),
            ("ouvert 7/7", "ouvert sept/sept"),
            ("le 1er et le 21e, la 5ème", "le premier et le vingt et unième, la cinquième"),
            ("Appelez le 034 12 345 67", "Appelez le zéro trente-quatre douze trois cent quarante-cinq soixante-sept"),
            ("Taux 0,05", "Taux zéro virgule zéro cinq"),
            ("version 5.5.1", "version cinq point cinq point un"),
            ("touche F1, 4K, n°3", "touche F un, quatre K, numéro trois"),
            ("il fait -5°", "il fait moins cinq degrés"),
            ("En 2024 100 clients", "En deux mille vingt-quatre cent clients"),
            ("Total 1 234 567 unités", "Total un million deux cent trente-quatre mille cinq cent soixante-sept unités"),
            ("(3 fichiers)", "(trois fichiers)"),
        ] {
            assert_eq!(dit(brut), attendu);
        }
    }

    #[test]
    fn reglage_tolere_l_inconnu() {
        assert_eq!(Reglage::new("M1", 1.0), Reglage { locuteur: Some(5), vitesse: 1.0 });
        assert_eq!(Reglage::new(" f5 ", 9.0), Reglage { locuteur: Some(4), vitesse: 1.5 });
        assert_eq!(Reglage::new("windows", f32::NAN), Reglage { locuteur: None, vitesse: 1.0 });
        assert_eq!(Reglage::new("?", 0.1), Reglage { locuteur: Some(0), vitesse: 0.7 });
    }

    #[test]
    fn silences_rognes() {
        let mut v = vec![0.0f32; 1000];
        v.extend([0.5; 100]);
        v.extend([0.001; 2000]);
        assert_eq!(rogner_silences(&v, 1000).len(), 20 + 100 + 60);
        assert!(rogner_silences(&[0.0; 50], 1000).is_empty());
    }

    /// Rappel audio hors sortie réelle : blocs de 10 ms à 48 kHz.
    struct Banc {
        tx: Sender<Lecture>,
        rappel: Rappel,
        p: Poignee,
    }

    impl Banc {
        fn new() -> Self {
            let (tx, rx) = unbounded();
            let p = Poignee::default();
            Self { tx, rappel: Rappel::new(rx, p.clone(), 48_000), p }
        }
        /// Première phrase d'un nouveau texte ; rend le numéro du texte.
        fn dire(&self, ech: Vec<f32>) -> u64 {
            let n = self.p.numeroter();
            self.tx.send(Lecture { n, echantillons: ech }).unwrap();
            n
        }
        fn fin(&self, n: u64) {
            self.tx.send(Lecture { n, echantillons: Vec::new() }).unwrap();
        }
        fn bloc(&mut self) -> Vec<f32> {
            self.rappel.debut_de_bloc(Duration::ZERO);
            (0..480).map(|_| self.rappel.suivant()).collect()
        }
    }

    #[test]
    fn coupure_nette_et_file_videe() {
        let mut b = Banc::new();
        b.dire(vec![0.5; 48_000]);
        b.dire(vec![0.4; 48_000]);
        assert!(b.bloc().iter().all(|&v| v == 0.5));
        b.p.couper();
        let v = b.bloc();
        assert!(v[0] > 0.0 && v[0] <= 0.5 && v[239] < 0.01, "fondu de 5 ms");
        assert!(v[240..].iter().all(|&v| v == 0.0));
        assert!(b.bloc().iter().all(|&v| v == 0.0), "ni reprise, ni texte en file");
        b.dire(vec![0.25; 100]);
        let v = b.bloc();
        assert!(v[..100].iter().all(|&v| v == 0.25) && v[100..].iter().all(|&v| v == 0.0), "un texte demandé après est dit");
    }

    /// Lecture longue : toutes les phrases en file du texte coupé sont jetées, le texte suivant est dit.
    #[test]
    fn coupure_d_un_texte_long() {
        let mut b = Banc::new();
        let n = b.dire(vec![0.5; 4_800]);
        for _ in 0..40 {
            b.tx.send(Lecture { n, echantillons: vec![0.5; 4_800] }).unwrap();
        }
        b.tx.send(Lecture { n, echantillons: Vec::new() }).unwrap();
        assert!(b.bloc().iter().all(|&v| v == 0.5));
        b.p.couper();
        b.bloc();
        assert!(b.bloc().iter().all(|&v| v == 0.0) && !b.p.0.suite.load(Ordering::SeqCst), "file vidée d'un coup");
        b.dire(vec![0.25; 100]);
        assert!(b.bloc()[..100].iter().all(|&v| v == 0.25));
        // Aucun plafond de longueur : 4000 caractères donnent toutes leurs phrases.
        let texte = "Une phrase ordinaire de la réponse lue. ".repeat(100);
        assert_eq!(texte.chars().count(), 4000);
        assert_eq!(phrases(&texte).len(), 100);
        // La synthèse n'attend que si la sortie a plus de 15 s d'avance.
        let t = Instant::now();
        assert!(!trop_d_avance(t + Duration::from_secs(14), t) && trop_d_avance(t + Duration::from_secs(16), t) && !trop_d_avance(t, t + AVANCE_MAX));
    }

    /// Coupure d'une lecture longue puis texte court : l'avance du texte coupé est oubliée, la
    /// synthèse du texte suivant n'attend pas (et le micro n'est pas sourd pour rien).
    #[test]
    fn coupure_puis_texte_court() {
        let t = Instant::now();
        let seconde = Duration::from_secs(1);
        // Lecture longue : 20 s confiées d'avance.
        let fin = fin_apres(t, false, t, Duration::from_secs(20));
        assert!(trop_d_avance(fin, t));
        // Sans coupure, la phrase suivante s'ajoute à ce qui attend.
        assert_eq!(fin_apres(fin, false, t, seconde), fin + seconde);
        // Coupée : le texte suivant repart de maintenant.
        let apres = fin_apres(fin, true, t + seconde, seconde);
        assert_eq!(apres, t + 2 * seconde);
        assert!(!trop_d_avance(apres, t + seconde));
        // Sortie restée ouverte sans rien à dire : on repart aussi de maintenant.
        assert_eq!(fin_apres(t, false, t + 5 * seconde, seconde), t + 6 * seconde);
    }

    #[test]
    fn parle_jusqu_a_la_traine() {
        let mut b = Banc::new();
        b.p.couper(); // rien en cours : sans effet sur la suite
        assert!(!b.p.parle());
        let n = b.dire(vec![0.5; 100]);
        b.bloc();
        b.bloc();
        std::thread::sleep(TRAINE + Duration::from_millis(50));
        assert!(b.p.parle(), "la phrase suivante du même texte se prépare");
        b.tx.send(Lecture { n, echantillons: vec![0.5; 100] }).unwrap();
        b.tx.send(Lecture { n, echantillons: Vec::new() }).unwrap();
        b.bloc();
        b.bloc();
        assert!(b.p.parle(), "traîne");
        std::thread::sleep(TRAINE + Duration::from_millis(50));
        assert!(!b.p.parle());
    }

    /// Suivi d'un texte : rien, en cours, dit en entier ; coupé avant la fin, sauté ou jamais
    /// confié : perdu. Une coupure APRÈS la fin ne change rien à ce qui a été dit.
    #[test]
    fn suivi_d_un_texte() {
        let mut b = Banc::new();
        let t0 = Instant::now();
        assert_eq!(b.p.suivi(1), Suivi::Perdu, "numéro jamais demandé");
        // Dit en entier : deux phrases, puis la fin.
        let n = b.dire(vec![0.5; 480]);
        assert_eq!(b.p.suivi(n), Suivi::Attente);
        b.bloc();
        let Suivi::EnCours { debut } = b.p.suivi(n) else { panic!("{:?}", b.p.suivi(n)) };
        assert!(debut >= t0 - Duration::from_millis(2) && debut <= Instant::now());
        b.tx.send(Lecture { n, echantillons: vec![0.5; 480] }).unwrap();
        b.bloc();
        assert!(matches!(b.p.suivi(n), Suivi::EnCours { .. }), "la fin n'est pas encore sortie");
        b.fin(n);
        for _ in 0..3 {
            b.bloc();
        }
        let Suivi::Dit { debut: d, fin } = b.p.suivi(n) else { panic!("{:?}", b.p.suivi(n)) };
        assert!(d == debut && fin >= d);
        // Coupure après la fin (la touche du pilote pour répondre) : toujours « dit ».
        b.p.couper();
        b.bloc();
        assert!(matches!(b.p.suivi(n), Suivi::Dit { .. }));
        // Coupé en route : perdu, même si la fin du texte arrive ensuite.
        let n = b.dire(vec![0.5; 48_000]);
        b.fin(n);
        b.bloc();
        assert!(matches!(b.p.suivi(n), Suivi::EnCours { .. }));
        b.p.couper();
        b.bloc();
        assert_eq!(b.p.suivi(n), Suivi::Perdu);
        b.bloc();
        assert_eq!(b.p.suivi(n), Suivi::Perdu);
        // Coupé avant le premier son : perdu sans avoir commencé.
        let n = b.dire(vec![0.5; 480]);
        b.fin(n);
        b.p.couper();
        b.bloc();
        assert_eq!(b.p.suivi(n), Suivi::Perdu);
        // Deuxième phrase sautée (coupure entre deux phrases) : perdu.
        let n = b.dire(vec![0.5; 480]);
        b.bloc();
        b.bloc();
        b.p.couper();
        b.tx.send(Lecture { n, echantillons: vec![0.5; 480] }).unwrap();
        b.fin(n);
        b.bloc();
        assert_eq!(b.p.suivi(n), Suivi::Perdu);
        // Jamais confié à la sortie (abandonné, rien à dire) : la boucle le déclare perdu.
        let n = b.p.numeroter();
        assert_eq!(b.p.suivi(n), Suivi::Attente);
        b.p.perd(n);
        assert_eq!(b.p.suivi(n), Suivi::Perdu);
        // Deux textes de suite : chacun son suivi ; le second n'efface pas le premier.
        let (n1, n2) = (b.dire(vec![0.5; 480]), b.p.numeroter());
        b.fin(n1);
        b.tx.send(Lecture { n: n2, echantillons: vec![0.5; 4_800] }).unwrap();
        for _ in 0..3 {
            b.bloc();
        }
        assert!(matches!(b.p.suivi(n1), Suivi::Dit { .. }) && matches!(b.p.suivi(n2), Suivi::EnCours { .. }));
        b.p.couper();
        b.bloc();
        assert!(matches!(b.p.suivi(n1), Suivi::Dit { .. }), "couper la suite ne retire rien à ce qui est dit");
        assert_eq!(b.p.suivi(n2), Suivi::Perdu);
        // Plus suivi au-delà de SUIVIS textes : perdu, jamais « dit » par erreur.
        for _ in 0..SUIVIS {
            b.p.numeroter();
        }
        assert_eq!(b.p.suivi(n1), Suivi::Perdu);
    }

    /// Sortie débranchée ou fil mort en pleine lecture : le micro est rendu.
    #[test]
    fn sortie_muette_rend_le_micro() {
        let mut b = Banc::new();
        b.dire(vec![0.5; 48_000]);
        b.bloc();
        assert!(b.p.parle());
        std::thread::sleep(SORTIE_MUETTE + Duration::from_millis(50));
        assert!(!b.p.parle(), "plus aucun bloc demandé");
        b.bloc();
        assert!(b.p.parle(), "la sortie a repris");
        let r: Result<()> = sans_panique(|| panic!("panique de test"));
        assert!(r.unwrap_err().to_string().contains("panique") && sans_panique(|| Ok(())).is_ok());
    }

    /// L'utilisateur parle : le texte attend, part dès qu'il a fini, ou est abandonné.
    #[test]
    fn attend_la_fin_de_la_parole() {
        let p = Poignee::default();
        let n = p.numeroter();
        let dans = |ms| Instant::now() + Duration::from_millis(ms);
        let reste = std::cell::Cell::new(3);
        let occupe = || {
            assert!(reste.get() == 0 || !p.parle(), "micro ouvert tant que l'utilisateur parle");
            reste.replace(reste.get().max(1) - 1) > 0
        };
        assert!(attendre_silence(n, dans(5_000), &p, occupe));
        assert!(p.parle(), "micro sourd avant le premier son");
        p.poser_suite(false);
        // Parole commencée au tout dernier moment.
        let appels = std::cell::Cell::new(0);
        let juste_apres = || appels.replace(appels.get() + 1) == 1;
        assert!(attendre_silence(n, dans(5_000), &p, juste_apres));
        assert_eq!(appels.get(), 4);
        p.poser_suite(false);
        assert!(!attendre_silence(n, dans(60), &p, || true), "trop attendu");
        // Une lecture demandée attend plus longtemps qu'une première ligne, qui garde son délai.
        assert_eq!(attente_de(false), ATTENTE_MAX);
        assert_eq!(ATTENTE_MAX, Duration::from_secs(10), "délai ordinaire inchangé");
        assert!(attente_de(true) >= 6 * ATTENTE_MAX);
        // Abandon : journal seul pour une première ligne, signalé pour une lecture ; une coupure
        // volontaire ou un départ ne sont jamais des abandons.
        assert_eq!(issue_de_l_attente(false, false, false), Attente::Abandon);
        assert_eq!(issue_de_l_attente(false, false, true), Attente::AbandonSignale);
        for lecture in [false, true] {
            assert_eq!(issue_de_l_attente(true, false, lecture), Attente::Normale);
            assert_eq!(issue_de_l_attente(false, true, lecture), Attente::Normale);
        }
        assert!(!p.parle());
        p.couper();
        assert!(!attendre_silence(n, dans(5_000), &p, || false), "coupé pendant l'attente");
        assert!(!p.parle());
    }

    /// Une lecture demandée n'utilise pas le même test de parole qu'une première ligne : pendant
    /// une dictée (parole récente), la première ligne part à la première respiration, la lecture
    /// attend le vrai silence, et elle est abandonnée plutôt que dite par-dessus la dictée.
    #[test]
    fn lecture_attend_le_vrai_silence() {
        fn respiration() -> bool {
            false
        }
        fn dictee() -> bool {
            true
        }
        assert!(!occupe_pour(false, respiration, dictee)(), "première ligne : test ordinaire");
        assert!(occupe_pour(true, respiration, dictee)(), "lecture : test du vrai silence");
        let p = Poignee::default();
        let n = p.numeroter();
        let dans = |ms| Instant::now() + Duration::from_millis(ms);
        // Dictée en cours pendant tout le délai : jamais dite, micro jamais rendu sourd.
        let ok = attendre_silence(n, dans(90), &p, || {
            assert!(!p.parle(), "micro ouvert tant que la dictée dure");
            occupe_pour(true, respiration, dictee)()
        });
        assert!(!ok && !p.parle());
        assert_eq!(issue_de_l_attente(ok, p.coupee(n), true), Attente::AbandonSignale);
        // La dictée s'arrête (vrai silence) : la lecture part.
        let debut = Instant::now();
        assert!(attendre_silence(n, dans(5_000), &p, || debut.elapsed() < Duration::from_millis(80)));
        assert!(p.parle());
        p.poser_suite(false);
    }

    /// Joue vraiment du son : phrase entière, puis coupure en route.
    #[test]
    #[ignore]
    fn voix_reelle() {
        let p = Poignee::default();
        let v = Voix::demarrer(Reglage::new("F1", 1.0), p.clone(), || false).unwrap();
        v.dire("C'est fait. Le devis part à 14h30.");
        v.attendre();
        v.dire("Cette phrase est assez longue pour être coupée bien avant sa fin, normalement.");
        while !p.parle() {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(400));
        let t = Instant::now();
        p.couper();
        v.attendre();
        assert!(t.elapsed() < Duration::from_millis(600), "{:?}", t.elapsed());
    }
}

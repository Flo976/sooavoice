//! Rejeu et mesure du mode réunion sur fichiers :
//! - `sooavoice.exe reunion-fichier <micro.wav> <systeme.wav>` : chaîne complète de la passe
//!   finale (même code que l'appli), écriture md/json, durée de chaque étape, et si
//!   `--reference` est donné : WER et exactitude d'attribution des intervenants ;
//! - `sooavoice.exe reunion-montage <plan.json> <dossier>` (caché) : assemble une réunion
//!   synthétique (scripts\make-reunion-tts.ps1) en deux pistes + `reference.json`.

use super::doc::{MeetingDoc, SELF_ID, Timeline};
use super::final_pass::{self, FinalInput, PieceTranscriber};
use super::voiceprint::{Voiceprint, VoiceprintStore};
use crate::types::SAMPLE_RATE;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

// ======================================================================= montage

#[derive(Debug, Clone, Deserialize)]
pub struct PlanTurn {
    pub wav: String,
    pub speaker: String,
    /// « micro » ou « systeme ».
    pub track: String,
    pub text: String,
    /// Silence avant ce tour (ms) ; négatif = chevauchement avec le tour précédent.
    #[serde(default)]
    pub gap_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Plan {
    pub turns: Vec<PlanTurn>,
    /// Silence en tête (ms).
    #[serde(default)]
    pub lead_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefTurn {
    pub start: f64,
    pub end: f64,
    pub speaker: String,
    pub track: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reference {
    pub turns: Vec<RefTurn>,
    pub duration: f64,
}

/// Assemble les deux pistes : chaque tour est posé à la suite du précédent (± `gap_ms`) sur la
/// piste demandée ; l'autre piste reste silencieuse pendant ce temps.
pub fn montage(plan_path: &Path, out_dir: &Path) -> Result<Reference> {
    let plan: Plan = serde_json::from_str(&std::fs::read_to_string(plan_path).with_context(|| format!("lecture de {}", plan_path.display()))?)?;
    let base = plan_path.parent().unwrap_or(Path::new("."));
    let sr = SAMPLE_RATE as f64;
    let mut mic: Vec<f32> = Vec::new();
    let mut sys: Vec<f32> = Vec::new();
    let mut cursor = plan.lead_ms as f64 / 1000.0;
    let mut turns = Vec::new();
    for t in &plan.turns {
        let audio = crate::audio::load_wav_16k_mono(&base.join(&t.wav))?;
        let start = (cursor + t.gap_ms as f64 / 1000.0).max(0.0);
        let a = (start * sr) as usize;
        let track = match t.track.as_str() {
            "micro" => &mut mic,
            "systeme" => &mut sys,
            other => bail!("piste inconnue : {other}"),
        };
        if track.len() < a + audio.len() {
            track.resize(a + audio.len(), 0.0);
        }
        for (i, x) in audio.iter().enumerate() {
            track[a + i] += x;
        }
        let end = start + audio.len() as f64 / sr;
        // Référence au plus juste : silences de tête et de fin du clip de synthèse retirés.
        let (lead, tail) = speech_bounds(&audio);
        turns.push(RefTurn {
            start: start + lead as f64 / sr,
            end: start + tail as f64 / sr,
            speaker: t.speaker.clone(),
            track: t.track.clone(),
            text: t.text.clone(),
        });
        cursor = end;
    }
    let n = mic.len().max(sys.len()) + SAMPLE_RATE as usize;
    mic.resize(n, 0.0);
    sys.resize(n, 0.0);
    std::fs::create_dir_all(out_dir)?;
    crate::audio::write_wav_16k_mono(&out_dir.join("micro.wav"), &mic)?;
    crate::audio::write_wav_16k_mono(&out_dir.join("systeme.wav"), &sys)?;
    let r = Reference { turns, duration: n as f64 / sr };
    std::fs::write(out_dir.join("reference.json"), serde_json::to_string_pretty(&r)?)?;
    Ok(r)
}

/// Premier et dernier échantillon « audible » (|x| > 0,01) d'un clip.
pub fn speech_bounds(a: &[f32]) -> (usize, usize) {
    let first = a.iter().position(|x| x.abs() > 0.01).unwrap_or(0);
    let last = a.iter().rposition(|x| x.abs() > 0.01).map(|i| i + 1).unwrap_or(a.len());
    (first, last.max(first))
}

// ======================================================================= mesures

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scores {
    /// WER (chiffres rapprochés) sur tout le texte, dans l'ordre du temps.
    pub wer: f64,
    pub ref_words: usize,
    pub errors: usize,
    /// Part du temps de parole de référence attribuée au bon intervenant, après appariement
    /// optimal des étiquettes (première réunion : noms inconnus).
    pub attribution: f64,
    /// Même mesure en comparant directement les NOMS (voix reconnues par empreinte).
    pub attribution_by_name: f64,
    /// Part du temps de parole de référence couvert par un segment transcrit (le reste : parole
    /// manquée ou bords de segments).
    pub coverage: f64,
    /// Correspondance étiquette trouvée → intervenant de référence.
    pub mapping: Vec<(String, String)>,
}

/// Mesure un document par rapport à la référence (temps de piste = temps du document : pas de
/// pause dans une réunion synthétique). `self_ref` = nom de l'intervenant de la piste micro.
pub fn score(doc: &MeetingDoc, reference: &Reference) -> Scores {
    // WER global, textes dans l'ordre du temps.
    let mut rt: Vec<&RefTurn> = reference.turns.iter().collect();
    rt.sort_by(|a, b| a.start.total_cmp(&b.start));
    let ref_text: String = rt.iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join(" ");
    let hyp_text: String = doc.segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ");
    let r = crate::wer::normalize_numbers(&ref_text);
    let h = crate::wer::normalize_numbers(&hyp_text);
    let errors = crate::wer::word_errors(&r, &h);

    // Attribution par trames de 10 ms dans les tours de référence.
    let step = 0.01;
    let hyp_at = |t: f64| -> Option<&str> {
        doc.segments.iter().find(|s| s.start <= t && t < s.end).map(|s| s.speaker_id.as_str())
    };
    let mut overlap: std::collections::BTreeMap<(String, String), f64> = Default::default();
    let mut total = 0.0;
    let mut frames: Vec<(String, Option<String>)> = Vec::new();
    for t in &rt {
        let mut x = t.start + step / 2.0;
        while x < t.end {
            let h = hyp_at(x).map(str::to_string);
            if let Some(h) = &h {
                *overlap.entry((h.clone(), t.speaker.clone())).or_default() += step;
            }
            frames.push((t.speaker.clone(), h));
            total += step;
            x += step;
        }
    }
    // Appariement glouton par recouvrement décroissant (un-pour-un).
    let mut pairs: Vec<(&(String, String), &f64)> = overlap.iter().collect();
    pairs.sort_by(|a, b| b.1.total_cmp(a.1));
    let mut mapping: Vec<(String, String)> = Vec::new();
    for ((h, r), _) in pairs {
        if mapping.iter().any(|(mh, mr)| mh == h || mr == r) {
            continue;
        }
        mapping.push((h.clone(), r.clone()));
    }
    let mapped = |h: &str| mapping.iter().find(|(mh, _)| mh == h).map(|(_, r)| r.as_str());
    // Exactitude mesurée sur le temps couvert par un segment (la parole manquée est comptée à part,
    // dans `coverage`) : c'est le « bon intervenant x % du temps » du critère.
    let covered = frames.iter().filter(|(_, h)| h.is_some()).count();
    let correct = frames.iter().filter(|(r, h)| h.as_deref().and_then(mapped) == Some(r.as_str())).count();
    let name_of = |id: &str| doc.speakers.iter().find(|s| s.id == id).map(|s| s.name.clone()).unwrap_or_default();
    let by_name = frames.iter().filter(|(r, h)| h.as_deref().map(name_of).as_deref() == Some(r.as_str())).count();
    let n = covered.max(1) as f64;
    let _ = total;
    Scores {
        wer: if r.is_empty() { 0.0 } else { errors as f64 / r.len() as f64 },
        ref_words: r.len(),
        errors,
        attribution: correct as f64 / n,
        attribution_by_name: by_name as f64 / n,
        coverage: covered as f64 / frames.len().max(1) as f64,
        mapping: mapping.into_iter().map(|(h, r)| (format!("{} ({})", name_of(&h), h), r)).collect(),
    }
}

// ======================================================================= rejeu sur fichiers

/// Transcription des morceaux par un moteur chargé dans ce processus (ligne de commande).
pub struct OfflineAsr {
    pub engine: crate::engine::OfflineEngine,
    pub vocab: std::sync::Arc<crate::types::VocabSnapshot>,
    pub beam: Option<i32>,
}

impl PieceTranscriber for OfflineAsr {
    fn transcribe_all(&mut self, pieces: Vec<Vec<f32>>, progress: &mut dyn FnMut(usize)) -> Result<Vec<Option<String>>> {
        let mut out = Vec::with_capacity(pieces.len());
        for (i, p) in pieces.iter().enumerate() {
            out.push(self.engine.transcribe_piece(p, &self.vocab, self.beam)?);
            progress(i + 1);
        }
        Ok(out)
    }
    fn describe(&self) -> String {
        self.engine.describe()
    }
}

pub struct FileRunArgs {
    pub mic: PathBuf,
    pub sys: PathBuf,
    pub title: String,
    pub out_root: Option<PathBuf>,
    pub reference: Option<PathBuf>,
    pub voiceprints_dir: Option<PathBuf>,
    /// « s1=Nom » : intervenants dont la voix est mémorisée à la fin (comme la case cochée).
    pub remember: Vec<(String, String)>,
    pub cpu: bool,
    pub cluster_threshold: Option<f32>,
    pub voiceprint_threshold: Option<f32>,
    pub embedding_model: Option<PathBuf>,
    pub segmentation_step: Option<f32>,
    /// Faisceau de la passe finale (défaut : config).
    pub beam: Option<u32>,
}

/// `reunion-fichier` : renvoie le code de sortie.
pub fn run_files(a: &FileRunArgs) -> Result<i32> {
    let (cfg, _) = crate::config::Config::load_or_default(&crate::config::config_path()?);
    let mut ms = cfg.meeting.clone();
    if let Some(t) = a.cluster_threshold {
        ms.cluster_threshold = t;
    }
    if let Some(t) = a.voiceprint_threshold {
        ms.voiceprint_threshold = t;
    }
    if let Some(s) = a.segmentation_step {
        ms.segmentation_step = s;
    }
    if let Some(m) = &a.embedding_model {
        ms.embedding_model = m.clone();
    }
    let models_dir = crate::config::models_dir()?;
    let vad_model = if cfg.engine.vad_model.is_absolute() { cfg.engine.vad_model.clone() } else { models_dir.join(&cfg.engine.vad_model) };
    let settings = super::final_settings(&ms, &models_dir, vad_model);

    let t_load = std::time::Instant::now();
    whisper_rs::install_logging_hooks();
    let mic = crate::audio::load_wav_16k_mono(&a.mic)?;
    let sys = crate::audio::load_wav_16k_mono(&a.sys)?;
    let n = mic.len().max(sys.len());
    let (mut mic, mut sys) = (mic, sys);
    mic.resize(n, 0.0);
    sys.resize(n, 0.0);
    let vocab = crate::vocab::VocabStore::load(&crate::config::data_dir()?)?.snapshot(cfg.engine.use_prompt, cfg.engine.max_prompt_chars as usize);
    let engine = crate::engine::OfflineEngine::load(&cfg.engine, &models_dir, a.cpu)?;
    eprintln!("Moteur : {} (chargement {:.1} s)", engine.describe(), t_load.elapsed().as_secs_f64());
    let beam = a.beam.or(ms.final_beam_size.filter(|b| *b > 0)).map(|b| b as i32);
    eprintln!("Faisceau de la passe finale : {}", beam.map(|b| b.to_string()).unwrap_or_else(|| format!("{} (dictée)", cfg.engine.gpu_beam_size)));
    let mut asr = OfflineAsr { engine, vocab, beam };

    let store = match &a.voiceprints_dir {
        Some(d) => VoiceprintStore::open(d)?,
        None => VoiceprintStore::open(&super::voiceprint::default_dir()?)?,
    };
    let (prints, bad): (Vec<Voiceprint>, usize) = store.list();
    eprintln!("Empreintes mémorisées : {} ({} illisibles) dans {}", prints.len(), bad, store.dir().display());

    let start = chrono::Local::now().fixed_offset();
    let secs = n as f64 / SAMPLE_RATE as f64;
    let input = FinalInput {
        mic,
        sys,
        timeline: Timeline::default(),
        title: a.title.clone(),
        start,
        end: start + chrono::Duration::milliseconds((secs * 1000.0) as i64),
    };
    let out = final_pass::run(&input, &settings, &prints, &mut asr, &mut |p| eprintln!("  … {}", p.label()))?;
    let t = &out.timings;
    println!("Audio : {:.1} s ({:.1} min) | morceaux : {}", t.audio_seconds, t.audio_seconds / 60.0, t.pieces);
    println!(
        "Passe finale : {:.1} s au total (VAD {:.1} s, diarisation {:.1} s en parallèle, transcription {:.1} s, empreintes {:.1} s)",
        t.total.as_secs_f64(),
        t.vad.as_secs_f64(),
        t.diarization.as_secs_f64(),
        t.asr.as_secs_f64(),
        t.embeddings.as_secs_f64()
    );
    println!(
        "Rapport : {:.1} s de calcul par heure d'audio",
        t.total.as_secs_f64() / (t.audio_seconds / 3600.0).max(1e-9)
    );
    for s in &out.doc.speakers {
        let d = out.details.iter().find(|d| d.id == s.id);
        println!(
            "  {:<4} {:<20} reconnu : {:<4} score : {:<6} parole : {:>5.1} s | « {} »",
            s.id,
            s.name,
            if s.voiceprint_matched { "oui" } else { "non" },
            s.score.map(|x| format!("{x:.3}")).unwrap_or_else(|| "-".into()),
            d.map(|d| d.speech_seconds).unwrap_or(0.0),
            d.map(|d| final_pass::excerpt_text(&d.excerpt, 60)).unwrap_or_default()
        );
    }
    let root = super::output::meetings_root(a.out_root.as_deref());
    let dir = super::output::write(&out.doc, &root, None)?;
    println!("Transcription : {}", dir.display());

    // Mémorisation (équivalent des cases cochées de l'écran de nommage).
    for (id, name) in &a.remember {
        let Some(d) = out.details.iter().find(|d| &d.id == id) else {
            eprintln!("Intervenant inconnu : {id}");
            continue;
        };
        match &d.embedding {
            Some(e) => {
                let v = store.remember(name, d.matched_id.as_deref(), e, &out.embedding_model)?;
                println!("Empreinte mémorisée : {} ← {} (réunions : {})", v.name, id, v.count);
            }
            None => eprintln!("Pas d'empreinte pour {id} (trop peu de parole)"),
        }
    }

    if let Some(rp) = &a.reference {
        let reference: Reference = serde_json::from_str(&std::fs::read_to_string(rp)?)?;
        let s = score(&out.doc, &reference);
        println!(
            "WER : {:.2} % ({} erreurs / {} mots) | bon intervenant : {:.1} % du temps (appariement optimal), {:.1} % par nom | parole couverte : {:.1} %",
            s.wer * 100.0,
            s.errors,
            s.ref_words,
            s.attribution * 100.0,
            s.attribution_by_name * 100.0,
            s.coverage * 100.0
        );
        for (h, r) in &s.mapping {
            println!("  {h} → {r}");
        }
        let speakers_ref: std::collections::BTreeSet<&str> = reference.turns.iter().filter(|t| t.track == "systeme").map(|t| t.speaker.as_str()).collect();
        let found = out.doc.speakers.iter().filter(|s| s.id != SELF_ID && out.doc.segments.iter().any(|g| g.speaker_id == s.id)).count();
        println!("Intervenants (piste système) : {} attendus, {} trouvés", speakers_ref.len(), found);
    }
    Ok(0)
}

/// « s1=Marc,s2=Léa » → [(s1, Marc), (s2, Léa)].
pub fn parse_remember(s: &str) -> Vec<(String, String)> {
    s.split(',')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::doc::*;

    #[test]
    fn mesure_attribution_et_wer() {
        let start = chrono::DateTime::parse_from_rfc3339("2026-11-02T14:00:00+01:00").unwrap();
        let sp = |id: &str, name: &str| Speaker { id: id.into(), name: name.into(), is_self: id == SELF_ID, voiceprint_matched: false, score: None };
        let doc = MeetingDoc {
            schema_version: 1,
            meeting: MeetingInfo { title: "t".into(), start, end: start, duration: 10.0, recorded_duration: 10.0, language: "fr".into() },
            speakers: vec![sp(SELF_ID, "Moi"), sp("s1", "Intervenant 1"), sp("s2", "Paul")],
            segments: vec![
                Segment { start: 0.0, end: 2.0, speaker_id: "s1".into(), text: "bonjour à tous".into() },
                Segment { start: 2.0, end: 4.0, speaker_id: "s2".into(), text: "salut".into() },
                Segment { start: 4.0, end: 6.0, speaker_id: SELF_ID.into(), text: "on commence".into() },
            ],
            pauses: vec![],
            generator: Generator { app: "a".into(), version: "v".into(), asr_model: "m".into(), diarization: "d".into(), final_pass_seconds: 0.0 },
        };
        let rt = |s: f64, e: f64, who: &str, tr: &str, tx: &str| RefTurn { start: s, end: e, speaker: who.into(), track: tr.into(), text: tx.into() };
        let reference = Reference {
            turns: vec![
                rt(0.0, 2.0, "Julie", "systeme", "Bonjour à tous."),
                rt(2.0, 3.0, "Paul", "systeme", "Salut !"),
                rt(3.0, 4.0, "Julie", "systeme", "Ça va ?"), // attribué à Paul : faux
                rt(4.0, 6.0, "Moi", "micro", "On commence."),
            ],
            duration: 6.0,
        };
        let s = score(&doc, &reference);
        assert_eq!(s.ref_words, 8);
        assert_eq!(s.errors, 2, "« ça va » manquant");
        assert!((s.attribution - 5.0 / 6.0).abs() < 0.01, "{s:?}");
        // par nom : seuls Paul (1 s) et Moi (2 s) sont nommés correctement
        assert!((s.attribution_by_name - 3.0 / 6.0).abs() < 0.01, "{s:?}");
        assert!((s.coverage - 1.0).abs() < 1e-9);
        assert_eq!(speech_bounds(&[0.0, 0.001, 0.5, 0.0, -0.3, 0.0]), (2, 5));
    }

    #[test]
    fn options_memoriser() {
        assert_eq!(parse_remember("s1=Marc, s2 = Léa,x"), vec![("s1".into(), "Marc".into()), ("s2".into(), "Léa".into())]);
    }
}

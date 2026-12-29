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
    /// Gain appliqué au clip (dB) : variations de volume d'une visio réelle.
    #[serde(default)]
    pub gain_db: f32,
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
        let mut audio = crate::audio::load_wav_16k_mono(&base.join(&t.wav))?;
        // Bornes de parole mesurées avant le gain (même référence quel que soit le volume).
        let (lead, tail) = speech_bounds(&audio);
        if t.gain_db != 0.0 {
            let g = 10f32.powf(t.gain_db / 20.0);
            audio.iter_mut().for_each(|x| *x *= g);
        }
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
    /// Exactitude d'attribution sur la seule piste système (les autres participants), même
    /// appariement un-pour-un : un intervenant éclaté en plusieurs groupes ne compte juste que
    /// pour son groupe principal.
    pub attribution_sys: f64,
    /// Intervenants distincts trouvés sur la piste système.
    pub found_sys: usize,
    /// Intervenants de la piste système dans la référence.
    pub expected_sys: usize,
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
    let mut sys_frame: Vec<bool> = Vec::new();
    for t in &rt {
        let mut x = t.start + step / 2.0;
        while x < t.end {
            let h = hyp_at(x).map(str::to_string);
            if let Some(h) = &h {
                *overlap.entry((h.clone(), t.speaker.clone())).or_default() += step;
            }
            frames.push((t.speaker.clone(), h));
            sys_frame.push(t.track == "systeme");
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
    let sys_cov = frames.iter().zip(&sys_frame).filter(|((_, h), s)| **s && h.is_some()).count();
    let sys_ok = frames
        .iter()
        .zip(&sys_frame)
        .filter(|((r, h), s)| **s && h.as_deref().and_then(mapped) == Some(r.as_str()))
        .count();
    let found_sys = {
        let mut v: Vec<&str> = doc.segments.iter().filter(|g| g.speaker_id != SELF_ID).map(|g| g.speaker_id.as_str()).collect();
        v.sort_unstable();
        v.dedup();
        v.len()
    };
    let expected_sys = {
        let mut v: Vec<&str> = reference.turns.iter().filter(|t| t.track == "systeme").map(|t| t.speaker.as_str()).collect();
        v.sort_unstable();
        v.dedup();
        v.len()
    };
    Scores {
        wer: if r.is_empty() { 0.0 } else { errors as f64 / r.len() as f64 },
        ref_words: r.len(),
        errors,
        attribution: correct as f64 / n,
        attribution_by_name: by_name as f64 / n,
        coverage: covered as f64 / frames.len().max(1) as f64,
        mapping: mapping.into_iter().map(|(h, r)| (format!("{} ({})", name_of(&h), h), r)).collect(),
        attribution_sys: sys_ok as f64 / sys_cov.max(1) as f64,
        found_sys,
        expected_sys,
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
    /// Interlocuteurs distants connus (0 = automatique ; défaut : config).
    pub remote_speakers: Option<u32>,
    /// Seuil de re-fusion des centroïdes (défaut : config).
    pub merge_similarity: Option<f32>,
    /// Durée minimale d'un groupe avant absorption (défaut : config).
    pub min_group_seconds: Option<f32>,
    /// Pas de transcription (texte factice) : mesure de la seule attribution, rapide.
    pub diar_only: bool,
    /// Balayage de réglages de regroupement sur les mêmes empreintes, ex.
    /// « fusion=0.4,0.5;groupe=0,20;n=1,2,3 » ; une ligne par réglage (et en JSON si `sweep_out`).
    pub sweep: Option<String>,
    pub sweep_out: Option<PathBuf>,
}

/// Transcription factice (mesure de l'attribution seule).
struct NoAsr;

impl PieceTranscriber for NoAsr {
    fn transcribe_all(&mut self, pieces: Vec<Vec<f32>>, progress: &mut dyn FnMut(usize)) -> Result<Vec<Option<String>>> {
        progress(pieces.len());
        Ok(pieces.iter().map(|_| Some("x".to_string())).collect())
    }
    fn describe(&self) -> String {
        "aucune (diarisation seule)".into()
    }
}

/// « fusion=0.4,0.5;groupe=0,20;n=1,2 » → (fusions, groupes, n).
pub fn parse_sweep(s: &str) -> (Vec<f32>, Vec<f32>, Vec<usize>) {
    let (mut f, mut g, mut n) = (Vec::new(), Vec::new(), Vec::new());
    for part in s.split(';') {
        let Some((k, v)) = part.split_once('=') else { continue };
        let vals = v.split(',').map(str::trim).filter(|x| !x.is_empty());
        match k.trim() {
            "fusion" => f.extend(vals.filter_map(|x| x.parse::<f32>().ok())),
            "groupe" => g.extend(vals.filter_map(|x| x.parse::<f32>().ok())),
            "n" => n.extend(vals.filter_map(|x| x.parse::<usize>().ok())),
            _ => {}
        }
    }
    (f, g, n)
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
    if let Some(n) = a.remote_speakers {
        ms.remote_speakers = n;
    }
    if let Some(m) = a.merge_similarity {
        ms.merge_similarity = m;
    }
    if let Some(g) = a.min_group_seconds {
        ms.min_group_seconds = g;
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
    let mut asr: Box<dyn PieceTranscriber> = if a.diar_only {
        eprintln!("Diarisation seule : pas de transcription (texte factice), WER non mesuré");
        Box::new(NoAsr)
    } else {
        let vocab = crate::vocab::VocabStore::load(&crate::config::data_dir()?)?.snapshot(cfg.engine.use_prompt, cfg.engine.max_prompt_chars as usize, cfg.commands.correct_enabled);
        let engine = crate::engine::OfflineEngine::load(&cfg.engine, &models_dir, a.cpu)?;
        eprintln!("Moteur : {} (chargement {:.1} s)", engine.describe(), t_load.elapsed().as_secs_f64());
        let beam = a.beam.or(ms.final_beam_size.filter(|b| *b > 0)).map(|b| b as i32);
        eprintln!("Faisceau de la passe finale : {}", beam.map(|b| b.to_string()).unwrap_or_else(|| format!("{} (dictée)", cfg.engine.gpu_beam_size)));
        Box::new(OfflineAsr { engine, vocab, beam })
    };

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
    let mut out = final_pass::run(&input, &settings, &prints, asr.as_mut(), &mut |p| eprintln!("  … {}", p.label()))?;
    println!("Diarisation : {} groupes (sherpa, seuil {:.2}) → {} intervenants après regroupement ({})", out.grouping.sherpa_groups(), ms.cluster_threshold, out.details.len(), out.doc.generator.diarization);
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
    // Noms et mémorisation (équivalent de l'écran de nommage, cases cochées) : les homonymes
    // sont fusionnés, une seule empreinte par personne.
    if !a.remember.is_empty() {
        for (id, _) in &a.remember {
            if !out.details.iter().any(|d| &d.id == id) {
                eprintln!("Intervenant inconnu : {id}");
            }
        }
        let entries: Vec<super::naming::Entry> =
            a.remember.iter().map(|(id, name)| super::naming::Entry { id: id.clone(), name: name.clone(), consent: true }).collect();
        let applied = super::naming::apply(&mut out.doc, &out.details, &entries);
        if applied.merged > 0 {
            println!("Fusion par nom : {} intervenant(s) fondu(s) dans un homonyme", applied.merged);
        }
        for r in &applied.remember {
            let v = store.remember(&r.name, r.matched_id.as_deref(), &r.embedding, &out.embedding_model)?;
            println!("Empreinte mémorisée : {} ← {} (réunions : {})", v.name, r.from.join("+"), v.count);
        }
    }
    let root = super::output::meetings_root(a.out_root.as_deref());
    let dir = super::output::write(&out.doc, &root, None)?;
    println!("Transcription : {}", dir.display());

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
        println!("Bon intervenant sur la piste système : {:.1} % du temps", s.attribution_sys * 100.0);

        // Balayage de réglages de regroupement sur les mêmes empreintes (calibration).
        if let Some(sw) = &a.sweep {
            let (fusions, groups, ns) = parse_sweep(sw);
            let base = out.grouping.regroup_settings();
            let mut lines = Vec::new();
            let mut run = |out: &mut final_pass::FinalOutput, remote: Option<usize>, r: super::regroup::RegroupSettings| {
                out.grouping.set_regroup_settings(r);
                out.regroup(remote);
                let s = score(&out.doc, &reference);
                let mode = remote.map(|n| format!("n={n}")).unwrap_or_else(|| format!("auto fusion={:.2} groupe={:.0}", r.merge_similarity, r.min_group_s));
                println!(
                    "BALAYAGE {mode:<32} trouvés {:>3} / {} | système juste {:>5.1} % | tout {:>5.1} %",
                    s.found_sys,
                    s.expected_sys,
                    s.attribution_sys * 100.0,
                    s.attribution * 100.0
                );
                lines.push(serde_json::json!({
                    "mode": if remote.is_some() { "fixe" } else { "auto" },
                    "n": remote,
                    "fusion": r.merge_similarity,
                    "groupe_s": r.min_group_s,
                    "trouves": s.found_sys,
                    "attendus": s.expected_sys,
                    "juste_systeme": s.attribution_sys,
                    "juste_tout": s.attribution,
                    "groupes_sherpa": out.grouping.sherpa_groups(),
                }));
            };
            let fusions = if fusions.is_empty() { vec![base.merge_similarity] } else { fusions };
            let groups = if groups.is_empty() { vec![base.min_group_s as f32] } else { groups };
            for &f in &fusions {
                for &g in &groups {
                    run(&mut out, None, super::regroup::RegroupSettings { merge_similarity: f, min_group_s: g as f64 });
                }
            }
            for &n in &ns {
                run(&mut out, Some(n), base);
            }
            if let Some(p) = &a.sweep_out {
                let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p)?;
                use std::io::Write;
                for mut l in lines {
                    l["essai"] = serde_json::Value::String(a.title.clone());
                    l["seuil_sherpa"] = serde_json::json!(ms.cluster_threshold);
                    writeln!(f, "{l}")?;
                }
            }
        }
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

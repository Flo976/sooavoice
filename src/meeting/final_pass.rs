//! Passe finale, à l'arrêt de la réunion (ou par `sooavoice.exe reunion-fichier`) :
//!
//! 1. détection de parole (Silero, whisper.cpp) sur les deux pistes ;
//! 2. diarisation de la piste « les autres » (sherpa-onnx, CPU), en parallèle de la
//!    transcription de la piste micro (GPU) ;
//! 3. découpage en morceaux d'un seul intervenant (≤ 25 s), retranscription complète par
//!    Whisper (le modèle déjà chargé) ;
//! 4. empreinte moyenne de chaque intervenant, appariement aux voix mémorisées ;
//! 5. fusion des pistes → [`MeetingDoc`].

use super::diarize::{self, DiarSettings, Embedder, Turn};
use super::doc::{self, Generator, MeetingDoc, MeetingInfo, SELF_ID, Speaker, Timeline, TrackSegment};
use super::voiceprint::{self, Voiceprint};
use crate::types::SAMPLE_RATE;
use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, FixedOffset};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Longueur maximale d'un morceau transcrit d'un coup (fenêtre de Whisper : 30 s).
pub const MAX_PIECE_S: f64 = 25.0;
/// Deux morceaux du même intervenant séparés de moins que ça sont transcrits ensemble.
pub const MERGE_GAP_S: f64 = 1.0;
/// Morceau d'un autre intervenant plus court que ça, à l'intérieur d'une zone de parole : rattaché
/// au voisin (bruit de la diarisation).
const MIN_RUN_S: f64 = 0.4;
/// Durée d'audio utilisée au plus pour l'empreinte d'un intervenant.
const EMBED_MAX_AUDIO_S: f64 = 90.0;

/// Transcription d'un lot de morceaux (16 kHz) : dans l'appli, par le thread moteur (modèle déjà
/// chargé) ; en ligne de commande, par un moteur hors ligne.
pub trait PieceTranscriber {
    /// Un texte par morceau (None = jeté : silence, hallucination).
    fn transcribe_all(&mut self, pieces: Vec<Vec<f32>>, progress: &mut dyn FnMut(usize)) -> Result<Vec<Option<String>>>;
    /// Modèle et backend (pour le document).
    fn describe(&self) -> String;
}

#[derive(Debug, Clone)]
pub struct FinalSettings {
    pub vad_model: PathBuf,
    pub diar: DiarSettings,
    /// Seuil de similarité cosinus pour reconnaître une voix mémorisée.
    pub voiceprint_threshold: f32,
    pub self_name: String,
}

/// Entrée de la passe finale.
pub struct FinalInput {
    pub mic: Vec<f32>,
    pub sys: Vec<f32>,
    pub timeline: Timeline,
    pub title: String,
    pub start: DateTime<FixedOffset>,
    pub end: DateTime<FixedOffset>,
}

/// Ce qu'il faut savoir d'un intervenant pour l'écran de nommage (au-delà du document).
#[derive(Debug, Clone)]
pub struct SpeakerDetail {
    pub id: String,
    pub embedding: Option<Vec<f32>>,
    pub matched_id: Option<String>,
    /// Extrait textuel (le plus long morceau, coupé à ~220 caractères).
    pub excerpt: String,
    /// Extrait audio (secondes de la piste système) pour l'écoute avant suppression.
    pub excerpt_audio: Option<(f64, f64)>,
    pub speech_seconds: f64,
}

#[derive(Debug, Clone, Default)]
pub struct Timings {
    pub vad: Duration,
    pub diarization: Duration,
    pub asr: Duration,
    pub embeddings: Duration,
    pub total: Duration,
    pub pieces: usize,
    pub audio_seconds: f64,
}

pub struct FinalOutput {
    pub doc: MeetingDoc,
    pub details: Vec<SpeakerDetail>,
    pub timings: Timings,
    pub embedding_model: String,
}

/// Étape en cours (affichée dans la fenêtre réunion).
#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    Vad,
    Diarization,
    Transcription { done: usize, total: usize },
    Voiceprints,
}

impl Progress {
    pub fn label(&self) -> String {
        match self {
            Progress::Vad => "détection de la parole…".into(),
            Progress::Diarization => "reconnaissance des intervenants…".into(),
            Progress::Transcription { done, total } => format!("transcription {done}/{total}…"),
            Progress::Voiceprints => "empreintes vocales…".into(),
        }
    }
}

// ======================================================================= découpage (pur)

/// Zone de parole attribuée (secondes de piste).
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub start: f64,
    pub end: f64,
    pub speaker: String,
}

/// Fusionne les morceaux consécutifs d'un même intervenant (écart < `gap`, total ≤ `max_len`).
pub fn merge_pieces(mut v: Vec<Piece>, gap: f64, max_len: f64) -> Vec<Piece> {
    v.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut out: Vec<Piece> = Vec::new();
    for p in v {
        if let Some(last) = out.last_mut()
            && last.speaker == p.speaker
            && p.start - last.end < gap
            && p.end - last.start <= max_len
        {
            last.end = last.end.max(p.end);
            continue;
        }
        out.push(p);
    }
    out
}

/// Coupe une zone trop longue en parts égales ≤ `max_len` (cas rare : le VAD coupe déjà à 25 s).
pub fn split_long(v: Vec<Piece>, max_len: f64) -> Vec<Piece> {
    let mut out = Vec::new();
    for p in v {
        let len = p.end - p.start;
        if len <= max_len {
            out.push(p);
            continue;
        }
        let n = (len / max_len).ceil() as usize;
        let step = len / n as f64;
        for k in 0..n {
            out.push(Piece { start: p.start + step * k as f64, end: p.start + step * (k + 1) as f64, speaker: p.speaker.clone() });
        }
    }
    out
}

/// Attribue chaque zone de parole (VAD) aux intervenants de la diarisation : la zone est coupée
/// là où l'intervenant change ; un bout non couvert prend l'intervenant le plus proche ; un
/// passage de moins de `MIN_RUN_S` est rattaché à son voisin.
pub fn assign_regions(regions: &[(f64, f64)], turns: &[Turn], label: &dyn Fn(usize) -> String) -> Vec<Piece> {
    let mut out = Vec::new();
    if turns.is_empty() {
        return out;
    }
    for &(rs, re) in regions {
        // Échantillonnage à 50 ms : intervenant dominant à chaque instant.
        let step = 0.05;
        let n = (((re - rs) / step).ceil() as usize).max(1);
        let mut labels: Vec<usize> = Vec::with_capacity(n);
        for k in 0..n {
            let t = rs + (k as f64 + 0.5) * step;
            let inside: Vec<&Turn> = turns.iter().filter(|x| x.start <= t && t < x.end).collect();
            let c = if inside.is_empty() {
                // le plus proche dans le temps
                turns
                    .iter()
                    .min_by(|a, b| dist(a, t).total_cmp(&dist(b, t)))
                    .map(|x| x.cluster)
                    .unwrap_or(0)
            } else {
                // chevauchement : le tour le plus court (le plus spécifique) l'emporte
                inside.iter().min_by(|a, b| (a.end - a.start).total_cmp(&(b.end - b.start))).map(|x| x.cluster).unwrap_or(0)
            };
            labels.push(c);
        }
        // passages trop courts rattachés au voisin précédent (ou suivant en tête)
        let min_run = (MIN_RUN_S / step).round() as usize;
        let mut runs: Vec<(usize, usize, usize)> = Vec::new(); // (début, fin exclue, intervenant)
        for (i, &c) in labels.iter().enumerate() {
            match runs.last_mut() {
                Some(r) if r.2 == c => r.1 = i + 1,
                _ => runs.push((i, i + 1, c)),
            }
        }
        let mut merged: Vec<(usize, usize, usize)> = Vec::new();
        for r in runs {
            let single = merged.len() == 1;
            if r.1 - r.0 < min_run {
                if let Some(last) = merged.last_mut() {
                    last.1 = r.1;
                    continue;
                }
            }
            match merged.last_mut() {
                Some(last) if last.2 == r.2 => last.1 = r.1,
                Some(last) if last.1 - last.0 < min_run && single => {
                    // tête trop courte : prend l'intervenant suivant
                    *last = (last.0, r.1, r.2);
                }
                _ => merged.push(r),
            }
        }
        for (a, b, c) in merged {
            out.push(Piece { start: rs + a as f64 * step, end: (rs + b as f64 * step).min(re), speaker: label(c) });
        }
    }
    out
}

fn dist(t: &Turn, x: f64) -> f64 {
    if x < t.start {
        t.start - x
    } else if x > t.end {
        x - t.end
    } else {
        0.0
    }
}

// ======================================================================= VAD hors ligne

/// Zones de parole d'une piste entière (secondes), coupées à `MAX_PIECE_S` au plus.
pub fn vad_regions(vad_model: &std::path::Path, samples: &[f32]) -> Result<Vec<(f64, f64)>> {
    use whisper_rs::{WhisperVadContext, WhisperVadContextParams, WhisperVadParams};
    if samples.len() < SAMPLE_RATE as usize / 2 {
        return Ok(Vec::new());
    }
    let path = crate::win::ansi_safe_path(vad_model)?;
    let mut cp = WhisperVadContextParams::new();
    cp.set_n_threads(4);
    cp.set_use_gpu(false);
    let mut ctx = WhisperVadContext::new(&path, cp).map_err(|e| anyhow!("chargement du VAD : {e:?}"))?;
    let mut p = WhisperVadParams::new();
    p.set_threshold(0.5);
    p.set_min_speech_duration(250);
    p.set_min_silence_duration(400);
    p.set_max_speech_duration(MAX_PIECE_S as f32);
    p.set_speech_pad(150);
    p.set_samples_overlap(0.0);
    let segs = ctx.segments_from_samples(p, samples).map_err(|e| anyhow!("VAD : {e:?}"))?;
    let total = samples.len() as f64 / SAMPLE_RATE as f64;
    Ok(segs.map(|s| ((s.start as f64 / 100.0).max(0.0), (s.end as f64 / 100.0).min(total))).filter(|(a, b)| b > a).collect())
}

fn slice(samples: &[f32], start: f64, end: f64) -> Vec<f32> {
    let sr = SAMPLE_RATE as f64;
    let a = ((start * sr) as usize).min(samples.len());
    let b = ((end * sr).ceil() as usize).min(samples.len());
    samples[a..b.max(a)].to_vec()
}

// ======================================================================= orchestration

/// Passe finale complète. `progress` est appelé depuis le thread appelant.
pub fn run(
    input: &FinalInput,
    settings: &FinalSettings,
    prints: &[Voiceprint],
    asr: &mut dyn PieceTranscriber,
    progress: &mut dyn FnMut(Progress),
) -> Result<FinalOutput> {
    let t_all = Instant::now();
    let mut timings = Timings {
        audio_seconds: input.mic.len().max(input.sys.len()) as f64 / SAMPLE_RATE as f64,
        ..Default::default()
    };

    // La diarisation (CPU, la plus longue) part tout de suite ; pendant ce temps : détection de
    // parole des deux pistes (en parallèle), puis transcription de la piste micro (GPU).
    progress(Progress::Vad);
    let sys_audible = input.sys.iter().any(|x| x.abs() > 1e-4);
    let (diar_res, mic_part) = std::thread::scope(|scope| {
        let h = sys_audible.then(|| {
            scope.spawn(|| {
                let t = Instant::now();
                let r = diarize::diarize(&input.sys, &settings.diar);
                (r, t.elapsed())
            })
        });
        let mic_part = (|| -> Result<_> {
            let t = Instant::now();
            let hv = scope.spawn(|| vad_regions(&settings.vad_model, &input.sys));
            let mic_regions = vad_regions(&settings.vad_model, &input.mic).context("détection de parole (micro)")?;
            let sys_regions = hv.join().map_err(|_| anyhow!("la détection de parole a planté"))?.context("détection de parole (système)")?;
            let vad_dt = t.elapsed();
            let mic_pieces = split_long(
                merge_pieces(mic_regions.iter().map(|&(s, e)| Piece { start: s, end: e, speaker: SELF_ID.into() }).collect(), MERGE_GAP_S, MAX_PIECE_S),
                MAX_PIECE_S,
            );
            let t = Instant::now();
            let audio: Vec<Vec<f32>> = mic_pieces.iter().map(|p| slice(&input.mic, p.start, p.end)).collect();
            let texts = asr.transcribe_all(audio, &mut |_| {}).context("transcription de la piste micro")?;
            Ok((sys_regions, mic_pieces, texts, vad_dt, t.elapsed()))
        })();
        if h.is_some() {
            progress(Progress::Diarization);
        }
        let d = h.map(|h| h.join().unwrap_or_else(|_| (Err(anyhow!("la diarisation a planté")), Duration::ZERO)));
        (d, mic_part)
    });
    let (sys_regions, mic_pieces, mic_texts, vad_dt, mic_dt) = mic_part?;
    timings.vad = vad_dt;
    timings.asr += mic_dt;

    let turns: Vec<Turn> = match diar_res {
        None => Vec::new(),
        Some((Ok(t), dt)) => {
            timings.diarization = dt;
            t
        }
        Some((Err(e), dt)) => {
            // Sans diarisation, la transcription reste utile : tout « les autres » = un intervenant.
            timings.diarization = dt;
            tracing::warn!("diarisation impossible, un seul intervenant pour la piste système : {e:#}");
            sys_regions.iter().map(|&(s, e)| Turn { start: s, end: e, cluster: 0 }).collect()
        }
    };
    let n_clusters = turns.iter().map(|t| t.cluster + 1).max().unwrap_or(0);
    let label = |c: usize| format!("s{}", c + 1);
    let sys_pieces = split_long(merge_pieces(assign_regions(&sys_regions, &turns, &label), MERGE_GAP_S, MAX_PIECE_S), MAX_PIECE_S);

    let total = sys_pieces.len();
    progress(Progress::Transcription { done: 0, total });
    let t = Instant::now();
    let audio: Vec<Vec<f32>> = sys_pieces.iter().map(|p| slice(&input.sys, p.start, p.end)).collect();
    let sys_texts = asr
        .transcribe_all(audio, &mut |done| progress(Progress::Transcription { done, total }))
        .context("transcription de la piste système")?;
    timings.asr += t.elapsed();
    timings.pieces = mic_pieces.len() + sys_pieces.len();

    // Empreintes et appariement aux voix mémorisées.
    progress(Progress::Voiceprints);
    let t = Instant::now();
    let embedding_model = diarize::model_file_name(&settings.diar.embedding_model);
    let mut embeddings: Vec<Option<Vec<f32>>> = vec![None; n_clusters];
    if n_clusters > 0 {
        match Embedder::load(&settings.diar.embedding_model, settings.diar.threads) {
            Ok(emb) => {
                for (c, slot) in embeddings.iter_mut().enumerate() {
                    *slot = diarize::cluster_embedding(&emb, &input.sys, &turns, c, EMBED_MAX_AUDIO_S);
                }
            }
            Err(e) => tracing::warn!("empreintes non calculées : {e:#}"),
        }
    }
    let present: Vec<usize> = (0..n_clusters).filter(|c| embeddings[*c].is_some()).collect();
    let present_emb: Vec<Vec<f32>> = present.iter().map(|c| embeddings[*c].clone().unwrap_or_default()).collect();
    let matches = voiceprint::match_speakers(&present_emb, prints, &embedding_model, settings.voiceprint_threshold);
    timings.embeddings = t.elapsed();

    // Segments de piste
    let to_segs = |pieces: &[Piece], texts: &[Option<String>]| -> Vec<TrackSegment> {
        pieces
            .iter()
            .zip(texts)
            .filter_map(|(p, t)| t.as_ref().map(|t| TrackSegment { start: p.start, end: p.end, speaker_id: p.speaker.clone(), text: t.clone() }))
            .collect()
    };
    let mic_segs = to_segs(&mic_pieces, &mic_texts);
    let sys_segs = to_segs(&sys_pieces, &sys_texts);
    let segments = doc::merge_tracks(&mic_segs, &sys_segs, &input.timeline);

    // Intervenants
    let mut speakers = vec![Speaker {
        id: SELF_ID.into(),
        name: if settings.self_name.trim().is_empty() { "Moi".into() } else { settings.self_name.trim().to_string() },
        is_self: true,
        voiceprint_matched: false,
        score: None,
    }];
    let mut details = Vec::new();
    for c in 0..n_clusters {
        let id = label(c);
        let m = present.iter().position(|p| *p == c).map(|i| matches[i].clone());
        let (name, matched, score, matched_id) = match &m {
            Some(r) => match &r.matched {
                Some((pid, pname)) => (pname.clone(), true, r.best_score, Some(pid.clone())),
                None => (format!("Intervenant {}", c + 1), false, r.best_score, None),
            },
            None => (format!("Intervenant {}", c + 1), false, None, None),
        };
        let score = score.map(|s| (s * 1000.0).round() / 1000.0);
        speakers.push(Speaker { id: id.clone(), name, is_self: false, voiceprint_matched: matched, score });
        let mine: Vec<&TrackSegment> = sys_segs.iter().filter(|s| s.speaker_id == id).collect();
        let best = mine.iter().max_by(|a, b| a.text.chars().count().cmp(&b.text.chars().count()));
        let excerpt = best.map(|s| excerpt_text(&s.text, 220)).unwrap_or_default();
        let excerpt_audio = best.map(|s| (s.start, s.end.min(s.start + 10.0)));
        let speech_seconds: f64 = turns.iter().filter(|t| t.cluster == c).map(|t| t.end - t.start).sum();
        details.push(SpeakerDetail { id, embedding: embeddings[c].clone(), matched_id, excerpt, excerpt_audio, speech_seconds });
    }

    timings.total = t_all.elapsed();
    let recorded = timings.audio_seconds;
    // Heures à la seconde ; durées à la milliseconde.
    use chrono::Timelike;
    let start = input.start.with_nanosecond(0).unwrap_or(input.start);
    let end = input.end.with_nanosecond(0).unwrap_or(input.end);
    let duration = (end - start).num_milliseconds() as f64 / 1000.0;
    let r3 = |x: f64| (x * 1000.0).round() / 1000.0;
    let doc = MeetingDoc {
        schema_version: doc::SCHEMA_VERSION,
        meeting: MeetingInfo {
            title: input.title.clone(),
            start,
            end,
            duration: r3(duration.max(recorded)),
            recorded_duration: r3(recorded),
            language: "fr".into(),
        },
        speakers,
        segments,
        pauses: input.timeline.wall_pauses(),
        generator: Generator {
            app: "sooavoice".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            asr_model: asr.describe(),
            diarization: format!(
                "sherpa-onnx {} + {} (seuil {:.2})",
                diarize::model_file_name(&settings.diar.segmentation_model),
                embedding_model,
                settings.diar.cluster_threshold
            ),
            final_pass_seconds: (timings.total.as_secs_f64() * 10.0).round() / 10.0,
        },
    };
    tracing::info!(
        audio_s = format!("{:.0}", timings.audio_seconds),
        vad_ms = timings.vad.as_millis() as u64,
        diarisation_ms = timings.diarization.as_millis() as u64,
        transcription_ms = timings.asr.as_millis() as u64,
        empreintes_ms = timings.embeddings.as_millis() as u64,
        total_ms = timings.total.as_millis() as u64,
        morceaux = timings.pieces,
        intervenants = n_clusters,
        "passe finale de la réunion terminée"
    );
    Ok(FinalOutput { doc, details, timings, embedding_model })
}

/// Extrait de texte coupé proprement sur un mot.
pub fn excerpt_text(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let cut: String = s.chars().take(max_chars).collect();
    let on_boundary = s.chars().nth(max_chars).is_some_and(char::is_whitespace);
    let cut = match cut.rfind(' ') {
        _ if on_boundary => cut,
        Some(i) if i > max_chars / 2 => cut[..i].to_string(),
        _ => cut,
    };
    format!("{}…", cut.trim_end_matches([',', ';', ' ']))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: f64, e: f64, who: &str) -> Piece {
        Piece { start: s, end: e, speaker: who.into() }
    }

    #[test]
    fn fusion_des_morceaux() {
        let v = vec![p(0.0, 2.0, "a"), p(2.5, 4.0, "a"), p(4.2, 5.0, "b"), p(5.1, 6.0, "a"), p(9.0, 10.0, "a")];
        let m = merge_pieces(v, 1.0, 25.0);
        assert_eq!(m, vec![p(0.0, 4.0, "a"), p(4.2, 5.0, "b"), p(5.1, 6.0, "a"), p(9.0, 10.0, "a")]);
        // longueur maximale respectée
        let m = merge_pieces(vec![p(0.0, 20.0, "a"), p(20.5, 30.0, "a")], 1.0, 25.0);
        assert_eq!(m.len(), 2);
        let s = split_long(vec![p(0.0, 60.0, "a")], 25.0);
        assert_eq!(s.len(), 3);
        assert!((s[2].end - 60.0).abs() < 1e-9 && (s[1].start - 20.0).abs() < 1e-9);
    }

    #[test]
    fn attribution_des_zones_aux_intervenants() {
        let turns = vec![
            Turn { start: 0.0, end: 4.0, cluster: 0 },
            Turn { start: 4.0, end: 8.0, cluster: 1 },
            Turn { start: 6.0, end: 6.2, cluster: 0 }, // éclat de 0,2 s : rattaché
            Turn { start: 20.0, end: 22.0, cluster: 2 },
        ];
        let label = |c: usize| format!("s{}", c + 1);
        // zone 1 : chevauche 0 puis 1 → coupée à 4 s ; zone 2 : hors de tout tour → le plus proche
        let r = assign_regions(&[(0.5, 7.5), (18.5, 19.5)], &turns, &label);
        assert_eq!(r.len(), 3, "{r:?}");
        assert_eq!(r[0].speaker, "s1");
        assert!((r[0].end - 4.0).abs() < 0.06, "{r:?}");
        assert_eq!(r[1].speaker, "s2");
        assert!((r[1].end - 7.5).abs() < 1e-9);
        assert_eq!(r[2].speaker, "s3");
        assert!(assign_regions(&[(0.0, 1.0)], &[], &label).is_empty());
    }

    #[test]
    fn extraits() {
        assert_eq!(excerpt_text("court", 10), "court");
        let e = excerpt_text("un deux trois quatre cinq six sept", 20);
        assert_eq!(e, "un deux trois quatre…");
    }
}

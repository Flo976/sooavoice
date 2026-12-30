//! Banc de mesure (docs/ARCHITECTURE.md §5) : passe par EXACTEMENT la chaîne de l'appli
//! (AudioHandle → VAD Silero → Segmenter → EngineHandle → nettoyage → remplacements).
//!
//! - `bench` : Florent lit les textes au micro, phrase par phrase ; chaque lecture est enregistrée
//!   (WAV 16 kHz + session.json) dans `%LOCALAPPDATA%\Sooavoice\banc\<date>\`, puis rapport.
//! - `bench --replay DIR` : rejoue une session enregistrée (au rythme réel par défaut, donc latence
//!   réaliste) pour comparer modèle, faisceau, prompt, CPU… sans relire.
//! - `essai-saisie` : bout en bout jusqu'à la frappe, dans une zone de texte créée pour l'essai.
//!
//! Critères : WER corpus = Σ erreurs / Σ mots de référence. Le verdict (< 5 %) porte sur le WER
//! « chiffres rapprochés » (`wer::normalize_numbers` : « 9h » = « neuf heures ») ; le WER normalisé
//! simple et le WER avec ponctuation et casse sont donnés à côté.
//! Latence du banc = `transcribed_at − detected_at` : pause détectée → texte PRÊT, frappe exclue.
//! La latence jusqu'au texte TAPÉ (le critère du MVP) est mesurée par `essai-saisie`, qui passe par
//! `app::deliver` ; la frappe y ajoute quelques millisecondes.

use crate::app;
use crate::audio::{self, AudioHandle};
use crate::config::{self, Config};
use crate::engine::{self, EngineHandle};
use crate::types::*;
use crate::vocab::VocabStore;
use crate::wer;
use anyhow::{Context, Result, bail};
use crossbeam_channel::{Receiver, unbounded};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Textes de test par défaut (sans nom de client), embarqués dans l'exe.
const DEFAULT_TEXTES: &str = include_str!("../assets/banc/textes.txt");
const SESSION_FILE: &str = "session.json";

/// Options communes du banc.
#[derive(Debug, Clone, Default)]
pub struct BenchOpts {
    /// Fichier de textes (une phrase ou un court paragraphe par ligne).
    pub textes: Option<PathBuf>,
    /// Textes personnels : %APPDATA%\Sooavoice\banc-perso.txt.
    pub perso: bool,
    /// Rejouer une session enregistrée.
    pub replay: Option<PathBuf>,
    /// Rejeu au plus vite (latences non significatives).
    pub rapide: bool,
    pub cpu: bool,
    pub no_prompt: bool,
    pub beam: Option<u32>,
    pub model: Option<PathBuf>,
    /// Nombre maximal de phrases.
    pub limite: Option<usize>,
    /// Attente (s) après le chargement du modèle, avant le rejeu : mesure après inactivité du GPU.
    pub attente_s: Option<u64>,
    /// Dictée par le modèle malgache (`bench --moteur malgache`, mode apprentissage en mode
    /// malgache) ; sinon Whisper français.
    pub malgache: bool,
}

// ======================================================================= session sur disque

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionItem {
    pub index: usize,
    pub reference: String,
    /// Fichier WAV relatif au dossier de la session.
    pub wav: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Session {
    pub version: u32,
    pub created: String,
    pub source: String,
    pub items: Vec<SessionItem>,
}

impl Session {
    pub fn load(dir: &Path) -> Result<Self> {
        let p = dir.join(SESSION_FILE);
        let text = std::fs::read_to_string(&p).with_context(|| format!("lecture de {}", p.display()))?;
        serde_json::from_str(text.trim_start_matches('\u{feff}')).with_context(|| format!("{} invalide", p.display()))
    }

    fn save(&self, dir: &Path) -> Result<()> {
        let p = dir.join(SESSION_FILE);
        std::fs::write(&p, serde_json::to_string_pretty(self)?).with_context(|| format!("écriture de {}", p.display()))
    }
}

// ======================================================================= pipeline

/// Ce qu'une phrase (un passage audio) a produit.
#[derive(Debug, Default)]
pub(crate) struct Collected {
    pub(crate) transcripts: Vec<Transcript>,
    /// (segment, latence pause → texte tapé en ms, résultat) — essai de saisie uniquement.
    outputs: Vec<(u64, u32, InjectOutcome)>,
    pub(crate) discarded: Vec<String>,
    pub(crate) errors: Vec<String>,
    segments: usize,
}

/// Chaîne audio → VAD → moteur, identique à celle de l'appli.
pub(crate) struct Pipeline {
    audio: Option<AudioHandle>,
    engine: Option<EngineHandle>,
    events: Receiver<AppEvent>,
    transcripts: Option<Receiver<Transcript>>,
    seg_probe: Receiver<SpeechSegment>,
    tap: Option<Receiver<Vec<f32>>>,
    sink: EventSink,
    backend: BackendState,
    pub(crate) settings: EngineSettings,
    pub(crate) snapshot: Arc<VocabSnapshot>,
    vram_free_before_mb: Option<u64>,
    vram_free_after_mb: Option<u64>,
    load_ms: u32,
    /// Casse « smart » des phrases jointes (config), pour reconstituer le texte tapé.
    smart_case: bool,
}

fn engine_settings(cfg: &Config, opts: &BenchOpts) -> EngineSettings {
    let mut s = cfg.engine.clone();
    // Le banc mesure le Whisper français, même si la dictée est réglée en malgache (sauf demande
    // explicite : apprentissage des commandes du mode malgache).
    s.dictation_language = if opts.malgache { crate::malgache::LANG_CODE } else { "fr" }.into();
    if opts.cpu {
        s.prefer_gpu = false;
    }
    if opts.no_prompt {
        s.use_prompt = false;
    }
    if let Some(b) = opts.beam {
        s.gpu_beam_size = b;
    }
    if let Some(m) = &opts.model {
        if opts.cpu {
            s.cpu_model = m.clone();
        } else {
            s.gpu_model = m.clone();
        }
    }
    s
}

impl Pipeline {
    pub(crate) fn new(cfg: &Config, opts: &BenchOpts, with_tap: bool) -> Result<Self> {
        whisper_rs::install_logging_hooks();
        let models_dir = config::models_dir()?;
        let settings = engine_settings(cfg, opts);
        let store = VocabStore::load(&config::data_dir()?).context("chargement du vocabulaire")?;
        let snapshot = store.snapshot(settings.use_prompt, settings.max_prompt_chars as usize, cfg.commands.correct_enabled);

        let (ev_tx, ev_rx) = unbounded::<AppEvent>();
        let sink = EventSink::detached(ev_tx);
        let (seg_tx, seg_rx) = crossbeam_channel::bounded::<SpeechSegment>(16);
        let (tr_tx, tr_rx) = unbounded::<Transcript>();

        let vram_free_before_mb = engine::probe_gpu().map(|p| p.free_mb);
        let t0 = Instant::now();
        let engine = EngineHandle::spawn(
            settings.clone(),
            models_dir.clone(),
            snapshot.clone(),
            seg_rx.clone(),
            tr_tx,
            sink.clone(),
        )?;
        let deadline = Instant::now() + Duration::from_secs(180);
        let backend = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match ev_rx.recv_timeout(left) {
                Ok(AppEvent::Engine(EngineEvent::Backend(BackendState::Loading))) => {}
                Ok(AppEvent::Engine(EngineEvent::Backend(s))) => break s,
                Ok(_) => {}
                Err(_) => bail!("le moteur ne s'est pas chargé en 180 s"),
            }
        };
        let load_ms = app::ms_between(t0, Instant::now());
        if let BackendState::Unavailable { reason } = &backend {
            bail!("moteur indisponible : {reason}");
        }
        let vram_free_after_mb = engine::probe_gpu().map(|p| p.free_mb);

        let (tap_tx, tap_rx) = if with_tap {
            let (t, r) = unbounded::<Vec<f32>>();
            (Some(t), Some(r))
        } else {
            (None, None)
        };
        let vad = if cfg.engine.vad_model.is_absolute() {
            cfg.engine.vad_model.clone()
        } else {
            models_dir.join(&cfg.engine.vad_model)
        };
        let audio = AudioHandle::spawn(vad, cfg.vad.clone(), seg_tx, sink.clone(), tap_tx)?;
        Ok(Self {
            audio: Some(audio),
            engine: Some(engine),
            events: ev_rx,
            transcripts: Some(tr_rx),
            seg_probe: seg_rx,
            tap: tap_rx,
            sink,
            backend,
            settings,
            snapshot,
            vram_free_before_mb,
            vram_free_after_mb,
            load_ms,
            // Casse « intelligente » française coupée en malgache (comme `app::deliver`).
            smart_case: !opts.malgache && cfg.injection.continuation_case.eq_ignore_ascii_case("smart"),
        })
    }

    pub(crate) fn audio(&self) -> &AudioHandle {
        self.audio.as_ref().expect("audio actif")
    }

    pub(crate) fn backend_label(&self) -> String {
        match &self.backend {
            BackendState::Gpu { device_name } => format!("GPU ({device_name})"),
            BackendState::CpuFallback { reason } => format!("CPU ({reason})"),
            BackendState::Loading => "chargement".into(),
            BackendState::Distant { nom } => format!("distant ({nom})"),
            BackendState::Unavailable { reason } => format!("indisponible ({reason})"),
        }
    }

    pub(crate) fn model_label(&self) -> String {
        let m = match self.backend {
            BackendState::Gpu { .. } => &self.settings.gpu_model,
            _ => &self.settings.cpu_model,
        };
        m.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    pub(crate) fn beam(&self) -> u32 {
        match self.backend {
            BackendState::Gpu { .. } => self.settings.gpu_beam_size.max(1),
            _ => 1,
        }
    }

    /// Langue effective de la dictée au démarrage (`EngineEvent::DictationMode`, émis après le
    /// chargement du modèle malgache) : à appeler juste après `new` avec `BenchOpts::malgache`.
    /// Échec du chargement : erreur (la dictée serait restée en Whisper français).
    pub(crate) fn wait_dictation_mode(&mut self, timeout: Duration) -> Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(AppEvent::Engine(EngineEvent::DictationMode { error: Some(e), .. })) => bail!("modèle malgache : {e}"),
                Ok(AppEvent::Engine(EngineEvent::DictationMode { malagasy, .. })) => return Ok(malagasy),
                Ok(AppEvent::Engine(EngineEvent::Backend(s))) if s != BackendState::Loading => self.backend = s,
                Ok(_) => {}
                Err(_) => bail!("le modèle malgache ne s'est pas chargé en {} s", timeout.as_secs()),
            }
        }
    }

    /// `bench --moteur malgache` : attend le modèle malgache (erreur s'il ne se charge pas, la
    /// mesure porterait sinon sur le Whisper français). Rien à faire sans l'option.
    fn wait_malagasy_if_asked(&mut self, opts: &BenchOpts) -> Result<()> {
        if !opts.malgache {
            return Ok(());
        }
        if !self.wait_dictation_mode(Duration::from_secs(120))? {
            bail!("le modèle malgache n'est pas actif");
        }
        println!("Moteur de la dictée : malgache (w2v-bert CTC int8, sherpa-onnx, CPU) ; Whisper chargé à côté.");
        Ok(())
    }

    /// Vide les événements et la copie audio laissés par un passage précédent.
    pub(crate) fn drain(&self) {
        while self.events.try_recv().is_ok() {}
        if let Some(t) = &self.tap {
            while t.try_recv().is_ok() {}
        }
    }

    fn take_tap(&self) -> Vec<f32> {
        let mut v = Vec::new();
        if let Some(t) = &self.tap {
            for chunk in t.try_iter() {
                v.extend(chunk);
            }
        }
        v
    }

    /// Attend la fin d'un passage : `Stopped` reçu, puis tous les segments transcrits (ou jetés).
    pub(crate) fn collect(&mut self, max_wait: Duration, pump: &mut dyn FnMut()) -> Collected {
        let mut c = Collected::default();
        let never = crossbeam_channel::never::<Transcript>();
        let tr = self.transcripts.clone().unwrap_or(never);
        let (mut busy, mut done) = (0usize, 0usize);
        let mut stopped_at: Option<Instant> = None;
        let mut last_ev = Instant::now();
        let deadline = Instant::now() + max_wait;
        loop {
            crossbeam_channel::select! {
                recv(self.events) -> ev => {
                    last_ev = Instant::now();
                    match ev {
                        Ok(AppEvent::Audio(AudioEvent::Stopped)) => stopped_at = Some(Instant::now()),
                        Ok(AppEvent::Audio(AudioEvent::Error(e))) => {
                            c.errors.push(format!("audio : {e}"));
                            stopped_at.get_or_insert_with(Instant::now);
                        }
                        Ok(AppEvent::Audio(AudioEvent::DeviceLost { reason })) => c.errors.push(format!("micro : {reason}")),
                        Ok(AppEvent::Engine(EngineEvent::Busy { .. })) => busy += 1,
                        Ok(AppEvent::Engine(EngineEvent::Discarded { reason, .. })) => {
                            done += 1;
                            c.discarded.push(reason);
                        }
                        Ok(AppEvent::Engine(EngineEvent::Error(e))) => {
                            done += 1;
                            c.errors.push(format!("moteur : {e}"));
                        }
                        Ok(AppEvent::Engine(EngineEvent::Backend(s))) => self.backend = s,
                        Ok(AppEvent::Output(OutputEvent::Injected { segment_id, latency_ms, outcome, .. })) => {
                            done += 1;
                            c.outputs.push((segment_id, latency_ms, outcome));
                        }
                        _ => {}
                    }
                },
                recv(tr) -> t => if let Ok(t) = t {
                    last_ev = Instant::now();
                    done += 1;
                    c.transcripts.push(t);
                },
                default(Duration::from_millis(10)) => {},
            }
            pump();
            let now = Instant::now();
            if let Some(s) = stopped_at
                && busy == done
                && self.seg_probe.is_empty()
                && now.saturating_duration_since(s) >= Duration::from_millis(600)
                && now.saturating_duration_since(last_ev) >= Duration::from_millis(300)
            {
                break;
            }
            if now >= deadline {
                c.errors.push("délai dépassé en attendant la transcription".into());
                break;
            }
        }
        c.segments = busy;
        c.transcripts.sort_by_key(|t| t.segment_id);
        c
    }

    pub(crate) fn shutdown(&mut self) {
        if let Some(a) = self.audio.take() {
            a.shutdown();
        }
        if let Some(e) = self.engine.take() {
            e.shutdown();
        }
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// ======================================================================= scores et rapport

#[derive(Debug, Clone, Serialize)]
pub struct SegmentReport {
    pub segment_id: u64,
    pub audio_ms: u32,
    pub inference_ms: u32,
    /// Pause détectée → texte prêt.
    pub latency_ms: u32,
    pub text: String,
    pub raw_text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemReport {
    pub index: usize,
    pub reference: String,
    pub hypothesis: String,
    pub ref_words: usize,
    pub errors: usize,
    pub raw_errors: usize,
    pub wer: f64,
    /// WER « chiffres rapprochés » (verdict).
    pub num_ref_words: usize,
    pub num_errors: usize,
    /// WER avec ponctuation et casse.
    pub punct_ref_tokens: usize,
    pub punct_errors: usize,
    pub has_digits: bool,
    pub segments: Vec<SegmentReport>,
    pub discarded: Vec<String>,
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Stats {
    pub n: usize,
    pub median: u32,
    pub p95: u32,
    pub max: u32,
    pub mean: u32,
}

impl Stats {
    pub fn of(values: &[u32]) -> Self {
        if values.is_empty() {
            return Self::default();
        }
        let mut v = values.to_vec();
        v.sort_unstable();
        let pct = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
        Self {
            n: v.len(),
            median: pct(0.5),
            p95: pct(0.95),
            max: *v.last().unwrap(),
            mean: (v.iter().map(|&x| x as u64).sum::<u64>() / v.len() as u64) as u32,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub date: String,
    pub mode: String,
    /// Faux pour un rejeu « au plus vite » : la latence n'a alors pas de sens.
    pub realtime: bool,
    pub source: String,
    pub backend: String,
    pub model: String,
    pub beam: u32,
    pub prompt: bool,
    pub prompt_text: String,
    pub vram_free_before_mb: Option<u64>,
    pub vram_free_after_mb: Option<u64>,
    pub load_ms: u32,
    pub items: usize,
    pub ref_words: usize,
    pub errors: usize,
    pub wer: f64,
    pub wer_ci95: (f64, f64),
    pub raw_errors: usize,
    pub wer_raw: f64,
    /// WER « chiffres rapprochés » : celui du verdict < 5 %.
    pub num_ref_words: usize,
    pub num_errors: usize,
    pub wer_numbers: f64,
    pub wer_numbers_ci95: (f64, f64),
    /// WER avec ponctuation et casse (points parasites, majuscules).
    pub punct_errors: usize,
    pub wer_punct: f64,
    pub segments: usize,
    pub discarded: usize,
    /// Segments jetés par motif (sans texte).
    pub discard_motives: std::collections::BTreeMap<String, usize>,
    pub latency_ms: Stats,
    pub inference_ms: Stats,
    pub under_1s_percent: f64,
    pub version: String,
    pub details: Vec<ItemReport>,
}

/// Mots « bruts » : minuscules et découpage sur les blancs, sans autre normalisation.
fn raw_words(s: &str) -> Vec<String> {
    s.split_whitespace().map(|w| w.to_lowercase()).collect()
}

/// Hypothèse telle que la dictée la taperait dans un même champ : jonction par
/// `vocab::join_with_previous` (espace, et casse « smart » si configurée).
fn joined_hypothesis(c: &Collected, smart: bool, words: &[String]) -> String {
    let mut out = String::new();
    let mut last: Option<LastInjection> = None;
    let now = Instant::now();
    for t in c.transcripts.iter().filter(|t| !t.text.trim().is_empty()) {
        let piece = crate::vocab::join_with_previous(t.text.trim(), last.as_ref(), 1, now, Duration::from_secs(120), smart, words);
        out.push_str(&piece);
        last = Some(LastInjection { hwnd: 1, at: now, last_char: piece.chars().last(), focus: 0, input_seq: 0 });
    }
    out
}

fn item_report(index: usize, reference: &str, c: &Collected, smart: bool, words: &[String]) -> ItemReport {
    let hypothesis = joined_hypothesis(c, smart, words);
    let r = wer::normalize(reference);
    let h = wer::normalize(&hypothesis);
    let errors = wer::word_errors(&r, &h);
    let raw_errors = wer::word_errors(&raw_words(reference), &raw_words(&hypothesis));
    let rn = wer::normalize_numbers(reference);
    let num_errors = wer::word_errors(&rn, &wer::normalize_numbers(&hypothesis));
    let rp = wer::punct_tokens(reference);
    let punct_errors = wer::word_errors(&rp, &wer::punct_tokens(&hypothesis));
    ItemReport {
        index,
        reference: reference.to_string(),
        hypothesis,
        ref_words: r.len(),
        errors,
        raw_errors,
        wer: if r.is_empty() { 0.0 } else { errors as f64 / r.len() as f64 },
        num_ref_words: rn.len(),
        num_errors,
        punct_ref_tokens: rp.len(),
        punct_errors,
        has_digits: reference.chars().any(|c| c.is_ascii_digit()),
        segments: c
            .transcripts
            .iter()
            .map(|t| SegmentReport {
                segment_id: t.segment_id,
                audio_ms: t.audio_ms,
                inference_ms: t.inference_ms,
                latency_ms: app::ms_between(t.detected_at, t.transcribed_at),
                text: t.text.clone(),
                raw_text: t.raw_text.clone(),
            })
            .collect(),
        discarded: c.discarded.clone(),
        problems: c.errors.clone(),
    }
}

/// Intervalle de confiance à 95 % du WER corpus, bootstrap sur les phrases (graine fixe).
pub fn bootstrap_ci(items: &[(usize, usize)], iterations: usize) -> (f64, f64) {
    if items.is_empty() {
        return (0.0, 0.0);
    }
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        // xorshift64*
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    let mut wers: Vec<f64> = (0..iterations)
        .map(|_| {
            let (mut e, mut n) = (0usize, 0usize);
            for _ in 0..items.len() {
                let (ei, ni) = items[(next() % items.len() as u64) as usize];
                e += ei;
                n += ni;
            }
            if n == 0 { 0.0 } else { e as f64 / n as f64 }
        })
        .collect();
    wers.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let at = |p: f64| wers[((wers.len() - 1) as f64 * p).round() as usize];
    (at(0.025), at(0.975))
}

fn build_report(p: &Pipeline, mode: &str, realtime: bool, source: &str, details: Vec<ItemReport>) -> Report {
    let ref_words: usize = details.iter().map(|d| d.ref_words).sum();
    let errors: usize = details.iter().map(|d| d.errors).sum();
    let raw_ref: usize = details.iter().map(|d| raw_words(&d.reference).len()).sum();
    let raw_errors: usize = details.iter().map(|d| d.raw_errors).sum();
    let lat: Vec<u32> = details.iter().flat_map(|d| d.segments.iter().map(|s| s.latency_ms)).collect();
    let inf: Vec<u32> = details.iter().flat_map(|d| d.segments.iter().map(|s| s.inference_ms)).collect();
    let pairs: Vec<(usize, usize)> = details.iter().map(|d| (d.errors, d.ref_words)).collect();
    let num_pairs: Vec<(usize, usize)> = details.iter().map(|d| (d.num_errors, d.num_ref_words)).collect();
    let num_ref_words: usize = details.iter().map(|d| d.num_ref_words).sum();
    let num_errors: usize = details.iter().map(|d| d.num_errors).sum();
    let punct_ref: usize = details.iter().map(|d| d.punct_ref_tokens).sum();
    let punct_errors: usize = details.iter().map(|d| d.punct_errors).sum();
    let mut discard_motives = std::collections::BTreeMap::new();
    for d in &details {
        for m in &d.discarded {
            let motive = m.split(" (").next().unwrap_or(m).to_string();
            *discard_motives.entry(motive).or_insert(0usize) += 1;
        }
    }
    Report {
        date: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        mode: mode.into(),
        realtime,
        source: source.into(),
        backend: p.backend_label(),
        model: p.model_label(),
        beam: p.beam(),
        prompt: p.settings.use_prompt,
        prompt_text: if p.settings.use_prompt { p.snapshot.prompt.clone() } else { String::new() },
        vram_free_before_mb: p.vram_free_before_mb,
        vram_free_after_mb: p.vram_free_after_mb,
        load_ms: p.load_ms,
        items: details.len(),
        ref_words,
        errors,
        wer: if ref_words == 0 { 0.0 } else { errors as f64 / ref_words as f64 },
        wer_ci95: bootstrap_ci(&pairs, 2000),
        raw_errors,
        wer_raw: if raw_ref == 0 { 0.0 } else { raw_errors as f64 / raw_ref as f64 },
        num_ref_words,
        num_errors,
        wer_numbers: if num_ref_words == 0 { 0.0 } else { num_errors as f64 / num_ref_words as f64 },
        wer_numbers_ci95: bootstrap_ci(&num_pairs, 2000),
        punct_errors,
        wer_punct: if punct_ref == 0 { 0.0 } else { punct_errors as f64 / punct_ref as f64 },
        segments: lat.len(),
        discarded: details.iter().map(|d| d.discarded.len()).sum(),
        discard_motives,
        latency_ms: Stats::of(&lat),
        inference_ms: Stats::of(&inf),
        under_1s_percent: if lat.is_empty() {
            0.0
        } else {
            100.0 * lat.iter().filter(|&&l| l < 1000).count() as f64 / lat.len() as f64
        },
        version: env!("CARGO_PKG_VERSION").into(),
        details,
    }
}

fn pct(x: f64) -> String {
    format!("{:.2} %", 100.0 * x).replace('.', ",")
}

fn verdict(ok: bool) -> &'static str {
    if ok { "atteint" } else { "NON atteint" }
}

/// Rapport lisible (console et rapport.md).
pub fn report_markdown(r: &Report) -> String {
    let mut s = String::new();
    let lat_ok = r.latency_ms.n > 0 && r.latency_ms.p95 < 1000;
    let wer_ok = r.num_ref_words > 0 && r.wer_numbers < 0.05;
    s.push_str(&format!("# Banc Sooavoice — {} ({})\n\n", r.date, r.mode));
    s.push_str("## Résultat\n\n");
    s.push_str("| Critère | Mesure | Objectif | Verdict |\n|---|---|---|---|\n");
    s.push_str(&format!(
        "| Erreurs de mots (WER, chiffres rapprochés) | **{}** ({} erreurs / {} mots ; IC 95 % : {} – {}) | < 5 % | {} |\n",
        pct(r.wer_numbers),
        r.num_errors,
        r.num_ref_words,
        pct(r.wer_numbers_ci95.0),
        pct(r.wer_numbers_ci95.1),
        verdict(wer_ok)
    ));
    if !r.realtime {
        s.push_str("| Latence pause → texte prêt (frappe exclue) | non mesurée (rejeu au plus vite : les segments s'accumulent) | < 1 s | — |\n\n");
    } else {
    s.push_str(&format!(
        "| Latence pause → texte prêt (frappe exclue) | médiane **{} ms**, p95 **{} ms**, max {} ms ; {:.0} % des segments < 1 s | < 1 s | {} |\n\n",
        r.latency_ms.median,
        r.latency_ms.p95,
        r.latency_ms.max,
        r.under_1s_percent,
        verdict(lat_ok)
    ));
    }
    s.push_str("La latence mesurée ici s'arrête au texte prêt ; la frappe ajoute quelques millisecondes à quelques dizaines (mesurée jusqu'au texte tapé par `essai-saisie`, et en usage réel dans le journal, « latence_totale_ms »).\n\n");
    s.push_str(&format!(
        "Autres mesures d'exactitude : WER normalisé simple (« 9h » ≠ « neuf heures ») **{}** ({} / {} mots) ; WER avec ponctuation et casse **{}** ({} erreurs, points parasites et majuscules compris).\n\n",
        pct(r.wer),
        r.errors,
        r.ref_words,
        pct(r.wer_punct),
        r.punct_errors
    ));
    s.push_str("## Contexte\n\n");
    s.push_str(&format!("- Source : {}\n", r.source));
    s.push_str(&format!("- Moteur : {} — modèle `{}`, faisceau {}, prompt de vocabulaire : {}\n", r.backend, r.model, r.beam, if r.prompt { "oui" } else { "non" }));
    if let (Some(a), Some(b)) = (r.vram_free_before_mb, r.vram_free_after_mb) {
        s.push_str(&format!("- VRAM libre avant / après chargement : {a} / {b} Mo (modèle : ~{} Mo)\n", a.saturating_sub(b)));
    }
    s.push_str(&format!("- Chargement du moteur : {} s\n", format!("{:.1}", r.load_ms as f64 / 1000.0).replace('.', ",")));
    s.push_str(&format!(
        "- {} phrases, {} segments transcrits, {} segments jetés (silence, bruit) ; inférence médiane {} ms, p95 {} ms\n",
        r.items, r.segments, r.discarded, r.inference_ms.median, r.inference_ms.p95
    ));
    s.push_str(&format!("- WER brut (sans normalisation, pour mémoire) : {}\n", pct(r.wer_raw)));
    if !r.discard_motives.is_empty() {
        let m: Vec<String> = r.discard_motives.iter().map(|(k, v)| format!("{k} : {v}")).collect();
        s.push_str(&format!("- Segments jetés par motif : {}\n", m.join(" ; ")));
    }
    let digits = r.details.iter().filter(|d| d.has_digits).count();
    if digits > 0 {
        s.push_str(&format!(
            "- {digits} phrase(s) contiennent des chiffres : Whisper peut écrire « 10 » ou « dix », écart compté comme une erreur.\n"
        ));
    }
    let mut worst: Vec<&ItemReport> = r.details.iter().filter(|d| d.num_errors > 0).collect();
    let w = |d: &ItemReport| d.num_errors as f64 / d.num_ref_words.max(1) as f64;
    worst.sort_by(|a, b| w(b).partial_cmp(&w(a)).unwrap().then(b.num_errors.cmp(&a.num_errors)));
    if !worst.is_empty() {
        s.push_str("\n## Phrases les plus fautives\n\n");
        for d in worst.iter().take(10) {
            s.push_str(&format!("**{}.** {} erreur(s) / {} mots ({})\n\n", d.index, d.num_errors, d.num_ref_words, pct(w(d))));
            s.push_str(&format!("- référence : {}\n- obtenu : {}\n\n", d.reference, d.hypothesis));
        }
    }
    let problems: Vec<String> = r.details.iter().flat_map(|d| d.problems.iter().map(move |p| format!("{} : {p}", d.index))).collect();
    if !problems.is_empty() {
        s.push_str("\n## Incidents\n\n");
        for p in problems {
            s.push_str(&format!("- {p}\n"));
        }
    }
    s
}

fn write_report(dir: &Path, r: &Report) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("rapport.json"), serde_json::to_string_pretty(r)?)?;
    std::fs::write(dir.join("rapport.md"), report_markdown(r))?;
    Ok(())
}

// ======================================================================= entrées console

pub(crate) fn ask(prompt: &str) -> Option<String> {
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_lowercase()),
    }
}

fn read_textes(opts: &BenchOpts) -> Result<(String, Vec<String>)> {
    let (source, text) = if let Some(p) = &opts.textes {
        (p.display().to_string(), std::fs::read_to_string(p).with_context(|| format!("lecture de {}", p.display()))?)
    } else if opts.perso {
        let p = config::perso_bench_path()?;
        (p.display().to_string(), std::fs::read_to_string(&p).with_context(|| format!("lecture de {}", p.display()))?)
    } else {
        ("assets/banc/textes.txt (intégré)".to_string(), DEFAULT_TEXTES.to_string())
    };
    let lines: Vec<String> = text
        .lines()
        .map(|l| l.trim_start_matches('\u{feff}').trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .take(opts.limite.unwrap_or(usize::MAX))
        .collect();
    if lines.is_empty() {
        bail!("aucun texte dans {source}");
    }
    Ok((source, lines))
}

// ======================================================================= sous-commandes

pub fn run(opts: BenchOpts) -> Result<()> {
    let (cfg, warnings) = Config::load_or_default(&config::config_path()?);
    for w in warnings {
        eprintln!("configuration : {w}");
    }
    match opts.replay.clone() {
        Some(dir) => replay(&cfg, &opts, &dir),
        None => record(&cfg, &opts),
    }
}

/// Lecture au micro par Florent.
fn record(cfg: &Config, opts: &BenchOpts) -> Result<()> {
    let (source, lines) = read_textes(opts)?;
    let dir = config::bench_dir()?.join(chrono::Local::now().format("%Y-%m-%d_%Hh%M").to_string());
    std::fs::create_dir_all(&dir)?;
    println!("Banc de mesure Sooavoice — {} phrases ({source})", lines.len());
    println!("Chargement du modèle…");
    let mut p = Pipeline::new(cfg, opts, true)?;
    p.wait_malagasy_if_asked(opts)?;
    println!(
        "Moteur : {} — modèle {}, faisceau {}, prompt : {}",
        p.backend_label(),
        p.model_label(),
        p.beam(),
        if p.settings.use_prompt { "oui" } else { "non" }
    );
    match audio::list_input_devices() {
        Ok(d) => {
            let name = match &cfg.audio.device {
                Some(id) => d.iter().find(|x| &x.id == id).map(|x| x.name.clone()).unwrap_or(id.0.clone()),
                None => d.iter().find(|x| x.is_default).map(|x| format!("{} (par défaut)", x.name)).unwrap_or_default(),
            };
            println!("Micro : {name}");
        }
        Err(e) => println!("Micro : ? ({e:#})"),
    }
    println!("Enregistrements (WAV + session.json) : {}", dir.display());
    println!();
    println!("Pour chaque phrase : Entrée, lisez d'une voix naturelle (les pauses découpent comme en");
    println!("dictée réelle), puis Entrée. Réponses possibles : s = passer, r = recommencer, q = terminer.");

    let mut session = Session {
        version: 1,
        created: chrono::Local::now().to_rfc3339(),
        source: source.clone(),
        items: Vec::new(),
    };
    let mut details: Vec<ItemReport> = Vec::new();
    let mic = CaptureSource::Microphone(cfg.audio.device.clone());
    let n = lines.len();
    'items: for (i, text) in lines.iter().enumerate() {
        let index = i + 1;
        println!("\n[{index}/{n}] {text}");
        match ask("  Entrée = commencer · s = passer · q = terminer > ").as_deref() {
            None | Some("q") => break,
            Some("s") => continue,
            _ => {}
        }
        loop {
            p.drain();
            p.audio().start(mic.clone());
            let started = Instant::now();
            println!("  ● Enregistrement… lisez, puis Entrée.");
            let stop = ask("");
            p.audio().stop();
            let c = p.collect(Duration::from_secs(60), &mut || {});
            let samples = p.take_tap();
            let wav = format!("{index:03}.wav");
            if let Err(e) = audio::write_wav_16k_mono(&dir.join(&wav), &samples) {
                eprintln!("  écriture de {wav} : {e:#}");
            }
            let rep = item_report(index, text, &c, p.smart_case, &p.snapshot.words);
            let lat: Vec<u32> = rep.segments.iter().map(|s| s.latency_ms).collect();
            println!("  → {}", if rep.hypothesis.is_empty() { "(rien)" } else { &rep.hypothesis });
            println!(
                "    {} erreur(s) / {} mots ({}) · {} segment(s) · latence max {} ms · {:.1} s lus",
                rep.errors,
                rep.ref_words,
                pct(rep.wer),
                rep.segments.len(),
                lat.iter().max().copied().unwrap_or(0),
                started.elapsed().as_secs_f64()
            );
            for pb in &rep.problems {
                println!("    ! {pb}");
            }
            if stop.is_none() {
                details.retain(|d| d.index != index);
                details.push(rep);
                session.items.retain(|it| it.index != index);
                session.items.push(SessionItem { index, reference: text.clone(), wav });
                let _ = session.save(&dir);
                break 'items;
            }
            let next = ask("  Entrée = suivante · r = recommencer · q = terminer > ");
            match next.as_deref() {
                Some("r") => continue,
                _ => {
                    details.retain(|d| d.index != index);
                    details.push(rep);
                    session.items.retain(|it| it.index != index);
                    session.items.push(SessionItem { index, reference: text.clone(), wav });
                    session.save(&dir)?;
                    if matches!(next.as_deref(), None | Some("q")) {
                        break 'items;
                    }
                    break;
                }
            }
        }
    }
    finish(&mut p, "lecture au micro", true, &source, details, &dir)
}

/// Rejeu d'une session enregistrée (ou fabriquée par scripts/make-bench-tts.ps1).
fn replay(cfg: &Config, opts: &BenchOpts, dir: &Path) -> Result<()> {
    let session = Session::load(dir)?;
    let mut items: Vec<SessionItem> = session.items.clone();
    items.sort_by_key(|i| i.index);
    if let Some(l) = opts.limite {
        items.truncate(l);
    }
    if items.is_empty() {
        bail!("session vide : {}", dir.display());
    }
    let mut tag = vec![chrono::Local::now().format("%Y-%m-%d_%Hh%Mm%S").to_string()];
    if opts.cpu {
        tag.push("cpu".into());
    }
    if opts.no_prompt {
        tag.push("sans-prompt".into());
    }
    if let Some(b) = opts.beam {
        tag.push(format!("faisceau{b}"));
    }
    if opts.rapide {
        tag.push("rapide".into());
    }
    if opts.malgache {
        tag.push("malgache".into());
    }
    if let Some(s) = opts.attente_s {
        tag.push(format!("apres-{s}s"));
    }
    let out = dir.join(format!("rejeu-{}", tag.join("-")));
    println!("Rejeu de {} ({} passages, {})", dir.display(), items.len(), if opts.rapide { "au plus vite" } else { "au rythme réel" });
    let mut p = Pipeline::new(cfg, opts, false)?;
    p.wait_malagasy_if_asked(opts)?;
    if let Some(s) = opts.attente_s {
        // Mesure après inactivité : la carte redescend en fréquence de repos (P-state).
        println!("Attente de {s} s avant le rejeu (GPU inactif)…");
        std::thread::sleep(Duration::from_secs(s));
    }
    println!(
        "Moteur : {} — modèle {}, faisceau {}, prompt : {} (chargé en {:.1} s)",
        p.backend_label(),
        p.model_label(),
        p.beam(),
        if p.settings.use_prompt { "oui" } else { "non" },
        p.load_ms as f64 / 1000.0
    );
    let mut details = Vec::new();
    for it in &items {
        let wav = dir.join(&it.wav);
        if !wav.exists() {
            eprintln!("[{}] {} absent : ignoré", it.index, wav.display());
            continue;
        }
        p.drain();
        let dur = audio::load_wav_16k_mono(&wav).map(|s| s.len() as f64 / SAMPLE_RATE as f64).unwrap_or(30.0);
        p.audio().start(CaptureSource::WavFile { path: wav.clone(), realtime: !opts.rapide });
        let c = p.collect(Duration::from_secs_f64(dur + 90.0), &mut || {});
        let rep = item_report(it.index, &it.reference, &c, p.smart_case, &p.snapshot.words);
        let lat = rep.segments.iter().map(|s| s.latency_ms).max().unwrap_or(0);
        println!(
            "[{}] {} err / {} mots · {} seg · latence max {} ms · {}",
            it.index,
            rep.errors,
            rep.ref_words,
            rep.segments.len(),
            lat,
            rep.hypothesis
        );
        for pb in &rep.problems {
            println!("    ! {pb}");
        }
        details.push(rep);
    }
    finish(&mut p, "rejeu", !opts.rapide, &format!("{} ({})", dir.display(), session.source), details, &out)
}

fn finish(p: &mut Pipeline, mode: &str, realtime: bool, source: &str, details: Vec<ItemReport>, dir: &Path) -> Result<()> {
    p.shutdown();
    if details.is_empty() {
        println!("Aucune phrase mesurée.");
        return Ok(());
    }
    let r = build_report(p, mode, realtime, source, details);
    write_report(dir, &r)?;
    println!("\n{}", report_markdown(&r));
    println!("Rapport : {}", dir.join("rapport.md").display());
    Ok(())
}

// ======================================================================= essai de bout en bout (saisie)

/// Essai complet : WAV au rythme réel → VAD → moteur → thread de sortie → frappe SendInput dans une
/// zone de texte créée pour l'occasion (fermée ensuite). Vérifie que le texte reçu par la fenêtre
/// est exactement celui envoyé (accents compris) et mesure pause → texte tapé.
/// À lancer dans la session de l'utilisateur (pas en session 0).
#[cfg(windows)]
pub fn essai_saisie(wav: &Path, reference: Option<&str>, opts: &BenchOpts, collage: bool) -> Result<bool> {
    use crate::app::{OutputCtx, SharedVocab};
    use std::sync::Mutex;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;

    if crate::win::in_service_session() {
        bail!("session 0 (lancé depuis WSL ou un service) : pas de bureau, essai impossible");
    }
    // Le presse-papiers de l'utilisateur est rendu à la fin, quoi qu'il arrive (une phrase non
    // tapée y serait laissée).
    struct Rendre(Option<crate::win::clipboard::ClipboardBackup>);
    impl Drop for Rendre {
        fn drop(&mut self) {
            if let Some(b) = self.0.take() {
                let _ = crate::win::clipboard::restore(b, None);
            }
        }
    }
    let _rendre = Rendre(crate::win::clipboard::backup().ok());
    let (mut cfg, _) = Config::load_or_default(&config::config_path()?);
    if collage {
        cfg.injection.mode = InjectMode::Clipboard;
    }
    let mut p = Pipeline::new(&cfg, opts, false)?;
    println!(
        "Moteur : {} — modèle {}, faisceau {} — sortie : {}",
        p.backend_label(),
        p.model_label(),
        p.beam(),
        if collage { "collage (presse-papiers, rendu différé)" } else { "frappe Unicode" }
    );

    // Zone de texte de l'essai, au premier plan.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            w!("EDIT"),
            w!(""),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_VSCROLL | WINDOW_STYLE(0x0004 | 0x0040), // ES_MULTILINE | ES_AUTOVSCROLL
            60,
            60,
            720,
            220,
            None,
            None,
            None,
            None,
        )?
    };
    let pump = || unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    };
    let ours = || crate::win::foreground::foreground_window().map(|f| f.hwnd) == Some(hwnd.0 as isize);
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        pump();
        if !ours() {
            // Windows refuse parfois le premier plan à un processus lancé en arrière-plan :
            // rattachement temporaire à la file d'entrée de la fenêtre active.
            let fg = GetForegroundWindow();
            let fg_tid = GetWindowThreadProcessId(fg, None);
            let me = GetCurrentThreadId();
            let _ = windows::Win32::System::Threading::AttachThreadInput(me, fg_tid, true);
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            let _ = windows::Win32::System::Threading::AttachThreadInput(me, fg_tid, false);
            pump();
        }
    }
    let close = |h: HWND| unsafe {
        let _ = DestroyWindow(h);
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    };
    if !ours() {
        close(hwnd);
        bail!("Windows a refusé le premier plan à la fenêtre d'essai : rien n'a été tapé");
    }

    // Thread de sortie de l'appli, limité à la fenêtre d'essai.
    let sent: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let ctx = OutputCtx {
        pilot: None,
        injection: cfg.injection.clone(),
        history: None,
        vocab: SharedVocab::new(Mutex::new(p.snapshot.clone())),
        log_text: false,
        events: p.sink.clone(),
        only_into: Some(hwnd.0 as isize),
        paste: None,
        relays: None,
        remote_copy: Mutex::new(None),
        clean: None,
        correct: None,
    };
    let rx = p.transcripts.take().expect("transcriptions");
    let sent_w = sent.clone();
    let out = std::thread::Builder::new().name("sv-output".into()).spawn(move || {
        let mut last = None;
        for t in rx {
            let s = app::deliver(&t, &ctx, &mut last);
            sent_w.lock().unwrap().push(s);
        }
    })?;

    let started = Instant::now();
    p.audio().start(CaptureSource::WavFile { path: wav.to_path_buf(), realtime: true });
    let mut pump_mut = || pump();
    let c = p.collect(Duration::from_secs(90), &mut pump_mut);
    for _ in 0..20 {
        pump();
        std::thread::sleep(Duration::from_millis(10));
    }
    if !ours() {
        let fg = crate::win::foreground::foreground_window();
        println!(
            "  ! la fenêtre d'essai n'est plus au premier plan : {} ({})",
            fg.as_ref().map(|f| f.process_name.clone()).unwrap_or_default(),
            fg.as_ref().map(|f| crate::win::foreground::class_name(f.hwnd)).unwrap_or_default()
        );
    }
    let received = unsafe {
        let n = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = SendMessageW(hwnd, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0;
        String::from_utf16_lossy(&buf[..got.max(0) as usize])
    };
    close(hwnd);
    p.shutdown();
    let _ = out.join();
    let sent = sent.lock().unwrap().concat();

    println!("Durée de l'essai : {:.1} s", started.elapsed().as_secs_f64());
    println!("Envoyé : {sent}");
    println!("Reçu   : {received}");
    let exact = sent == received && !sent.is_empty();
    println!("Texte reçu identique à l'envoyé (accents compris) : {}", if exact { "oui" } else { "NON" });
    let lat: Vec<u32> = c.outputs.iter().map(|o| o.1).collect();
    let st = Stats::of(&lat);
    println!(
        "Segments : {} tapés, {} jetés · latence pause → texte tapé : médiane {} ms, max {} ms",
        c.outputs.len(),
        c.discarded.len(),
        st.median,
        st.max
    );
    for (seg, l, o) in &c.outputs {
        println!("  segment {seg} : {l} ms, {o:?}");
    }
    for e in &c.errors {
        println!("  ! {e}");
    }
    // Référence : celle passée en argument, sinon celle de la session du banc qui contient le WAV.
    let session_ref = wav.parent().and_then(|d| Session::load(d).ok()).and_then(|s| {
        let name = wav.file_name()?.to_string_lossy().into_owned();
        s.items.into_iter().find(|i| i.wav == name).map(|i| i.reference)
    });
    if let Some(r) = reference.map(String::from).or(session_ref) {
        let rw = wer::normalize(&r);
        let e = wer::word_errors(&rw, &wer::normalize(&received));
        println!("WER contre la référence : {} ({e} / {} mots)", pct(e as f64 / rw.len().max(1) as f64), rw.len());
    }
    Ok(exact)
}

/// La zone de texte de l'essai est une fenêtre Win32.
#[cfg(not(windows))]
pub fn essai_saisie(_wav: &Path, _reference: Option<&str>, _opts: &BenchOpts, _collage: bool) -> Result<bool> {
    bail!(crate::sys::pas_encore("essai de saisie"))
}

// ------------------------------------------------------------------ banc du moteur malgache

/// `bench-fichiers --moteur malgache` : transcrit les fichiers d'un TSV (fichier<TAB>référence)
/// avec le modèle malgache (malgache.rs), sans VAD. WER normalisé SANS la règle française des
/// nombres (`wer::normalize`, qui sépare aussi aux tirets et apostrophes) et WER « mots
/// séparés par les espaces » (comme jiwer, pour comparer aux mesures Python). Texte mesuré = texte
/// final de la dictée (rejet du bruit et post-traitement compris ; phrase jetée = hypothèse vide).
pub fn bench_files_malagasy(refs: &Path, threads: Option<i32>, repeat: usize, quiet: bool) -> Result<()> {
    let content = std::fs::read_to_string(refs).with_context(|| format!("lecture de {}", refs.display()))?;
    let base = refs.parent().map(PathBuf::from).unwrap_or_default();
    let mut items = Vec::new();
    for line in content.lines() {
        let line = line.trim_start_matches('\u{feff}');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((file, text)) = line.split_once('\t') else {
            bail!("ligne TSV invalide : {line}");
        };
        let samples = audio::load_wav_16k_mono(&base.join(file))?;
        items.push((file.to_string(), text.to_string(), samples));
    }
    if items.is_empty() {
        bail!("aucune entrée dans {}", refs.display());
    }
    let threads = threads.unwrap_or_else(crate::malgache::default_threads);
    let m = crate::malgache::Malagasy::load(&engine::models_dir(), threads)?;
    eprintln!(
        "Modèle : {} | {} fils | chargement : {:.2} s (dont empreintes : {:.2} s)",
        m.dir.display(),
        m.threads,
        m.load_time.as_secs_f64(),
        m.verify_time.as_secs_f64()
    );
    let t0 = Instant::now();
    m.transcribe(&items[0].2)?;
    eprintln!("Échauffement : {} ms", t0.elapsed().as_millis());

    let spaces = |s: &str| -> Vec<String> { s.to_lowercase().split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-').to_string()).filter(|w| !w.is_empty()).collect() };
    let mut latencies: Vec<Duration> = Vec::new();
    let (mut errors, mut words, mut errors_sp, mut words_sp, mut rejected) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut audio_secs = 0.0;
    // Débit de lettres par seconde de chaque sortie brute (réglage du rejet du bruit).
    let mut rates: Vec<f32> = Vec::new();
    for pass in 0..repeat.max(1) {
        for (file, reference, samples) in &items {
            let t = Instant::now();
            let raw = m.transcribe(samples)?;
            let dt = t.elapsed();
            latencies.push(dt);
            if pass > 0 {
                continue;
            }
            let ms = (samples.len() as u64 * 1000 / SAMPLE_RATE as u64) as u32;
            let letters = raw.chars().filter(|c| c.is_alphabetic()).count();
            rates.push(letters as f32 * 1000.0 / ms.max(1) as f32);
            let (text, why) = crate::malgache::postprocess(&raw, ms, &[], false, false);
            if why.is_some() {
                rejected += 1;
            }
            let hyp = text.unwrap_or_default();
            let (r, h) = (wer::normalize(reference), wer::normalize(&hyp));
            let e = wer::word_errors(&r, &h);
            errors += e;
            words += r.len();
            let (rs, hs) = (spaces(reference), spaces(&hyp));
            errors_sp += wer::word_errors(&rs, &hs);
            words_sp += rs.len();
            audio_secs += ms as f64 / 1000.0;
            if !quiet || e > 0 || why.is_some() {
                println!(
                    "{file}\t{} ms\t{e} err\t{hyp}{}{}",
                    dt.as_millis(),
                    why.map(|w| format!("\t[jeté : {w}]")).unwrap_or_default(),
                    if e > 0 { format!("\t[réf : {reference}]") } else { String::new() }
                );
            }
        }
    }
    latencies.sort();
    let pct = |p: f64| latencies[((latencies.len() - 1) as f64 * p).round() as usize];
    let mean = latencies.iter().sum::<Duration>() / latencies.len() as u32;
    rates.sort_by(|a, b| a.total_cmp(b));
    let rate_pct = |p: f64| rates[((rates.len() - 1) as f64 * p).round() as usize];
    println!("---");
    println!("Moteur : malgache (w2v-bert CTC int8, sherpa-onnx, CPU) | fils : {}", m.threads);
    println!(
        "Phrases : {} ({audio_secs:.1} s d'audio) | WER : {:.2} % ({errors} erreurs / {words} mots) | WER mots séparés par les espaces : {:.2} % ({errors_sp} / {words_sp}) | jetées : {rejected}",
        items.len(),
        100.0 * errors as f64 / words.max(1) as f64,
        100.0 * errors_sp as f64 / words_sp.max(1) as f64,
    );
    println!(
        "Latence par phrase : médiane {} ms | p90 {} ms | p95 {} ms | max {} ms | moyenne {} ms ({} mesures) | RTF {:.3}",
        pct(0.5).as_millis(),
        pct(0.9).as_millis(),
        pct(0.95).as_millis(),
        latencies.last().unwrap().as_millis(),
        mean.as_millis(),
        latencies.len(),
        mean.as_secs_f64() * items.len() as f64 / audio_secs.max(0.001)
    );
    println!(
        "Débit des sorties brutes (lettres/s) : min {:.1} | p1 {:.1} | p5 {:.1} | médiane {:.1} (seuil de rejet : {:.1} sous {} mots)",
        rates[0],
        rate_pct(0.01),
        rate_pct(0.05),
        rate_pct(0.5),
        crate::malgache::MIN_LETTERS_PER_S,
        crate::malgache::NOISE_MAX_WORDS
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_percentiles() {
        let s = Stats::of(&[100, 200, 300, 400, 1000]);
        assert_eq!((s.n, s.median, s.max), (5, 300, 1000));
        assert_eq!(s.p95, 1000);
        assert_eq!(Stats::of(&[]).n, 0);
    }

    #[test]
    fn bootstrap_encadre_le_wer() {
        let items: Vec<(usize, usize)> = (0..50).map(|i| (i % 3, 20)).collect();
        let total: f64 = items.iter().map(|x| x.0).sum::<usize>() as f64 / (items.len() * 20) as f64;
        let (lo, hi) = bootstrap_ci(&items, 1000);
        assert!(lo <= total && total <= hi, "{lo} {total} {hi}");
        assert_eq!(bootstrap_ci(&items, 1000), (lo, hi), "graine fixe : reproductible");
    }

    #[test]
    fn rapport_et_hypothese() {
        let now = Instant::now();
        let t = |id, text: &str| Transcript {
            segment_id: id,
            origin: AudioOrigin::Microphone,
            text: text.into(),
            raw_text: text.into(),
            speech_start_at: now,
            pause_before_ms: 10_000,
            speech_end_at: now,
            detected_at: now,
            transcribed_at: now + Duration::from_millis(120),
            audio_ms: 2000,
            inference_ms: 100,
            backend: BackendKind::Gpu,
            forced_cut: false,
            meeting: false,
            pilot: false,
            ptt: false,
            malagasy: false,
        };
        let c = Collected { transcripts: vec![t(1, "Bonjour à tous."), t(2, "On commence ?")], ..Default::default() };
        let r = item_report(1, "Bonjour à tous, on commence ?", &c, true, &[]);
        assert_eq!(r.hypothesis, "Bonjour à tous. On commence ?");
        assert_eq!(r.errors, 0);
        assert_eq!(r.segments[0].latency_ms, 120);
        assert!(!r.has_digits);
    }

    #[test]
    fn textes_par_defaut_sans_vide() {
        let (_, lines) = read_textes(&BenchOpts::default()).unwrap();
        assert!(lines.len() >= 50);
        assert!(lines.iter().all(|l| !l.starts_with('#')));
    }

    #[test]
    fn session_aller_retour() {
        let dir = std::env::temp_dir().join(format!("sooavoice-banc-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = Session {
            version: 1,
            created: "x".into(),
            source: "test".into(),
            items: vec![SessionItem { index: 1, reference: "Déjà l’été".into(), wav: "001.wav".into() }],
        };
        s.save(&dir).unwrap();
        let back = Session::load(&dir).unwrap();
        assert_eq!(back.items[0].reference, "Déjà l’été");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

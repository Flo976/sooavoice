//! Détection de voix (Silero) et découpage du flux en phrases.
//!
//! - [`SpeechProb`] : probabilité de parole trame par trame (32 ms à 16 kHz), implémentation remplaçable.
//! - [`WhisperSileroVad`] : Silero v6 au format ggml via le VAD intégré de whisper.cpp, sur CPU.
//!   `detect_speech()` remet l'état LSTM à zéro à chaque appel : on rejoue donc à chaque trame
//!   une fenêtre glissante des `context_frames` dernières trames et on garde la dernière probabilité.
//! - [`Segmenter`] : machine à états pure (hystérésis, pause minimale, coupe forcée, marges),
//!   testable sans modèle avec un `SpeechProb` factice.
//!
//! Toutes les durées sont arrondies à la trame (32 ms) près.

#![allow(dead_code)] // branché par app.rs (intégrateur) ; en attendant, seuls les tests l'utilisent

use crate::types::{AudioOrigin, SAMPLE_RATE, SpeechSegment, VadSettings};
use anyhow::{Context, Result, anyhow};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use whisper_rs::{WhisperVadContext, WhisperVadContextParams};

/// Nombre d'échantillons d'une trame Silero à 16 kHz.
pub const FRAME_SAMPLES: usize = 512;

/// Durée d'une trame en millisecondes (512 / 16 000 = 32 ms).
const FRAME_MS: u32 = (FRAME_SAMPLES as u32 * 1000) / SAMPLE_RATE;

/// Fenêtre de recherche du point de coupe lors d'une coupe forcée.
const FORCED_CUT_SEARCH_MS: u32 = 2_000;

/// Identifiants de segments : uniques pour tout le processus (la v2 aura deux Segmenter).
static NEXT_SEGMENT_ID: AtomicU64 = AtomicU64::new(1);

/// Segments d'identifiant inférieur : à jeter sans les transcrire ni les taper (session
/// verrouillée). Partagé par l'audio, le moteur et la sortie.
static DISCARD_BEFORE: AtomicU64 = AtomicU64::new(0);

/// Jette tout ce qui a déjà été découpé (en file, en transcription ou en attente de frappe).
pub fn discard_all_pending() {
    DISCARD_BEFORE.fetch_max(NEXT_SEGMENT_ID.load(Ordering::SeqCst), Ordering::SeqCst);
}

/// Vrai si ce segment a été annulé par `discard_all_pending`.
pub fn is_discarded(segment_id: u64) -> bool {
    segment_id < DISCARD_BEFORE.load(Ordering::SeqCst)
}

/// Mode pilote actif (posé par l'App) : lu au DÉBUT de chaque parole de la dictée, pour qu'une
/// phrase commencée avant une bascule parte au bon endroit (ordre ou texte tapé).
static PILOT_CAPTURE: AtomicBool = AtomicBool::new(false);

/// Identifiant du prochain segment clos : les segments déjà clos ont un identifiant inférieur
/// (session du mode pilote : voir `PilotHandle::set_active_since`).
pub fn next_segment_id() -> u64 {
    NEXT_SEGMENT_ID.load(Ordering::SeqCst)
}

/// L'App passe en mode pilote (true) ou en sort (false).
pub fn set_pilot_capture(on: bool) {
    PILOT_CAPTURE.store(on, Ordering::SeqCst);
}

/// Mode pilote actif (correction auto : jamais en mode pilote).
pub fn pilot_capture() -> bool {
    PILOT_CAPTURE.load(Ordering::SeqCst)
}

/// En mode pilote, seul ce qui est dit touche maintenue est écouté (`[pilot] ecoute = "touche"`).
static PILOT_KEY_ONLY: AtomicBool = AtomicBool::new(false);

pub fn set_pilot_key_only(on: bool) {
    PILOT_KEY_ONLY.store(on, Ordering::SeqCst);
}

/// Touche du pilote, posée par `win::ptt` : relâchée, maintenue, ou phrase abandonnée (la touche
/// servait à un raccourci).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PttState {
    Up = 0,
    Held = 1,
    Cancelled = 2,
}

static PTT: AtomicU8 = AtomicU8::new(0);

pub fn set_ptt(s: PttState) {
    PTT.store(s as u8, Ordering::SeqCst);
}

/// Durée maximale d'une phrase dite touche maintenue.
const PTT_MAX_MS: u32 = 90_000;
/// Écoute prolongée après le relâchement (fin du dernier mot).
const PTT_TAIL_MS: u32 = 200;

/// Début de la dernière parole détectée par un découpeur de dictée (hors réunion) : mesure du
/// silence APRÈS un segment (« Soit valide » doit être suivi d'une vraie pause).
static LAST_DICTATION_ONSET: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

/// Début de la dernière parole détectée en dictée (None : aucune depuis le lancement).
pub fn last_dictation_onset() -> Option<Instant> {
    *LAST_DICTATION_ONSET.lock().unwrap_or_else(|e| e.into_inner())
}

fn note_dictation_onset(at: Instant) {
    let mut g = LAST_DICTATION_ONSET.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none_or(|p| at > p) {
        *g = Some(at);
    }
}

/// Dernière trame reçue pendant une parole de dictée ou de pilote (hors réunion). Un instant et non
/// un drapeau : il se périme seul si la capture s'arrête en pleine parole.
static LAST_SPEECH: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
const SPEECH_STALE: Duration = Duration::from_millis(300);

/// L'utilisateur est en train de parler, ou tient la touche du pilote : la voix attend.
pub fn user_speaking() -> bool {
    PTT.load(Ordering::SeqCst) == PttState::Held as u8
        || LAST_SPEECH.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < SPEECH_STALE)
}

/// Silence exigé avant une lecture à voix haute hors du mode pilote : une dictée fait des pauses
/// plus longues qu'une respiration, et la lecture rendrait le micro sourd pendant toute sa durée.
pub const SILENCE_AVANT_LECTURE: Duration = Duration::from_secs(3);

/// Une parole (dictée ou pilote, hors réunion) a été entendue depuis moins de `d`.
pub fn parole_depuis(d: Duration) -> bool {
    parole_recente(*LAST_SPEECH.lock().unwrap_or_else(|e| e.into_inner()), Instant::now(), d)
}

fn parole_recente(derniere: Option<Instant>, maintenant: Instant, d: Duration) -> bool {
    derniere.is_some_and(|t| maintenant.saturating_duration_since(t) < d)
}

/// Une lecture à voix haute doit attendre : l'utilisateur parle, ou (hors du mode pilote) il a
/// dicté il y a moins de [`SILENCE_AVANT_LECTURE`] et peut reprendre.
pub fn lecture_doit_attendre() -> bool {
    user_speaking() || dictee_recente(PILOT_CAPTURE.load(Ordering::SeqCst), parole_depuis(SILENCE_AVANT_LECTURE))
}

/// En mode pilote, ce qui est dit est un ordre, pas une dictée : la lecture part dès le silence.
fn dictee_recente(pilote: bool, parole_recente: bool) -> bool {
    !pilote && parole_recente
}

/// Pause courte recherchée pour une coupe forcée (au moins 160 ms sous le seuil bas).
const FORCED_CUT_MIN_PAUSE_MS: u32 = 160;

/// Probabilité de parole trame par trame (implémentation remplaçable).
pub trait SpeechProb: Send {
    /// Une trame de exactement `FRAME_SAMPLES` échantillons → probabilité [0, 1].
    fn push_frame(&mut self, frame: &[f32]) -> Result<f32>;
    fn reset(&mut self);
}

// ======================================================================= Silero (whisper.cpp)

/// Silero ggml via `whisper_rs::WhisperVadContext`, sur CPU, fenêtre glissante de `context_frames` trames.
pub struct WhisperSileroVad {
    ctx: WhisperVadContext,
    context_frames: usize,
    /// Dernières trames reçues (au plus `context_frames * FRAME_SAMPLES` échantillons).
    history: VecDeque<f32>,
    /// Tampon contigu réutilisé pour l'appel FFI.
    window: Vec<f32>,
}

impl WhisperSileroVad {
    pub fn new(model_path: &Path, context_frames: usize) -> Result<Self> {
        if !model_path.is_file() {
            return Err(anyhow!("modèle VAD introuvable : {}", model_path.display()));
        }
        // whisper.cpp ouvre le fichier avec la page de code ANSI : nom court 8.3 si accents.
        let path = crate::win::ansi_safe_path(model_path)?;
        let path = path.as_str();
        let mut params = WhisperVadContextParams::new();
        params.set_n_threads(1);
        params.set_use_gpu(false);
        let ctx = WhisperVadContext::new(path, params)
            .map_err(|e| anyhow!("chargement du modèle VAD {} : {e:?}", model_path.display()))?;
        let context_frames = context_frames.max(1);
        Ok(Self {
            ctx,
            context_frames,
            history: VecDeque::with_capacity(context_frames * FRAME_SAMPLES),
            window: Vec::with_capacity(context_frames * FRAME_SAMPLES),
        })
    }
}

impl SpeechProb for WhisperSileroVad {
    fn push_frame(&mut self, frame: &[f32]) -> Result<f32> {
        if frame.len() != FRAME_SAMPLES {
            return Err(anyhow!("trame VAD de {} échantillons (attendu {FRAME_SAMPLES})", frame.len()));
        }
        let cap = self.context_frames * FRAME_SAMPLES;
        while self.history.len() + FRAME_SAMPLES > cap {
            self.history.pop_front();
        }
        self.history.extend(frame.iter().copied());
        self.window.clear();
        self.window.extend(self.history.iter().copied());
        self.ctx
            .detect_speech(&self.window)
            .map_err(|e| anyhow!("détection de voix (whisper.cpp) : {e:?}"))?;
        let p = self
            .ctx
            .probabilities()
            .last()
            .copied()
            .context("le VAD n'a renvoyé aucune probabilité")?;
        Ok(p.clamp(0.0, 1.0))
    }

    fn reset(&mut self) {
        self.history.clear();
    }
}

// ======================================================================= Segmenter

/// Réglages convertis en nombres de trames.
#[derive(Debug, Clone, Copy)]
struct FrameCfg {
    threshold: f32,
    neg_threshold: f32,
    min_speech: usize,
    min_silence: usize,
    max_segment: usize,
    pre_pad: usize,
    post_pad: usize,
    cut_search: usize,
    cut_min_pause: usize,
}

fn frames_ceil(ms: u32) -> usize {
    ms.div_ceil(FRAME_MS) as usize
}

impl FrameCfg {
    fn from(cfg: &VadSettings) -> Self {
        let threshold = cfg.threshold.clamp(0.0, 1.0);
        Self {
            threshold,
            // le seuil bas ne peut pas dépasser le seuil haut
            neg_threshold: cfg.neg_threshold.clamp(0.0, threshold),
            min_speech: frames_ceil(cfg.min_speech_ms).max(1),
            min_silence: frames_ceil(cfg.min_silence_ms).max(1),
            // au moins 1 s, sinon la coupe forcée n'a pas de sens
            max_segment: frames_ceil(cfg.max_segment_ms).max(frames_ceil(1_000)),
            pre_pad: frames_ceil(cfg.pre_pad_ms),
            post_pad: frames_ceil(cfg.post_pad_ms),
            cut_search: frames_ceil(FORCED_CUT_SEARCH_MS),
            cut_min_pause: frames_ceil(FORCED_CUT_MIN_PAUSE_MS),
        }
    }
}

/// Une trame déjà évaluée : échantillons, probabilité, instant de capture de son dernier échantillon.
struct Frame {
    samples: Vec<f32>,
    prob: f32,
    end_at: Instant,
}

/// Machine à états de découpage en phrases (pure, testable sans modèle avec un SpeechProb factice).
///
/// Règles (inspirées de `get_speech_timestamps` de silero-vad) :
/// - au repos, une trame ≥ `threshold` déclenche un segment, qui reprend les `pre_pad` trames précédentes ;
/// - en parole, une trame < `neg_threshold` ouvre une pause ; seule une trame ≥ `threshold` l'annule
///   (les trames intermédiaires prolongent la pause en cours, ou la parole s'il n'y a pas de pause) ;
/// - pause ≥ `min_silence` → segment clos à la dernière trame de parole + `post_pad` (pris dans le
///   silence déjà écoulé, sans attente supplémentaire) ; jeté si la parole dure moins de `min_speech` ;
/// - segment ≥ `max_segment` → coupe forcée au point de plus faible probabilité des 2 dernières secondes,
///   la suite repart comme début du segment suivant.
pub struct Segmenter {
    cfg: VadSettings,
    fc: FrameCfg,
    prob: Box<dyn SpeechProb>,
    origin: AudioOrigin,
    /// Segments du mode réunion.
    meeting: bool,
    /// Drapeau « mode pilote » lu au début de chaque parole (`PILOT_CAPTURE`, remplaçable en test).
    pilot_source: &'static AtomicBool,
    /// La parole en cours a commencé en mode pilote.
    pilot: bool,
    /// Touche du pilote et « touche seulement » (`PTT`, `PILOT_KEY_ONLY`, remplaçables en test).
    ptt_source: &'static AtomicU8,
    key_only_source: &'static AtomicBool,
    /// La voix du pilote parle (`voix::poignee`, remplaçable en test).
    voice_source: fn() -> bool,
    /// Phrase en cours dite touche maintenue : aucune pause ne la ferme.
    ptt: bool,
    /// Trames de parole de cette phrase, et trames écoulées depuis le relâchement.
    ptt_voiced: usize,
    ptt_tail: usize,
    /// Phrase fermée au bout de `PTT_MAX_MS` : attendre le relâchement avant une autre.
    ptt_done: bool,
    /// Échantillons en attente d'une trame complète.
    pending: Vec<f32>,
    /// Au repos : dernières trames (marge avant).
    pre: VecDeque<Frame>,
    /// En parole : trames du segment en cours (marge avant comprise).
    seg: Vec<Frame>,
    /// Index dans `seg` de la trame qui a déclenché la parole.
    speech_start: usize,
    /// Index dans `seg` de la dernière trame de parole.
    last_speech: usize,
    /// Nombre de trames de la pause en cours (0 = pas de pause).
    silence_run: usize,
    triggered: bool,
    /// Début de la parole du segment en cours.
    speech_start_at: Option<Instant>,
    /// Silence (ms) avant le segment en cours.
    pause_before_ms: u32,
    /// Fin de la dernière parole (segment clos, même jeté car trop court) depuis le début de l'écoute.
    last_voice_end: Option<Instant>,
    /// Début de l'écoute (première trame après `new` / `reset`).
    listen_start: Option<Instant>,
}

impl Segmenter {
    pub fn new(cfg: VadSettings, prob: Box<dyn SpeechProb>, origin: AudioOrigin) -> Self {
        Self {
            fc: FrameCfg::from(&cfg),
            cfg,
            prob,
            origin,
            meeting: false,
            pilot_source: &PILOT_CAPTURE,
            pilot: false,
            ptt_source: &PTT,
            key_only_source: &PILOT_KEY_ONLY,
            voice_source: || crate::voix::poignee().parle(),
            ptt: false,
            ptt_voiced: 0,
            ptt_tail: 0,
            ptt_done: false,
            pending: Vec::with_capacity(FRAME_SAMPLES),
            pre: VecDeque::new(),
            seg: Vec::new(),
            speech_start: 0,
            last_speech: 0,
            silence_run: 0,
            triggered: false,
            speech_start_at: None,
            pause_before_ms: 0,
            last_voice_end: None,
            listen_start: None,
        }
    }

    /// Échantillons 16 kHz mono, longueur quelconque ; `now` = instant de capture du dernier échantillon.
    /// Renvoie 0..n segments terminés (pause ≥ min_silence ou coupe forcée), et la première erreur
    /// du VAD s'il y en a eu une : la trame fautive compte alors comme silence (probabilité 0) et le
    /// traitement continue, pour ne jamais perdre les segments déjà terminés ni la suite du lot.
    pub fn push(&mut self, samples: &[f32], now: Instant) -> (Vec<SpeechSegment>, Option<anyhow::Error>) {
        let mut out = Vec::new();
        let mut first_err = None;
        // Nombre total d'échantillons « en vol » : sert à dater la fin de chaque trame.
        let total = self.pending.len() + samples.len();
        let mut consumed = 0usize; // échantillons du total déjà rangés en trames
        let mut rest = samples;
        while self.pending.len() + rest.len() >= FRAME_SAMPLES {
            let take = FRAME_SAMPLES - self.pending.len();
            let mut frame = std::mem::replace(&mut self.pending, Vec::with_capacity(FRAME_SAMPLES));
            frame.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            consumed += FRAME_SAMPLES;
            let end_at = instant_minus_samples(now, total - consumed);
            let prob = match self.prob.push_frame(&frame) {
                Ok(p) => p,
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                    0.0
                }
            };
            if let Some(s) = self.step(Frame { samples: frame, prob, end_at }) {
                out.push(s);
            }
        }
        self.pending.extend_from_slice(rest);
        if self.triggered && !self.meeting {
            *LAST_SPEECH.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        }
        (out, first_err)
    }

    /// Termine la parole en cours (arrêt de l'écoute) ; None si rien d'utile.
    pub fn flush(&mut self, now: Instant) -> Option<SpeechSegment> {
        let mut result = None;
        if self.ptt {
            result = self.end_ptt(now);
        } else if self.triggered {
            let speech_frames = self.last_speech + 1 - self.speech_start;
            if speech_frames >= self.fc.min_speech {
                let (mut samples, end) = if self.silence_run == 0 {
                    // parole jusqu'au bout : on garde tout, y compris la trame incomplète
                    let mut s = concat(&self.seg);
                    s.extend_from_slice(&self.pending);
                    (s, now)
                } else {
                    let keep = (self.last_speech + 1 + self.fc.post_pad).min(self.seg.len());
                    (concat(&self.seg[..keep]), self.seg[self.last_speech].end_at)
                };
                samples.shrink_to_fit();
                result = Some(self.make_segment(samples, end, now, false));
            }
        }
        self.reset();
        result
    }

    pub fn reset(&mut self) {
        self.pending.clear();
        self.pre.clear();
        self.seg.clear();
        self.speech_start = 0;
        self.last_speech = 0;
        self.silence_run = 0;
        self.triggered = false;
        self.ptt = false;
        self.speech_start_at = None;
        self.pause_before_ms = 0;
        self.last_voice_end = None;
        self.listen_start = None;
        self.prob.reset();
    }

    pub fn set_config(&mut self, cfg: VadSettings) {
        self.fc = FrameCfg::from(&cfg);
        self.cfg = cfg;
        while self.pre.len() > self.fc.pre_pad {
            self.pre.pop_front();
        }
    }

    /// Vrai si une parole est en cours (pour AudioEvent::Speech).
    pub fn in_speech(&self) -> bool {
        self.triggered
    }

    /// Aperçu en direct : début de la phrase de dictée en cours. None au repos, en réunion, et pour
    /// ce qui s'adresse au pilote ; ni dans un silence : la phrase finale va peut-être partir.
    pub fn apercu_debut(&self) -> Option<Instant> {
        if self.triggered && self.silence_run == 0 && !self.meeting && !self.pilot && !self.ptt { self.speech_start_at } else { None }
    }

    /// Audio de la phrase en cours, marge avant comprise.
    pub fn apercu_samples(&self) -> Vec<f32> {
        concat(&self.seg)
    }

    /// Réglages courants.
    pub fn config(&self) -> &VadSettings {
        &self.cfg
    }

    // ------------------------------------------------------------------- interne

    fn step(&mut self, mut f: Frame) -> Option<SpeechSegment> {
        let fc = self.fc;
        let frame_start = instant_minus_samples(f.end_at, FRAME_SAMPLES);
        let listen_start = *self.listen_start.get_or_insert(frame_start);
        if !self.meeting {
            let key = self.ptt_source.load(Ordering::SeqCst);
            let held = key == PttState::Held as u8;
            self.ptt_done &= held;
            if self.ptt {
                return self.step_ptt(f, key);
            }
            if held && !self.ptt_done {
                return self.begin_ptt(f, frame_start);
            }
        }
        // La voix du pilote sort des haut-parleurs : ce que le micro entend n'est pas l'utilisateur.
        // La réunion, elle, enregistre tout ; la touche maintenue est traitée plus haut.
        let voice = !self.meeting && (self.voice_source)();
        if voice {
            f.prob = 0.0;
        }
        // Mode pilote à touche : hors de la touche, rien n'est une parole.
        let deaf = !self.meeting && self.key_only_source.load(Ordering::SeqCst) && self.pilot_source.load(Ordering::SeqCst);
        if !self.triggered {
            if f.prob >= fc.threshold && !deaf {
                let since = self.last_voice_end.unwrap_or(listen_start);
                self.speech_start_at = Some(frame_start);
                self.pause_before_ms = ms_since(since, frame_start);
                if !self.meeting {
                    note_dictation_onset(frame_start);
                }
                // Marqué à la capture : une coupe forcée garde le marqueur pour la suite.
                self.pilot = !self.meeting && self.pilot_source.load(Ordering::SeqCst);
                self.triggered = true;
                self.seg = self.pre.drain(..).collect();
                self.speech_start = self.seg.len();
                self.last_speech = self.seg.len();
                self.silence_run = 0;
                self.seg.push(f);
            } else if voice {
                // Jamais la voix dans la marge avant de la phrase suivante.
                self.pre.clear();
            } else {
                self.pre.push_back(f);
                while self.pre.len() > fc.pre_pad {
                    self.pre.pop_front();
                }
            }
            return None;
        }

        // En parole
        let p = f.prob;
        let end_at = f.end_at;
        self.seg.push(f);
        let idx = self.seg.len() - 1;
        if p >= fc.threshold {
            self.silence_run = 0;
            self.last_speech = idx;
        } else if self.silence_run > 0 || p < fc.neg_threshold {
            self.silence_run += 1;
        } else {
            // zone d'hystérésis sans pause ouverte : la parole continue
            self.last_speech = idx;
        }

        if self.silence_run >= fc.min_silence {
            return self.close_on_pause(end_at);
        }
        if self.seg.len() >= fc.max_segment {
            return Some(self.forced_cut(end_at));
        }
        None
    }

    /// Touche enfoncée : la phrase commence ici (marge avant comprise). Une dictée en cours est
    /// fermée et rendue.
    fn begin_ptt(&mut self, f: Frame, frame_start: Instant) -> Option<SpeechSegment> {
        let previous = if self.triggered { self.close_on_pause(frame_start) } else { None };
        note_dictation_onset(frame_start);
        self.seg = self.pre.drain(..).collect();
        self.triggered = true;
        self.ptt = true;
        self.ptt_voiced = 0;
        self.ptt_tail = 0;
        self.pilot = true;
        self.pause_before_ms = 0;
        self.speech_start_at = Some(frame_start);
        self.speech_start = self.seg.len();
        self.last_speech = self.seg.len();
        self.silence_run = 0;
        self.push_ptt(f);
        previous
    }

    fn push_ptt(&mut self, f: Frame) {
        if f.prob >= self.fc.threshold {
            // Silence de tête (touche tenue avant de parler) : gardé hors de la phrase.
            if self.ptt_voiced == 0 {
                self.speech_start = self.seg.len();
            }
            self.ptt_voiced += 1;
            self.last_speech = self.seg.len();
        }
        self.seg.push(f);
    }

    fn step_ptt(&mut self, f: Frame, key: u8) -> Option<SpeechSegment> {
        let end_at = f.end_at;
        self.push_ptt(f);
        if key == PttState::Cancelled as u8 {
            self.ptt_voiced = 0;
            return self.end_ptt(end_at);
        }
        if key == PttState::Held as u8 {
            self.ptt_tail = 0;
            if self.seg.len() >= frames_ceil(PTT_MAX_MS) {
                self.ptt_done = true;
                return self.end_ptt(end_at);
            }
            return None;
        }
        self.ptt_tail += 1;
        if self.ptt_tail >= frames_ceil(PTT_TAIL_MS) { self.end_ptt(end_at) } else { None }
    }

    /// Fin de la phrase dite touche maintenue ; None si rien n'a été dit, ou si la touche a servi à
    /// un raccourci.
    fn end_ptt(&mut self, detected_at: Instant) -> Option<SpeechSegment> {
        let frames = std::mem::take(&mut self.seg);
        let cancelled = self.ptt_source.load(Ordering::SeqCst) == PttState::Cancelled as u8;
        let spoken = !cancelled && self.ptt_voiced >= self.fc.min_speech;
        let from = self.speech_start.saturating_sub(self.fc.pre_pad);
        let to = (self.last_speech + 1 + self.fc.post_pad).min(frames.len());
        let out = spoken.then(|| {
            let end = frames[self.last_speech.min(frames.len() - 1)].end_at;
            self.last_voice_end = Some(end);
            self.make_segment(concat(&frames[from..to]), end, detected_at, false)
        });
        self.ptt = false;
        self.triggered = false;
        self.silence_run = 0;
        self.speech_start = 0;
        self.last_speech = 0;
        out
    }

    /// Pause confirmée à `detected_at` (fin de la trame courante).
    fn close_on_pause(&mut self, detected_at: Instant) -> Option<SpeechSegment> {
        let fc = self.fc;
        let speech_frames = self.last_speech + 1 - self.speech_start;
        let keep = (self.last_speech + 1 + fc.post_pad).min(self.seg.len());
        let speech_end_at = self.seg[self.last_speech].end_at;
        self.last_voice_end = Some(speech_end_at);
        let mut frames = std::mem::take(&mut self.seg);
        // Le silence non utilisé sert de marge avant au segment suivant.
        let tail = frames.split_off(keep);
        self.pre = tail.into_iter().collect();
        while self.pre.len() > fc.pre_pad {
            self.pre.pop_front();
        }
        self.triggered = false;
        self.silence_run = 0;
        self.speech_start = 0;
        self.last_speech = 0;
        if speech_frames < fc.min_speech {
            return None; // clic, toux : ignoré
        }
        Some(self.make_segment(concat(&frames), speech_end_at, detected_at, false))
    }

    /// Coupe forcée : au point de plus faible probabilité des dernières secondes.
    fn forced_cut(&mut self, detected_at: Instant) -> SpeechSegment {
        let fc = self.fc;
        let n = self.seg.len();
        // On ne coupe pas dans la marge avant ni sur la toute dernière trame.
        let lo = n.saturating_sub(fc.cut_search).max(self.speech_start + 1);
        let hi = n - 1;
        let probs: Vec<f32> = self.seg.iter().map(|f| f.prob).collect();
        let cut = forced_cut_point(&probs, lo, hi, fc.neg_threshold, fc.cut_min_pause).unwrap_or(n);
        let mut frames = std::mem::take(&mut self.seg);
        let rest = frames.split_off(cut);
        let speech_end_at = frames.last().map(|f| f.end_at).unwrap_or(detected_at);
        let samples = concat(&frames);
        let segment = self.make_segment(samples, speech_end_at, detected_at, true);
        self.last_voice_end = Some(speech_end_at);

        // La suite redevient le début du segment suivant (toujours en parole).
        self.seg = rest;
        self.speech_start = 0;
        self.recompute_after_cut();
        // La suite continue la même parole : aucune pause avant elle.
        self.speech_start_at = Some(speech_end_at);
        self.pause_before_ms = 0;
        segment
    }

    /// Recalcule `last_speech` / `silence_run` / `triggered` sur les trames restantes après une coupe.
    fn recompute_after_cut(&mut self) {
        let fc = self.fc;
        self.last_speech = 0;
        self.silence_run = 0;
        for (i, f) in self.seg.iter().enumerate() {
            if f.prob >= fc.threshold {
                self.silence_run = 0;
                self.last_speech = i;
            } else if self.silence_run > 0 || f.prob < fc.neg_threshold {
                self.silence_run += 1;
            } else {
                self.last_speech = i;
            }
        }
        if self.seg.is_empty() {
            self.triggered = false;
        }
    }

    /// Marque les segments produits comme appartenant au mode réunion.
    pub fn set_meeting(&mut self, on: bool) {
        self.meeting = on;
    }

    /// Source du drapeau « mode pilote » (tests : un drapeau propre au test).
    #[cfg(test)]
    pub fn set_pilot_source(&mut self, src: &'static AtomicBool) {
        self.pilot_source = src;
    }

    /// Sources de la touche du pilote (tests : drapeaux propres au test).
    #[cfg(test)]
    pub fn set_ptt_source(&mut self, key: &'static AtomicU8, key_only: &'static AtomicBool) {
        self.ptt_source = key;
        self.key_only_source = key_only;
    }

    /// « La voix parle » (tests).
    #[cfg(test)]
    pub fn set_voice_source(&mut self, src: fn() -> bool) {
        self.voice_source = src;
    }

    fn make_segment(
        &self,
        samples: Vec<f32>,
        speech_end_at: Instant,
        detected_at: Instant,
        forced_cut: bool,
    ) -> SpeechSegment {
        SpeechSegment {
            id: NEXT_SEGMENT_ID.fetch_add(1, Ordering::Relaxed),
            samples,
            origin: self.origin,
            speech_start_at: self.speech_start_at.unwrap_or(speech_end_at),
            pause_before_ms: self.pause_before_ms,
            speech_end_at,
            detected_at,
            forced_cut,
            meeting: self.meeting,
            pilot: self.pilot,
            ptt: self.ptt,
        }
    }
}

/// Point de coupe forcée dans `[lo, hi)` : de préférence au milieu de la plus longue pause courte
/// (au moins `min_pause` trames sous `neg_threshold`, ce qui évite de couper un mot), sinon juste
/// après la trame de plus faible probabilité. Renvoie l'index de la première trame du segment
/// suivant, ou None si la fenêtre est vide.
pub(crate) fn forced_cut_point(probs: &[f32], lo: usize, hi: usize, neg_threshold: f32, min_pause: usize) -> Option<usize> {
    if lo >= hi || hi > probs.len() {
        return None;
    }
    // Plus longue suite de trames sous le seuil bas ; à égalité, la plus récente.
    let (mut best_len, mut best_mid) = (0usize, 0usize);
    let mut i = lo;
    while i < hi {
        if probs[i] < neg_threshold {
            let start = i;
            while i < hi && probs[i] < neg_threshold {
                i += 1;
            }
            let len = i - start;
            if len >= best_len {
                best_len = len;
                best_mid = start + len / 2;
            }
        } else {
            i += 1;
        }
    }
    if best_len >= min_pause.max(1) {
        return Some(best_mid + 1);
    }
    let mut best = lo;
    for j in lo..hi {
        if probs[j] < probs[best] {
            best = j;
        }
    }
    Some(best + 1) // la trame la plus faible reste dans le premier segment
}

fn concat(frames: &[Frame]) -> Vec<f32> {
    let mut v = Vec::with_capacity(frames.len() * FRAME_SAMPLES);
    for f in frames {
        v.extend_from_slice(&f.samples);
    }
    v
}

/// `now` moins la durée de `n` échantillons à 16 kHz.
/// Millisecondes de `from` à `to` (0 si `to` précède `from`), bornées à u32.
fn ms_since(from: Instant, to: Instant) -> u32 {
    to.saturating_duration_since(from).as_millis().min(u32::MAX as u128) as u32
}

fn instant_minus_samples(now: Instant, n: usize) -> Instant {
    let d = Duration::from_micros(n as u64 * 1_000_000 / SAMPLE_RATE as u64);
    now.checked_sub(d).unwrap_or(now)
}

// ======================================================================= tests

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Probabilités scriptées, une par trame (la dernière se répète).
    pub(crate) struct Scripted {
        probs: Vec<f32>,
        i: usize,
        resets: Arc<Mutex<u32>>,
    }

    impl Scripted {
        fn new(probs: Vec<f32>) -> (Self, Arc<Mutex<u32>>) {
            let r = Arc::new(Mutex::new(0));
            (Self { probs, i: 0, resets: r.clone() }, r)
        }
    }

    impl SpeechProb for Scripted {
        fn push_frame(&mut self, frame: &[f32]) -> Result<f32> {
            assert_eq!(frame.len(), FRAME_SAMPLES);
            let p = *self.probs.get(self.i).or(self.probs.last()).unwrap_or(&0.0);
            self.i += 1;
            Ok(p)
        }
        fn reset(&mut self) {
            *self.resets.lock().unwrap() += 1;
        }
    }

    /// Probabilité dérivée de l'énergie (RMS) : sert à découper un signal synthétique.
    pub(crate) struct EnergyProb;
    impl SpeechProb for EnergyProb {
        fn push_frame(&mut self, frame: &[f32]) -> Result<f32> {
            let rms = (frame.iter().map(|x| x * x).sum::<f32>() / frame.len() as f32).sqrt();
            Ok(if rms > 0.05 { 0.95 } else { 0.02 })
        }
        fn reset(&mut self) {}
    }

    fn cfg() -> VadSettings {
        VadSettings::default()
    }

    /// Script : `(nb_trames, probabilité)`.
    fn script(parts: &[(usize, f32)]) -> Vec<f32> {
        parts.iter().flat_map(|&(n, p)| std::iter::repeat_n(p, n)).collect()
    }

    /// Pousse `n` trames de signal (chaque échantillon = index de trame global, pour repérer les coupes).
    fn feed(seg: &mut Segmenter, start_frame: usize, n: usize, t0: Instant) -> Vec<SpeechSegment> {
        let mut out = Vec::new();
        for k in start_frame..start_frame + n {
            let frame = vec![k as f32; FRAME_SAMPLES];
            let now = t0 + Duration::from_millis(((k + 1) * 32) as u64);
            out.extend(seg.push(&frame, now).0);
        }
        out
    }

    fn frame_ids(s: &SpeechSegment) -> (usize, usize) {
        (s.samples[0] as usize, *s.samples.last().unwrap() as usize)
    }

    #[test]
    fn apercu_seulement_pour_une_dictee_en_cours() {
        static PILOTE: AtomicBool = AtomicBool::new(false);
        let neuf = || {
            let mut s = Segmenter::new(cfg(), Box::new(Scripted::new(script(&[(10, 0.0), (20, 0.9), (30, 0.0)])).0), AudioOrigin::Microphone);
            s.set_pilot_source(&PILOTE);
            s
        };
        let t0 = Instant::now();
        let mut s = neuf();
        feed(&mut s, 0, 10, t0);
        assert_eq!(s.apercu_debut(), None, "au repos");
        feed(&mut s, 10, 20, t0);
        assert_eq!(s.apercu_debut(), Some(t0 + Duration::from_millis(320)));
        let a = s.apercu_samples();
        assert_eq!((a[0] as usize, *a.last().unwrap() as usize), (3, 29), "7 trames de marge, puis la parole");
        feed(&mut s, 30, 1, t0);
        assert!(s.in_speech() && s.apercu_debut().is_none(), "silence");
        assert_eq!(feed(&mut s, 31, 29, t0).len(), 1);
        assert_eq!(s.apercu_debut(), None, "phrase close");

        let mut s = neuf();
        s.set_meeting(true);
        feed(&mut s, 0, 20, t0);
        assert!(s.in_speech() && s.apercu_debut().is_none(), "réunion");

        PILOTE.store(true, Ordering::SeqCst);
        let mut s = neuf();
        feed(&mut s, 0, 20, t0);
        assert!(s.in_speech() && s.apercu_debut().is_none(), "pilote");
    }

    #[test]
    fn frame_constants() {
        assert_eq!(FRAME_MS, 32);
        let fc = FrameCfg::from(&cfg());
        assert_eq!(fc.min_silence, 16); // 500 ms → 16 trames (512 ms)
        assert_eq!(fc.min_speech, 8); // 250 ms → 8 trames
        assert_eq!(fc.pre_pad, 7); // 200 ms → 7 trames
        assert_eq!(fc.post_pad, 5); // 150 ms → 5 trames
        assert_eq!(fc.max_segment, 563); // 18 s
    }

    #[test]
    fn pause_before_and_speech_start() {
        // 20 silence, 40 parole (20..59), 50 silence (60..109), 30 parole (110..139), 20 silence
        let (p, _) = Scripted::new(script(&[(20, 0.0), (40, 0.9), (50, 0.0), (30, 0.9), (20, 0.0)]));
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        let t0 = Instant::now();
        let segs = feed(&mut s, 0, 160, t0);
        assert_eq!(segs.len(), 2);
        // Début d'écoute → parole : 20 trames de silence.
        assert_eq!(segs[0].pause_before_ms, 20 * 32);
        assert_eq!(segs[0].speech_start_at, t0 + Duration::from_millis(20 * 32));
        // Fin de la parole (fin de la trame 59) → début de la trame 110 : 50 trames.
        assert_eq!(segs[1].pause_before_ms, 50 * 32);
        assert_eq!(segs[1].speech_start_at, t0 + Duration::from_millis(110 * 32));
        assert!(last_dictation_onset().is_some());
        // Après reset (nouvelle écoute), la pause repart du début de l'écoute.
        s.reset();
        let (p, _) = Scripted::new(script(&[(10, 0.0), (30, 0.9), (20, 0.0)]));
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        let segs = feed(&mut s, 0, 60, t0);
        assert_eq!(segs[0].pause_before_ms, 10 * 32);
    }

    /// Le marqueur « pilote » est lu au début de la parole : une bascule pendant la phrase ne
    /// change pas sa destination ; la réunion n'est jamais marquée pilote.
    #[test]
    fn marque_pilote_au_debut_de_la_parole() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        let (p, _) = Scripted::new(script(&[(10, 0.0), (30, 0.9), (20, 0.0), (30, 0.9), (20, 0.0)]));
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        s.set_pilot_source(&FLAG);
        let t0 = Instant::now();
        // Première phrase commencée en dictée, bascule en pilote au milieu.
        let mut segs = feed(&mut s, 0, 25, t0);
        FLAG.store(true, Ordering::SeqCst);
        segs.extend(feed(&mut s, 25, 35, t0));
        assert_eq!(segs.len(), 1);
        assert!(!segs[0].pilot);
        // Deuxième phrase commencée en pilote, retour en dictée avant la fin.
        segs.extend(feed(&mut s, 60, 15, t0));
        FLAG.store(false, Ordering::SeqCst);
        segs.extend(feed(&mut s, 75, 35, t0));
        assert_eq!(segs.len(), 2);
        assert!(segs[1].pilot);
        // Réunion : jamais pilote.
        FLAG.store(true, Ordering::SeqCst);
        let (p, _) = Scripted::new(script(&[(10, 0.0), (30, 0.9), (20, 0.0)]));
        let mut r = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        r.set_pilot_source(&FLAG);
        r.set_meeting(true);
        let segs = feed(&mut r, 0, 60, t0);
        assert!(segs[0].meeting && !segs[0].pilot);
    }

    /// Touche maintenue : une seule phrase malgré les pauses, marquée pilote ; rien hors de la touche
    /// en mode pilote ; phrase abandonnée si la touche servait à un raccourci ; dictée rendue.
    #[test]
    fn touche_maintenue() {
        static PILOT: AtomicBool = AtomicBool::new(false);
        static KEY_ONLY: AtomicBool = AtomicBool::new(true);
        static KEY: AtomicU8 = AtomicU8::new(0);
        let new = |parts: &[(usize, f32)]| {
            PILOT.store(false, Ordering::SeqCst);
            KEY.store(0, Ordering::SeqCst);
            let (p, _) = Scripted::new(script(parts));
            let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
            s.set_pilot_source(&PILOT);
            s.set_ptt_source(&KEY, &KEY_ONLY);
            s
        };
        let key = |k: PttState| KEY.store(k as u8, Ordering::SeqCst);
        let t0 = Instant::now();
        // Deux morceaux séparés par 1,6 s de silence : une phrase, close après le relâchement.
        let mut s = new(&[(10, 0.0), (30, 0.9), (50, 0.0), (30, 0.9), (60, 0.0)]);
        assert!(feed(&mut s, 0, 10, t0).is_empty());
        key(PttState::Held);
        assert!(feed(&mut s, 10, 115, t0).is_empty());
        key(PttState::Up);
        let segs = feed(&mut s, 125, 10, t0);
        assert_eq!(segs.len(), 1);
        assert!(segs[0].pilot && segs[0].ptt && !segs[0].forced_cut);
        let (a, b) = frame_ids(&segs[0]);
        assert!(a <= 10 && (119..=125).contains(&b), "{a} {b}");
        assert!(!s.in_speech());
        // Mode pilote sans la touche : sourd.
        let mut s = new(&[(10, 0.0), (30, 0.9), (30, 0.0)]);
        PILOT.store(true, Ordering::SeqCst);
        assert!(feed(&mut s, 0, 70, t0).is_empty());
        // Touche tenue sans parler, puis raccourci : rien.
        let mut s = new(&[(60, 0.0), (30, 0.9), (30, 0.0)]);
        key(PttState::Held);
        assert!(feed(&mut s, 0, 50, t0).is_empty());
        key(PttState::Up);
        assert!(feed(&mut s, 50, 10, t0).is_empty());
        key(PttState::Held);
        assert!(feed(&mut s, 60, 30, t0).is_empty());
        key(PttState::Cancelled);
        assert!(feed(&mut s, 90, 30, t0).is_empty());
        // Dictée en cours : rendue telle quelle quand la touche est enfoncée.
        let mut s = new(&[(10, 0.0), (30, 0.9), (2, 0.0), (30, 0.9), (30, 0.0)]);
        let mut segs = feed(&mut s, 0, 41, t0);
        key(PttState::Held);
        segs.extend(feed(&mut s, 41, 31, t0));
        key(PttState::Up);
        segs.extend(feed(&mut s, 72, 12, t0));
        assert_eq!(segs.iter().map(|s| s.ptt).collect::<Vec<_>>(), [false, true]);
        assert!(!segs[0].pilot);
    }

    /// La voix du pilote parle : dictée sourde, sans trace dans la marge avant ; touche maintenue
    /// et réunion écoutent toujours.
    #[test]
    fn sourd_pendant_la_voix() {
        static VOICE: AtomicBool = AtomicBool::new(false);
        static PILOT: AtomicBool = AtomicBool::new(false);
        static KEY_ONLY: AtomicBool = AtomicBool::new(false);
        static KEY: AtomicU8 = AtomicU8::new(0);
        let new = |parts: &[(usize, f32)]| {
            let (p, _) = Scripted::new(script(parts));
            let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
            s.set_pilot_source(&PILOT);
            s.set_ptt_source(&KEY, &KEY_ONLY);
            s.set_voice_source(|| VOICE.load(Ordering::SeqCst));
            s
        };
        let t0 = Instant::now();
        let parts = [(40, 0.9), (30, 0.9), (30, 0.0)];
        // Trames 0 à 39 : la voix ; ensuite l'utilisateur.
        let mut s = new(&parts);
        VOICE.store(true, Ordering::SeqCst);
        assert!(feed(&mut s, 0, 40, t0).is_empty());
        assert!(!s.in_speech());
        VOICE.store(false, Ordering::SeqCst);
        let segs = feed(&mut s, 40, 60, t0);
        assert_eq!(segs.len(), 1);
        assert_eq!(frame_ids(&segs[0]).0, 40, "rien de la voix dans la phrase");
        // Touche maintenue : entendue.
        let mut s = new(&parts);
        VOICE.store(true, Ordering::SeqCst);
        KEY.store(PttState::Held as u8, Ordering::SeqCst);
        feed(&mut s, 0, 40, t0);
        assert!(s.in_speech() && user_speaking());
        KEY.store(PttState::Up as u8, Ordering::SeqCst);
        assert_eq!(feed(&mut s, 40, 60, t0).len(), 1);
        // Réunion : entendue.
        let mut s = new(&parts);
        s.set_meeting(true);
        assert_eq!(feed(&mut s, 0, 100, t0).len(), 1);
    }

    /// Usage quotidien : tant que la voix du pilote ne parle pas, la dictée est découpée
    /// exactement comme sans elle (même phrase, mêmes trames) ; et une fois la voix coupée, la
    /// phrase suivante est entendue en entier.
    #[test]
    fn dictee_ordinaire_inchangee_sans_voix() {
        static VOICE: AtomicBool = AtomicBool::new(false);
        let parts = [(20, 0.0), (40, 0.9), (30, 0.0)];
        let t0 = Instant::now();
        let decoupe = |avec_source: bool| {
            let (p, _) = Scripted::new(script(&parts));
            let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
            if avec_source {
                s.set_voice_source(|| VOICE.load(Ordering::SeqCst));
            } else {
                s.set_voice_source(|| false);
            }
            let segs = feed(&mut s, 0, 90, t0);
            segs.iter().map(|g| (frame_ids(g), g.ptt, g.pilot, g.forced_cut)).collect::<Vec<_>>()
        };
        let reference = decoupe(false);
        assert_eq!(reference.len(), 1);
        assert_eq!(decoupe(true), reference, "voix silencieuse : rien ne change");
        // La voix parlait puis est coupée (changement d'état, touche) avant la phrase : entendue.
        VOICE.store(true, Ordering::SeqCst);
        let (p, _) = Scripted::new(script(&parts));
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        s.set_voice_source(|| VOICE.load(Ordering::SeqCst));
        assert!(feed(&mut s, 0, 10, t0).is_empty());
        VOICE.store(false, Ordering::SeqCst);
        let segs = feed(&mut s, 10, 80, t0);
        assert_eq!(segs.iter().map(|g| (frame_ids(g), g.ptt, g.pilot, g.forced_cut)).collect::<Vec<_>>(), reference);
    }

    /// Lecture à voix haute hors pilote : elle attend le vrai silence de la dictée ; sans dictée
    /// récente (usage quotidien, micro au repos) et en mode pilote, rien ne la retarde.
    #[test]
    fn lecture_attend_le_silence_de_la_dictee() {
        let t = Instant::now();
        let s = SILENCE_AVANT_LECTURE;
        assert!(s > SPEECH_STALE, "plus long qu'une respiration");
        // Jamais parlé, ou parlé il y a longtemps : pas de parole récente.
        assert!(!parole_recente(None, t, s));
        assert!(!parole_recente(Some(t), t + s, s));
        // Respiration au milieu d'une dictée : la parole n'est plus « en cours », mais récente.
        let pause = Duration::from_millis(800);
        assert!(!parole_recente(Some(t), t + pause, SPEECH_STALE));
        assert!(parole_recente(Some(t), t + pause, s));
        // Instant postérieur (horloges de deux fils) : récent, sans panique.
        assert!(parole_recente(Some(t + pause), t, s));
        assert!(dictee_recente(false, true), "dictée : la lecture attend");
        assert!(!dictee_recente(true, true), "mode pilote : un ordre, pas une dictée");
        assert!(!dictee_recente(false, false) && !dictee_recente(true, false));
    }

    #[test]
    fn pause_closes_segment_with_padding() {
        // 20 silence, 40 parole (trames 20..59), 30 silence
        let (p, _) = Scripted::new(script(&[(20, 0.0), (40, 0.9), (30, 0.0)]));
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        let t0 = Instant::now();
        let mut segs = feed(&mut s, 0, 59, t0);
        assert!(segs.is_empty());
        assert!(s.in_speech());
        // 15 trames de silence : pas encore clos
        segs.extend(feed(&mut s, 59, 1 + 15, t0));
        assert!(segs.is_empty(), "clos trop tôt");
        // 16e trame de silence (trame 75) : clos
        segs.extend(feed(&mut s, 75, 1, t0));
        assert_eq!(segs.len(), 1);
        assert!(!s.in_speech());
        let g = &segs[0];
        // marge avant 7 trames (13..19), parole 20..59, marge après 5 trames (60..64)
        assert_eq!(frame_ids(g), (13, 64));
        assert_eq!(g.samples.len(), (64 - 13 + 1) * FRAME_SAMPLES);
        assert!(!g.forced_cut);
        assert_eq!(g.origin, AudioOrigin::Microphone);
        // dernier échantillon voisé = fin de la trame 59 ; pause détectée = fin de la trame 75
        assert_eq!(g.speech_end_at, t0 + Duration::from_millis(60 * 32));
        assert_eq!(g.detected_at, t0 + Duration::from_millis(76 * 32));
        assert_eq!(g.detected_at - g.speech_end_at, Duration::from_millis(16 * 32));
    }

    #[test]
    fn short_noise_is_ignored() {
        // 5 trames de « parole » (160 ms < 250 ms) puis silence
        let (p, _) = Scripted::new(script(&[(10, 0.0), (5, 0.9), (40, 0.0)]));
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        let segs = feed(&mut s, 0, 55, Instant::now());
        assert!(segs.is_empty());
        assert!(!s.in_speech());
    }

    #[test]
    fn short_pause_does_not_split() {
        // parole, 10 trames de silence (320 ms < 500 ms), parole, silence
        let (p, _) = Scripted::new(script(&[(30, 0.9), (10, 0.0), (30, 0.9), (30, 0.0)]));
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        let segs = feed(&mut s, 0, 100, Instant::now());
        assert_eq!(segs.len(), 1);
        assert_eq!(frame_ids(&segs[0]), (0, 74));
    }

    #[test]
    fn hysteresis_band_keeps_speech_and_does_not_reset_pause() {
        // 0.45 est entre neg (0.35) et seuil (0.50)
        let mut v = script(&[(20, 0.9), (10, 0.45)]); // zone grise : la parole continue
        v.extend(script(&[(5, 0.1), (11, 0.45)])); // pause ouverte, la zone grise la prolonge → 16 trames
        v.extend(script(&[(10, 0.0)]));
        let (p, _) = Scripted::new(v);
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        let segs = feed(&mut s, 0, 56, Instant::now());
        assert_eq!(segs.len(), 1);
        // dernière trame de parole = 29 (fin de la zone grise), marge après jusqu'à 34
        assert_eq!(frame_ids(&segs[0]), (0, 34));
    }

    #[test]
    fn forced_cut_at_lowest_probability() {
        // 600 trames de parole (> 563) avec un creux à la trame 540 (dans les 2 dernières secondes)
        let mut v = vec![0.9f32; 600];
        v[540] = 0.4;
        v[530] = 0.6;
        let (p, _) = Scripted::new(v);
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        let t0 = Instant::now();
        let segs = feed(&mut s, 0, 600, t0);
        assert_eq!(segs.len(), 1);
        let g = &segs[0];
        assert!(g.forced_cut);
        assert_eq!(frame_ids(g), (0, 540));
        // coupe faite à la fin de la trame 562 (563e trame)
        assert_eq!(g.detected_at, t0 + Duration::from_millis(563 * 32));
        assert!(s.in_speech(), "la suite reste en parole");
        // la suite (541..) part avec la phrase suivante
        let tail = s.flush(t0 + Duration::from_secs(60)).unwrap();
        assert_eq!(frame_ids(&tail).0, 541);
        assert!(!tail.forced_cut);
        assert!(tail.id > g.id);
    }

    #[test]
    fn forced_cut_prefers_a_short_pause() {
        // 600 trames de parole avec une pause courte (6 trames = 192 ms) en 520..525 et un creux
        // isolé plus bas en 550 : on coupe au milieu de la pause, pas sur le creux (milieu de mot).
        let mut v = vec![0.9f32; 600];
        for p in &mut v[520..526] {
            *p = 0.2;
        }
        v[550] = 0.05;
        let (p, _) = Scripted::new(v);
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        let segs = feed(&mut s, 0, 600, Instant::now());
        assert_eq!(segs.len(), 1);
        assert!(segs[0].forced_cut);
        assert_eq!(frame_ids(&segs[0]), (0, 523));
    }

    #[test]
    fn forced_cut_point_rules() {
        let mut p = vec![0.9f32; 20];
        assert_eq!(forced_cut_point(&p, 5, 5, 0.35, 5), None);
        // pas de pause : creux le plus bas
        p[12] = 0.4;
        assert_eq!(forced_cut_point(&p, 2, 19, 0.35, 5), Some(13));
        // pause trop courte (3 trames) : toujours le creux le plus bas
        for x in &mut p[4..7] {
            *x = 0.1;
        }
        assert_eq!(forced_cut_point(&p, 2, 19, 0.35, 5), Some(5));
        // pause assez longue : milieu de la pause
        for x in &mut p[14..19] {
            *x = 0.2;
        }
        assert_eq!(forced_cut_point(&p, 2, 19, 0.35, 5), Some(17));
    }

    /// VAD en erreur sur une trame : les segments terminés dans le même lot ne sont pas perdus.
    #[test]
    fn vad_error_does_not_lose_segments() {
        struct Failing {
            k: usize,
        }
        impl SpeechProb for Failing {
            fn push_frame(&mut self, _frame: &[f32]) -> Result<f32> {
                self.k += 1;
                match self.k {
                    1..=40 => Ok(0.9),
                    41..=60 => Ok(0.0),
                    61 => Err(anyhow!("panne simulée")),
                    _ => Ok(0.0),
                }
            }
            fn reset(&mut self) {}
        }
        let mut s = Segmenter::new(cfg(), Box::new(Failing { k: 0 }), AudioOrigin::Microphone);
        // un seul lot de 70 trames : la phrase se termine (trame 56), puis l'erreur (trame 61)
        let (segs, err) = s.push(&vec![0.0; 70 * FRAME_SAMPLES], Instant::now());
        assert_eq!(segs.len(), 1, "segment terminé avant l'erreur conservé");
        assert!(err.unwrap().to_string().contains("panne"));
    }

    #[test]
    fn discard_gate() {
        let (p, _) = Scripted::new(script(&[(40, 0.9), (30, 0.0)]));
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        let segs = feed(&mut s, 0, 70, Instant::now());
        assert_eq!(segs.len(), 1);
        assert!(!is_discarded(segs[0].id));
        discard_all_pending();
        assert!(is_discarded(segs[0].id));
    }

    #[test]
    fn flush_returns_ongoing_speech_and_resets() {
        let (p, resets) = Scripted::new(script(&[(10, 0.0), (20, 0.9)]));
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Loopback);
        let t0 = Instant::now();
        let segs = feed(&mut s, 0, 30, t0);
        assert!(segs.is_empty());
        // + trame incomplète : gardée car la parole continue
        let _ = s.push(&[99.0; 100], t0 + Duration::from_secs(1));
        let end = t0 + Duration::from_secs(2);
        let g = s.flush(end).unwrap();
        assert_eq!(g.samples[0] as usize, 3); // marge avant : trames 3..9
        assert_eq!(g.samples.len(), 27 * FRAME_SAMPLES + 100);
        assert_eq!(g.detected_at, end);
        assert_eq!(g.origin, AudioOrigin::Loopback);
        assert!(!s.in_speech());
        assert_eq!(*resets.lock().unwrap(), 1);
        assert!(s.flush(end).is_none());
    }

    #[test]
    fn flush_during_pause_trims_to_post_pad() {
        let (p, _) = Scripted::new(script(&[(20, 0.9), (10, 0.0)]));
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        feed(&mut s, 0, 30, Instant::now());
        let g = s.flush(Instant::now()).unwrap();
        assert_eq!(frame_ids(&g), (0, 24));
    }

    #[test]
    fn flush_too_short_gives_nothing() {
        let (p, _) = Scripted::new(script(&[(3, 0.9)]));
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        feed(&mut s, 0, 3, Instant::now());
        assert!(s.in_speech());
        assert!(s.flush(Instant::now()).is_none());
    }

    #[test]
    fn arbitrary_chunk_sizes_and_timestamps() {
        // Même scénario qu'en trames entières, mais poussé par blocs de 300 échantillons.
        let probs = script(&[(20, 0.0), (40, 0.9), (30, 0.0)]);
        let (p, _) = Scripted::new(probs);
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        let signal: Vec<f32> = (0..90 * FRAME_SAMPLES).map(|i| (i / FRAME_SAMPLES) as f32).collect();
        let t0 = Instant::now();
        let mut segs = Vec::new();
        let mut pos = 0;
        while pos < signal.len() {
            let end = (pos + 300).min(signal.len());
            let now = t0 + Duration::from_micros(end as u64 * 1_000_000 / 16_000);
            segs.extend(s.push(&signal[pos..end], now).0);
            pos = end;
        }
        assert_eq!(segs.len(), 1);
        assert_eq!(frame_ids(&segs[0]), (13, 64));
        assert_eq!(segs[0].speech_end_at, t0 + Duration::from_millis(60 * 32));
        assert_eq!(segs[0].detected_at, t0 + Duration::from_millis(76 * 32));
    }

    #[test]
    fn consecutive_phrases_and_unique_ids() {
        let (p, _) = Scripted::new(script(&[
            (10, 0.0),
            (30, 0.9),
            (20, 0.0),
            (30, 0.9),
            (20, 0.0),
            (30, 0.9),
            (20, 0.0),
        ]));
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        let segs = feed(&mut s, 0, 160, Instant::now());
        assert_eq!(segs.len(), 3);
        assert!(segs[0].id < segs[1].id && segs[1].id < segs[2].id);
        // la 2e phrase reprend en marge avant le silence non utilisé de la 1re
        assert_eq!(frame_ids(&segs[1]), (60 - 7, 90 + 4));
    }

    #[test]
    fn set_config_changes_min_silence() {
        let (p, _) = Scripted::new(script(&[(20, 0.9), (12, 0.0), (20, 0.9), (30, 0.0)]));
        let mut s = Segmenter::new(cfg(), Box::new(p), AudioOrigin::Microphone);
        let mut c = cfg();
        c.min_silence_ms = 300; // 10 trames
        s.set_config(c.clone());
        assert_eq!(s.config(), &c);
        let segs = feed(&mut s, 0, 82, Instant::now());
        assert_eq!(segs.len(), 2);
    }

    /// Découpage d'un « WAV » synthétique (bouffées de bruit séparées de silences) avec un VAD à énergie.
    #[test]
    fn synthetic_wav_is_split_on_pauses() {
        let sr = 16_000usize;
        let mut sig = Vec::new();
        let mut rng = 12345u32;
        let mut noise = |n: usize, amp: f32, out: &mut Vec<f32>| {
            for _ in 0..n {
                rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                out.push(((rng >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0) * amp);
            }
        };
        noise(sr / 2, 0.001, &mut sig); // 0,5 s de quasi-silence
        noise(sr * 2, 0.3, &mut sig); // « phrase » 1 : 2 s
        noise(sr / 5, 0.001, &mut sig); // pause courte 0,2 s (ne coupe pas)
        noise(sr, 0.3, &mut sig); // suite : 1 s
        noise(sr, 0.001, &mut sig); // pause 1 s (coupe)
        noise(sr * 3 / 2, 0.3, &mut sig); // « phrase » 2 : 1,5 s
        noise(sr / 10, 0.3, &mut sig);
        noise(sr, 0.001, &mut sig); // pause finale
        noise(sr / 20, 0.3, &mut sig); // clic de 50 ms (ignoré)
        noise(sr, 0.001, &mut sig);

        let mut s = Segmenter::new(cfg(), Box::new(EnergyProb), AudioOrigin::Microphone);
        let t0 = Instant::now();
        let mut segs = Vec::new();
        for (k, chunk) in sig.chunks(480).enumerate() {
            let now = t0 + Duration::from_millis(((k + 1) * 30) as u64);
            segs.extend(s.push(chunk, now).0);
        }
        assert_eq!(segs.len(), 2, "durées : {:?}", segs.iter().map(|g| g.samples.len()).collect::<Vec<_>>());
        let d0 = segs[0].samples.len() as f32 / sr as f32;
        let d1 = segs[1].samples.len() as f32 / sr as f32;
        // 3,2 s de phrase + marges (≈ 0,22 + 0,16 s), arrondi à la trame
        assert!((3.4..3.7).contains(&d0), "phrase 1 : {d0} s");
        assert!((1.8..2.1).contains(&d1), "phrase 2 : {d1} s");
        assert!(s.flush(Instant::now()).is_none());
    }

    // ------------------------------------------------------------------- avec le vrai modèle

    fn local_models_dir() -> Option<std::path::PathBuf> {
        std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("Sooavoice").join("models"))
    }

    /// Charge Silero (ggml) et vérifie : silence → probabilité faible ; parole de synthèse → découpage.
    /// Mesure aussi le coût CPU pour K = 8 et K = 16.
    /// `scripts\test.ps1 -Ignored` (ou `cargo test -- --ignored --nocapture`).
    #[test]
    #[ignore = "nécessite ggml-silero-v6.2.0.bin et testdata/tts (hors dépôt)"]
    fn silero_on_tts_wavs() {
        whisper_rs::install_logging_hooks(); // silence les journaux INFO (3 lignes par appel)
        let model = local_models_dir().unwrap().join("ggml-silero-v6.2.0.bin");
        let tts = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join("tts");
        let mut files: Vec<_> = std::fs::read_dir(&tts)
            .expect("testdata/tts absent : lancer scripts/make-test-wavs.ps1")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "wav"))
            .collect();
        files.sort();
        let files: Vec<_> = files.into_iter().take(12).collect();

        // Signal : 0,8 s de silence entre chaque phrase (≥ 500 ms : une phrase = un segment attendu).
        let gap = vec![0.0f32; 12_800];
        let mut sig = gap.clone();
        for f in &files {
            sig.extend(crate::audio::load_wav_16k_mono(f).unwrap());
            sig.extend_from_slice(&gap);
        }
        let audio_s = sig.len() as f64 / 16_000.0;

        for k in [8usize, 16] {
            let vad = WhisperSileroVad::new(&model, k).unwrap();
            let mut s = Segmenter::new(cfg(), Box::new(vad), AudioOrigin::Microphone);
            let t0 = Instant::now();
            let mut segs = Vec::new();
            for chunk in sig.chunks(480) {
                segs.extend(s.push(chunk, Instant::now()).0);
            }
            segs.extend(s.flush(Instant::now()));
            let cpu = t0.elapsed().as_secs_f64();
            let durs: Vec<String> =
                segs.iter().map(|g| format!("{:.2}", g.samples.len() as f64 / 16_000.0)).collect();
            println!(
                "K={k:2} : {} phrases → {} segments ; {audio_s:.1} s d'audio traitées en {cpu:.3} s \
                 ({:.2} % d'un cœur) ; durées : {}",
                files.len(),
                segs.len(),
                100.0 * cpu / audio_s,
                durs.join(" ")
            );
            assert_eq!(segs.len(), files.len(), "K={k} : une phrase = un segment");
        }

        // Silence pur : probabilité basse
        let mut vad = WhisperSileroVad::new(&model, 16).unwrap();
        let p = (0..20).map(|_| vad.push_frame(&[0.0; FRAME_SAMPLES]).unwrap()).fold(0.0f32, f32::max);
        println!("silence : probabilité max {p:.3}");
        assert!(p < 0.2);
    }
}

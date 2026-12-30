//! Capture audio et conversion en PCM f32 mono 16 kHz (format attendu par Whisper et Silero).
//!
//! - Fichiers : [`load_wav_16k_mono`], [`resample`] (CLI `transcribe` / `bench`).
//! - Micro : thread « sv-audio » ([`AudioHandle`]) : cpal (WASAPI partagé, PulseAudio, Core Audio) →
//!   mono → 16 kHz (rubato, en flux) → [`Segmenter`] → file de [`SpeechSegment`]. Au repos, aucun flux
//!   n'est ouvert (le micro est libéré et l'indicateur de confidentialité du système s'éteint).
//! - Son de l'ordinateur : la sortie ouverte comme une entrée (WASAPI, Core Audio), ou son moniteur
//!   (PulseAudio, et PipeWire par pipewire-pulse).
//! - Rejeu d'un WAV (banc `--replay`) par la même chaîne, au rythme réel ou au plus vite.

#![allow(dead_code)] // AudioHandle est branché par app.rs (intégrateur)

use crate::types::{
    AppEvent, AudioEvent, AudioOrigin, CaptureSource, DeviceId, EventSink, InputDeviceInfo,
    SAMPLE_RATE, SpeechSegment, VadSettings,
};
use crate::apercu::Apercu;
use crate::vad::{FRAME_SAMPLES, Segmenter, WhisperSileroVad};
use anyhow::{Context, Result, anyhow, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, never, select, unbounded};
use rubato::{FftFixedIn, Resampler};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Fréquence d'échantillonnage attendue par Whisper.
pub const WHISPER_SAMPLE_RATE: u32 = SAMPLE_RATE;

/// Plus de données du micro depuis ce délai → micro considéré comme perdu.
const WATCHDOG: Duration = Duration::from_secs(2);
/// Délai entre deux tentatives de réouverture d'un micro perdu.
const RETRY_EVERY: Duration = Duration::from_secs(2);
/// Vérification du périphérique par défaut du système (mode « par défaut »).
const DEFAULT_CHECK_EVERY: Duration = Duration::from_secs(3);
/// Le même contrôle sous Linux, où il protège aussi un appareil choisi (voir `MicStream::entree`).
const LINUX_CHECK_EVERY: Duration = Duration::from_millis(500);
/// Tampon demandé à ALSA, seul service de son de Linux ouvert par cpal (PulseAudio : voir `pulse`).
const TAMPON_LINUX_MS: u32 = 40;
/// Au plus un avertissement (bulle) toutes les 30 s pour les erreurs passagères.
const WARNING_EVERY: Duration = Duration::from_secs(30);
/// File de segments en attente du moteur au-delà de laquelle on prévient (moteur en retard).
const OUT_BACKLOG_WARN: usize = 6;
/// Délai d'initialisation du flux.
const OPEN_TIMEOUT: Duration = Duration::from_secs(3);
/// Silence ajouté après un WAV rejoué, pour que la dernière phrase se termine par une vraie pause.
const REPLAY_TAIL_SILENCE: usize = SAMPLE_RATE as usize;

/// Capture du son de l'ordinateur : WASAPI, entre autres, ne livre rien quand rien ne joue. Au-delà
/// de ce délai sans données, du silence est injecté (le découpage en phrases et l'enregistrement avancent).
/// Sous Linux, le moniteur livre aussi le silence : seule une source arrêtée ne donne rien. Un serveur en
/// retard, lui, rendra tout : du silence mis trop tôt prendrait la place du vrai son.
const LOOPBACK_SILENCE_AFTER: Duration = Duration::from_millis(if cfg!(target_os = "linux") { 2_000 } else { 300 });
/// Marge laissée avant « maintenant » quand on injecte du silence (données réelles en route).
const LOOPBACK_SILENCE_MARGIN: Duration = Duration::from_millis(100);

/// macOS ne signale pas une autorisation refusée : il livre des zéros. Délai avant d'en parler.
const ZEROS_SUSPECTS: Duration = Duration::from_secs(30);

#[cfg(windows)]
const PRIVACY_MSG: &str = "Accès au micro refusé : Paramètres > Confidentialité > Microphone > \
                           Autoriser les applications de bureau";
#[cfg(target_os = "macos")]
const PRIVACY_MSG: &str = "Accès au micro refusé : Réglages Système > Confidentialité et sécurité > \
                           Microphone > autoriser Sooavoice";
#[cfg(not(any(windows, target_os = "macos")))]
const PRIVACY_MSG: &str = "Accès au micro refusé par le serveur de son de cette session";

// ======================================================================= fichiers WAV

/// Charge un WAV (PCM entier 8/16/24/32 bits ou flottant 32 bits, mono ou multicanal)
/// et renvoie des échantillons f32 mono à 16 kHz.
pub fn load_wav_16k_mono(path: &Path) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path)
        .with_context(|| format!("ouverture du WAV {}", path.display()))?;
    let spec = reader.spec();
    let channels = spec.channels as usize;
    if channels == 0 {
        bail!("WAV sans canal : {}", path.display());
    }

    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 * scale))
                .collect::<Result<_, _>>()?
        }
    };

    let mono = downmix(&interleaved, channels);
    if spec.sample_rate == WHISPER_SAMPLE_RATE {
        Ok(mono)
    } else {
        resample(&mono, spec.sample_rate, WHISPER_SAMPLE_RATE)
    }
}

/// Écrit un WAV 16 kHz mono f32 (tests, banc). À n'utiliser que hors du dépôt.
pub fn write_wav_16k_mono(path: &Path, samples: &[f32]) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(path, spec)
        .with_context(|| format!("création du WAV {}", path.display()))?;
    for &s in samples {
        w.write_sample(s)?;
    }
    w.finalize()?;
    Ok(())
}

/// Rééchantillonnage de bonne qualité (FFT, rubato), fichier entier.
pub fn resample(input: &[f32], from: u32, to: u32) -> Result<Vec<f32>> {
    if input.is_empty() || from == to {
        return Ok(input.to_vec());
    }
    let chunk = 1024;
    let mut rs = FftFixedIn::<f32>::new(from as usize, to as usize, chunk, 2, 1)?;
    let mut out = Vec::with_capacity(input.len() * to as usize / from as usize + chunk);
    let mut pos = 0;
    while pos + chunk <= input.len() {
        let res = rs.process(&[&input[pos..pos + chunk]], None)?;
        out.extend_from_slice(&res[0]);
        pos += chunk;
    }
    // Dernier bloc incomplet + vidage du retard interne
    let rest = &input[pos..];
    let res = rs.process_partial(Some(&[rest]), None)?;
    out.extend_from_slice(&res[0]);
    let res = rs.process_partial::<&[f32]>(None, None)?;
    out.extend_from_slice(&res[0]);

    // Compensation du retard introduit par le filtre, puis coupe à la longueur attendue
    let delay = rs.output_delay();
    let expected = (input.len() as u64 * to as u64 / from as u64) as usize;
    let start = delay.min(out.len());
    let mut out = out.split_off(start);
    out.truncate(expected);
    Ok(out)
}

// ======================================================================= conversion en flux

/// Mixage mono d'un bloc entrelacé (moyenne des canaux).
pub fn downmix(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks_exact(channels)
        .map(|f| f.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// Rééchantillonneur en flux vers 16 kHz (mono), pour le thread audio.
pub struct StreamResampler {
    from: u32,
    rs: Option<FftFixedIn<f32>>,
    inbuf: Vec<f32>,
}

impl StreamResampler {
    pub fn new(from: u32) -> Result<Self> {
        if from == 0 {
            bail!("fréquence d'échantillonnage nulle");
        }
        let rs = if from == SAMPLE_RATE {
            None
        } else {
            // blocs de 10 ms (480 échantillons à 48 kHz : rapport entier 3:1)
            let chunk = (from as usize / 100).max(160);
            Some(FftFixedIn::<f32>::new(from as usize, SAMPLE_RATE as usize, chunk, 2, 1)?)
        };
        Ok(Self { from, rs, inbuf: Vec::new() })
    }

    pub fn input_rate(&self) -> u32 {
        self.from
    }

    /// Ajoute des échantillons mono à la fréquence d'entrée ; renvoie ce qui est prêt à 16 kHz.
    pub fn process(&mut self, mono: &[f32]) -> Result<Vec<f32>> {
        let Some(rs) = self.rs.as_mut() else {
            return Ok(mono.to_vec());
        };
        self.inbuf.extend_from_slice(mono);
        let mut out = Vec::with_capacity(mono.len() * SAMPLE_RATE as usize / self.from as usize + 16);
        let mut pos = 0;
        loop {
            let need = rs.input_frames_next();
            if self.inbuf.len() - pos < need {
                break;
            }
            let res = rs.process(&[&self.inbuf[pos..pos + need]], None)?;
            out.extend_from_slice(&res[0]);
            pos += need;
        }
        self.inbuf.drain(..pos);
        Ok(out)
    }

    /// Retard entre l'entrée et la sortie (échantillons en attente + retard du filtre).
    pub fn latency(&self) -> Duration {
        match &self.rs {
            None => Duration::ZERO,
            Some(rs) => {
                let pending = self.inbuf.len() as f64 / self.from as f64;
                let filter = rs.output_delay() as f64 / SAMPLE_RATE as f64;
                Duration::from_secs_f64(pending + filter)
            }
        }
    }
}

// ======================================================================= périphériques

fn cpal_id_string(d: &cpal::Device) -> Option<String> {
    d.id().ok().map(|id| id.to_string())
}

fn device_info(d: &cpal::Device, default_id: Option<&str>) -> InputDeviceInfo {
    let id = cpal_id_string(d).unwrap_or_default();
    let name = d
        .description()
        .map(|desc| desc.name().to_string())
        .unwrap_or_else(|_| id.clone());
    InputDeviceInfo { is_default: default_id == Some(id.as_str()), id: DeviceId(id), name }
}

#[cfg(not(target_os = "linux"))]
pub fn hote() -> cpal::Host {
    cpal::default_host()
}

/// Le service de son. Un seul pour tout le programme : avec PulseAudio, chaque hôte de cpal ouvre une
/// connexion et un fil qui ne se ferment pas (pulseaudio 0.3.2), et le serveur en accepte 64 au plus.
/// Il est remplacé si le serveur ne répond plus, ou s'il n'était pas encore là (repli sur ALSA).
#[cfg(target_os = "linux")]
pub fn hote() -> Arc<cpal::Host> {
    static HOTE: std::sync::Mutex<Option<Arc<cpal::Host>>> = std::sync::Mutex::new(None);
    let mut garde = HOTE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(h) = garde.as_ref().filter(|h| h.id() == cpal::HostId::PulseAudio && h.devices().is_ok()) {
        return h.clone();
    }
    let neuf = Arc::new(cpal::default_host());
    *garde = Some(neuf.clone());
    neuf
}

/// Ce périphérique d'entrée n'est pas un micro : il rend le son de l'ordinateur (moniteur de
/// PulseAudio, appareil que cpal crée sur Mac pendant une réunion).
fn rend_le_son_du_pc(id: &str) -> bool {
    (id.starts_with("pulseaudio:") && id.ends_with(".monitor")) || id.starts_with("coreaudio:com.cpal.LoopbackRecord")
}

/// ALSA seul (ni PulseAudio ni PipeWire) énumère aussi des convertisseurs et chaque carte sous plusieurs
/// noms : ne garder que l'entrée par défaut et, par carte, celle qui convertit les formats.
fn greffon_alsa(id: &str) -> bool {
    let Some(pcm) = id.strip_prefix("alsa:") else { return false };
    let carte = pcm.strip_prefix("plughw:CARD=").is_some_and(|c| !c.split(',').next().unwrap_or("").bytes().all(|b| b.is_ascii_digit()));
    pcm != "default" && !carte
}

/// Énumère les micros (rapide, appelable depuis le thread UI à l'ouverture du menu).
#[cfg(not(target_os = "macos"))]
pub fn list_input_devices() -> Result<Vec<InputDeviceInfo>> {
    enumerer_micros()
}

/// Énumère les micros. Tant qu'une demande d'enregistrer le son du système est à l'écran, macOS fait
/// attendre tous les appels au son : passé ce délai, la dernière liste connue, sans retenir l'appelant.
#[cfg(target_os = "macos")]
pub fn list_input_devices() -> Result<Vec<InputDeviceInfo>> {
    use std::sync::{Mutex, atomic::AtomicBool};
    static CONNUS: Mutex<Vec<InputDeviceInfo>> = Mutex::new(Vec::new());
    static EN_COURS: AtomicBool = AtomicBool::new(false);
    let connus = || CONNUS.lock().unwrap_or_else(|e| e.into_inner());
    if EN_COURS.swap(true, Ordering::SeqCst) {
        return Ok(connus().clone());
    }
    let (tx, rx) = bounded(1);
    let fil = std::thread::Builder::new().name("sv-micros".into()).spawn(move || {
        let r = enumerer_micros();
        if let Ok(l) = &r {
            *connus() = l.clone();
        }
        EN_COURS.store(false, Ordering::SeqCst);
        let _ = tx.send(r);
    });
    if let Err(e) = fil {
        EN_COURS.store(false, Ordering::SeqCst);
        return Err(anyhow!("énumération des micros : {e}"));
    }
    rx.recv_timeout(Duration::from_secs(1)).unwrap_or_else(|_| Ok(connus().clone()))
}

/// Attend la fin d'un fil du son. Sur Mac, pas plus de 3 s : une demande d'autorisation à l'écran le retient,
/// et l'arrêt de la réunion ou la fermeture de la session attendrait la réponse. Il finit alors seul.
pub(crate) fn attendre_fin(fil: std::thread::JoinHandle<()>) {
    #[cfg(target_os = "macos")]
    {
        let limite = Instant::now() + Duration::from_secs(3);
        while !fil.is_finished() {
            if Instant::now() >= limite {
                tracing::warn!("un fil du son ne répond pas : laissé de côté");
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let _ = fil.join();
}

fn enumerer_micros() -> Result<Vec<InputDeviceInfo>> {
    let host = hote();
    let default_id = host.default_input_device().and_then(|d| cpal_id_string(&d));
    let devices = host
        .input_devices()
        .map_err(|e| anyhow!("énumération des micros : {e}"))?;
    Ok(devices
        .map(|d| device_info(&d, default_id.as_deref()))
        .filter(|d| !rend_le_son_du_pc(&d.id.0) && !greffon_alsa(&d.id.0))
        .collect())
}

// ======================================================================= thread audio

enum Cmd {
    Start(CaptureSource),
    Stop,
    /// Arrêt SANS garder la phrase en cours ni les segments en attente (session verrouillée).
    StopDiscard,
    SetVad(VadSettings),
    Shutdown,
}

/// Bloc d'audio 16 kHz mono horodaté (instant de capture du dernier échantillon), pour
/// l'enregistrement temporaire du mode réunion (alignement des deux pistes).
#[derive(Debug, Clone)]
pub struct TapChunk {
    pub end_at: Instant,
    pub samples: Vec<f32>,
}

/// Options d'un thread audio (dictée : valeurs par défaut).
pub struct AudioOptions {
    pub origin: AudioOrigin,
    /// Segments du mode réunion (jamais tapés).
    pub meeting: bool,
    /// Copie horodatée de l'audio 16 kHz (enregistrement temporaire de la réunion).
    pub timeline_tap: Option<Sender<TapChunk>>,
    /// Emballage des événements (la réunion a les siens, distincts de ceux de la dictée).
    pub wrap: fn(AudioEvent) -> AppEvent,
    /// Aperçu en direct de la phrase en cours (dictée seulement).
    pub apercu: Option<Apercu>,
}

impl Default for AudioOptions {
    fn default() -> Self {
        Self { origin: AudioOrigin::Microphone, meeting: false, timeline_tap: None, wrap: AppEvent::Audio, apercu: None }
    }
}

/// Thread "sv-audio" : capture → mono → 16 kHz → Segmenter → `segments`.
/// Émet AppEvent::Audio(..) via `events`. Au repos, aucun flux n'est ouvert.
pub struct AudioHandle {
    cmd: Sender<Cmd>,
    thread: Option<JoinHandle<()>>,
}

impl AudioHandle {
    /// `tap` : copie de l'audio 16 kHz mono (banc uniquement : enregistrement WAV). None en usage normal.
    /// Utiliser un canal non borné : un envoi qui échoue (canal plein) perd l'audio de la copie.
    pub fn spawn(
        vad_model: PathBuf,
        vad: VadSettings,
        segments: Sender<SpeechSegment>,
        events: EventSink,
        tap: Option<Sender<Vec<f32>>>,
    ) -> Result<Self> {
        Self::spawn_with(vad_model, vad, segments, events, tap, AudioOptions::default())
    }

    /// Comme `spawn`, avec origine, marqueur réunion, copie horodatée et emballage des événements.
    pub fn spawn_with(
        vad_model: PathBuf,
        vad: VadSettings,
        segments: Sender<SpeechSegment>,
        events: EventSink,
        tap: Option<Sender<Vec<f32>>>,
        opts: AudioOptions,
    ) -> Result<Self> {
        // Chargé ici pour que l'appelant voie tout de suite un modèle absent ou invalide.
        let prob = WhisperSileroVad::new(&vad_model, vad.context_frames as usize)?;
        let mut segmenter = Segmenter::new(vad.clone(), Box::new(prob), opts.origin);
        segmenter.set_meeting(opts.meeting);
        let name = if opts.meeting {
            if opts.origin == AudioOrigin::Loopback { "sv-reunion-sys" } else { "sv-reunion-mic" }
        } else {
            "sv-audio"
        };
        let (cmd_tx, cmd_rx) = unbounded();
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let mut w = Worker {
                    vad_model,
                    vad,
                    segmenter,
                    segments,
                    events,
                    tap,
                    timeline_tap: opts.timeline_tap,
                    wrap: opts.wrap,
                    apercu: opts.apercu,
                    origin: opts.origin,
                    meeting: opts.meeting,
                    out: VecDeque::new(),
                    active: None,
                    speaking: false,
                    warn: WarnLimiter::default(),
                    warn_dropped: WarnLimiter::default(),
                    dropped_total: 0,
                };
                w.run(cmd_rx);
            })
            .context("création du thread sv-audio")?;
        Ok(Self { cmd: cmd_tx, thread: Some(thread) })
    }

    /// Ouvre le flux (ou rejoue le WAV). Idempotent.
    pub fn start(&self, source: CaptureSource) {
        let _ = self.cmd.send(Cmd::Start(source));
    }

    /// Ferme le flux après `flush()` du segment en cours (la dernière phrase n'est pas perdue).
    pub fn stop(&self) {
        let _ = self.cmd.send(Cmd::Stop);
    }

    /// Ferme le flux en JETANT la phrase en cours et les segments pas encore transcrits
    /// (verrouillage de la session : rien de ce qui a été capté ne doit être tapé ni gardé).
    pub fn stop_discard(&self) {
        crate::vad::discard_all_pending();
        let _ = self.cmd.send(Cmd::StopDiscard);
    }

    pub fn set_vad(&self, vad: VadSettings) {
        let _ = self.cmd.send(Cmd::SetVad(vad));
    }

    /// Arrête le thread et attend sa fin.
    pub fn shutdown(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        let _ = self.cmd.send(Cmd::Shutdown);
        if let Some(t) = self.thread.take() {
            attendre_fin(t);
        }
    }
}

impl Drop for AudioHandle {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

#[cfg(not(target_os = "linux"))]
type Flux = cpal::Stream;

/// Un enregistrement ouvert, gardé tant qu'il sert.
#[cfg(target_os = "linux")]
enum Flux {
    Pulse(pulse::Enregistrement),
    #[allow(dead_code)] // gardé ouvert, jamais lu
    Cpal(cpal::Stream),
}

/// Bloc audio reçu du callback cpal : mono, fréquence native, instant de réception.
struct Chunk {
    mono: Vec<f32>,
    at: Instant,
}

/// Flux micro ouvert.
struct MicStream {
    _stream: Flux,
    rx: Receiver<Chunk>,
    err_rx: Receiver<cpal::Error>,
    conv: StreamResampler,
    info: InputDeviceInfo,
    last_data: Instant,
    dropped: Arc<AtomicU64>,
    /// Instant de capture du dernier échantillon passé au découpage (réel ou silence injecté).
    fed_until: Option<Instant>,
    /// Son de l'ordinateur : silence injecté jusqu'à cet instant (le prochain bloc réel qui le
    /// chevauche est élagué d'autant).
    injected_until: Option<Instant>,
    /// Linux : l'entrée par défaut à l'ouverture. Quand elle change (micro branché, casque retiré), le
    /// serveur de son peut déplacer un enregistrement en cours vers une autre source, sans que cpal le
    /// dise : la piste du PC contiendrait la voix de l'utilisateur, ou le micro le son du PC. On rouvre donc.
    entree: Option<String>,
}

const CONTROLE: Duration = if cfg!(target_os = "linux") { LINUX_CHECK_EVERY } else { DEFAULT_CHECK_EVERY };

/// Entrée par défaut, seulement là où le serveur de son déplace les enregistrements.
fn entree_a_suivre(host: &cpal::Host) -> Option<String> {
    if cfg!(target_os = "linux") { host.default_input_device().and_then(|d| cpal_id_string(&d)) } else { None }
}

/// Linux : l'appareil choisi n'est plus là. Son enregistrement continue pourtant, sur une autre source.
#[cfg(target_os = "linux")]
fn disparu(host: &cpal::Host, choisi: &DeviceId) -> bool {
    host.id() == cpal::HostId::PulseAudio && choisi.0.parse().is_ok_and(|id| host.device_by_id(&id).is_none())
}

#[cfg(not(target_os = "linux"))]
fn disparu(_host: &cpal::Host, _choisi: &DeviceId) -> bool {
    false
}

struct MicState {
    requested: Option<DeviceId>,
    /// Capture du son de l'ordinateur (requested : périphérique de SORTIE).
    loopback: bool,
    stream: Option<MicStream>,
    /// Micro perdu : prochaine tentative de réouverture.
    retry_at: Option<Instant>,
    next_default_check: Instant,
    /// Mac seulement.
    zeros: Option<Zeros>,
}

/// Repère une piste qui n'a jamais contenu autre chose que des zéros.
struct Zeros {
    depuis: Instant,
    /// Un vrai son est passé, ou l'avertissement est donné.
    fini: bool,
}

impl Zeros {
    fn new(now: Instant) -> Self {
        Self { depuis: now, fini: false }
    }

    fn entendre(&mut self, sons: &[f32]) {
        self.fini = self.fini || sons.iter().any(|v| *v != 0.0);
    }

    /// Vrai une seule fois, après `ZEROS_SUSPECTS`.
    fn suspects(&mut self, now: Instant) -> bool {
        let oui = !self.fini && now.saturating_duration_since(self.depuis) >= ZEROS_SUSPECTS;
        self.fini |= oui;
        oui
    }
}

struct WavState {
    samples: Vec<f32>,
    pos: usize,
    realtime: bool,
    started: Instant,
}

enum Active {
    Mic(MicState),
    Wav(WavState),
}

struct Worker {
    vad_model: PathBuf,
    vad: VadSettings,
    segmenter: Segmenter,
    segments: Sender<SpeechSegment>,
    events: EventSink,
    tap: Option<Sender<Vec<f32>>>,
    timeline_tap: Option<Sender<TapChunk>>,
    wrap: fn(AudioEvent) -> AppEvent,
    apercu: Option<Apercu>,
    origin: AudioOrigin,
    meeting: bool,
    /// Segments en attente de place dans la file du moteur (jamais d'envoi bloquant).
    out: VecDeque<SpeechSegment>,
    active: Option<(CaptureSource, Active)>,
    speaking: bool,
    warn: WarnLimiter,
    warn_dropped: WarnLimiter,
    /// Blocs audio perdus depuis le dernier compte rendu dans le journal.
    dropped_total: u64,
}

/// Limite les avertissements (journal + bulle) des erreurs passagères qui peuvent se répéter à
/// chaque bloc de 10 ms : un message, puis un résumé du nombre d'occurrences.
#[derive(Default)]
struct WarnLimiter {
    last: Option<Instant>,
    suppressed: u32,
}

impl WarnLimiter {
    /// Some(message à émettre) au plus une fois par `WARNING_EVERY`.
    fn check(&mut self, msg: &str, now: Instant) -> Option<String> {
        if self.last.is_some_and(|t| now.saturating_duration_since(t) < WARNING_EVERY) {
            self.suppressed += 1;
            return None;
        }
        self.last = Some(now);
        let n = std::mem::take(&mut self.suppressed);
        Some(if n > 0 { format!("{msg} (+{n} autre(s) depuis le dernier avertissement)") } else { msg.to_string() })
    }
}

/// Échec d'ouverture du micro, classé pour décider de la suite.
enum OpenError {
    /// Pas de micro (débranché) : on retente.
    Unavailable(String),
    /// Refus ou format : pas de nouvelle tentative.
    Fatal(String),
}

impl Worker {
    fn run(&mut self, cmd_rx: Receiver<Cmd>) {
        loop {
            self.drain_out();
            let audio_rx = match &self.active {
                Some((_, Active::Mic(m))) => m.stream.as_ref().map(|s| s.rx.clone()),
                _ => None,
            }
            .unwrap_or_else(never);
            let timeout = self.next_timeout();
            select! {
                recv(cmd_rx) -> m => match m {
                    Ok(Cmd::Shutdown) | Err(_) => break,
                    Ok(cmd) => self.handle(cmd),
                },
                recv(audio_rx) -> m => if let Ok(c) = m { self.on_mic_chunk(c, &audio_rx) },
                default(timeout) => {},
            }
            self.tick();
        }
        // Arrêt : la dernière phrase n'est pas perdue, on laisse au moteur une seconde pour la prendre.
        self.stop_active(false);
        let deadline = Instant::now() + Duration::from_secs(1);
        while let Some(s) = self.out.pop_front() {
            let left = deadline.saturating_duration_since(Instant::now());
            if self.segments.send_timeout(s, left).is_err() {
                break;
            }
        }
    }

    fn next_timeout(&self) -> Duration {
        if !self.out.is_empty() {
            return Duration::from_millis(20);
        }
        match &self.active {
            None => Duration::from_secs(1),
            Some((_, Active::Mic(_))) => Duration::from_millis(250),
            Some((_, Active::Wav(w))) if !w.realtime => Duration::ZERO,
            Some((_, Active::Wav(w))) => {
                let next = w.started + samples_to_dur(w.pos + FRAME_SAMPLES);
                next.saturating_duration_since(Instant::now())
            }
        }
    }

    fn emit(&self, ev: AudioEvent) {
        self.events.send((self.wrap)(ev));
    }

    /// Erreur passagère : journal et bulle limités, la capture continue.
    fn warning(&mut self, msg: &str) {
        if let Some(m) = self.warn.check(msg, Instant::now()) {
            tracing::warn!("audio : {m}");
            self.emit(AudioEvent::Warning(m));
        }
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Start(src) => {
                if self.active.as_ref().is_some_and(|(cur, _)| *cur == src) {
                    return; // idempotent
                }
                if self.active.is_some() {
                    self.stop_active(false);
                }
                self.start(src);
            }
            Cmd::Stop => self.stop_active(true),
            Cmd::StopDiscard => {
                if let Some((_, active)) = self.active.take() {
                    drop(active);
                    self.emit(AudioEvent::Stopped);
                }
                self.segmenter.reset();
                self.phrase_close();
                self.out.clear();
                crate::vad::discard_all_pending();
                self.update_speaking();
            }
            Cmd::SetVad(v) => self.set_vad(v),
            Cmd::Shutdown => {}
        }
    }

    fn set_vad(&mut self, v: VadSettings) {
        if v.context_frames != self.vad.context_frames {
            match WhisperSileroVad::new(&self.vad_model, v.context_frames as usize) {
                Ok(prob) => {
                    self.flush_segmenter();
                    self.segmenter = Segmenter::new(v.clone(), Box::new(prob), self.origin);
                    self.segmenter.set_meeting(self.meeting);
                    self.update_speaking();
                }
                Err(e) => {
                    // Les anciens réglages restent en place : la capture continue.
                    self.warning(&format!("Réglages du VAD non appliqués : {e:#}"));
                    return;
                }
            }
        } else {
            self.segmenter.set_config(v.clone());
        }
        self.vad = v;
    }

    fn start(&mut self, src: CaptureSource) {
        match &src {
            CaptureSource::Microphone(req) | CaptureSource::Loopback(req) => {
                let loopback = matches!(src, CaptureSource::Loopback(_));
                let mut m = MicState {
                    requested: req.clone(),
                    loopback,
                    stream: None,
                    retry_at: None,
                    next_default_check: Instant::now() + CONTROLE,
                    zeros: cfg!(target_os = "macos").then(|| Zeros::new(Instant::now())),
                };
                match open_mic(req.as_ref(), loopback) {
                    Ok(s) => {
                        self.emit(AudioEvent::Started(s.info.clone()));
                        m.stream = Some(s);
                    }
                    Err(OpenError::Unavailable(r)) => {
                        self.emit(AudioEvent::DeviceLost { reason: r });
                        m.retry_at = Some(Instant::now() + RETRY_EVERY);
                    }
                    Err(OpenError::Fatal(r)) => {
                        self.emit(AudioEvent::Error(r));
                        return;
                    }
                }
                self.segmenter.reset();
                self.active = Some((src, Active::Mic(m)));
            }
            CaptureSource::WavFile { path, realtime } => match load_wav_16k_mono(path) {
                Ok(mut samples) => {
                    samples.extend(std::iter::repeat_n(0.0, REPLAY_TAIL_SILENCE));
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.emit(AudioEvent::Started(InputDeviceInfo {
                        id: DeviceId(format!("wav:{}", path.display())),
                        name,
                        is_default: false,
                    }));
                    self.segmenter.reset();
                    let w = WavState { samples, pos: 0, realtime: *realtime, started: Instant::now() };
                    self.active = Some((src, Active::Wav(w)));
                }
                Err(e) => self.emit(AudioEvent::Error(format!("{e:#}"))),
            },
        }
    }

    /// Ferme la source active : flush du segment en cours, puis `Stopped` si `notify`.
    fn stop_active(&mut self, notify: bool) {
        let Some((_, active)) = self.active.take() else {
            return;
        };
        drop(active); // ferme le flux cpal (libère le micro)
        self.flush_segmenter();
        if notify {
            self.emit(AudioEvent::Stopped);
        }
    }

    /// La phrase en cours est finie ou abandonnée : son aperçu s'interrompt.
    fn phrase_close(&self) {
        if let Some(a) = &self.apercu {
            a.phrase_close();
        }
    }

    /// La phrase en cours contient peut-être le son d'une autre source : elle n'est pas gardée.
    fn jeter_la_phrase(&mut self) {
        self.segmenter.reset();
        self.phrase_close();
        self.update_speaking();
    }

    fn flush_segmenter(&mut self) {
        self.phrase_close();
        if let Some(s) = self.segmenter.flush(Instant::now()) {
            self.out.push_back(s);
        }
        self.update_speaking();
    }

    fn update_speaking(&mut self) {
        let now = self.segmenter.in_speech();
        if now != self.speaking {
            self.speaking = now;
            self.emit(AudioEvent::Speech(now));
        }
    }

    /// Passe des échantillons 16 kHz au segmenter (et à la copie du banc).
    fn feed(&mut self, samples: Vec<f32>, now: Instant) {
        if samples.is_empty() {
            return;
        }
        let parlait = self.segmenter.in_speech();
        let (segs, err) = self.segmenter.push(&samples, now);
        // Phrase rendue, ou trop courte et jetée (toux).
        if !segs.is_empty() || (parlait && !self.segmenter.in_speech()) {
            self.phrase_close();
        }
        self.out.extend(segs);
        if let (Some(a), Some(debut)) = (&self.apercu, self.segmenter.apercu_debut()) {
            a.proposer(debut, now, || self.segmenter.apercu_samples());
        }
        if let Some(e) = err {
            self.warning(&format!("Détection de voix en erreur (trame ignorée) : {e:#}"));
        }
        if self.out.len() >= OUT_BACKLOG_WARN {
            let n = self.out.len();
            self.warning(&format!("Transcription en retard : {n} phrases en attente (moteur trop lent ?)"));
        }
        if let Some(tt) = &self.timeline_tap {
            let _ = tt.send(TapChunk { end_at: now, samples: samples.clone() });
        }
        if let Some(tap) = &self.tap {
            let _ = tap.try_send(samples);
        }
        self.update_speaking();
    }

    fn on_mic_chunk(&mut self, first: Chunk, rx: &Receiver<Chunk>) {
        // Regroupe tout ce qui est déjà arrivé.
        let mut chunks = vec![first];
        chunks.extend(rx.try_iter());
        let Some((_, Active::Mic(m))) = self.active.as_mut() else {
            return;
        };
        let Some(s) = m.stream.as_mut() else {
            return;
        };
        let at = chunks.last().map(|c| c.at).unwrap_or_else(Instant::now);
        s.last_data = at;
        if let Some(z) = m.zeros.as_mut() {
            chunks.iter().for_each(|c| z.entendre(&c.mono));
        }
        let mut out = Vec::new();
        let mut err = None;
        for c in &chunks {
            match s.conv.process(&c.mono) {
                Ok(v) => out.extend(v),
                Err(e) => err = Some(e),
            }
        }
        // Instant de capture du dernier échantillon sorti du rééchantillonneur.
        let now = at.checked_sub(s.conv.latency()).unwrap_or(at);
        // Son de l'ordinateur : si du silence a été injecté au-delà du début de ce bloc (reprise du
        // son après un silence), la partie qui chevauche est retirée pour garder l'horloge.
        if let Some(inj) = s.injected_until.take() {
            let overlap = inj.saturating_duration_since(now.checked_sub(samples_to_dur(out.len())).unwrap_or(now));
            let n = (overlap.as_secs_f64() * SAMPLE_RATE as f64) as usize;
            if n > 0 {
                out.drain(..n.min(out.len()));
            }
        }
        if !out.is_empty() {
            s.fed_until = Some(now);
        }
        if let Some(e) = err {
            self.warning(&format!("Rééchantillonnage en erreur (bloc audio ignoré) : {e:#}"));
        }
        self.feed(out, now);
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let (wav, mic) = match &self.active {
            Some((_, Active::Wav(_))) => (true, false),
            Some((_, Active::Mic(_))) => (false, true),
            None => (false, false),
        };
        if wav {
            self.tick_wav(now);
        } else if mic {
            self.tick_mic(now);
        }
        if self.dropped_total > 0 {
            let d = self.dropped_total;
            // Trous dans l'audio (thread audio en retard, CPU saturé) : phrases dégradées.
            if let Some(m) = self.warn_dropped.check(&format!("{d} blocs audio perdus (traitement en retard)"), now) {
                self.dropped_total = 0;
                tracing::warn!("audio : {m}");
                self.emit(AudioEvent::Warning(m));
            }
        }
    }

    fn tick_wav(&mut self, now: Instant) {
        let Some((_, Active::Wav(w))) = self.active.as_mut() else {
            return;
        };
        // au plus 10 s d'audio par tour en mode rapide, pour rester réactif aux commandes
        let budget = if w.realtime { usize::MAX } else { SAMPLE_RATE as usize * 10 };
        let mut batch = Vec::new();
        let mut t_last = now;
        while w.pos < w.samples.len() && batch.len() < budget {
            let end = (w.pos + FRAME_SAMPLES).min(w.samples.len());
            if w.realtime {
                let due = w.started + samples_to_dur(end);
                if due > now {
                    break;
                }
                t_last = due;
            }
            batch.extend_from_slice(&w.samples[w.pos..end]);
            w.pos = end;
        }
        let finished = w.pos >= w.samples.len();
        if !batch.is_empty() {
            self.feed(batch, t_last);
        }
        if finished {
            self.stop_active(true);
        }
    }

    fn tick_mic(&mut self, now: Instant) {
        let Some((_, Active::Mic(m))) = self.active.as_mut() else {
            return;
        };
        let mut lost: Option<String> = None;
        let mut reopen_silently = false;
        // Linux : le son de l'ordinateur a pu être pris pour le micro depuis le dernier contrôle.
        let mut douteuse = false;

        if let Some(s) = m.stream.as_ref() {
            for e in s.err_rx.try_iter() {
                match e.kind() {
                    cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::DeviceChanged => {}
                    // WASAPI : le périphérique par défaut a changé → on rouvre sur le nouveau
                    cpal::ErrorKind::StreamInvalidated if m.requested.is_none() => reopen_silently = true,
                    _ => lost = Some(format!("Micro débranché ou indisponible ({e})")),
                }
            }
            // Son de l'ordinateur : pas de données quand rien ne joue, ce n'est pas une panne.
            if lost.is_none() && !m.loopback && now.saturating_duration_since(s.last_data) > WATCHDOG {
                lost = Some("Micro débranché : plus de son reçu depuis 2 s".into());
            }
            let d = s.dropped.swap(0, Ordering::Relaxed);
            if d > 0 {
                self.dropped_total += d;
            }
            // Mode « par défaut » : suivre le périphérique par défaut du système. Sous Linux, un appareil
            // choisi est contrôlé aussi : le serveur de son peut l'avoir remplacé.
            if lost.is_none() && !reopen_silently && (m.requested.is_none() || cfg!(target_os = "linux")) && now >= m.next_default_check {
                m.next_default_check = now + CONTROLE;
                #[cfg(target_os = "linux")]
                if let Flux::Pulse(f) = &s._stream
                    && f.ferme()
                {
                    lost = Some("Le serveur de son a coupé l'enregistrement".into());
                }
                let host = hote();
                let entree = entree_a_suivre(&host);
                if let Some(choisi) = &m.requested {
                    if disparu(&host, choisi) {
                        lost = Some("Le micro choisi est débranché ou introuvable".into());
                        douteuse = !m.loopback;
                    }
                } else {
                    let cur = if m.loopback { host.default_output_device() } else { host.default_input_device() }
                        .and_then(|d| cpal_id_string(&d));
                    reopen_silently = cur.as_deref().is_some_and(|c| c != s.info.id.0);
                }
                if lost.is_none() && entree != s.entree {
                    reopen_silently = true;
                    douteuse = !m.loopback && entree.as_deref().is_none_or(rend_le_son_du_pc);
                }
            }
        }
        let loopback = m.loopback;
        let a_zero = m.stream.is_some() && m.zeros.as_mut().is_some_and(|z| z.suspects(now));
        let muette = if a_zero { message_zeros(loopback) } else { None };
        let silence_from = m.stream.as_ref().and_then(|s| {
            let fed = s.fed_until.unwrap_or(s.last_data);
            (loopback && lost.is_none() && now.saturating_duration_since(s.last_data) > LOOPBACK_SILENCE_AFTER)
                .then_some(fed)
        });
        if let Some(fed) = silence_from {
            // Rien ne joue : silence injecté jusqu'à (maintenant − marge).
            let until = now.checked_sub(LOOPBACK_SILENCE_MARGIN).unwrap_or(now);
            let gap = until.saturating_duration_since(fed);
            let n = (gap.as_secs_f64() * SAMPLE_RATE as f64) as usize;
            if n >= FRAME_SAMPLES {
                if let Some((_, Active::Mic(m))) = self.active.as_mut()
                    && let Some(s) = m.stream.as_mut()
                {
                    s.fed_until = Some(fed + samples_to_dur(n));
                    s.injected_until = s.fed_until;
                }
                self.feed(vec![0.0; n], fed + samples_to_dur(n));
            }
        }
        if let Some(t) = muette {
            tracing::warn!("audio : {t}");
            self.emit(AudioEvent::Warning(t.into()));
        }
        let Some((_, Active::Mic(m))) = self.active.as_mut() else {
            return;
        };

        if lost.is_none() && reopen_silently {
            let avant = m.stream.take().map(|s| s.info.id);
            let req = m.requested.clone();
            let loopback = m.loopback;
            if douteuse {
                self.jeter_la_phrase();
            } else {
                self.flush_segmenter();
            }
            match open_mic(req.as_ref(), loopback) {
                Ok(s) => {
                    // Hors de Windows, le flux peut aussi se rouvrir sur la même sortie.
                    if loopback && (cfg!(windows) || avant.as_ref() != Some(&s.info.id)) {
                        self.emit(AudioEvent::OutputChanged(s.info.name.clone()));
                    }
                    self.emit(AudioEvent::Started(s.info.clone()));
                    if let Some((_, Active::Mic(m))) = self.active.as_mut() {
                        m.stream = Some(s);
                        m.next_default_check = now + CONTROLE;
                        m.zeros.iter_mut().for_each(|z| z.depuis = now);
                    }
                }
                Err(OpenError::Unavailable(r)) | Err(OpenError::Fatal(r)) => lost = Some(r),
            }
        }

        if let Some(reason) = lost {
            if let Some((_, Active::Mic(m))) = self.active.as_mut() {
                m.stream = None;
                m.retry_at = Some(now + RETRY_EVERY);
            }
            if douteuse {
                self.jeter_la_phrase();
            } else {
                self.flush_segmenter();
            }
            self.emit(AudioEvent::DeviceLost { reason });
            return;
        }

        // Micro perdu : on retente toutes les 2 s tant que l'écoute est active.
        let Some((_, Active::Mic(m))) = self.active.as_mut() else {
            return;
        };
        if m.stream.is_none() && m.retry_at.is_some_and(|t| now >= t) {
            match open_mic(m.requested.as_ref(), m.loopback) {
                Ok(s) => {
                    m.retry_at = None;
                    m.next_default_check = now + CONTROLE;
                    m.zeros.iter_mut().for_each(|z| z.depuis = now);
                    let info = s.info.clone();
                    m.stream = Some(s);
                    self.segmenter.reset();
                    self.emit(AudioEvent::Started(info));
                }
                Err(OpenError::Unavailable(_)) => m.retry_at = Some(now + RETRY_EVERY),
                Err(OpenError::Fatal(r)) => {
                    self.active = None;
                    self.emit(AudioEvent::Error(r));
                }
            }
        }
    }

    fn drain_out(&mut self) {
        while let Some(s) = self.out.pop_front() {
            match self.segments.try_send(s) {
                Ok(()) => {}
                Err(TrySendError::Full(s)) => {
                    self.out.push_front(s);
                    break;
                }
                Err(TrySendError::Disconnected(_)) => {
                    self.out.clear();
                    break;
                }
            }
        }
    }
}

fn samples_to_dur(n: usize) -> Duration {
    Duration::from_micros(n as u64 * 1_000_000 / SAMPLE_RATE as u64)
}

// ======================================================================= ouverture cpal

fn classify(e: &cpal::Error, what: &str) -> OpenError {
    let msg = format!("{what} : {e}");
    let text = msg.to_lowercase();
    let denied = text.contains("80070005") || text.contains("access is denied") || text.contains("accès refusé");
    match e.kind() {
        cpal::ErrorKind::PermissionDenied => OpenError::Fatal(PRIVACY_MSG.into()),
        _ if denied => OpenError::Fatal(PRIVACY_MSG.into()),
        cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::DeviceBusy | cpal::ErrorKind::HostUnavailable => {
            OpenError::Unavailable(msg)
        }
        // Pendant un redémarrage du serveur de son, cpal se replie sur ALSA, dont l'échec n'a pas de sens
        // précis : on retente au lieu d'arrêter l'écoute.
        _ if cfg!(target_os = "linux") => OpenError::Unavailable(msg),
        _ => OpenError::Fatal(msg),
    }
}

/// Ce qu'il faut dire d'une piste restée à zéro. None : rien d'anormal.
#[cfg(target_os = "macos")]
fn message_zeros(loopback: bool) -> Option<&'static str> {
    use sooavoice_mac::{Autorisation, accordee};
    if loopback {
        // Rien ne permet de demander à macOS si cette autorisation est donnée.
        Some("Aucun son de l'ordinateur depuis 30 s. Si les autres participants parlent, autorisez Sooavoice à \
              enregistrer l'audio du système : Réglages Système > Confidentialité et sécurité")
    } else {
        (!accordee(Autorisation::Micro)).then_some(PRIVACY_MSG)
    }
}

#[cfg(not(target_os = "macos"))]
fn message_zeros(_loopback: bool) -> Option<&'static str> {
    None
}

/// Mac : cpal n'écoute une sortie que si elle n'a pas aussi une entrée. Pour un casque vu comme un seul
/// appareil, il ouvrirait le micro, et la piste des autres contiendrait la voix de l'utilisateur.
fn refus_de_sortie(mac: bool, nom: &str, a_une_entree: impl FnOnce() -> bool) -> Option<String> {
    (mac && a_une_entree()).then(|| {
        format!("la sortie « {nom} » a aussi un micro, qui serait enregistré à la place du son de l'ordinateur. Choisissez une autre sortie, par exemple les haut-parleurs")
    })
}

/// La source qui rend ce que joue cette sortie.
#[cfg(target_os = "linux")]
fn moniteur(host: &cpal::Host, sortie: &DeviceId) -> std::result::Result<cpal::Device, OpenError> {
    format!("{}.monitor", sortie.0)
        .parse()
        .ok()
        .and_then(|id| host.device_by_id(&id))
        .ok_or_else(|| OpenError::Unavailable("La sortie audio n'a pas de moniteur : son de l'ordinateur indisponible".into()))
}

/// Démarrages sans réponse : la source, et la connexion au serveur de son. Tant que l'un d'eux attend, la
/// même source n'est pas rouverte, sinon chaque tentative laisserait un fil et un enregistrement de plus.
#[cfg(target_os = "linux")]
static MUETTES: std::sync::Mutex<Vec<(String, std::sync::Weak<cpal::Host>)>> = std::sync::Mutex::new(Vec::new());

#[cfg(target_os = "linux")]
const MUETTE: &str = "Le périphérique audio ne donne aucun son";

/// Démarre le flux. Avec PulseAudio, le premier son est attendu sans limite de temps.
#[cfg(target_os = "linux")]
fn demarrer(
    ouvrir: impl FnOnce() -> std::result::Result<Flux, cpal::Error> + Send + 'static,
    host: &Arc<cpal::Host>,
    source: &str,
) -> std::result::Result<Flux, OpenError> {
    let muettes = || MUETTES.lock().unwrap_or_else(|e| e.into_inner());
    let moi = (source.to_string(), Arc::downgrade(host));
    muettes().push(moi.clone());
    let (tx, rx) = bounded(1);
    // Resté seul, ce fil lâche le flux dès que le démarrage aboutit ou échoue.
    std::thread::spawn(move || {
        let r = ouvrir();
        let mut m = muettes();
        if let Some(i) = m.iter().position(|(s, h)| *s == moi.0 && h.ptr_eq(&moi.1)) {
            m.swap_remove(i);
        }
        drop(m);
        let _ = tx.send(r);
    });
    match rx.recv_timeout(OPEN_TIMEOUT) {
        Ok(r) => r.map_err(|e| classify(&e, "démarrage du micro")),
        Err(_) => Err(OpenError::Unavailable(MUETTE.into())),
    }
}

/// Cette source n'a toujours pas répondu à une ouverture précédente. Une connexion remplacée ne compte plus.
#[cfg(target_os = "linux")]
fn encore_muette(host: &Arc<cpal::Host>, source: &str) -> bool {
    let mut m = MUETTES.lock().unwrap_or_else(|e| e.into_inner());
    m.retain(|(_, h)| h.strong_count() > 0);
    m.iter().any(|(s, h)| s == source && h.ptr_eq(&Arc::downgrade(host)))
}

#[cfg(not(target_os = "linux"))]
fn demarrer(stream: cpal::Stream) -> std::result::Result<cpal::Stream, OpenError> {
    stream.play().map_err(|e| classify(&e, "démarrage du micro"))?;
    Ok(stream)
}

/// Ouvre le micro, ou (loopback) la capture du son d'un périphérique de SORTIE : cpal active le mode
/// loopback de WASAPI, ou un « tap » de Core Audio, quand on ouvre un flux d'entrée sur une sortie.
/// Sous Linux, c'est le moniteur de la sortie qui est ouvert.
fn open_mic(requested: Option<&DeviceId>, loopback: bool) -> std::result::Result<MicStream, OpenError> {
    let host = hote();
    #[cfg(target_os = "linux")]
    if loopback && host.id() != cpal::HostId::PulseAudio {
        // Ou bien le serveur de son redémarre : on retentera.
        return Err(OpenError::Unavailable("Le son de l'ordinateur demande PulseAudio ou PipeWire (pipewire-pulse)".into()));
    }
    let default_dev = if loopback { host.default_output_device() } else { host.default_input_device() };
    let default_id = default_dev.as_ref().and_then(cpal_id_string);
    let device = match requested {
        None => default_dev.ok_or_else(|| {
            OpenError::Unavailable(if loopback { "Aucune sortie audio disponible".into() } else { "Aucun micro disponible".into() })
        })?,
        Some(id) => {
            let parsed: cpal::DeviceId = id
                .0
                .parse()
                .map_err(|e| OpenError::Fatal(format!("identifiant de micro invalide « {} » : {e}", id.0)))?;
            host.device_by_id(&parsed)
                .ok_or_else(|| OpenError::Unavailable("Le micro choisi est débranché ou introuvable".into()))?
        }
    };
    // Celui de la sortie, pas du moniteur : tick_mic le compare à la sortie par défaut.
    let info = device_info(&device, default_id.as_deref());
    if !loopback && requested.is_none() && rend_le_son_du_pc(&info.id.0) {
        // Sans micro, PulseAudio propose le moniteur de la sortie : le son du PC serait dicté.
        return Err(OpenError::Unavailable("Aucun micro disponible".into()));
    }
    if loopback && let Some(r) = refus_de_sortie(cfg!(target_os = "macos"), &info.name, || device.supports_input()) {
        return Err(OpenError::Unavailable(r));
    }
    let supported = if loopback { device.default_output_config() } else { device.default_input_config() }
        .map_err(|e| classify(&e, if loopback { "configuration de la sortie audio" } else { "configuration du micro" }))?;
    #[cfg(target_os = "linux")]
    let device = if loopback { moniteur(&host, &info.id)? } else { device };
    #[cfg(target_os = "linux")]
    let source = format!("{}{}", info.id.0, if loopback { ".monitor" } else { "" });
    #[cfg(target_os = "linux")]
    if encore_muette(&host, &source) {
        return Err(OpenError::Unavailable(MUETTE.into()));
    }
    let entree = entree_a_suivre(&host);
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.config();
    let channels = config.channels as usize;
    let conv = StreamResampler::new(config.sample_rate)
        .map_err(|e| OpenError::Fatal(format!("rééchantillonneur : {e:#}")))?;

    // ~640 ms de marge à 10 ms par bloc ; au-delà, on compte les pertes au lieu de bloquer le callback.
    // Sous Linux, le serveur peut livrer d'un coup plusieurs secondes de retard.
    let (tx, rx) = bounded::<Chunk>(if cfg!(target_os = "linux") { 1024 } else { 64 });
    let (err_tx, err_rx) = unbounded::<cpal::Error>();
    let dropped = Arc::new(AtomicU64::new(0));

    #[cfg(target_os = "linux")]
    if let Some(nom) = source.strip_prefix("pulseaudio:") {
        let (nom, hz, d) = (nom.to_string(), config.sample_rate, dropped.clone());
        let stream = demarrer(move || pulse::Enregistrement::ouvrir(&nom, hz, tx, err_tx, d).map(Flux::Pulse), &host, &source)?;
        return Ok(MicStream { _stream: stream, rx, err_rx, conv, info, last_data: Instant::now(), dropped, fed_until: None, injected_until: None, entree });
    }

    let tampons = if cfg!(target_os = "linux") {
        vec![cpal::BufferSize::Fixed(config.sample_rate / 1000 * TAMPON_LINUX_MS), config.buffer_size]
    } else {
        vec![config.buffer_size]
    };
    use cpal::SampleFormat as F;
    let ouvrir = |tampon: cpal::BufferSize| {
        let config = cpal::StreamConfig { buffer_size: tampon, ..config.clone() };
        let (tx, err_tx, d) = (tx.clone(), err_tx.clone(), dropped.clone());
        Ok(match format {
            F::F32 => build::<f32>(&device, &config, channels, tx, err_tx, d),
            F::I16 => build::<i16>(&device, &config, channels, tx, err_tx, d),
            F::I32 => build::<i32>(&device, &config, channels, tx, err_tx, d),
            F::U16 => build::<u16>(&device, &config, channels, tx, err_tx, d),
            F::I8 => build::<i8>(&device, &config, channels, tx, err_tx, d),
            F::U8 => build::<u8>(&device, &config, channels, tx, err_tx, d),
            F::F64 => build::<f64>(&device, &config, channels, tx, err_tx, d),
            other => return Err(OpenError::Fatal(format!("format audio non pris en charge : {other}"))),
        })
    };
    let mut essai = ouvrir(tampons[0])?;
    for t in &tampons[1..] {
        if essai.is_err() {
            essai = ouvrir(*t)?;
        }
    }
    let flux = essai.map_err(|e| classify(&e, "ouverture du micro"))?;
    #[cfg(target_os = "linux")]
    let stream = demarrer(move || flux.play().map(|()| Flux::Cpal(flux)), &host, &source)?;
    #[cfg(not(target_os = "linux"))]
    let stream = demarrer(flux)?;

    Ok(MicStream {
        _stream: stream,
        rx,
        err_rx,
        conv,
        info,
        last_data: Instant::now(),
        dropped,
        fed_until: None,
        injected_until: None,
        entree,
    })
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    channels: usize,
    tx: Sender<Chunk>,
    err_tx: Sender<cpal::Error>,
    dropped: Arc<AtomicU64>,
) -> std::result::Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let channels = channels.max(1);
    device.build_input_stream::<T, _, _>(
        config.clone(),
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            // Callback temps réel : conversion + mixage mono, envoi non bloquant.
            let at = Instant::now();
            let mono: Vec<f32> = data
                .chunks_exact(channels)
                .map(|f| f.iter().map(|&s| cpal::Sample::to_sample::<f32>(s)).sum::<f32>() / channels as f32)
                .collect();
            if tx.try_send(Chunk { mono, at }).is_err() {
                dropped.fetch_add(1, Ordering::Relaxed);
            }
        },
        move |e| {
            let _ = err_tx.send(e);
        },
        Some(OPEN_TIMEOUT),
    )
}

// ======================================================================= tests

#[cfg(target_os = "linux")]
mod pulse;

#[cfg(all(test, target_os = "linux"))]
mod essais_linux;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moniteurs_et_greffons_hors_de_la_liste_des_micros() {
        for id in ["pulseaudio:bac.monitor", "pulseaudio:alsa_output.pci-0000_00_1f.3.analog-stereo.monitor", "coreaudio:com.cpal.LoopbackRecordAggregateDevice.12.0"] {
            assert!(rend_le_son_du_pc(id), "{id}");
        }
        for id in ["pulseaudio:alsa_input.usb-Blue.mono-fallback", "coreaudio:BuiltInMicrophoneDevice", "wasapi:{0.0.1.00000000}.{abc}", "wasapi:x.monitor"] {
            assert!(!rend_le_son_du_pc(id) && !greffon_alsa(id), "{id}");
        }
        for id in ["alsa:default", "alsa:plughw:CARD=PCH,DEV=0"] {
            assert!(!greffon_alsa(id), "{id}");
        }
        for id in ["alsa:null", "alsa:samplerate", "alsa:hw:CARD=PCH,DEV=0", "alsa:plughw:CARD=0,DEV=0", "alsa:sysdefault:CARD=PCH"] {
            assert!(greffon_alsa(id), "{id}");
        }
    }

    /// Mac : un casque à la fois entrée et sortie ferait enregistrer le micro à la place du son du PC.
    #[test]
    fn sortie_avec_micro_refusee_sur_mac_seulement() {
        assert!(refus_de_sortie(true, "Casque", || true).unwrap().contains("« Casque »"));
        assert_eq!(refus_de_sortie(true, "Haut-parleurs", || false), None);
        assert_eq!(refus_de_sortie(false, "Casque", || panic!("rien à demander ailleurs que sur Mac")), None);
    }

    /// Un refus est définitif partout ; une panne sans cause connue se retente sous Linux.
    #[test]
    fn pannes_a_retenter() {
        let e = |k| classify(&cpal::Error::with_message(k, "x"), "ouverture du micro");
        assert!(matches!(e(cpal::ErrorKind::PermissionDenied), OpenError::Fatal(m) if m == PRIVACY_MSG));
        assert!(matches!(e(cpal::ErrorKind::DeviceNotAvailable), OpenError::Unavailable(_)));
        assert_eq!(matches!(e(cpal::ErrorKind::BackendError), OpenError::Unavailable(_)), cfg!(target_os = "linux"));
    }

    #[test]
    fn piste_de_zeros_signalee_une_fois() {
        let t = Instant::now();
        let mut z = Zeros::new(t);
        z.entendre(&[0.0, -0.0]);
        assert!(!z.suspects(t + ZEROS_SUSPECTS / 2));
        assert!(z.suspects(t + ZEROS_SUSPECTS));
        assert!(!z.suspects(t + ZEROS_SUSPECTS * 2), "une seule fois");
        let mut z = Zeros::new(t);
        z.entendre(&[0.0, 1e-7]);
        z.entendre(&[0.0]);
        assert!(!z.suspects(t + ZEROS_SUSPECTS), "un vrai son est passé");
    }

    #[test]
    fn resample_keeps_duration() {
        let input: Vec<f32> = (0..44_100).map(|i| (i as f32 * 0.01).sin()).collect();
        let out = resample(&input, 44_100, 16_000).unwrap();
        assert_eq!(out.len(), 16_000);
    }

    #[test]
    fn downmix_averages_channels() {
        assert_eq!(downmix(&[1.0, 0.0, 0.5, 0.5, -1.0, 1.0], 2), vec![0.5, 0.5, 0.0]);
        assert_eq!(downmix(&[0.1, 0.2], 1), vec![0.1, 0.2]);
    }

    /// Le rééchantillonneur en flux, alimenté par blocs irréguliers, produit la bonne durée
    /// (à un bloc de 10 ms près, encore en tampon) et conserve le signal.
    #[test]
    fn stream_resampler_48k_and_44k() {
        for from in [48_000u32, 44_100] {
            let n = from as usize * 2; // 2 s
            let input: Vec<f32> = (0..n)
                .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / from as f32).sin() * 0.5)
                .collect();
            let mut rs = StreamResampler::new(from).unwrap();
            let mut out = Vec::new();
            let mut pos = 0;
            let mut k = 0;
            while pos < n {
                let len = [137usize, 480, 1000, 7][k % 4];
                let end = (pos + len).min(n);
                out.extend(rs.process(&input[pos..end]).unwrap());
                pos = end;
                k += 1;
            }
            let got = out.len() as f32;
            assert!((32_000.0 - got).abs() <= 16_000.0 * 0.011 + 1.0, "{from} Hz : {got} échantillons");
            // énergie conservée (sinus d'amplitude 0,5 → RMS ≈ 0,354), hors démarrage du filtre
            let tail = &out[2_000..];
            let rms = (tail.iter().map(|x| x * x).sum::<f32>() / tail.len() as f32).sqrt();
            assert!((rms - 0.3536).abs() < 0.01, "{from} Hz : RMS {rms}");
            assert!(rs.latency() < Duration::from_millis(40), "{from} Hz : latence {:?}", rs.latency());
        }
        // 16 kHz : passe-plat
        let mut rs = StreamResampler::new(16_000).unwrap();
        assert_eq!(rs.process(&[0.1, 0.2, 0.3]).unwrap(), vec![0.1, 0.2, 0.3]);
        assert_eq!(rs.latency(), Duration::ZERO);
    }

    #[test]
    fn wav_roundtrip() {
        let dir = std::env::temp_dir().join(format!("sooavoice-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("rt.wav");
        let sig: Vec<f32> = (0..1600).map(|i| (i as f32 / 100.0).sin() * 0.25).collect();
        write_wav_16k_mono(&p, &sig).unwrap();
        let back = load_wav_16k_mono(&p).unwrap();
        assert_eq!(back, sig);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(windows))]
    use crate::engine::models_dir;

    #[cfg(windows)]
    fn models_dir() -> PathBuf {
        PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA"))
            .join("Sooavoice")
            .join("models")
    }

    fn tts_files() -> Vec<PathBuf> {
        let tts = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join("tts");
        let mut files: Vec<_> = std::fs::read_dir(&tts)
            .expect("testdata/tts absent : lancer scripts/make-test-wavs.ps1")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "wav"))
            .collect();
        files.sort();
        files
    }

    /// Rejeu d'un WAV par le thread audio complet (Silero réel) : segments reçus, Started/Stopped émis.
    #[test]
    #[ignore = "nécessite ggml-silero-v6.2.0.bin et testdata/tts (hors dépôt)"]
    fn replay_wav_through_audio_thread() {
        whisper_rs::install_logging_hooks();
        // 3 phrases séparées par 0,8 s de silence, écrites dans un WAV temporaire hors dépôt
        let mut sig = vec![0.0f32; 8_000];
        for f in tts_files().iter().take(3) {
            sig.extend(load_wav_16k_mono(f).unwrap());
            sig.extend(std::iter::repeat_n(0.0, 12_800));
        }
        let dir = std::env::temp_dir().join(format!("sooavoice-replay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("replay.wav");
        write_wav_16k_mono(&wav, &sig).unwrap();

        let (seg_tx, seg_rx) = bounded(16);
        let (ev_tx, ev_rx) = unbounded();
        let (tap_tx, tap_rx) = unbounded();
        let h = AudioHandle::spawn(
            models_dir().join("ggml-silero-v6.2.0.bin"),
            VadSettings::default(),
            seg_tx,
            EventSink::detached(ev_tx),
            Some(tap_tx),
        )
        .unwrap();
        h.start(CaptureSource::WavFile { path: wav.clone(), realtime: false });
        let mut stopped = false;
        let mut started = false;
        let deadline = Instant::now() + Duration::from_secs(30);
        while !stopped && Instant::now() < deadline {
            if let Ok(AppEvent::Audio(ev)) = ev_rx.recv_timeout(Duration::from_millis(100)) {
                match ev {
                    AudioEvent::Started(_) => started = true,
                    AudioEvent::Stopped => stopped = true,
                    AudioEvent::Error(e) => panic!("erreur audio : {e}"),
                    _ => {}
                }
            }
        }
        h.shutdown();
        let segs: Vec<_> = seg_rx.try_iter().collect();
        let tapped: usize = tap_rx.try_iter().map(|v| v.len()).sum();
        let _ = std::fs::remove_dir_all(&dir);
        println!(
            "segments : {:?}",
            segs.iter().map(|s| format!("{:.2} s", s.samples.len() as f32 / 16_000.0)).collect::<Vec<_>>()
        );
        assert!(started && stopped);
        assert_eq!(segs.len(), 3);
        assert_eq!(tapped, sig.len() + REPLAY_TAIL_SILENCE);
    }

    /// Puissance d'une fréquence dans un signal (algorithme de Goertzel), normalisée.
    fn goertzel(x: &[f32], freq: f32) -> f32 {
        let w = 2.0 * std::f32::consts::PI * freq / SAMPLE_RATE as f32;
        let c = 2.0 * w.cos();
        let (mut s1, mut s2) = (0.0f32, 0.0f32);
        for &v in x {
            let s0 = v + c * s1 - s2;
            s2 = s1;
            s1 = s0;
        }
        (s1 * s1 + s2 * s2 - c * s1 * s2) / (x.len().max(1) as f32).powi(2)
    }

    #[test]
    fn goertzel_trouve_la_frequence() {
        let tone: Vec<f32> = (0..16_000).map(|i| (2.0 * std::f32::consts::PI * 1234.0 * i as f32 / 16_000.0).sin() * 0.02).collect();
        assert!(goertzel(&tone, 1234.0) > 100.0 * goertzel(&tone, 700.0));
    }

    /// Capture du son de l'ordinateur (loopback WASAPI de la sortie par défaut) : joue 1,2 s d'un
    /// son de 1 234 Hz TRÈS FAIBLE (−34 dBFS) et vérifie qu'il est capté, puis que la capture
    /// continue (silence injecté) quand rien ne joue. Rien n'est écrit.
    /// À lancer dans la session de l'utilisateur :
    /// scripts\test-interactive.ps1 -Filter audio::tests::loopback -IncludeIgnored -NoCapture
    #[cfg(windows)]
    #[test]
    #[ignore = "joue un son discret sur la sortie par défaut"]
    fn loopback_capte_un_son_joue() {
        use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC};
        whisper_rs::install_logging_hooks();
        let (seg_tx, _seg_rx) = bounded(16);
        let (ev_tx, ev_rx) = unbounded();
        let (tt_tx, tt_rx) = unbounded::<TapChunk>();
        let h = AudioHandle::spawn_with(
            models_dir().join("ggml-silero-v6.2.0.bin"),
            VadSettings::default(),
            seg_tx,
            EventSink::detached(ev_tx),
            None,
            AudioOptions { origin: AudioOrigin::Loopback, meeting: true, timeline_tap: Some(tt_tx), wrap: AppEvent::Audio, apercu: None },
        )
        .unwrap();
        h.start(CaptureSource::Loopback(None));
        std::thread::sleep(Duration::from_millis(1500));
        let t_play = Instant::now();
        // WAV 48 kHz mono 16 bits en mémoire : 1,2 s de 1 234 Hz à 2 % de la pleine échelle.
        let sr = 48_000u32;
        let n = (sr as f32 * 1.2) as usize;
        let mut wav: Vec<u8> = Vec::new();
        let data_len = (n * 2) as u32;
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&sr.to_le_bytes());
        wav.extend_from_slice(&(sr * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..n {
            let fade = ((i.min(n - i)) as f32 / 480.0).min(1.0);
            let v = (2.0 * std::f32::consts::PI * 1234.0 * i as f32 / sr as f32).sin() * 0.02 * fade;
            wav.extend_from_slice(&((v * 32767.0) as i16).to_le_bytes());
        }
        // SAFETY : tampon valide pendant la lecture synchrone.
        let played = unsafe { PlaySoundW(windows::core::PCWSTR(wav.as_ptr() as *const u16), None, SND_MEMORY | SND_SYNC | SND_NODEFAULT) }.as_bool();
        let t_end = Instant::now();
        std::thread::sleep(Duration::from_millis(1500));
        h.stop();
        std::thread::sleep(Duration::from_millis(300));
        h.shutdown();
        let events: Vec<_> = ev_rx.try_iter().collect();
        for e in &events {
            if let AppEvent::Audio(AudioEvent::Started(i)) = e {
                println!("sortie capturée : {}", i.name);
            }
        }
        assert!(played, "PlaySound a échoué");
        assert!(events.iter().any(|e| matches!(e, AppEvent::Audio(AudioEvent::Started(_)))), "{events:?}");
        let chunks: Vec<TapChunk> = tt_rx.try_iter().collect();
        let total: usize = chunks.iter().map(|c| c.samples.len()).sum();
        // Audio pendant la lecture (bornes élargies de 100 ms) et avant la lecture.
        let mut during = Vec::new();
        let mut before = Vec::new();
        for c in &chunks {
            let dur = Duration::from_secs_f64(c.samples.len() as f64 / SAMPLE_RATE as f64);
            let start = c.end_at.checked_sub(dur).unwrap_or(c.end_at);
            if start + Duration::from_millis(100) >= t_play && c.end_at <= t_end + Duration::from_millis(300) {
                during.extend_from_slice(&c.samples);
            } else if c.end_at < t_play {
                before.extend_from_slice(&c.samples);
            }
        }
        let p_during = goertzel(&during, 1234.0);
        let p_before = goertzel(&before, 1234.0);
        let rms = (during.iter().map(|x| x * x).sum::<f32>() / during.len().max(1) as f32).sqrt();
        println!(
            "capté : {:.2} s au total ({} blocs) | pendant la lecture : {:.2} s, RMS {rms:.4}, 1234 Hz {p_during:.3e} | avant : {p_before:.3e}",
            total as f32 / 16_000.0,
            chunks.len(),
            during.len() as f32 / 16_000.0
        );
        assert!(during.len() > 16_000, "trop peu d'audio capté pendant la lecture");
        assert!(p_during > 1e-6 && p_during > 20.0 * p_before.max(1e-12), "son de 1 234 Hz non capté");
        // Timeline continue (silence injecté quand rien ne joue) : ≥ 80 % du temps écoulé.
        assert!(total as f32 / 16_000.0 > 0.8 * 4.2, "capture discontinue : {:.2} s", total as f32 / 16_000.0);
    }

    /// Ouvre le micro par défaut 3 s : vérifie que le flux démarre, que l'audio arrive, et qu'il se ferme.
    /// L'audio n'est ni conservé ni écrit.
    #[test]
    #[ignore = "nécessite un micro ; ouvre le micro par défaut 3 s"]
    fn microphone_opens_and_streams() {
        whisper_rs::install_logging_hooks();
        let devs = list_input_devices().unwrap();
        for d in &devs {
            println!("micro : {} {}", d.name, if d.is_default { "(défaut)" } else { "" });
        }
        let (seg_tx, _seg_rx) = bounded(16);
        let (ev_tx, ev_rx) = unbounded();
        let (tap_tx, tap_rx) = unbounded();
        let h = AudioHandle::spawn(
            models_dir().join("ggml-silero-v6.2.0.bin"),
            VadSettings::default(),
            seg_tx,
            EventSink::detached(ev_tx),
            Some(tap_tx),
        )
        .unwrap();
        h.start(CaptureSource::Microphone(None));
        std::thread::sleep(Duration::from_secs(3));
        h.stop();
        std::thread::sleep(Duration::from_millis(300));
        h.shutdown();
        let events: Vec<_> = ev_rx.try_iter().collect();
        println!("événements : {events:?}");
        let tapped: usize = tap_rx.try_iter().map(|v| v.len()).sum();
        println!("audio 16 kHz reçu : {:.2} s", tapped as f32 / 16_000.0);
        assert!(events.iter().any(|e| matches!(e, AppEvent::Audio(AudioEvent::Started(_)))));
        assert!(events.iter().any(|e| matches!(e, AppEvent::Audio(AudioEvent::Stopped))));
        assert!(tapped > 16_000 * 2, "trop peu d'audio reçu");
    }
}

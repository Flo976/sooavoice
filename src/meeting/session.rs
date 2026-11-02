//! Réunion en cours dans l'appli : deux captures (micro = moi, son de l'ordinateur = les autres),
//! enregistrement temporaire, étiquetage en direct des intervenants, puis passe finale sur le
//! thread moteur (modèle déjà chargé). Pas d'interface ici : l'App pilote la fenêtre.

use super::final_pass::{self, FinalInput, FinalOutput, PieceTranscriber, Progress};
use super::live::{LiveLabel, LiveLabeler};
use super::recorder::{Recorded, RecorderHandle, Track};
use super::voiceprint::Voiceprint;
use crate::audio::{AudioHandle, AudioOptions};
use crate::engine::{EngineJob, JobSender};
use crate::types::*;
use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::{Sender, bounded, unbounded};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Ce qu'il faut pour lancer une réunion.
pub struct StartCtx {
    pub vad_model: PathBuf,
    pub vad: VadSettings,
    pub mic_device: Option<DeviceId>,
    /// File des segments du moteur (la même que la dictée, suspendue pendant la réunion).
    pub segments: Sender<SpeechSegment>,
    pub sink: EventSink,
    pub settings: MeetingSettings,
    pub models_dir: PathBuf,
    pub prints: Vec<Voiceprint>,
}

/// Réunion en cours (enregistrement ou pause).
pub struct LiveSession {
    pub title: String,
    pub start_wall: chrono::DateTime<chrono::Local>,
    /// Début de la pause en cours.
    pub paused: Option<(Instant, chrono::DateTime<chrono::Local>)>,
    mic: Option<AudioHandle>,
    sys: Option<AudioHandle>,
    mic_device: Option<DeviceId>,
    recorder: Option<RecorderHandle>,
    pub labels: Arc<Mutex<HashMap<u64, LiveLabel>>>,
    forwarder: Option<std::thread::JoinHandle<()>>,
}

fn wrap_mic(e: AudioEvent) -> AppEvent {
    AppEvent::MeetingAudio(AudioOrigin::Microphone, e)
}

fn wrap_sys(e: AudioEvent) -> AppEvent {
    AppEvent::MeetingAudio(AudioOrigin::Loopback, e)
}

impl LiveSession {
    pub fn start(ctx: StartCtx, title: String) -> Result<Self> {
        let started = Instant::now();
        let recorder = RecorderHandle::spawn(started).context("enregistrement temporaire")?;
        // Piste « les autres » : étiquetage en direct (empreinte + regroupement) avant le moteur.
        let (sys_tx, sys_rx) = bounded::<SpeechSegment>(16);
        let labels: Arc<Mutex<HashMap<u64, LiveLabel>>> = Arc::default();
        let fwd = {
            let labels = labels.clone();
            let out = ctx.segments.clone();
            let ms = ctx.settings.clone();
            let models_dir = ctx.models_dir.clone();
            let prints = ctx.prints.clone();
            std::thread::Builder::new()
                .name("sv-reunion-etiq".into())
                .spawn(move || {
                    let model = if ms.embedding_model.is_absolute() { ms.embedding_model.clone() } else { models_dir.join(&ms.embedding_model) };
                    let embedder = match super::diarize::Embedder::load(&model, 2) {
                        Ok(e) => Some(e),
                        Err(e) => {
                            tracing::warn!("intervenants en direct indisponibles : {e:#}");
                            None
                        }
                    };
                    let mut labeler = LiveLabeler::new(embedder, ms.live_threshold, prints, ms.voiceprint_threshold);
                    for seg in sys_rx {
                        let l = labeler.label(&seg.samples);
                        if let Ok(mut m) = labels.lock() {
                            m.insert(seg.id, l);
                        }
                        if out.send(seg).is_err() {
                            break;
                        }
                    }
                })
                .context("création du thread d'étiquetage")?
        };
        let mic = AudioHandle::spawn_with(
            ctx.vad_model.clone(),
            ctx.vad.clone(),
            ctx.segments.clone(),
            ctx.sink.clone(),
            None,
            AudioOptions { origin: AudioOrigin::Microphone, meeting: true, timeline_tap: Some(recorder.track_sender(Track::Mic)), wrap: wrap_mic },
        )?;
        let sys = AudioHandle::spawn_with(
            ctx.vad_model,
            ctx.vad,
            sys_tx,
            ctx.sink,
            None,
            AudioOptions { origin: AudioOrigin::Loopback, meeting: true, timeline_tap: Some(recorder.track_sender(Track::Sys)), wrap: wrap_sys },
        )?;
        mic.start(CaptureSource::Microphone(ctx.mic_device.clone()));
        sys.start(CaptureSource::Loopback(None));
        tracing::info!("réunion démarrée (micro + son de l'ordinateur)");
        Ok(Self {
            title,
            start_wall: chrono::Local::now(),
            paused: None,
            mic: Some(mic),
            sys: Some(sys),
            mic_device: ctx.mic_device,
            recorder: Some(recorder),
            labels,
            forwarder: Some(fwd),
        })
    }

    pub fn is_paused(&self) -> bool {
        self.paused.is_some()
    }

    /// Pause : captures fermées (rien n'est enregistré ni transcrit).
    pub fn pause(&mut self) {
        if self.paused.is_some() {
            return;
        }
        let now = Instant::now();
        for a in [&self.mic, &self.sys].into_iter().flatten() {
            a.stop();
        }
        if let Some(r) = &self.recorder {
            r.pause(now);
        }
        self.paused = Some((now, chrono::Local::now()));
        tracing::info!("réunion en pause");
    }

    pub fn resume(&mut self) {
        if self.paused.take().is_none() {
            return;
        }
        if let Some(r) = &self.recorder {
            r.resume(Instant::now());
        }
        if let Some(m) = &self.mic {
            m.start(CaptureSource::Microphone(self.mic_device.clone()));
        }
        if let Some(s) = &self.sys {
            s.start(CaptureSource::Loopback(None));
        }
        tracing::info!("réunion reprise");
    }

    /// Arrêt : captures fermées, fichiers temporaires terminés. Une pause en cours compte comme
    /// pause (marquée jusqu'à l'arrêt).
    pub fn stop(mut self) -> Result<(Recorded, chrono::DateTime<chrono::Local>)> {
        let end = chrono::Local::now();
        if let (Some(_), Some(r)) = (self.paused.take(), &self.recorder) {
            r.resume(Instant::now());
        }
        for a in [self.mic.take(), self.sys.take()].into_iter().flatten() {
            a.stop();
            a.shutdown();
        }
        if let Some(f) = self.forwarder.take() {
            let _ = f.join();
        }
        let rec = self.recorder.take().ok_or_else(|| anyhow!("enregistrement absent"))?.finish()?;
        tracing::info!(secondes = format!("{:.0}", rec.seconds), "réunion arrêtée");
        Ok((rec, end))
    }
}

impl Drop for LiveSession {
    fn drop(&mut self) {
        for a in [self.mic.take(), self.sys.take()].into_iter().flatten() {
            a.stop();
            a.shutdown();
        }
        if let Some(r) = self.recorder.take() {
            if let Ok(rec) = r.finish() {
                super::recorder::delete_recording(&rec.dir);
            }
        }
    }
}

// ======================================================================= passe finale

/// Transcription des morceaux par le thread moteur (modèle déjà chargé).
pub struct EngineAsr {
    pub jobs: JobSender,
    pub beam: Option<i32>,
    label: String,
}

impl EngineAsr {
    pub fn new(jobs: JobSender, beam: Option<i32>) -> Self {
        Self { jobs, beam, label: String::new() }
    }
}

enum JobMsg {
    Progress(usize),
    Done(Result<Vec<Option<String>>>, String),
}

impl PieceTranscriber for EngineAsr {
    fn transcribe_all(&mut self, pieces: Vec<Vec<f32>>, progress: &mut dyn FnMut(usize)) -> Result<Vec<Option<String>>> {
        let (tx, rx) = unbounded::<JobMsg>();
        let beam = self.beam;
        let job: EngineJob = Box::new(move |piece, label| {
            let mut out = Vec::with_capacity(pieces.len());
            let mut err = None;
            for (i, p) in pieces.iter().enumerate() {
                match piece(p, beam) {
                    Ok(t) => out.push(t),
                    Err(e) => {
                        err = Some(e);
                        break;
                    }
                }
                let _ = tx.send(JobMsg::Progress(i + 1));
            }
            let _ = tx.send(JobMsg::Done(err.map_or(Ok(out), Err), label));
        });
        if !self.jobs.submit(job) {
            bail!("moteur de transcription arrêté");
        }
        for m in rx {
            match m {
                JobMsg::Progress(n) => progress(n),
                JobMsg::Done(r, label) => {
                    self.label = label;
                    return r;
                }
            }
        }
        bail!("moteur de transcription arrêté pendant la passe finale")
    }

    fn describe(&self) -> String {
        format!("ggml-large-v3-turbo / {}", self.label)
    }
}

/// Résultat complet de la passe finale (transporté vers l'App).
pub struct Finished {
    pub out: FinalOutput,
    pub recorded: Recorded,
}

/// Lance la passe finale dans le thread « sv-reunion-fin » ; le résultat arrive en
/// `AppEvent::MeetingFinal`, l'avancement en `AppEvent::MeetingProgress`.
#[allow(clippy::too_many_arguments)]
pub fn spawn_final_pass(
    recorded: Recorded,
    title: String,
    start: chrono::DateTime<chrono::Local>,
    end: chrono::DateTime<chrono::Local>,
    settings: final_pass::FinalSettings,
    prints: Vec<Voiceprint>,
    mut asr: EngineAsr,
    sink: EventSink,
) {
    let r = std::thread::Builder::new().name("sv-reunion-fin".into()).spawn(move || {
        let res = (|| -> Result<FinalOutput> {
            let mic = crate::audio::load_wav_16k_mono(&recorded.mic)?;
            let sys = crate::audio::load_wav_16k_mono(&recorded.sys)?;
            let input = FinalInput {
                mic,
                sys,
                timeline: recorded.timeline.clone(),
                title,
                start: start.fixed_offset(),
                end: end.fixed_offset(),
            };
            let s2 = sink.clone();
            final_pass::run(&input, &settings, &prints, &mut asr, &mut |p: Progress| s2.send(AppEvent::MeetingProgress(p.label())))
        })();
        let ev = match res {
            Ok(out) => Ok(Opaque(Arc::new(Mutex::new(Some(Finished { out, recorded }))))),
            Err(e) => {
                tracing::error!("passe finale de la réunion : {e:#}");
                Err(format!("{e:#}"))
            }
        };
        sink.send(AppEvent::MeetingFinal(ev));
    });
    if let Err(e) = r {
        tracing::error!("thread de passe finale : {e}");
    }
}

/// Récupère le résultat transporté par `AppEvent::MeetingFinal`.
pub fn take_finished(o: &Opaque) -> Option<Finished> {
    o.0.downcast_ref::<Mutex<Option<Finished>>>()?.lock().ok()?.take()
}

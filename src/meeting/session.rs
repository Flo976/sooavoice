//! Réunion en cours dans l'appli : deux captures (micro = moi, son de l'ordinateur = les autres),
//! enregistrement temporaire, étiquetage en direct des intervenants, puis passe finale sur le
//! thread moteur (modèle déjà chargé). Pas d'interface ici : l'App pilote la fenêtre.

use super::final_pass::{self, FinalInput, FinalOutput, PieceTranscriber, Progress};
use super::live::{LiveLabel, LiveLabeler};
use super::recorder::{self, Fiche, Recorded, RecorderHandle, Track};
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

/// Lit les voix mémorisées, sur le fil qui s'en sert : un trousseau fermé peut attendre son mot de passe.
pub type Voix = Box<dyn FnOnce() -> Vec<Voiceprint> + Send>;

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
    pub prints: Voix,
    /// Sources (micro, système) imposées : rejeu de fichiers pour les essais. None = micro et
    /// sortie audio par défaut.
    pub sources: Option<(CaptureSource, CaptureSource)>,
}

/// Réunion en cours (enregistrement ou pause).
pub struct LiveSession {
    pub title: String,
    pub start_wall: chrono::DateTime<chrono::Local>,
    /// Début de la pause en cours.
    pub paused: Option<(Instant, chrono::DateTime<chrono::Local>)>,
    mic: Option<AudioHandle>,
    sys: Option<AudioHandle>,
    sources: (CaptureSource, CaptureSource),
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
        let start_wall = chrono::Local::now();
        let personnes = (ctx.settings.remote_speakers > 0).then_some(ctx.settings.remote_speakers as usize);
        let fiche = Fiche { titre: title.clone(), debut: start_wall, personnes };
        let recorder = RecorderHandle::spawn(started, &fiche).context("enregistrement temporaire")?;
        // Piste « les autres » : étiquetage en direct (empreinte + regroupement) avant le moteur.
        let (sys_tx, sys_rx) = bounded::<SpeechSegment>(16);
        let labels: Arc<Mutex<HashMap<u64, LiveLabel>>> = Arc::default();
        let fwd = {
            let labels = labels.clone();
            let out = ctx.segments.clone();
            let ms = ctx.settings.clone();
            let models_dir = ctx.models_dir.clone();
            let prints = ctx.prints;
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
                    let mut labeler = LiveLabeler::new(embedder, ms.live_threshold, prints(), ms.voiceprint_threshold);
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
            AudioOptions { origin: AudioOrigin::Microphone, meeting: true, timeline_tap: Some(recorder.track_sender(Track::Mic)), wrap: wrap_mic, apercu: None },
        )?;
        let sys = AudioHandle::spawn_with(
            ctx.vad_model,
            ctx.vad,
            sys_tx,
            ctx.sink,
            None,
            AudioOptions { origin: AudioOrigin::Loopback, meeting: true, timeline_tap: Some(recorder.track_sender(Track::Sys)), wrap: wrap_sys, apercu: None },
        )?;
        let sources = ctx.sources.unwrap_or((CaptureSource::Microphone(ctx.mic_device), CaptureSource::Loopback(None)));
        mic.start(sources.0.clone());
        sys.start(sources.1.clone());
        tracing::info!("réunion démarrée (micro + son de l'ordinateur)");
        Ok(Self {
            title,
            start_wall,
            paused: None,
            mic: Some(mic),
            sys: Some(sys),
            sources,
            recorder: Some(recorder),
            labels,
            forwarder: Some(fwd),
        })
    }

    /// Titre ou nombre de personnes changé : la fiche suit, pour une reprise après un arrêt brutal.
    pub fn noter(&self, personnes: Option<usize>) {
        if let Some(r) = &self.recorder {
            recorder::ecrire_fiche(r.dir(), &Fiche { titre: self.title.clone(), debut: self.start_wall, personnes });
        }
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
            m.start(self.sources.0.clone());
        }
        if let Some(s) = &self.sys {
            s.start(self.sources.1.clone());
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
            crate::audio::attendre_fin(f);
        }
        let rec = self.recorder.take().ok_or_else(|| anyhow!("enregistrement absent"))?.finish()?;
        tracing::info!(secondes = format!("{:.0}", rec.seconds), "réunion arrêtée");
        Ok((rec, end))
    }
}

/// Quittée sans être arrêtée (Sooavoice ou Windows se ferme) : le son est gardé, à reprendre.
impl Drop for LiveSession {
    fn drop(&mut self) {
        for a in [self.mic.take(), self.sys.take()].into_iter().flatten() {
            a.stop();
            a.shutdown();
        }
        if let Some(r) = self.recorder.take() {
            let _ = r.finish();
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
        self.label.clone()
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
    prints: Voix,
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
            final_pass::run(&input, &settings, &prints(), &mut asr, &mut |p: Progress| s2.send(AppEvent::MeetingProgress(p.label())))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::EngineHandle;

    /// Chaîne de l'appli de bout en bout, sans micro ni sortie audio : les deux pistes de la
    /// réunion synthétique n° 2 (scripts\make-reunion-tts.ps1 -Dialogue 2) sont rejouées AU
    /// RYTHME RÉEL par deux threads audio « réunion » → étiquetage en direct → moteur (GPU) →
    /// routage des phrases réunion ; puis enregistrement temporaire, passe finale par une tâche
    /// du thread moteur, mesures. ~2 min 30.
    #[test]
    #[ignore = "nécessite les modèles et testdata/reunion-out/2 (hors dépôt) ; ~2 min 30"]
    fn reunion_rejouee_par_la_chaine_de_l_appli() {
        whisper_rs::install_logging_hooks();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join("reunion-out").join("2");
        let cfg = crate::config::Config::default();
        let models = crate::config::models_dir().unwrap();
        let (tx, rx) = unbounded();
        let sink = EventSink::detached(tx);
        let (seg_tx, seg_rx) = bounded::<SpeechSegment>(16);
        let (tr_tx, tr_rx) = unbounded::<Transcript>();
        let engine = EngineHandle::spawn(cfg.engine.clone(), models.clone(), Arc::new(VocabSnapshot::default()), seg_rx, tr_tx, sink.clone()).unwrap();
        // Sortie : comme `app::deliver` pour les phrases de réunion (jamais tapées).
        let s2 = sink.clone();
        let out = std::thread::spawn(move || {
            let mut other = 0;
            for t in tr_rx {
                if t.meeting { s2.send(AppEvent::MeetingLive(t)) } else { other += 1 }
            }
            other
        });
        let vad_model = models.join(&cfg.engine.vad_model);
        let ctx = StartCtx {
            vad_model: vad_model.clone(),
            vad: cfg.vad.clone(),
            mic_device: None,
            segments: seg_tx.clone(),
            sink: sink.clone(),
            settings: cfg.meeting.clone(),
            models_dir: models.clone(),
            prints: Box::new(Vec::new),
            sources: Some((
                CaptureSource::WavFile { path: dir.join("micro.wav"), realtime: true },
                CaptureSource::WavFile { path: dir.join("systeme.wav"), realtime: true },
            )),
        };
        let start = chrono::Local::now();
        let live = LiveSession::start(ctx, "Essai".into()).unwrap();
        // Fin des deux rejeux.
        let mut stopped = 0;
        let mut lives: Vec<(AudioOrigin, String, Option<LiveLabel>)> = Vec::new();
        let deadline = Instant::now() + std::time::Duration::from_secs(400);
        while stopped < 2 && Instant::now() < deadline {
            match rx.recv_timeout(std::time::Duration::from_millis(200)) {
                Ok(AppEvent::MeetingAudio(_, AudioEvent::Stopped)) => stopped += 1,
                Ok(AppEvent::MeetingAudio(o, AudioEvent::Error(e))) => panic!("audio {o:?} : {e}"),
                Ok(AppEvent::MeetingLive(t)) => {
                    let l = live.labels.lock().unwrap().get(&t.segment_id).cloned();
                    lives.push((t.origin, t.text, l));
                }
                _ => {}
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(3));
        while let Ok(ev) = rx.try_recv() {
            if let AppEvent::MeetingLive(t) = ev {
                let l = live.labels.lock().unwrap().get(&t.segment_id).cloned();
                lives.push((t.origin, t.text, l));
            }
        }
        let (rec, end) = live.stop().unwrap();
        let mic_n = lives.iter().filter(|l| l.0 == AudioOrigin::Microphone).count();
        let sys_labels: std::collections::BTreeSet<usize> = lives.iter().filter_map(|l| l.2.as_ref().map(|x| x.index)).collect();
        println!("direct : {} phrases ({} micro), intervenants provisoires {:?}, enregistré {:.1} s", lives.len(), mic_n, sys_labels, rec.seconds);
        for (o, t, l) in lives.iter().take(6) {
            println!("  {:?} {:?} {}", o, l.as_ref().map(|l| l.display()), t);
        }
        assert!(mic_n >= 5 && lives.len() >= 15, "trop peu de phrases en direct");
        assert!(sys_labels.len() >= 2, "un seul intervenant provisoire");
        assert!(rec.seconds > 120.0, "enregistrement trop court : {:.1} s", rec.seconds);
        // Passe finale par une tâche du thread moteur (comme dans l'appli).
        let settings = crate::meeting::final_settings(&cfg.meeting, &models, vad_model);
        let rec_dir = rec.dir.clone();
        spawn_final_pass(rec, "Essai".into(), start, end, settings, Box::new(Vec::new), EngineAsr::new(engine.job_sender(), None), sink.clone());
        let fin = loop {
            match rx.recv_timeout(std::time::Duration::from_secs(120)).expect("passe finale trop longue") {
                AppEvent::MeetingFinal(Ok(o)) => break take_finished(&o).unwrap(),
                AppEvent::MeetingFinal(Err(e)) => panic!("passe finale : {e}"),
                _ => {}
            }
        };
        drop(seg_tx);
        engine.shutdown();
        let other = out.join().unwrap();
        assert_eq!(other, 0, "des phrases de réunion seraient passées par la frappe");
        let reference: crate::meeting::eval::Reference = serde_json::from_str(&std::fs::read_to_string(dir.join("reference.json")).unwrap()).unwrap();
        let s = crate::meeting::eval::score(&fin.out.doc, &reference);
        println!(
            "passe finale {:.1} s | WER {:.2} % | bon intervenant {:.1} % | couverture {:.1} % | {}",
            fin.out.timings.total.as_secs_f64(),
            s.wer * 100.0,
            s.attribution * 100.0,
            s.coverage * 100.0,
            fin.out.doc.generator.asr_model
        );
        super::super::recorder::delete_recording(&rec_dir);
        assert!(!rec_dir.exists(), "audio temporaire non supprimé");
        // 83,9 % mesurés (docs/MESURES.md, « Qui parle ») : deux voix proches, 17 et 19 s de parole.
        assert!(s.attribution > 0.8, "attribution {:.1} %", s.attribution * 100.0);
        // La voix anglaise (Zira) tire le WER vers le haut ; borne large.
        assert!(s.wer < 0.25, "WER {:.1} %", s.wer * 100.0);
    }

    /// Réunion coupée par un arrêt brutal, puis reprise : l'enregistreur n'est jamais terminé, le
    /// compte rendu est fait à partir de ce qui est sur le disque, avec le bon texte.
    #[test]
    #[ignore = "nécessite les modèles et testdata/reunion-out/2 (hors dépôt)"]
    fn compte_rendu_d_une_reunion_interrompue() {
        use crate::audio::TapChunk;
        use std::time::Duration;
        whisper_rs::install_logging_hooks();
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join("reunion-out").join("2");
        let cfg = crate::config::Config::default();
        let models = crate::config::models_dir().unwrap();
        let root = std::env::temp_dir().join(format!("sooavoice-reprise-complete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let t0 = Instant::now();
        let fiche = Fiche { titre: "Essai".into(), debut: chrono::Local::now(), personnes: None };
        let h = RecorderHandle::spawn_dans(&root, t0, &fiche).unwrap();
        for (piste, f) in [(Track::Mic, "micro.wav"), (Track::Sys, "systeme.wav")] {
            let son = crate::audio::load_wav_16k_mono(&source.join(f)).unwrap();
            let tx = h.track_sender(piste);
            for (i, c) in son.chunks(1600).enumerate() {
                let fin = Duration::from_secs_f64((i * 1600 + c.len()) as f64 / SAMPLE_RATE as f64);
                tx.send(TapChunk { end_at: t0 + fin, samples: c.to_vec() }).unwrap();
            }
        }
        std::thread::sleep(Duration::from_millis(2500));
        h.track_sender(Track::Mic).send(TapChunk { end_at: t0, samples: Vec::new() }).unwrap();
        h.track_sender(Track::Mic).send(TapChunk { end_at: t0, samples: Vec::new() }).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        std::mem::forget(h);

        let i = recorder::interrompues_dans(&root).pop().expect("réunion retrouvée");
        assert!(i.recorded.seconds > 120.0, "{:.1} s", i.recorded.seconds);
        let (tx, rx) = unbounded();
        let sink = EventSink::detached(tx);
        let (_seg_tx, seg_rx) = bounded::<SpeechSegment>(16);
        let (tr_tx, _tr_rx) = unbounded::<Transcript>();
        let engine = EngineHandle::spawn(cfg.engine.clone(), models.clone(), Arc::new(VocabSnapshot::default()), seg_rx, tr_tx, sink.clone()).unwrap();
        let vad = if cfg.engine.vad_model.is_absolute() { cfg.engine.vad_model.clone() } else { models.join(&cfg.engine.vad_model) };
        let settings = crate::meeting::final_settings(&cfg.meeting, &models, vad);
        let reference: crate::meeting::eval::Reference = serde_json::from_str(&std::fs::read_to_string(source.join("reference.json")).unwrap()).unwrap();
        let noter = |nom: &str, rec: Recorded| {
            spawn_final_pass(rec, i.fiche.titre.clone(), i.fiche.debut, i.fin(), settings.clone(), Box::new(Vec::new), EngineAsr::new(engine.job_sender(), None), sink.clone());
            let fin = loop {
                match rx.recv_timeout(Duration::from_secs(120)).expect("passe finale trop longue") {
                    AppEvent::MeetingFinal(Ok(o)) => break take_finished(&o).unwrap(),
                    AppEvent::MeetingFinal(Err(e)) => panic!("passe finale : {e}"),
                    _ => {}
                }
            };
            let s = crate::meeting::eval::score(&fin.out.doc, &reference);
            println!("{nom} : WER {:.2} % | bon intervenant {:.1} % | couverture {:.1} %", s.wer * 100.0, s.attribution * 100.0, s.coverage * 100.0);
            s
        };
        let reprise = noter("reprise", i.recorded.clone());
        // Témoin : les mêmes pistes, entières, sans arrêt brutal.
        let temoin = noter("témoin", Recorded { mic: source.join("micro.wav"), sys: source.join("systeme.wav"), ..i.recorded.clone() });
        engine.shutdown();
        let _ = std::fs::remove_dir_all(&root);
        assert!(reprise.wer < 0.25 && reprise.wer <= temoin.wer + 0.03, "texte moins bon qu'une réunion normale");
        assert!(reprise.attribution >= temoin.attribution - 0.05, "voix moins bien attribuées qu'une réunion normale");
        assert!(reprise.coverage >= temoin.coverage - 0.02, "du son manque");
    }
}

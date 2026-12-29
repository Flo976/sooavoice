//! Enregistrement TEMPORAIRE des deux pistes de la réunion (pour la passe finale et l'écoute
//! d'extraits), dans `%LOCALAPPDATA%\Sooavoice\reunion-temp\<horodatage>\` : `micro.wav` et
//! `systeme.wav`, 16 kHz mono 16 bits. Supprimé après le nommage.
//!
//! Arrêt brutal : rien n'est perdu. Une fiche (`reunion.json` : titre, début, personnes ; `pauses.json`)
//! accompagne le son, dont les fichiers sont remis en ordre toutes les 2 s. La fiche veut dire « compte
//! rendu pas encore écrit » : au démarrage suivant, [`interrompues`] retrouve la réunion.
//!
//! Alignement : chaque bloc arrive avec l'instant de capture de son dernier échantillon ; il est
//! placé à cette position sur l'horloge de la réunion (silence ajouté si la piste est en retard,
//! par exemple quand rien ne joue sur la sortie audio). Les pauses ne sont pas enregistrées :
//! elles sont notées dans une [`Timeline`] pour remettre les heures d'horloge à la fin.

use super::doc::{Timeline, TrackPause};
use crate::audio::TapChunk;
use crate::types::SAMPLE_RATE;
use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const MIC_FILE: &str = "micro.wav";
pub const SYS_FILE: &str = "systeme.wav";
const TEMP_DIR: &str = "reunion-temp";
const FICHE: &str = "reunion.json";
const PAUSES: &str = "pauses.json";
/// Au plus ce qui manque de son après un arrêt brutal.
const REMISE_EN_ORDRE: Duration = Duration::from_secs(2);
/// En dessous (secondes), une réunion interrompue ne vaut pas un compte rendu.
const MIN_REPRISE_S: f64 = 5.0;
/// Son d'une réunion interrompue jamais reprise.
const GARDE: Duration = Duration::from_secs(7 * 24 * 3600);
/// Retard toléré avant d'ajouter du silence pour réaligner une piste (60 ms).
const REALIGN_SAMPLES: u64 = SAMPLE_RATE as u64 * 6 / 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Track {
    Mic,
    Sys,
}

enum Msg {
    Pause(Instant),
    Resume(Instant),
    Finish(Sender<Result<Recorded>>),
}

/// Résultat de l'enregistrement.
#[derive(Debug, Clone, PartialEq)]
pub struct Recorded {
    pub dir: PathBuf,
    pub mic: PathBuf,
    pub sys: PathBuf,
    pub timeline: Timeline,
    pub seconds: f64,
}

/// Dossier racine des enregistrements temporaires.
pub fn temp_root() -> Result<PathBuf> {
    Ok(crate::config::local_data_dir()?.join(TEMP_DIR))
}

/// Ce qu'il faut savoir d'une réunion pour en faire le compte rendu plus tard.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Fiche {
    pub titre: String,
    pub debut: chrono::DateTime<chrono::Local>,
    /// Personnes à distance annoncées (None = automatique).
    pub personnes: Option<usize>,
}

/// Écrit un fichier d'un coup : un arrêt brutal laisse l'ancien ou le nouveau, jamais un morceau.
fn ecrire_json(path: &Path, v: &impl serde::Serialize) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(v)?).with_context(|| format!("écriture de {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("écriture de {}", path.display()))
}

fn lire_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub fn ecrire_fiche(dir: &Path, f: &Fiche) {
    if let Err(e) = ecrire_json(&dir.join(FICHE), f) {
        tracing::warn!("fiche de la réunion : {e:#}");
    }
}

/// Le compte rendu est écrit : cette réunion n'est plus à reprendre.
pub fn compte_rendu_ecrit(dir: &Path) {
    if let Err(e) = std::fs::remove_file(dir.join(FICHE)) {
        tracing::warn!("fiche de la réunion : {e}");
    }
}

/// Réunion dont le compte rendu n'a pas été fait (plantage, arrêt du PC, échec), son gardé.
#[derive(Debug, Clone, PartialEq)]
pub struct Interrompue {
    pub fiche: Fiche,
    pub recorded: Recorded,
}

impl Interrompue {
    fn lire(dir: &Path) -> Option<Self> {
        let fiche: Fiche = lire_json(&dir.join(FICHE))?;
        let (mic, sys) = (dir.join(MIC_FILE), dir.join(SYS_FILE));
        let duree = |p: &Path| hound::WavReader::open(p).map(|r| r.duration() as f64 / SAMPLE_RATE as f64);
        let seconds = duree(&mic).ok()?.max(duree(&sys).ok()?);
        let pauses: Vec<(f64, f64)> = lire_json(&dir.join(PAUSES)).unwrap_or_default();
        let timeline = Timeline { pauses: pauses.into_iter().map(|(at, duration)| TrackPause { at, duration }).collect() };
        Some(Self { fiche, recorded: Recorded { dir: dir.to_path_buf(), mic, sys, timeline, seconds } })
    }

    /// Nom de son dossier.
    pub fn id(&self) -> String {
        self.recorded.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// Heure du dernier son enregistré.
    pub fn fin(&self) -> chrono::DateTime<chrono::Local> {
        let s = self.recorded.timeline.to_wall(self.recorded.seconds, true);
        self.fiche.debut + chrono::Duration::milliseconds((s * 1000.0) as i64)
    }
}

/// Réunions à reprendre, la plus récente d'abord. À ne pas appeler pendant une réunion.
pub fn interrompues() -> Vec<Interrompue> {
    temp_root().map(|r| interrompues_dans(&r)).unwrap_or_default()
}

pub(super) fn interrompues_dans(root: &Path) -> Vec<Interrompue> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let mut l: Vec<Interrompue> = rd
        .flatten()
        .filter_map(|e| Interrompue::lire(&e.path()))
        .filter(|i| i.recorded.seconds >= MIN_REPRISE_S)
        .filter(|i| (chrono::Local::now() - i.fiche.debut).to_std().is_ok_and(|age| age < GARDE) || i.fiche.debut > chrono::Local::now())
        .collect();
    l.sort_by(|a, b| b.fiche.debut.cmp(&a.fiche.debut));
    l
}

/// Supprime les enregistrements temporaires (démarrage, fermeture), sauf ceux des réunions à
/// reprendre. Renvoie le nombre de dossiers supprimés.
pub fn purge_temp() -> usize {
    temp_root().map(|r| purger(&r)).unwrap_or(0)
}

fn purger(root: &Path) -> usize {
    let garder: Vec<PathBuf> = interrompues_dans(root).into_iter().map(|i| i.recorded.dir).collect();
    let Ok(rd) = std::fs::read_dir(root) else { return 0 };
    let mut n = 0;
    for e in rd.flatten().filter(|e| !garder.contains(&e.path())) {
        if std::fs::remove_dir_all(e.path()).is_ok() || std::fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    n
}

/// Supprime un dossier d'enregistrement (après la validation du nommage).
pub fn delete_recording(dir: &Path) {
    if let Err(e) = std::fs::remove_dir_all(dir) {
        tracing::warn!("suppression de l'audio temporaire : {e}");
    }
}

/// Une piste en cours d'écriture.
struct TrackWriter {
    w: hound::WavWriter<std::io::BufWriter<std::fs::File>>,
    written: u64,
}

impl TrackWriter {
    fn create(path: &Path) -> Result<Self> {
        let spec = hound::WavSpec { channels: 1, sample_rate: SAMPLE_RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let w = hound::WavWriter::create(path, spec).with_context(|| format!("création de {}", path.display()))?;
        Ok(Self { w, written: 0 })
    }

    fn zeros(&mut self, n: u64) -> Result<()> {
        for _ in 0..n {
            self.w.write_sample(0i16)?;
        }
        self.written += n;
        Ok(())
    }

    fn samples(&mut self, s: &[f32]) -> Result<()> {
        for &x in s {
            self.w.write_sample((x.clamp(-1.0, 1.0) * 32767.0) as i16)?;
        }
        self.written += s.len() as u64;
        Ok(())
    }
}

/// Position (échantillons) où placer un bloc, d'après l'horloge de la réunion.
pub fn placement(base: Instant, offset: u64, end_at: Instant, len: usize) -> Option<u64> {
    if end_at < base {
        return None; // bloc d'avant la reprise
    }
    let end = offset + (end_at.duration_since(base).as_secs_f64() * SAMPLE_RATE as f64) as u64;
    Some(end.saturating_sub(len as u64))
}

struct State {
    dir: PathBuf,
    mic: TrackWriter,
    sys: TrackWriter,
    base: Instant,
    offset: u64,
    paused_at: Option<Instant>,
    timeline: Timeline,
}

impl State {
    fn on_chunk(&mut self, t: Track, c: TapChunk) -> Result<()> {
        if self.paused_at.is_some() {
            return Ok(());
        }
        let Some(start) = placement(self.base, self.offset, c.end_at, c.samples.len()) else {
            return Ok(());
        };
        let w = match t {
            Track::Mic => &mut self.mic,
            Track::Sys => &mut self.sys,
        };
        if start > w.written + REALIGN_SAMPLES {
            let gap = start - w.written;
            w.zeros(gap)?;
        }
        w.samples(&c.samples)
    }

    /// Fichiers lisibles tels quels, même si le programme s'arrête juste après.
    fn remettre_en_ordre(&mut self) -> Result<()> {
        self.mic.w.flush()?;
        self.sys.w.flush()?;
        Ok(())
    }

    fn noter_pauses(&self) {
        let p: Vec<(f64, f64)> = self.timeline.pauses.iter().map(|p| (p.at, p.duration)).collect();
        if let Err(e) = ecrire_json(&self.dir.join(PAUSES), &p) {
            tracing::warn!("pauses de la réunion : {e:#}");
        }
    }

    /// Les deux pistes à la même longueur (pause, fin).
    fn even_up(&mut self) -> Result<u64> {
        let n = self.mic.written.max(self.sys.written);
        let (m, s) = (n - self.mic.written, n - self.sys.written);
        self.mic.zeros(m)?;
        self.sys.zeros(s)?;
        Ok(n)
    }
}

/// Fil d'enregistrement (thread « sv-reunion-rec »).
pub struct RecorderHandle {
    dir: PathBuf,
    tx: Sender<Msg>,
    mic_tx: Sender<TapChunk>,
    sys_tx: Sender<TapChunk>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl RecorderHandle {
    /// Crée le dossier temporaire et lance l'écriture. `start` = instant de début de la réunion.
    pub fn spawn(start: Instant, fiche: &Fiche) -> Result<Self> {
        Self::spawn_dans(&temp_root()?, start, fiche)
    }

    pub(super) fn spawn_dans(root: &Path, start: Instant, fiche: &Fiche) -> Result<Self> {
        let dir = root.join(chrono::Local::now().format("%Y%m%d-%H%M%S").to_string());
        std::fs::create_dir_all(&dir).with_context(|| format!("création de {}", dir.display()))?;
        let mic = TrackWriter::create(&dir.join(MIC_FILE))?;
        let sys = TrackWriter::create(&dir.join(SYS_FILE))?;
        ecrire_fiche(&dir, fiche);
        let (tx, rx) = unbounded::<Msg>();
        let (mic_tx, mic_rx) = unbounded::<TapChunk>();
        let (sys_tx, sys_rx) = unbounded::<TapChunk>();
        let st = State { dir: dir.clone(), mic, sys, base: start, offset: 0, paused_at: None, timeline: Timeline::default() };
        let thread = std::thread::Builder::new()
            .name("sv-reunion-rec".into())
            .spawn(move || run(st, rx, mic_rx, sys_rx))
            .context("création du thread d'enregistrement")?;
        Ok(Self { dir, tx, mic_tx, sys_tx, thread: Some(thread) })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Émetteur à donner au thread audio d'une piste.
    pub fn track_sender(&self, t: Track) -> Sender<TapChunk> {
        match t {
            Track::Mic => self.mic_tx.clone(),
            Track::Sys => self.sys_tx.clone(),
        }
    }

    pub fn pause(&self, at: Instant) {
        let _ = self.tx.send(Msg::Pause(at));
    }

    pub fn resume(&self, at: Instant) {
        let _ = self.tx.send(Msg::Resume(at));
    }

    /// Termine les fichiers (pistes à la même longueur) et renvoie leur description.
    pub fn finish(mut self) -> Result<Recorded> {
        let (rtx, rrx) = crossbeam_channel::bounded(1);
        let _ = self.tx.send(Msg::Finish(rtx));
        let r = rrx.recv().unwrap_or_else(|_| Err(anyhow::anyhow!("enregistrement interrompu")));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        r
    }
}

fn run(mut st: State, rx: Receiver<Msg>, mic_rx: Receiver<TapChunk>, sys_rx: Receiver<TapChunk>) {
    let mut failed: Option<String> = None;
    let mut write = |st: &mut State, t: Track, c: TapChunk| {
        if failed.is_none()
            && let Err(e) = st.on_chunk(t, c)
        {
            tracing::error!("enregistrement de la réunion : {e:#}");
            failed = Some(format!("{e:#}"));
        }
    };
    let mut en_ordre = Instant::now();
    loop {
        if en_ordre.elapsed() >= REMISE_EN_ORDRE {
            // Un échec se verra à la prochaine écriture.
            let _ = st.remettre_en_ordre();
            en_ordre = Instant::now();
        }
        let m = crossbeam_channel::select! {
            recv(mic_rx) -> c => { if let Ok(c) = c { write(&mut st, Track::Mic, c); } continue; }
            recv(sys_rx) -> c => { if let Ok(c) = c { write(&mut st, Track::Sys, c); } continue; }
            recv(rx) -> m => match m { Ok(m) => m, Err(_) => return },
        };
        match m {
            Msg::Pause(at) => {
                if st.paused_at.is_none() {
                    let _ = st.even_up();
                    let _ = st.remettre_en_ordre();
                    st.paused_at = Some(at);
                }
            }
            Msg::Resume(at) => {
                if let Some(p) = st.paused_at.take() {
                    let pos = st.even_up().unwrap_or(st.mic.written);
                    st.timeline.pauses.push(TrackPause { at: pos as f64 / SAMPLE_RATE as f64, duration: at.saturating_duration_since(p).as_secs_f64() });
                    st.base = at;
                    st.offset = pos;
                    st.noter_pauses();
                }
            }
            Msg::Finish(reply) => {
                // Ce qui est encore en file avant la fin.
                while let Ok(c) = mic_rx.try_recv() {
                    write(&mut st, Track::Mic, c);
                }
                while let Ok(c) = sys_rx.try_recv() {
                    write(&mut st, Track::Sys, c);
                }
                drop(write);
                let r = (|| -> Result<Recorded> {
                    if let Some(e) = &failed {
                        anyhow::bail!("écriture de l'audio temporaire : {e}");
                    }
                    let n = st.even_up()?;
                    let State { dir, mic, sys, timeline, .. } = st;
                    mic.w.finalize()?;
                    sys.w.finalize()?;
                    Ok(Recorded { mic: dir.join(MIC_FILE), sys: dir.join(SYS_FILE), dir, timeline, seconds: n as f64 / SAMPLE_RATE as f64 })
                })();
                let _ = reply.send(r);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn placement_sur_horloge() {
        let b = Instant::now();
        // bloc de 0,1 s finissant à 1 s → commence à 0,9 s
        assert_eq!(placement(b, 0, b + Duration::from_secs(1), 1600), Some(14_400));
        // après une reprise : décalé de la position de reprise
        assert_eq!(placement(b, 32_000, b + Duration::from_millis(500), 1600), Some(32_000 + 8_000 - 1_600));
        // bloc d'avant la reprise : ignoré
        assert_eq!(placement(b + Duration::from_secs(1), 0, b, 10), None);
    }

    fn essai(nom: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sooavoice-reprise-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn fiche(titre: &str) -> Fiche {
        Fiche { titre: titre.into(), debut: chrono::Local::now(), personnes: Some(2) }
    }

    /// Arrêt brutal : l'enregistreur n'est jamais terminé. Tout le son arrivé plus de 2 s avant est
    /// retrouvé, avec le titre et la pause ; la fermeture et le démarrage ne l'effacent pas.
    #[test]
    fn reunion_retrouvee_apres_un_arret_brutal() {
        let root = essai("brutal");
        let t0 = Instant::now();
        let h = RecorderHandle::spawn_dans(&root, t0, &fiche("Point hebdo")).unwrap();
        let dir = h.dir().to_path_buf();
        let (mic, sys) = (h.track_sender(Track::Mic), h.track_sender(Track::Sys));
        let ck = |end_s: u64, n: usize, v: f32| TapChunk { end_at: t0 + Duration::from_secs(end_s), samples: vec![v; n] };
        mic.send(ck(10, 160_000, 0.5)).unwrap();
        sys.send(ck(6, 96_000, 0.25)).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        h.pause(t0 + Duration::from_secs(10));
        h.resume(t0 + Duration::from_secs(70));
        std::thread::sleep(Duration::from_millis(300));
        mic.send(ck(75, 80_000, 0.5)).unwrap();
        std::thread::sleep(REMISE_EN_ORDRE);
        // Un bloc de plus : la boucle tourne et remet les fichiers en ordre.
        mic.send(ck(76, 16_000, 0.5)).unwrap();
        mic.send(ck(76, 0, 0.5)).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        std::mem::forget(h);
        ecrire_fiche(&dir, &Fiche { titre: "Titre corrigé".into(), ..fiche("") });

        assert_eq!(purger(&root), 0, "le son d'une réunion à reprendre n'est jamais effacé");
        let l = interrompues_dans(&root);
        assert_eq!(l.len(), 1);
        let i = &l[0];
        assert_eq!((i.fiche.titre.as_str(), i.fiche.personnes), ("Titre corrigé", Some(2)));
        assert_eq!(i.recorded.timeline.pauses, vec![TrackPause { at: 10.0, duration: 60.0 }]);
        assert!(i.recorded.seconds >= 15.0, "{} s", i.recorded.seconds);
        assert!((i.fin() - i.fiche.debut).num_seconds() >= 75, "la pause compte dans l'heure de fin");
        let son = crate::audio::load_wav_16k_mono(&i.recorded.mic).unwrap();
        assert!(son.len() >= 240_000 && (son[230_000] - 0.5).abs() < 1e-3);
        assert_eq!(crate::audio::load_wav_16k_mono(&i.recorded.sys).unwrap()[100], 0.25f32.mul_add(32767.0, 0.0).trunc() / 32768.0);

        compte_rendu_ecrit(&dir);
        assert!(interrompues_dans(&root).is_empty(), "compte rendu écrit : plus rien à reprendre");
    }

    /// Trop court, trop vieux, sans fiche ou abîmé : effacé au démarrage, sans rien proposer.
    #[test]
    fn restes_sans_valeur_effaces() {
        let root = essai("restes");
        let poser = |nom: &str, secondes: usize, f: Option<Fiche>| {
            let d = root.join(nom);
            std::fs::create_dir_all(&d).unwrap();
            for p in [MIC_FILE, SYS_FILE] {
                let mut w = TrackWriter::create(&d.join(p)).unwrap();
                w.zeros((secondes * SAMPLE_RATE as usize) as u64).unwrap();
                w.w.finalize().unwrap();
            }
            if let Some(f) = f {
                ecrire_fiche(&d, &f);
            }
            d
        };
        let il_y_a = |jours: i64| Fiche { debut: chrono::Local::now() - chrono::Duration::days(jours), ..fiche("x") };
        poser("court", 2, Some(il_y_a(0)));
        poser("vieux", 20, Some(il_y_a(8)));
        poser("sans-fiche", 20, None);
        let abime = poser("abime", 20, Some(il_y_a(0)));
        std::fs::write(abime.join(MIC_FILE), b"RIFF").unwrap();
        let a = poser("hier", 20, Some(il_y_a(1)));
        let b = poser("maintenant", 20, Some(il_y_a(0)));
        assert_eq!(interrompues_dans(&root).into_iter().map(|i| i.recorded.dir).collect::<Vec<_>>(), [b, a], "la plus récente d'abord");
        assert_eq!(purger(&root), 4);
        assert_eq!(interrompues_dans(&root).len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pistes_alignees_et_pauses() {
        let dir = std::env::temp_dir().join(format!("sooavoice-rec-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let t0 = Instant::now();
        let mut st = State {
            dir: dir.clone(),
            mic: TrackWriter::create(&dir.join(MIC_FILE)).unwrap(),
            sys: TrackWriter::create(&dir.join(SYS_FILE)).unwrap(),
            base: t0,
            offset: 0,
            paused_at: None,
            timeline: Timeline::default(),
        };
        let ck = |end_ms: u64, n: usize, v: f32| TapChunk { end_at: t0 + Duration::from_millis(end_ms), samples: vec![v; n] };
        // micro continu 0–1 s ; système : rien jusqu'à 0,5 s puis 0,5–1 s
        st.on_chunk(Track::Mic, ck(1000, 16_000, 0.5)).unwrap();
        st.on_chunk(Track::Sys, ck(1000, 8_000, 0.25)).unwrap();
        assert_eq!(st.sys.written, 16_000, "silence ajouté devant");
        // pause de 1 à 3 s ; un bloc arrivé pendant la pause est ignoré
        let mut st = { st.paused_at = Some(t0 + Duration::from_secs(1)); st.even_up().unwrap(); st };
        st.on_chunk(Track::Mic, ck(2000, 1600, 0.9)).unwrap();
        assert_eq!(st.mic.written, 16_000);
        // reprise à 3 s
        let pos = st.even_up().unwrap();
        st.timeline.pauses.push(TrackPause { at: pos as f64 / 16_000.0, duration: 2.0 });
        st.paused_at = None;
        st.base = t0 + Duration::from_secs(3);
        st.offset = pos;
        st.on_chunk(Track::Mic, ck(3500, 8_000, 0.5)).unwrap();
        assert_eq!(st.mic.written, 24_000);
        assert_eq!(st.timeline.pauses, vec![TrackPause { at: 1.0, duration: 2.0 }]);
        let n = st.even_up().unwrap();
        assert_eq!((st.mic.written, st.sys.written), (n, n));
        st.mic.w.finalize().unwrap();
        st.sys.w.finalize().unwrap();
        let sys = crate::audio::load_wav_16k_mono(&dir.join(SYS_FILE)).unwrap();
        assert_eq!(sys.len(), 24_000);
        assert_eq!(sys[100], 0.0);
        assert!((sys[12_000] - 0.25).abs() < 1e-3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

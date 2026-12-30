//! Capture par un vrai PulseAudio, sans rien jouer sur le PC. Dans le bac, un seul essai à la fois :
//! `scripts/linux/bac.sh --son -- <programme d'essai> audio::essais_linux --include-ignored --test-threads=1`

use super::*;
use std::process::{Child, Command, Stdio};

const LA: f32 = 440.0;

/// Refuse de tourner hors du bac : ces essais changent les réglages du serveur de son.
fn dans_le_bac() {
    assert!(std::env::var_os("BAC").is_some(), "à lancer par scripts/linux/bac.sh --son");
}

fn pactl(args: &[&str]) -> String {
    let s = Command::new("pactl").args(args).output().expect("pactl");
    assert!(s.status.success(), "pactl {args:?} : {}", String::from_utf8_lossy(&s.stderr));
    String::from_utf8_lossy(&s.stdout).trim().to_string()
}

/// Module chargé le temps de l'essai, même s'il échoue.
struct Module(String);

impl Module {
    fn new(args: &[&str]) -> Self {
        Self(pactl(&[&["load-module"], args].concat()))
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        let _ = Command::new("pactl").args(["unload-module", &self.0]).status();
    }
}

/// Sinusoïde de 440 Hz jouée en boucle par un autre programme, d'amplitude 0,1 sauf mention contraire.
struct Son(Child);

impl Son {
    fn jouer(sortie: &str, amplitude: f32) -> Self {
        // 48 000 échantillons contiennent 440 périodes entières : la boucle n'a pas de saut.
        let seconde: Vec<f32> = (0..48_000).map(|i| (2.0 * std::f32::consts::PI * LA * i as f32 / 48_000.0).sin() * amplitude).collect();
        Self::en_boucle(sortie, 50, &seconde)
    }

    /// `avance_ms` : ce que le serveur garde d'avance, donc le retard qu'il supporte sans trou à la source.
    fn en_boucle(sortie: &str, avance_ms: u32, sons: &[f32]) -> Self {
        let avance = format!("--latency-msec={avance_ms}");
        let mut p = Command::new("pacat")
            .args(["--playback", "--raw", "--format=float32le", "--rate=48000", "--channels=2", &avance, "-d", sortie])
            .stdin(Stdio::piped())
            .spawn()
            .expect("pacat");
        let mut vers = p.stdin.take().unwrap();
        let octets: Vec<u8> = sons.iter().flat_map(|v| [v.to_le_bytes(), v.to_le_bytes()].concat()).collect();
        std::thread::spawn(move || while std::io::Write::write_all(&mut vers, &octets).is_ok() {});
        std::thread::sleep(Duration::from_millis(700));
        Self(p)
    }
}

impl Drop for Son {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Ecoute {
    h: Option<AudioHandle>,
    ev: Receiver<AppEvent>,
    blocs: Receiver<TapChunk>,
    vus: Vec<AudioEvent>,
}

impl Ecoute {
    fn new(source: CaptureSource) -> Self {
        dans_le_bac();
        whisper_rs::install_logging_hooks();
        let (seg, _) = bounded(16);
        let (ev_tx, ev) = unbounded();
        let (tt, blocs) = unbounded();
        let origin = if matches!(source, CaptureSource::Loopback(_)) { AudioOrigin::Loopback } else { AudioOrigin::Microphone };
        let h = AudioHandle::spawn_with(
            crate::engine::models_dir().join("ggml-silero-v6.2.0.bin"),
            VadSettings::default(),
            seg,
            EventSink::detached(ev_tx),
            None,
            AudioOptions { origin, meeting: true, timeline_tap: Some(tt), wrap: AppEvent::Audio, apercu: None },
        )
        .unwrap();
        h.start(source);
        Self { h: Some(h), ev, blocs, vus: Vec::new() }
    }

    /// Attend un événement ; garde ceux qui passent.
    fn attendre(&mut self, delai: Duration, quoi: &str, f: impl Fn(&AudioEvent) -> bool) -> AudioEvent {
        let fin = Instant::now() + delai;
        while let Ok(e) = self.ev.recv_deadline(fin) {
            let AppEvent::Audio(e) = e else { continue };
            self.vus.push(e.clone());
            if f(&e) {
                return e;
            }
        }
        panic!("{quoi} : rien en {delai:?}, reçu {:?}", self.vus);
    }

    fn ouverte(&mut self) -> InputDeviceInfo {
        match self.attendre(Duration::from_secs(5), "ouverture", |e| matches!(e, AudioEvent::Started(_))) {
            AudioEvent::Started(i) => i,
            _ => unreachable!(),
        }
    }

    /// Jette ce qui est déjà capté, puis écoute pendant ce temps.
    fn capter(&self, duree: Duration) -> Vec<TapChunk> {
        self.blocs.try_iter().for_each(drop);
        std::thread::sleep(duree);
        self.blocs.try_iter().collect()
    }

    fn fermer(mut self) -> Vec<AudioEvent> {
        self.h.take().unwrap().shutdown();
        self.vus.extend(self.ev.try_iter().filter_map(|e| if let AppEvent::Audio(e) = e { Some(e) } else { None }));
        self.vus
    }
}

/// Amplitude du 440 Hz dans un signal à 16 kHz.
fn amplitude(x: &[f32]) -> f32 {
    let (mut c, mut s) = (0f64, 0f64);
    for (i, v) in x.iter().enumerate() {
        let a = 2.0 * std::f64::consts::PI * LA as f64 * i as f64 / SAMPLE_RATE as f64;
        c += *v as f64 * a.cos();
        s += *v as f64 * a.sin();
    }
    (2.0 * c.hypot(s) / x.len().max(1) as f64) as f32
}

fn signal(blocs: &[TapChunk]) -> Vec<f32> {
    blocs.iter().flat_map(|b| b.samples.iter().copied()).collect()
}

/// Seconde par seconde : un trou ou un paquet perdu casse la phase et fait baisser l'amplitude.
fn verifier_amplitude(x: &[f32], attendue: f32) {
    let a: Vec<f32> = x.chunks_exact(16_000).map(amplitude).collect();
    println!("amplitude du 440 Hz, seconde par seconde : {a:.4?}");
    assert!(!a.is_empty() && a.iter().all(|v| (v - attendue).abs() <= 0.01), "{attendue} attendu : {a:?}");
}

fn ecart_maximal(blocs: &[TapChunk]) -> Duration {
    blocs.windows(2).map(|p| p[1].end_at.saturating_duration_since(p[0].end_at)).max().unwrap_or(Duration::MAX)
}

fn fils() -> usize {
    std::fs::read_dir("/proc/self/task").unwrap().count()
}

#[test]
#[ignore = "demande scripts/linux/bac.sh --son"]
fn son_du_pc_par_le_moniteur() {
    dans_le_bac();
    let _son = Son::jouer("bac", 0.1);
    let mut e = Ecoute::new(CaptureSource::Loopback(None));
    let info = e.ouverte();
    let ouverte = Instant::now();
    assert_eq!(info.id.0, "pulseaudio:bac", "l'identifiant doit rester celui de la sortie");
    std::thread::sleep(Duration::from_secs(1));
    let avant = fils();
    std::thread::sleep(Duration::from_secs(11));
    let (duree, apres) = (ouverte.elapsed(), fils());
    let blocs: Vec<TapChunk> = e.blocs.try_iter().collect();
    let vus = e.fermer();
    let x = signal(&blocs);
    let muet = x.iter().position(|v| v.abs() > 0.01).expect("aucun son") as f32 / 16.0;
    let debut = blocs[0].end_at.saturating_duration_since(ouverte);
    let ecart = ecart_maximal(&blocs);
    println!("silence initial {muet:.0} ms, premier bloc {debut:?} après l'ouverture, écart maximal {ecart:?}, {:.2} s captées en {duree:.2?}, fils {avant} puis {apres}", x.len() as f32 / 16_000.0);
    verifier_amplitude(&x[1_600..], 0.1);
    assert!(muet < 100.0 && debut < Duration::from_millis(100));
    assert!(ecart < Duration::from_millis(50));
    assert!((x.len() as f32 / 16_000.0 - duree.as_secs_f32()).abs() < 0.2, "son perdu ou en double");
    // Ni réouverture, ni perte, ni avertissement pendant ces douze secondes.
    assert!(matches!(&vus[..], [AudioEvent::Started(_)] | [AudioEvent::Started(_), AudioEvent::Speech(_), ..]), "{vus:?}");
    assert_eq!(vus.iter().filter(|e| matches!(e, AudioEvent::Speech(_))).count() + 1, vus.len(), "{vus:?}");
    assert!(apres <= avant, "une connexion de plus à chaque contrôle : {avant} fils, puis {apres}");
}

#[test]
#[ignore = "demande scripts/linux/bac.sh --son"]
fn micros_sans_moniteur() {
    dans_le_bac();
    // Seul le moniteur est là, et c'est l'entrée par défaut : ce n'est pas un micro.
    assert_eq!(list_input_devices().unwrap().iter().map(|d| d.id.0.as_str()).collect::<Vec<_>>(), Vec::<&str>::new());
    let mut e = Ecoute::new(CaptureSource::Microphone(None));
    e.attendre(Duration::from_secs(3), "refus", |e| matches!(e, AudioEvent::DeviceLost { reason } if reason == "Aucun micro disponible"));

    // Un micro est branché : il est proposé, et l'écoute en cours le prend.
    let _s = Module::new(&["module-null-sink", "sink_name=fil"]);
    let _m = Module::new(&["module-remap-source", "master=fil.monitor", "source_name=micro", "source_properties=device.description=Micro"]);
    pactl(&["set-default-source", "micro"]);
    let l = list_input_devices().unwrap();
    assert_eq!(l.iter().map(|d| (d.id.0.as_str(), d.is_default)).collect::<Vec<_>>(), [("pulseaudio:micro", true)], "{l:?}");
    let _son = Son::jouer("fil", 0.1);
    assert_eq!(e.ouverte().id.0, "pulseaudio:micro");
    let b = e.capter(Duration::from_secs(3));
    println!("micro : {} ({}), écart maximal {:?}", l[0].name, l[0].id.0, ecart_maximal(&b));
    verifier_amplitude(&signal(&b), 0.1);
    assert!(ecart_maximal(&b) < Duration::from_millis(50));

    // Débranché : ce n'est toujours pas le moniteur qui le remplace.
    pactl(&["set-default-source", "bac.monitor"]);
    drop(_m);
    e.attendre(Duration::from_secs(6), "débranchement", |e| matches!(e, AudioEvent::DeviceLost { .. }));
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(e.fermer().iter().filter(|e| matches!(e, AudioEvent::Started(_))).count(), 1);
}

/// La sortie par défaut change pendant la réunion : la capture suit, et le dit.
#[test]
#[ignore = "demande scripts/linux/bac.sh --son"]
fn son_du_pc_suit_la_sortie() {
    dans_le_bac();
    let _s = Module::new(&["module-null-sink", "sink_name=casque"]);
    pactl(&["set-default-sink", "bac"]);
    let _son = Son::jouer("casque", 0.1);
    let mut e = Ecoute::new(CaptureSource::Loopback(None));
    e.ouverte();
    assert!(amplitude(&signal(&e.capter(Duration::from_secs(1)))) < 0.001);
    pactl(&["set-default-sink", "casque"]);
    e.attendre(Duration::from_secs(5), "changement", |e| matches!(e, AudioEvent::OutputChanged(_)));
    assert_eq!(e.ouverte().id.0, "pulseaudio:casque");
    std::thread::sleep(Duration::from_millis(200));
    verifier_amplitude(&signal(&e.capter(Duration::from_secs(2))), 0.1);
    pactl(&["set-default-sink", "bac"]);
    e.fermer();
}

/// Brancher un micro ne doit pas faire passer la piste du PC sur ce micro, même quand le moniteur était
/// l'entrée par défaut (poste sans micro) et que le serveur déplace alors les enregistrements. Au plus une
/// demi-seconde de micro passe, le temps de s'en apercevoir.
#[test]
#[ignore = "demande scripts/linux/bac.sh --son"]
fn son_du_pc_ne_passe_pas_au_micro() {
    dans_le_bac();
    let mut e = Ecoute::new(CaptureSource::Loopback(None));
    e.ouverte();
    let _s = Module::new(&["module-null-sink", "sink_name=fil"]);
    let _m = Module::new(&["module-remap-source", "master=fil.monitor", "source_name=micro"]);
    let _son = Son::jouer("fil", 0.1);
    e.capter(Duration::from_millis(100));
    pactl(&["set-default-source", "micro"]);
    let sources = pactl(&["list", "short", "source-outputs"]);
    let a: Vec<f32> = signal(&e.capter(Duration::from_secs(6))).chunks_exact(8_000).map(amplitude).collect();
    pactl(&["set-default-source", "bac.monitor"]);
    println!("enregistrements : {sources}\nmicro entendu dans la piste du PC, par demi-seconde : {a:.4?}");
    let vus = e.fermer();
    println!("{vus:?}");
    assert!(a.len() > 4 && a[2..].iter().all(|v| *v < 0.001), "{a:?}");
    assert!(!vus.iter().any(|e| matches!(e, AudioEvent::OutputChanged(_))), "la sortie n'a pas changé : {vus:?}");
}

/// Un micro débranché ne doit pas être remplacé par le son du PC : au plus une demi-seconde passe, le temps
/// de s'en apercevoir, et l'écoute est annoncée perdue.
fn micro_debranche(choisi: bool) {
    dans_le_bac();
    pactl(&["set-default-sink", "bac"]);
    let _s = Module::new(&["module-null-sink", "sink_name=fil"]);
    let m = Module::new(&["module-remap-source", "master=fil.monitor", "source_name=micro"]);
    pactl(&["set-default-sink", "bac"]);
    pactl(&["set-default-source", if choisi { "bac.monitor" } else { "micro" }]);
    let _son = Son::jouer("bac", 0.1);
    let mut e = Ecoute::new(CaptureSource::Microphone(choisi.then(|| DeviceId("pulseaudio:micro".into()))));
    assert_eq!(e.ouverte().id.0, "pulseaudio:micro");
    assert!(amplitude(&signal(&e.capter(Duration::from_secs(1)))) < 0.001);
    drop(m);
    let a: Vec<f32> = signal(&e.capter(Duration::from_secs(6))).chunks_exact(8_000).map(amplitude).collect();
    let vus = e.fermer();
    pactl(&["set-default-source", "bac.monitor"]);
    println!("choisi {choisi}, son du PC pris pour le micro, par demi-seconde : {a:.3?}\n{vus:?}");
    assert!(a.iter().skip(2).all(|v| *v < 0.001) && a.iter().filter(|v| **v > 0.001).count() <= 2, "{a:?}");
    assert!(vus.iter().any(|e| matches!(e, AudioEvent::DeviceLost { .. })), "{vus:?}");
    assert_eq!(vus.iter().filter(|e| matches!(e, AudioEvent::Started(_))).count(), 1, "{vus:?}");
}

#[test]
#[ignore = "demande scripts/linux/bac.sh --son"]
fn micro_choisi_debranche() {
    micro_debranche(true);
}

#[test]
#[ignore = "demande scripts/linux/bac.sh --son"]
fn micro_par_defaut_debranche() {
    micro_debranche(false);
}

/// Le micro choisi, qui était aussi l'entrée par défaut, reste écouté quand le bureau en prend une autre.
#[test]
#[ignore = "demande scripts/linux/bac.sh --son"]
fn micro_choisi_garde_quand_le_defaut_change() {
    dans_le_bac();
    let _s = Module::new(&["module-null-sink", "sink_name=fil"]);
    let _m = Module::new(&["module-remap-source", "master=fil.monitor", "source_name=micro"]);
    let _s2 = Module::new(&["module-null-sink", "sink_name=fil2"]);
    let _m2 = Module::new(&["module-remap-source", "master=fil2.monitor", "source_name=autre"]);
    pactl(&["set-default-sink", "bac"]);
    pactl(&["set-default-source", "micro"]);
    let _autre = Son::jouer("fil2", 0.1);
    let mut e = Ecoute::new(CaptureSource::Microphone(Some(DeviceId("pulseaudio:micro".into()))));
    e.ouverte();
    e.capter(Duration::from_secs(1));
    pactl(&["set-default-source", "autre"]);
    let a: Vec<f32> = signal(&e.capter(Duration::from_secs(5))).chunks_exact(8_000).map(amplitude).collect();
    let _voulu = Son::jouer("fil", 0.05);
    let bon = signal(&e.capter(Duration::from_secs(2)));
    let vus = e.fermer();
    pactl(&["set-default-source", "bac.monitor"]);
    println!("autre micro entendu, par demi-seconde : {a:.3?}\n{vus:?}");
    assert!(a.iter().skip(2).all(|v| *v < 0.001), "{a:?}");
    verifier_amplitude(&bon, 0.05);
}

/// Source qui livre par blocs de 25 ms, comme une carte son dans une machine virtuelle : plus longs que
/// le tampon demandé à PulseAudio, ils seraient jetés entiers.
struct Lente(#[allow(dead_code)] Module, Arc<std::sync::atomic::AtomicBool>);

impl Lente {
    fn new(nom: &str) -> Self {
        let tube = format!("{}/essai-{nom}", std::env::var("XDG_RUNTIME_DIR").unwrap());
        let m = Module::new(&["module-pipe-source", &format!("source_name={nom}"), &format!("file={tube}"), "format=float32le", "rate=48000", "channels=1"]);
        let fin = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let arret = fin.clone();
        std::thread::spawn(move || {
            let mut f = std::fs::OpenOptions::new().write(true).open(tube).unwrap();
            let debut = Instant::now();
            for bloc in 0u32.. {
                let octets: Vec<u8> = (0..1_200)
                    .flat_map(|i| ((2.0 * std::f32::consts::PI * LA * ((bloc as u64 * 1_200 + i) % 48_000) as f32 / 48_000.0).sin() * 0.1).to_le_bytes())
                    .collect();
                if arret.load(Ordering::Relaxed) || std::io::Write::write_all(&mut f, &octets).is_err() {
                    return;
                }
                std::thread::sleep((debut + Duration::from_millis(25) * (bloc + 1)).saturating_duration_since(Instant::now()));
            }
        });
        Self(m, fin)
    }
}

impl Drop for Lente {
    fn drop(&mut self) {
        self.1.store(true, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(60));
    }
}

#[test]
#[ignore = "demande scripts/linux/bac.sh --son"]
fn source_a_gros_blocs_sans_perte() {
    dans_le_bac();
    let _m = Lente::new("lente");
    let mut e = Ecoute::new(CaptureSource::Microphone(Some(DeviceId("pulseaudio:lente".into()))));
    e.ouverte();
    std::thread::sleep(Duration::from_millis(500));
    let t = Instant::now();
    let b = e.capter(Duration::from_secs(5));
    let (duree, x) = (t.elapsed().as_secs_f32(), signal(&b));
    println!("{:.2} s captées en {duree:.2} s, écart maximal {:?}", x.len() as f32 / 16_000.0, ecart_maximal(&b));
    e.fermer();
    verifier_amplitude(&x, 0.1);
    assert!((x.len() as f32 / 16_000.0 - duree).abs() < 0.2, "son perdu");
}

/// Bruit que rien ne répète, pour situer chaque morceau de l'enregistrement dans ce qui a été joué. Assez
/// grave pour qu'un décalage de moins d'un échantillon ne compte pas.
fn bruit(n: usize) -> Vec<f32> {
    let (mut g, mut u, mut v) = (0x2545_f491_u32, 0f32, 0f32);
    (0..n)
        .map(|_| {
            g ^= g << 13;
            g ^= g >> 17;
            g ^= g << 5;
            u += 0.1 * (g as f32 / u32::MAX as f32 - 0.5 - u);
            v += 0.1 * (u - v);
            v
        })
        .collect()
}

/// Ressemblance de deux morceaux : 1, le même son.
fn ressemblance(a: &[f32], b: &[f32]) -> f32 {
    let p = |x: &[f32], y: &[f32]| x.iter().zip(y).map(|(x, y)| x * y).sum::<f32>();
    p(a, b) / (p(a, a) * p(b, b)).sqrt().max(1e-9)
}

/// Situe l'enregistrement dans ce qui a été joué : chaque morceau doit y être intact, à la suite du premier.
fn verifier_entier(x: &[f32], attendu: &[f32], duree_min_s: usize, vus: &[AudioEvent]) {
    let n = 800;
    let (ecart, r) = (0..attendu.len() - n)
        .map(|d| (d, ressemblance(&x[..n], &attendu[d..d + n])))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    let morceaux: Vec<f32> = x.chunks_exact(n).zip(attendu[ecart..].chunks_exact(n)).map(|(a, b)| ressemblance(a, b)).collect();
    let intacts = morceaux.iter().filter(|r| **r > 0.95).count();
    println!("{:.1} s, début reconnu à {r:.3}, {intacts} morceaux intacts sur {}", x.len() as f32 / 16_000.0, morceaux.len());
    assert!(r > 0.95, "début introuvable");
    assert!(x.len() > 16_000 * duree_min_s && intacts == morceaux.len(), "son perdu : {morceaux:.2?} {vus:?}");
}

const RETARDS_MS: [u64; 8] = [60, 120, 200, 400, 900, 60, 120, 200];

/// Serveur de son arrêté par moments, comme sur un PC chargé : le son arrive en retard, mais entier et à
/// sa place. Avec une file de la taille d'un bloc, une réunion perdait la moitié du son du PC.
/// PulseAudio seulement : le son s'arrête avec lui. PipeWire continue sans son serveur « pulse », et ce qui
/// sonne alors n'est gardé nulle part.
fn enregistre_entier_malgre_un_retard(source: CaptureSource) {
    let joue = bruit(48_000 * 40);
    let attendu = StreamResampler::new(48_000).unwrap().process(&joue).unwrap();
    let pid = String::from_utf8(Command::new("pidof").args(["pulseaudio", "pipewire-pulse"]).output().unwrap().stdout).unwrap();
    let pid = pid.split_whitespace().next().expect("serveur de son").to_string();
    let mut e = Ecoute::new(source);
    e.ouverte();
    let _son = Son::en_boucle("bac", 2_000, &joue);
    e.capter(Duration::from_secs(1));
    let signal_au_serveur = |s: &str| assert!(Command::new("kill").args([s, &pid]).status().unwrap().success());
    for ms in RETARDS_MS {
        signal_au_serveur("-STOP");
        std::thread::sleep(Duration::from_millis(ms));
        signal_au_serveur("-CONT");
        std::thread::sleep(Duration::from_millis(1_000));
    }
    std::thread::sleep(Duration::from_secs(1));
    let x = signal(&e.blocs.try_iter().collect::<Vec<_>>());
    let vus = e.fermer();
    verifier_entier(&x, &attendu, 11, &vus);
}

/// Sooavoice lit en retard : ce qui a sonné pendant ce temps l'attend au serveur. Vaut pour PulseAudio et
/// PipeWire. Un signal d'arrêt ne conviendrait pas : la reprise coupe la connexion de la crate `pulseaudio`.
#[test]
#[ignore = "demande scripts/linux/bac.sh --son"]
fn son_du_pc_entier_malgre_une_application_en_retard() {
    dans_le_bac();
    let joue = bruit(48_000 * 40);
    let attendu = StreamResampler::new(48_000).unwrap().process(&joue).unwrap();
    let mut e = Ecoute::new(CaptureSource::Loopback(None));
    e.ouverte();
    let _son = Son::en_boucle("bac", 2_000, &joue);
    e.capter(Duration::from_secs(1));
    for ms in RETARDS_MS {
        pulse::RETARD_MS.store(ms, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(ms + 1_000));
        assert_eq!(pulse::RETARD_MS.load(Ordering::Relaxed), 0, "retard pas encore pris");
    }
    std::thread::sleep(Duration::from_secs(1));
    let x = signal(&e.blocs.try_iter().collect::<Vec<_>>());
    let vus = e.fermer();
    verifier_entier(&x, &attendu, 11, &vus);
}

#[test]
#[ignore = "demande scripts/linux/bac.sh --son"]
fn son_du_pc_entier_malgre_un_retard() {
    dans_le_bac();
    enregistre_entier_malgre_un_retard(CaptureSource::Loopback(None));
}

#[test]
#[ignore = "demande scripts/linux/bac.sh --son"]
fn micro_entier_malgre_un_retard() {
    dans_le_bac();
    let _m = Module::new(&["module-remap-source", "master=bac.monitor", "source_name=micro"]);
    enregistre_entier_malgre_un_retard(CaptureSource::Microphone(Some(DeviceId("pulseaudio:micro".into()))));
}

/// PulseAudio seulement (PipeWire réveille la source). Une source suspendue ne donne aucun son : le fil audio doit rendre la main, puis reprendre seul.
#[test]
#[ignore = "demande scripts/linux/bac.sh --son"]
fn source_suspendue_sans_blocage() {
    dans_le_bac();
    let _m = Lente::new("dormeur");
    pactl(&["suspend-source", "dormeur", "1"]);
    let mut e = Ecoute::new(CaptureSource::Microphone(Some(DeviceId("pulseaudio:dormeur".into()))));
    let r = e.attendre(Duration::from_secs(6), "refus", |e| matches!(e, AudioEvent::DeviceLost { .. }));
    println!("{r:?}");
    // Rouverte en vain toutes les deux secondes, elle ne laisse pas un fil de plus à chaque fois.
    let avant = fils();
    std::thread::sleep(Duration::from_secs(14));
    assert!(fils() <= avant, "{avant} fils, puis {}", fils());
    pactl(&["suspend-source", "dormeur", "0"]);
    e.attendre(Duration::from_secs(8), "reprise", |e| matches!(e, AudioEvent::Started(_)));
    assert!(!e.capter(Duration::from_secs(1)).is_empty());
    let t = Instant::now();
    e.fermer();
    assert!(t.elapsed() < Duration::from_secs(1), "arrêt trop long : {:?}", t.elapsed());
}

/// Le serveur de son redémarre pendant une réunion : le micro et le son du PC reprennent seuls.
#[test]
#[ignore = "demande scripts/linux/bac.sh --son ; redémarre le serveur du bac, à passer en dernier"]
fn z_serveur_de_son_redemarre() {
    dans_le_bac();
    let mut pc = Ecoute::new(CaptureSource::Loopback(None));
    let mut micro = Ecoute::new(CaptureSource::Microphone(Some(DeviceId("pulseaudio:bac.monitor".into()))));
    pc.ouverte();
    micro.ouverte();
    let pid = String::from_utf8(Command::new("pidof").arg("pulseaudio").output().unwrap().stdout).unwrap().trim().to_string();
    let lire = |f: &str| -> Vec<String> {
        std::fs::read_to_string(format!("/proc/{pid}/{f}")).unwrap().split_terminator('\0').map(String::from).collect()
    };
    let (args, vars) = (lire("cmdline"), lire("environ"));
    assert!(Command::new("kill").arg(&pid).status().unwrap().success());
    for e in [&mut pc, &mut micro] {
        let r = e.attendre(Duration::from_secs(8), "coupure", |e| matches!(e, AudioEvent::DeviceLost { .. }));
        println!("{r:?}");
    }
    std::thread::sleep(Duration::from_secs(3));
    // Laissé au bac, qui l'arrête avec le reste.
    #[allow(clippy::zombie_processes)]
    Command::new(&args[0])
        .args(&args[1..])
        .envs(vars.iter().filter_map(|v| v.split_once('=')))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    for e in [&mut pc, &mut micro] {
        e.ouverte();
    }
    let _son = Son::jouer("bac", 0.1);
    for e in [&pc, &micro] {
        verifier_amplitude(&signal(&e.capter(Duration::from_secs(2))), 0.1);
    }
    for e in [pc, micro] {
        let vus = e.fermer();
        assert!(!vus.iter().any(|e| matches!(e, AudioEvent::Error(_))), "{vus:?}");
    }
}

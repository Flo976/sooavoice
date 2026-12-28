//! Textes provisoires de la frappe en direct : le thread audio propose l'audio de la phrase en cours,
//! le moteur le transcrit, le thread de sortie le tape (`en_direct`). La phrase finale suit son chemin
//! habituel et passe toujours avant.
//!
//! Chaque phrase close (tapée, jetée, coupée) fait avancer un numéro : une demande d'un numéro
//! précédent est périmée, ce qui interrompt aussi la passe en cours (`engine::Core::apercu`).

use crossbeam_channel::{Receiver, Sender, unbounded};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Temps entre deux passes, et avant la première.
const INTERVALLE: Duration = Duration::from_millis(600);
/// Au-delà, la carte est trop lente ou prise par un autre programme : une passe déborderait sur la
/// phrase finale (le calcul déjà confié à la carte ne s'interrompt pas). Suspension. Seuil large :
/// à la pause, l'essentiel de la phrase est déjà écrit, un petit retard de sa fin se voit peu.
const PASSE_TROP_LENTE: Duration = Duration::from_millis(800);
const SUSPENSION: Duration = Duration::from_secs(5);
/// La suspension double à chaque nouvel essai trop lent, jusqu'à cette durée.
const SUSPENSION_MAX: Duration = Duration::from_secs(40);
/// Une demande restée en file au-delà tomberait dans le silence qui suit la phrase.
const AGE_MAX: Duration = Duration::from_millis(200);

/// Du moteur vers la sortie, dans l'ordre des phrases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Provisoire {
    /// Texte de la phrase en cours (jamais journalisé) ; `prise` : instant de son audio.
    Texte { phrase: u64, prise: Instant, text: String },
    /// La phrase dite de `debut` à `fin` n'est pas de la parole (bruit, texte inventé) : son texte
    /// provisoire part.
    Rejetee { debut: Instant, fin: Instant },
}

/// Phrase en cours à transcrire (16 kHz mono).
pub struct Demande {
    pub phrase: u64,
    pub samples: Vec<f32>,
    pub prise: Instant,
}

impl Demande {
    pub fn trop_vieille(&self) -> bool {
        self.prise.elapsed() > AGE_MAX
    }
}

#[derive(Default)]
struct Rythme {
    /// Une demande est en file ou en transcription.
    occupe: bool,
    derniere: Option<Instant>,
    /// Nulle au rythme normal.
    suspension: Duration,
}

struct Partage {
    actif: AtomicBool,
    phrase: AtomicU64,
    rythme: Mutex<Rythme>,
    tx: Sender<Demande>,
    rx: Receiver<Demande>,
    textes_tx: Sender<Provisoire>,
    textes_rx: Receiver<Provisoire>,
}

/// Lien partagé entre l'App (réglage), l'audio et le moteur.
#[derive(Clone)]
pub struct Apercu(Arc<Partage>);

impl Apercu {
    pub fn new(actif: bool) -> Self {
        let (tx, rx) = unbounded();
        let (textes_tx, textes_rx) = unbounded();
        Self(Arc::new(Partage {
            actif: AtomicBool::new(actif),
            phrase: AtomicU64::new(1),
            rythme: Mutex::default(),
            tx,
            rx,
            textes_tx,
            textes_rx,
        }))
    }

    pub fn set_actif(&self, on: bool) {
        self.0.actif.store(on, Ordering::SeqCst);
    }

    pub fn actif(&self) -> bool {
        self.0.actif.load(Ordering::SeqCst)
    }

    /// Numéro de la phrase en cours.
    pub fn phrase(&self) -> u64 {
        self.0.phrase.load(Ordering::SeqCst)
    }

    /// La phrase en cours est finie ou abandonnée : ses demandes sont périmées.
    pub fn phrase_close(&self) {
        self.0.phrase.fetch_add(1, Ordering::SeqCst);
    }

    pub fn perimee(&self, d: &Demande) -> bool {
        !self.actif() || d.phrase != self.phrase()
    }

    /// Thread audio : propose la phrase commencée à `debut`. `samples` n'est appelé que si une
    /// passe est due. Vrai si une demande est partie.
    pub fn proposer(&self, debut: Instant, now: Instant, samples: impl FnOnce() -> Vec<f32>) -> bool {
        if !self.actif() {
            return false;
        }
        let mut r = self.0.rythme.lock().unwrap_or_else(|e| e.into_inner());
        let depuis = r.derniere.map_or(debut, |d| d.max(debut));
        // Suspension comptée depuis la dernière passe, même si une autre phrase a commencé depuis.
        let suspendu = r.derniere.is_some_and(|d| now.saturating_duration_since(d) < r.suspension);
        if r.occupe || suspendu || now.saturating_duration_since(depuis) < INTERVALLE {
            return false;
        }
        r.occupe = true;
        r.derniere = Some(now);
        drop(r);
        self.0.tx.send(Demande { phrase: self.phrase(), samples: samples(), prise: Instant::now() }).is_ok()
    }

    /// Thread moteur : demandes à transcrire. Chacune doit être suivie de [`Apercu::finie`].
    pub fn demandes(&self) -> Receiver<Demande> {
        self.0.rx.clone()
    }

    /// Thread moteur : vers la sortie.
    pub fn publier(&self, p: Provisoire) {
        let _ = self.0.textes_tx.send(p);
    }

    /// Thread de sortie : textes provisoires.
    pub fn textes(&self) -> Receiver<Provisoire> {
        self.0.textes_rx.clone()
    }

    /// Demande traitée en `duree`. Trop lente : aperçu suspendu. Rapide et menée à son terme
    /// (`complete`) : rythme normal. Sautée ou vite interrompue : ne dit rien de la carte.
    pub fn finie(&self, duree: Duration, complete: bool) {
        let mut r = self.0.rythme.lock().unwrap_or_else(|e| e.into_inner());
        r.occupe = false;
        if duree > PASSE_TROP_LENTE {
            r.suspension = (r.suspension * 2).clamp(SUSPENSION, SUSPENSION_MAX);
        } else if complete {
            r.suspension = Duration::ZERO;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn une_passe_toutes_les_600_ms_et_une_seule_a_la_fois() {
        let a = Apercu::new(true);
        let t = Instant::now();
        assert!(!a.proposer(t, t + ms(599), || panic!("audio copié pour rien")));
        assert!(a.proposer(t, t + ms(600), || vec![1.0]));
        assert!(!a.proposer(t, t + ms(5_000), Vec::new), "une demande est déjà en cours");
        let d = a.demandes().try_recv().unwrap();
        assert_eq!((d.phrase, d.samples.len()), (a.phrase(), 1));
        a.finie(ms(80), true);
        assert!(!a.proposer(t, t + ms(1_199), Vec::new));
        assert!(a.proposer(t, t + ms(1_200), Vec::new));
    }

    #[test]
    fn carte_trop_lente_suspendu_cinq_secondes() {
        let a = Apercu::new(true);
        let t = Instant::now();
        assert!(a.proposer(t, t + ms(600), Vec::new));
        // Même interrompue, une passe de plus de 800 ms compte.
        a.finie(ms(801), false);
        a.phrase_close();
        let suite = t + ms(2_000);
        assert!(!a.proposer(suite, t + ms(5_599), Vec::new), "autre phrase, toujours suspendu");
        assert!(a.proposer(suite, t + ms(5_600), Vec::new), "nouvel essai");
        // Interrompue tôt : ne dit pas que la carte est redevenue rapide.
        a.finie(ms(20), false);
        assert!(!a.proposer(suite, t + ms(10_599), Vec::new));
        assert!(a.proposer(suite, t + ms(10_600), Vec::new));
        a.finie(ms(80), true);
        assert!(a.proposer(suite, t + ms(11_200), Vec::new), "carte libre : rythme normal");
    }

    #[test]
    fn carte_toujours_lente_essais_de_plus_en_plus_rares() {
        let a = Apercu::new(true);
        let t = Instant::now();
        let mut quand = ms(600);
        for attente in [5, 10, 20, 40, 40] {
            assert!(a.proposer(t, t + quand, Vec::new));
            a.finie(ms(900), true);
            quand += Duration::from_secs(attente);
            assert!(!a.proposer(t, t + quand - ms(1), Vec::new));
        }
    }

    #[test]
    fn demande_restee_en_file_trop_longtemps() {
        let d = |age| Demande { phrase: 1, samples: vec![], prise: Instant::now() - age };
        assert!(!d(ms(0)).trop_vieille());
        assert!(d(ms(250)).trop_vieille());
    }

    #[test]
    fn perimee_apres_la_phrase_ou_reglage_eteint() {
        let a = Apercu::new(true);
        let t = Instant::now();
        a.proposer(t, t + ms(600), Vec::new);
        let d = a.demandes().try_recv().unwrap();
        assert!(!a.perimee(&d));
        a.set_actif(false);
        assert!(a.perimee(&d));
        a.set_actif(true);
        a.phrase_close();
        assert!(a.perimee(&d));
    }

    #[test]
    fn eteint_ne_demande_rien() {
        let a = Apercu::new(false);
        let t = Instant::now();
        assert!(!a.proposer(t, t + ms(60_000), || panic!("audio copié pour rien")));
        assert!(a.demandes().is_empty());
    }

    /// Rejoue dans un champ simulé les textes provisoires puis la phrase finale : le champ doit
    /// finir exactement par la phrase finale. Dit ce qu'il a fallu effacer.
    fn frappe_simulee(apercus: &[(u64, Instant, String)], finales: &[crate::types::Transcript]) {
        use crate::en_direct::{EnDirect, Suite, mots_surs, tests::Faux};
        use crate::reecriture::Clavier;
        for t in finales {
            let (mut cl, mut buf) = (Faux::default(), crate::erase::TypedBuffer::default());
            let mut e: Option<EnDirect> = None;
            for (phrase, prise, text) in apercus {
                let mut essai = EnDirect::nouveau(*phrase, cl.contexte(), None, *prise);
                if !essai.est(t.speech_start_at, t.detected_at) {
                    continue;
                }
                let Some(sur) = mots_surs(text, e.is_some()) else { continue };
                if e.is_none() {
                    eprintln!("premiers mots {} ms après le début", (*prise - t.speech_start_at).as_millis());
                    e = Some(std::mem::replace(&mut essai, EnDirect::nouveau(0, cl.contexte(), None, *prise)));
                }
                e.as_mut().unwrap().avancer(&mut cl, &mut buf, sur);
            }
            let Some(mut e) = e else { continue };
            let (pendant, tape) = (cl.effaces, e.tape.chars().count());
            let Suite::Corrige(reste) = e.conclure(&mut cl, &mut buf, &t.text, false) else { panic!("champ jamais touché") };
            cl.champ.push_str(&reste);
            assert_eq!(cl.champ, t.text);
            eprintln!("{} caractères : {tape} tapés en parlant, {pendant} effacés en parlant, {} à la fin", t.text.chars().count(), cl.effaces - pendant);
        }
    }

    /// Chaîne réelle (audio, VAD, moteur) au rythme réel, avec puis sans aperçu : des aperçus
    /// arrivent pour la phrase en cours et les phrases finales sont les mêmes.
    #[test]
    #[ignore = "nécessite les modèles et une carte graphique ; dure deux fois le WAV"]
    fn chaine_reelle_avec_et_sans_apercu() {
        use crate::types::{AppEvent, BackendState, CaptureSource, EngineEvent, EventSink, Transcript};
        let wav = std::path::PathBuf::from(std::env::var_os("SOOAVOICE_TEST_WAV").expect("SOOAVOICE_TEST_WAV"));
        let duree = ms(crate::audio::load_wav_16k_mono(&wav).unwrap().len() as u64 / 16);
        let modeles = crate::engine::models_dir();
        let cfg = crate::config::Config::default();
        let passe = |actif: bool| {
            let (ev_tx, ev) = unbounded();
            let sink = EventSink::detached(ev_tx);
            let (seg_tx, seg_rx) = crossbeam_channel::bounded(16);
            let (out_tx, out) = unbounded();
            let a = Apercu::new(actif);
            let e = crate::engine::EngineHandle::spawn_avec(cfg.engine.clone(), modeles.clone(), Default::default(), seg_rx, out_tx, sink.clone(), None).unwrap();
            e.brancher_apercu(a.clone());
            loop {
                match ev.recv_timeout(Duration::from_secs(30)).unwrap() {
                    AppEvent::Engine(EngineEvent::Backend(BackendState::Loading)) => {}
                    AppEvent::Engine(EngineEvent::Backend(BackendState::Gpu { .. })) => break,
                    x => panic!("{x:?}"),
                }
            }
            let opts = crate::audio::AudioOptions { apercu: Some(a.clone()), ..Default::default() };
            let audio = crate::audio::AudioHandle::spawn_with(modeles.join(&cfg.engine.vad_model), cfg.vad.clone(), seg_tx, sink, None, opts).unwrap();
            audio.start(CaptureSource::WavFile { path: wav.clone(), realtime: true });
            std::thread::sleep(duree + ms(2_500));
            audio.shutdown();
            e.shutdown();
            let apercus: Vec<(u64, Instant, String)> = a
                .textes()
                .try_iter()
                .filter_map(|x| match x {
                    Provisoire::Texte { phrase, prise, text } => Some((phrase, prise, text)),
                    Provisoire::Rejetee { .. } => None,
                })
                .collect();
            let ts: Vec<Transcript> = out.try_iter().collect();
            if actif {
                frappe_simulee(&apercus, &ts);
            }
            let finales: Vec<(String, u128)> =
                ts.into_iter().map(|t| (t.text, (t.transcribed_at - t.detected_at).as_millis())).collect();
            eprintln!("aperçu {actif} : {} aperçus, finales {finales:?}", apercus.len());
            (apercus, finales)
        };
        let (apercus, avec) = passe(true);
        let (rien, sans) = passe(false);
        assert!(rien.is_empty(), "réglage éteint");
        assert!(!apercus.is_empty(), "au moins un aperçu, même sur une carte occupée");
        assert!(apercus.windows(2).all(|p| p[0].0 <= p[1].0), "phrases dans l'ordre");
        let textes = |v: &[(String, u128)]| v.iter().map(|x| x.0.clone()).collect::<Vec<_>>();
        assert!(!avec.is_empty());
        assert_eq!(textes(&avec), textes(&sans), "texte final inchangé");
    }
}

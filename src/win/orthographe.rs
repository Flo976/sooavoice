//! Dictionnaire du français du poste : le vérificateur d'orthographe de Windows (ISpellChecker,
//! langue fr-FR), pour le correcteur (`sooavoice_correcteur::Dictionnaire`). Rien n'est téléchargé :
//! c'est le dictionnaire livré avec Windows. Il sert à une seule chose : savoir si une suite de mots
//! dictés est faite de vrais mots français, auquel cas elle ne devient jamais une forme du
//! vocabulaire de base (« mal caché » ne devient pas « malgache »).
//!
//! L'objet COM vit sur son propre fil (`sv-orthographe`, appartement multithread) ; les mots y
//! sont envoyés un par un et les réponses gardées en cache. Erreur : `None` (le correcteur le
//! compte alors comme français : dans le doute, rien n'est corrigé). Le temps est borné : un mot
//! sans réponse en [`DELAI_MOT`], ou plus de [`BUDGET_LENT`] de réponses lentes en
//! [`FENETRE`], met le vérificateur de côté pendant [`PAUSE`] ; le correcteur travaille alors
//! en mode coupé, comme sans dictionnaire (le côté sûr : voir `Dictionnaire::disponible`). Une
//! ouverture ratée est retentée après [`REESSAI_OUVERTURE`]. Le journal ne contient jamais de mot.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Sender, bounded, unbounded};
use tracing::{info, warn};

/// Délai d'une vérification (le dictionnaire est chargé à l'ouverture, par un premier mot).
const DELAI_MOT: Duration = Duration::from_millis(300);
/// Une réponse plus lente que ceci compte dans le budget des réponses lentes.
const LENT: Duration = Duration::from_millis(30);
/// Temps cumulé de réponses lentes permis sur une fenêtre (une phrase et son contrôle).
const BUDGET_LENT: Duration = Duration::from_millis(300);
const FENETRE: Duration = Duration::from_secs(2);
/// Durée pendant laquelle un vérificateur trop lent est mis de côté (mode coupé).
const PAUSE: Duration = Duration::from_secs(60);
/// Délai de l'ouverture du vérificateur.
const DELAI_OUVERTURE: Duration = Duration::from_secs(5);
/// Après une ouverture ratée, délai avant le prochain essai.
const REESSAI_OUVERTURE: Duration = Duration::from_secs(300);
/// Mots gardés en cache ; au-delà, le cache repart de zéro.
const CACHE_MAX: usize = 50_000;

type Requete = (String, Sender<Option<bool>>);

pub struct Orthographe {
    tx: Mutex<Sender<Requete>>,
    cache: Mutex<HashMap<String, bool>>,
    borne: Mutex<Borne>,
}

/// Le temps passé à attendre le vérificateur.
struct Borne {
    debut_fenetre: Instant,
    lent: Duration,
    pause_jusqua: Option<Instant>,
}

impl Orthographe {
    /// Pose la question au vérificateur et garde la réponse. `None` : pas de réponse à temps.
    fn demander(&self, mot: &str, delai: Duration) -> Option<Option<bool>> {
        let (rtx, rrx) = bounded(1);
        self.tx.lock().ok()?.send((mot.to_string(), rtx)).ok()?;
        let reponse = rrx.recv_timeout(delai).ok()?;
        if let (Some(r), Ok(mut c)) = (reponse, self.cache.lock()) {
            if c.len() >= CACHE_MAX {
                c.clear();
            }
            c.insert(mot.to_string(), r);
        }
        Some(reponse)
    }

    fn en_pause(&self) -> bool {
        let Ok(mut b) = self.borne.lock() else { return true };
        match b.pause_jusqua {
            Some(t) if Instant::now() < t => true,
            Some(_) => {
                b.pause_jusqua = None;
                info!("correcteur : dictionnaire fr-FR repris");
                false
            }
            None => false,
        }
    }

    /// Compte une attente ; au-delà de la borne, met le vérificateur de côté.
    fn compter(&self, attente: Duration, repondu: bool) {
        let Ok(mut b) = self.borne.lock() else { return };
        let maintenant = Instant::now();
        if maintenant.duration_since(b.debut_fenetre) > FENETRE {
            b.debut_fenetre = maintenant;
            b.lent = Duration::ZERO;
        }
        if attente > LENT {
            b.lent += attente;
        }
        if (!repondu || b.lent > BUDGET_LENT) && b.pause_jusqua.is_none() {
            b.pause_jusqua = Some(maintenant + PAUSE);
            b.lent = Duration::ZERO;
            warn!(pause_s = PAUSE.as_secs(), "correcteur : dictionnaire fr-FR trop lent, mode coupé (sans dictionnaire) le temps de la pause");
        }
    }
}

impl sooavoice_correcteur::Dictionnaire for Orthographe {
    fn est_francais(&self, mot: &str) -> Option<bool> {
        if let Some(&connu) = self.cache.lock().ok()?.get(mot) {
            return Some(connu);
        }
        if self.en_pause() {
            return None;
        }
        let t0 = Instant::now();
        let reponse = self.demander(mot, DELAI_MOT);
        // Fil du vérificateur mort : compté comme un délai dépassé (mode coupé).
        self.compter(t0.elapsed(), reponse.is_some());
        reponse.flatten()
    }

    fn disponible(&self) -> bool {
        !self.en_pause()
    }
}

/// Le même dictionnaire, pour un long texte lu en arrière-plan (« Mots à vérifier » après une
/// réunion) : il attend plus longtemps, et ses attentes ne comptent pas dans la borne de la dictée,
/// qu'une suite de milliers de mots mettrait en pause. Un seul mot sans réponse : il n'insiste pas.
pub struct Patient {
    dictionnaire: Arc<Orthographe>,
    muet: std::sync::atomic::AtomicBool,
}

/// Délai d'un mot pour [`Patient`].
const DELAI_PATIENT: Duration = Duration::from_secs(2);

impl Patient {
    pub fn new(dictionnaire: Arc<Orthographe>) -> Self {
        Self { dictionnaire, muet: Default::default() }
    }
}

impl sooavoice_correcteur::Dictionnaire for Patient {
    fn est_francais(&self, mot: &str) -> Option<bool> {
        use std::sync::atomic::Ordering::Relaxed;
        if let Some(&connu) = self.dictionnaire.cache.lock().ok()?.get(mot) {
            return Some(connu);
        }
        if self.muet.load(Relaxed) {
            return None;
        }
        let r = self.dictionnaire.demander(mot, DELAI_PATIENT);
        self.muet.store(r.is_none(), Relaxed);
        r.flatten()
    }
}

/// Pas de dictionnaire fr-FR sur ce poste : ne sait rien, donc rien n'est appris.
pub struct Absent;

impl sooavoice_correcteur::Dictionnaire for Absent {
    fn est_francais(&self, _: &str) -> Option<bool> {
        None
    }
}

/// Le dictionnaire du poste, ouvert au premier appel (None : fr-FR absent ou vérificateur
/// indisponible ; le correcteur travaille alors sans dictionnaire). Une ouverture ratée est
/// retentée après [`REESSAI_OUVERTURE`], au lieu de rester ratée jusqu'à la fin du processus.
pub fn francais() -> Option<Arc<Orthographe>> {
    static D: Mutex<(Option<Arc<Orthographe>>, Option<Instant>)> = Mutex::new((None, None));
    let mut d = D.lock().ok()?;
    if let Some(o) = &d.0 {
        return Some(o.clone());
    }
    if d.1.is_some_and(|t| Instant::now() < t) {
        return None;
    }
    match ouvrir() {
        Ok(o) => {
            info!("correcteur : dictionnaire fr-FR de Windows ouvert");
            let o = Arc::new(o);
            d.0 = Some(o.clone());
            Some(o)
        }
        Err(e) => {
            warn!(reessai_s = REESSAI_OUVERTURE.as_secs(), "correcteur : pas de dictionnaire fr-FR ({e}) : mode coupé, nouvel essai plus tard");
            d.1 = Some(Instant::now() + REESSAI_OUVERTURE);
            None
        }
    }
}

fn ouvrir() -> Result<Orthographe, String> {
    let (tx, rx) = unbounded::<Requete>();
    let (pret_tx, pret_rx) = bounded::<Result<(), String>>(1);
    std::thread::Builder::new()
        .name("sv-orthographe".into())
        .spawn(move || {
            let c = match verificateur() {
                Ok(c) => {
                    // Un premier mot charge le dictionnaire avant de dire l'ouverture faite : les
                    // mots suivants répondent dans le délai court de DELAI_MOT.
                    let _ = verifier(&c, "bonjour");
                    let _ = pret_tx.send(Ok(()));
                    c
                }
                Err(e) => {
                    let _ = pret_tx.send(Err(e));
                    return;
                }
            };
            for (mot, r) in rx {
                let _ = r.send(verifier(&c, &mot));
            }
        })
        .map_err(|e| format!("fil impossible : {e}"))?;
    pret_rx.recv_timeout(DELAI_OUVERTURE).map_err(|_| "pas de réponse du vérificateur".to_string())??;
    let borne = Borne { debut_fenetre: Instant::now(), lent: Duration::ZERO, pause_jusqua: None };
    Ok(Orthographe { tx: Mutex::new(tx), cache: Mutex::default(), borne: Mutex::new(borne) })
}

fn verificateur() -> Result<windows::Win32::Globalization::ISpellChecker, String> {
    use windows::Win32::Globalization::{ISpellCheckerFactory, SpellCheckerFactory};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    use windows::core::w;
    // SAFETY : COM initialisé sur ce fil, qui garde l'objet jusqu'à la fin du processus ; chaînes
    // constantes terminées par zéro.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().map_err(|e| format!("COM : {e}"))?;
        let f: ISpellCheckerFactory = CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| format!("fabrique : {e}"))?;
        if !f.IsSupported(w!("fr-FR")).map_err(|e| format!("langue : {e}"))?.as_bool() {
            return Err("langue fr-FR non installée".into());
        }
        f.CreateSpellChecker(w!("fr-FR")).map_err(|e| format!("vérificateur : {e}"))
    }
}

/// Le mot (tel qu'écrit) est-il connu ? None : erreur du vérificateur.
fn verifier(c: &windows::Win32::Globalization::ISpellChecker, mot: &str) -> Option<bool> {
    use windows::Win32::Foundation::S_OK;
    use windows::core::HSTRING;
    // SAFETY : chaîne HSTRING vivante le temps de l'appel ; erreurs lues une à une.
    unsafe {
        let erreurs = c.Check(&HSTRING::from(mot)).ok()?;
        let mut e = None;
        let hr = erreurs.Next(&mut e);
        if hr.is_err() {
            return None;
        }
        Some(!(hr == S_OK && e.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sooavoice_correcteur::Dictionnaire;

    /// Le corpus du test de propriété du correcteur (prénoms, noms malgaches, vocabulaire de
    /// l'utilisateur factice), partagé avec crates/sooavoice-correcteur/tests/propriete_vocabulaire.rs.
    #[allow(dead_code)]
    mod corpus {
        include!("../../crates/sooavoice-correcteur/tests/commun/mod.rs");
    }

    /// Vérificateur bloqué : le premier mot sans réponse met le dictionnaire de côté, les suivants
    /// rendent `None` sans attendre, et le vocabulaire travaille en mode coupé (sans dictionnaire).
    #[test]
    fn verificateur_bloque_mode_coupe() {
        let (tx, _muet) = unbounded::<Requete>();
        let borne = Borne { debut_fenetre: Instant::now(), lent: Duration::ZERO, pause_jusqua: None };
        let d = Arc::new(Orthographe { tx: Mutex::new(tx), cache: Mutex::default(), borne: Mutex::new(borne) });
        assert!(d.disponible());
        let t0 = Instant::now();
        assert_eq!(d.est_francais("caché"), None);
        assert!(!d.disponible());
        for m in ["botte", "recul", "son", "net"] {
            assert_eq!(d.est_francais(m), None);
        }
        assert!(t0.elapsed() < DELAI_MOT + Duration::from_millis(200), "{:?}", t0.elapsed());
        let v = sooavoice_correcteur::Vocab::mots(["Sonnet"]).avec_dictionnaire(d);
        assert!(v.a_un_dictionnaire());
        // Mode coupé : plusieurs mots ne vont jamais vers une forme, même de l'utilisateur.
        assert_eq!(sooavoice_correcteur::passe("Malgré son net recul.", &v), "Malgré son net recul.");
    }

    /// Vérificateur bloqué : le dictionnaire patient n'attend qu'une fois, et ne met pas en pause
    /// celui de la dictée.
    #[test]
    fn patient_n_insiste_pas_et_ne_coupe_pas_la_dictee() {
        let (tx, _muet) = unbounded::<Requete>();
        let borne = Borne { debut_fenetre: Instant::now(), lent: Duration::ZERO, pause_jusqua: None };
        let d = Arc::new(Orthographe { tx: Mutex::new(tx), cache: Mutex::default(), borne: Mutex::new(borne) });
        let p = Patient::new(d.clone());
        let t0 = Instant::now();
        for m in ["botte", "recul", "son", "net"] {
            assert_eq!(p.est_francais(m), None);
        }
        assert!(t0.elapsed() < DELAI_PATIENT + Duration::from_millis(500), "{:?}", t0.elapsed());
        assert!(d.disponible());
    }

    /// Troisième relecture (d) : le test de propriété aux noms, contre le vrai dictionnaire du poste
    /// (Windows connaît « Claudia », pas « claudia » ni « Soa »), pour la base seule et pour la base
    /// avec un vocabulaire de l'utilisateur fait de mots français, sur les phrases aux noms et sur
    /// le corpus ordinaire. Le dictionnaire doit rester disponible jusqu'au bout (sinon le test
    /// n'aurait vérifié que le mode coupé). Ignoré par défaut : dépend des langues installées.
    #[test]
    #[ignore]
    fn noms_contre_le_dictionnaire_du_poste() {
        let d = francais().expect("fr-FR");
        for (m, connu) in [("Claudia", true), ("claudia", false), ("Soa", false), ("à", true), ("caché", true)] {
            assert_eq!(d.est_francais(m), Some(connu), "{m}");
        }
        let formes = corpus::formes_visees();
        let ordinaires: Vec<String> = corpus::lignes(corpus::CORPUS).into_iter().map(String::from).collect();
        let mut toutes = Vec::new();
        let mut essais = 0;
        for v in [corpus::vocab_base().avec_dictionnaire(d.clone()), corpus::vocab_utilisateur_et_base().avec_dictionnaire(d.clone())] {
            for phrases in [corpus::phrases_avec_noms(), ordinaires.clone()] {
                let (f, n) = corpus::fautes(&phrases, &v, &formes);
                toutes.extend(f);
                essais += n;
            }
        }
        println!("[essais] {essais}");
        assert!(d.disponible(), "dictionnaire mis de côté pendant le test : seul le mode coupé a été vérifié");
        assert!(toutes.is_empty(), "{} fautes :\n{}", toutes.len(), toutes.join("\n"));
    }

    /// Sur un poste qui a fr-FR : les vrais mots sont connus, une transcription ratée ne l'est
    /// pas. Ignoré par défaut : dépend des langues installées.
    #[test]
    #[ignore]
    fn dictionnaire_du_poste() {
        let d = francais().expect("fr-FR");
        for m in ["caché", "botte", "recul", "codé", "arrive", "passion"] {
            assert_eq!(d.est_francais(m), Some(true), "{m}");
        }
        for m in ["malcaché", "pentest", "Vitest", "sooavoice", "vienst"] {
            assert_eq!(d.est_francais(m), Some(false), "{m}");
        }
    }

    /// Contre-relecture (A1) : chaque paire de la table de base livrée a, à gauche, au moins un mot
    /// que le dictionnaire du poste ne connaît pas (sinon « Claude code sans relâche » deviendrait
    /// « Claude Code »). Affiche les mots connus, à recopier dans
    /// crates/sooavoice-correcteur/testdata/dico-table-base.txt. Ignoré par défaut : dépend des
    /// langues installées.
    #[test]
    #[ignore]
    fn table_de_base_hors_dictionnaire() {
        let d = francais().expect("fr-FR");
        let exclues = crate::vocab::base_replacements_vrais_mots();
        let base: Vec<_> = crate::vocab::base_replacements().into_iter().filter(|r| !exclues.iter().any(|e| e.from == r.from && e.to == r.to)).collect();
        let mut connus = std::collections::BTreeSet::new();
        for r in crate::vocab::base_replacements() {
            for m in r.from.split(|c: char| !c.is_alphanumeric()).filter(|m| m.chars().count() > 1 && !m.chars().any(|c| c.is_ascii_digit())) {
                // Comme le correcteur : un mot tout en capitales est vérifié en minuscules.
                let q = if m.chars().all(char::is_uppercase) { m.to_lowercase() } else { m.to_string() };
                if d.est_francais(&q) != Some(false) {
                    connus.insert(q);
                }
            }
        }
        println!("[connus] {}", connus.into_iter().collect::<Vec<_>>().join("|"));
        let v = sooavoice_correcteur::Vocab::de_base(Vec::<String>::new(), base.iter().map(|r| (r.from.clone(), r.to.clone()))).avec_dictionnaire(d);
        let refusees = v.paires_de_vrais_mots();
        assert!(refusees.is_empty(), "paires de base faites de vrais mots : {refusees:?}");
    }
}

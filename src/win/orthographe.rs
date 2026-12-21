//! Dictionnaire du français du poste : le vérificateur d'orthographe de Windows (ISpellChecker,
//! langue fr-FR), pour le correcteur (`sooavoice_correcteur::Dictionnaire`). Rien n'est téléchargé :
//! c'est le dictionnaire livré avec Windows. Il sert à une seule chose : savoir si une suite de mots
//! dictés est faite de vrais mots français, auquel cas elle ne devient jamais une forme du
//! vocabulaire de base (« mal caché » ne devient pas « malgache »).
//!
//! L'objet COM vit sur son propre fil (`sv-orthographe`, appartement multithread) ; les mots y
//! sont envoyés un par un et les réponses gardées en cache. Mot non vérifié à temps, ou erreur :
//! `None` (le correcteur le compte alors comme français : dans le doute, rien n'est corrigé).
//! Le journal ne contient jamais de mot.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crossbeam_channel::{Sender, bounded, unbounded};
use tracing::{info, warn};

/// Délai d'une vérification (le premier appel charge le dictionnaire).
const DELAI_MOT: Duration = Duration::from_millis(800);
/// Délai de l'ouverture du vérificateur.
const DELAI_OUVERTURE: Duration = Duration::from_secs(5);
/// Mots gardés en cache ; au-delà, le cache repart de zéro.
const CACHE_MAX: usize = 50_000;

type Requete = (String, Sender<Option<bool>>);

pub struct Orthographe {
    tx: Mutex<Sender<Requete>>,
    cache: Mutex<HashMap<String, bool>>,
}

impl sooavoice_correcteur::Dictionnaire for Orthographe {
    fn est_francais(&self, mot: &str) -> Option<bool> {
        if let Some(&connu) = self.cache.lock().ok()?.get(mot) {
            return Some(connu);
        }
        let (rtx, rrx) = bounded(1);
        self.tx.lock().ok()?.send((mot.to_string(), rtx)).ok()?;
        let r = rrx.recv_timeout(DELAI_MOT).ok().flatten()?;
        if let Ok(mut c) = self.cache.lock() {
            if c.len() >= CACHE_MAX {
                c.clear();
            }
            c.insert(mot.to_string(), r);
        }
        Some(r)
    }
}

/// Le dictionnaire du poste, ouvert une fois (None : fr-FR absent ou vérificateur indisponible ;
/// le correcteur travaille alors sans dictionnaire).
pub fn francais() -> Option<Arc<Orthographe>> {
    static D: OnceLock<Option<Arc<Orthographe>>> = OnceLock::new();
    D.get_or_init(|| match ouvrir() {
        Ok(d) => {
            info!("correcteur : dictionnaire fr-FR de Windows ouvert");
            Some(Arc::new(d))
        }
        Err(e) => {
            warn!("correcteur : pas de dictionnaire fr-FR ({e}) : aucun rapprochement de plusieurs mots vers le vocabulaire de base");
            None
        }
    })
    .clone()
}

fn ouvrir() -> Result<Orthographe, String> {
    let (tx, rx) = unbounded::<Requete>();
    let (pret_tx, pret_rx) = bounded::<Result<(), String>>(1);
    std::thread::Builder::new()
        .name("sv-orthographe".into())
        .spawn(move || {
            let c = match verificateur() {
                Ok(c) => {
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
    Ok(Orthographe { tx: Mutex::new(tx), cache: Mutex::default() })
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

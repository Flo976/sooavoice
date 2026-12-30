//! Dictionnaire du français pour le correcteur, sous Linux et macOS : celui de Grammalecte, livré dans le
//! programme (res/dictionnaire, licence MPL 2.0). « Toutes variantes » : les graphies d'avant et d'après
//! 1990 sont de vrais mots, comme pour Windows.

use std::sync::{Arc, LazyLock};
use std::time::Instant;

pub use crate::win::commun::Absent;

const AFFIXES: &str = include_str!("../../../res/dictionnaire/fr-toutesvariantes.aff");
const MOTS: &str = include_str!("../../../res/dictionnaire/fr-toutesvariantes.dic");

pub struct Orthographe(spellbook::Dictionary);

impl sooavoice_correcteur::Dictionnaire for Orthographe {
    fn est_francais(&self, mot: &str) -> Option<bool> {
        Some(self.0.check(mot))
    }
}

/// Le même dictionnaire, pour un long texte lu en arrière-plan. Il répond en quelques microsecondes : rien
/// à attendre ici, contrairement à celui de Windows.
pub struct Patient(Arc<Orthographe>);

impl Patient {
    pub fn new(dictionnaire: Arc<Orthographe>) -> Self {
        Self(dictionnaire)
    }
}

impl sooavoice_correcteur::Dictionnaire for Patient {
    fn est_francais(&self, mot: &str) -> Option<bool> {
        self.0.est_francais(mot)
    }
}

/// Lu au premier appel, gardé ensuite.
pub fn francais() -> Option<Arc<Orthographe>> {
    static D: LazyLock<Option<Arc<Orthographe>>> = LazyLock::new(|| {
        let t = Instant::now();
        match spellbook::Dictionary::new(AFFIXES, MOTS) {
            Ok(d) => {
                tracing::info!(ms = t.elapsed().as_millis() as u64, "correcteur : dictionnaire français ouvert");
                Some(Arc::new(Orthographe(d)))
            }
            Err(e) => {
                tracing::warn!("correcteur : dictionnaire français illisible ({e}) : mode coupé");
                None
            }
        }
    });
    D.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sooavoice_correcteur::Dictionnaire;

    /// Le corpus du test de propriété du correcteur, partagé avec
    /// crates/sooavoice-correcteur/tests/propriete_vocabulaire.rs.
    #[allow(dead_code)]
    mod corpus {
        include!("../../../crates/sooavoice-correcteur/tests/commun/mod.rs");
    }

    /// Les mots dont dépendent les règles du correcteur ; les mêmes réponses que Windows.
    #[test]
    fn mots_connus_et_inconnus() {
        let d = francais().unwrap();
        for m in ["caché", "botte", "recul", "codé", "arrive", "passion", "à", "Claudia", "Claude", "cœur", "aujourd'hui", "l'eau", "l’eau", "mangeassions"] {
            assert_eq!(d.est_francais(m), Some(true), "{m}");
        }
        for m in ["malcaché", "pentest", "Vitest", "sooavoice", "vienst", "claudia", "Soa"] {
            assert_eq!(d.est_francais(m), Some(false), "{m}");
        }
        // Les deux orthographes.
        for m in ["connaître", "connaitre", "oignon", "ognon", "événement", "évènement"] {
            assert_eq!(d.est_francais(m), Some(true), "{m}");
        }
    }

    /// Les noms des phrases ne deviennent jamais une forme du vocabulaire, base seule ou avec celui de
    /// l'utilisateur. Le même essai que contre le dictionnaire de Windows.
    #[test]
    fn noms_contre_le_dictionnaire_livre() {
        let d = francais().unwrap();
        let formes = corpus::formes_visees();
        let ordinaires: Vec<String> = corpus::lignes(corpus::CORPUS).into_iter().map(String::from).collect();
        let mut toutes = Vec::new();
        for v in [corpus::vocab_base().avec_dictionnaire(d.clone()), corpus::vocab_utilisateur_et_base().avec_dictionnaire(d.clone())] {
            for phrases in [corpus::phrases_avec_noms(), ordinaires.clone()] {
                toutes.extend(corpus::fautes(&phrases, &v, &formes).0);
            }
        }
        assert!(toutes.is_empty(), "{} fautes :\n{}", toutes.len(), toutes.join("\n"));
    }

    /// Chaque paire de la table de base a, à gauche, un mot que ce dictionnaire ne connaît pas. Sauf les
    /// paires de casse seule, jamais appliquées comme paires (`paire_permise`) : « claude » est ici un vrai
    /// mot, la prune reine-claude.
    #[test]
    fn table_de_base_hors_dictionnaire() {
        let exclues = crate::vocab::base_replacements_vrais_mots();
        let base = crate::vocab::base_replacements().into_iter().filter(|r| !exclues.iter().any(|e| e.from == r.from && e.to == r.to)).map(|r| (r.from, r.to)).filter(|(mal, bon)| mal.to_lowercase() != bon.to_lowercase());
        let refusees = sooavoice_correcteur::Vocab::de_base(Vec::<String>::new(), base).avec_dictionnaire(francais().unwrap()).paires_de_vrais_mots();
        assert!(refusees.is_empty(), "paires de base faites de vrais mots : {refusees:?}");
    }
}

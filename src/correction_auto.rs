//! Mode « correction auto » : la minuterie de silence (logique pure, temps injecté ; le branchement
//! est dans `app::output_loop`). Contrat : docs/superpowers/specs/2026-12-21-correcteur-design.md §1 bis.
//!
//! - Une phrase tapée arme la minuterie ; après `delai` sans frappe, clic ni parole, la correction
//!   de ce qui n'a pas encore été corrigé est lancée (même flux que « Amboary »).
//! - Une parole sans phrase tapée (toux, mot trop court, commande) fait repartir la minuterie à la
//!   fin de la parole ; une frappe ou un clic la désarme (le champ n'est plus sûr).
//! - Correction en cours : toute parole, frappe ou clic l'annule, sans rien écrire.
//!
//! L'état du monde (compteur des saisies, début de la dernière parole, parole en cours) est relevé
//! par l'appelant à chaque tic : aucune horloge ni aucun global ici.

use std::time::{Duration, Instant};

/// Intervalle de sondage pendant l'attente et pendant une correction (parole, frappe, clic).
pub const SONDE: Duration = Duration::from_millis(100);
/// Au-delà, une correction lancée sans réponse est oubliée (service arrêté) : la minuterie repart.
pub const EN_COURS_MAX: Duration = Duration::from_secs(30);
/// Bornes du silence réglable (secondes).
pub const DELAI_MIN_S: u32 = 1;
pub const DELAI_MAX_S: u32 = 10;

/// Silence avant la correction, borné de 1 à 10 s.
pub fn delai(secondes: u32) -> Duration {
    Duration::from_secs(secondes.clamp(DELAI_MIN_S, DELAI_MAX_S) as u64)
}

/// Ce que l'appelant relève à chaque tic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observation {
    /// Frappes et clics réels de l'utilisateur (`userinput::strict_seq`).
    pub saisie: u64,
    /// Début de la dernière parole détectée (`vad::last_dictation_onset`).
    pub parole: Option<Instant>,
    /// Parole en cours (`vad::user_speaking`).
    pub parle: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Etat {
    Repos,
    /// Silence compté depuis `depuis` ; `vu` = l'état du monde à l'armement.
    Armee { depuis: Instant, vu: Observation },
    /// Correction lancée à `depuis`, sans réponse encore.
    EnCours { depuis: Instant, vu: Observation },
}

/// Décision d'un tic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Rien à faire avant ce délai (None : rien d'armé, attendre la prochaine phrase).
    Attendre(Option<Duration>),
    /// Lancer la correction de ce qui n'est pas encore corrigé.
    Lancer,
    /// Annuler la correction en cours (parole, frappe ou clic), sans rien écrire.
    Annuler,
}

/// La minuterie.
#[derive(Debug, Clone, Copy)]
pub struct Minuterie {
    etat: Etat,
}

impl Default for Minuterie {
    fn default() -> Self {
        Self { etat: Etat::Repos }
    }
}

impl Minuterie {
    /// Une phrase vient d'être tapée : la minuterie (re)part, même pendant une correction (que la
    /// nouvelle phrase a déjà annulée).
    pub fn phrase_tapee(&mut self, maintenant: Instant, vu: Observation) {
        self.etat = Etat::Armee { depuis: maintenant, vu };
    }

    /// Phrase qui n'a rien tapé (commande, phrase du pilote, refus) : plus rien à attendre. Une
    /// correction en cours n'est pas touchée (la nouvelle phrase l'a déjà annulée).
    pub fn autre_phrase(&mut self) {
        if matches!(self.etat, Etat::Armee { .. }) {
            self.etat = Etat::Repos;
        }
    }

    /// La correction lancée a répondu (écrite ou non).
    pub fn terminee(&mut self) {
        if matches!(self.etat, Etat::EnCours { .. }) {
            self.etat = Etat::Repos;
        }
    }

    /// Mode éteint ou bloqué (pilote, réunion) : tout s'arrête. Vrai s'il faut annuler une correction
    /// en cours.
    pub fn couper(&mut self) -> bool {
        let en_cours = self.en_cours();
        self.etat = Etat::Repos;
        en_cours
    }

    pub fn en_cours(&self) -> bool {
        matches!(self.etat, Etat::EnCours { .. })
    }

    #[cfg(test)]
    pub fn armee(&self) -> bool {
        matches!(self.etat, Etat::Armee { .. })
    }

    /// Un tic : relevé `vu` à `maintenant`, silence demandé `delai`.
    pub fn tic(&mut self, maintenant: Instant, vu: Observation, delai: Duration) -> Action {
        match self.etat {
            Etat::Repos => Action::Attendre(None),
            Etat::Armee { depuis, vu: avant } => {
                if vu.saisie != avant.saisie {
                    self.etat = Etat::Repos;
                    return Action::Attendre(None);
                }
                // Parole en cours, ou finie sans phrase : le silence recommence maintenant.
                let depuis = if vu.parle || vu.parole != avant.parole { maintenant } else { depuis };
                let ecoule = maintenant.saturating_duration_since(depuis);
                if !vu.parle && ecoule >= delai {
                    self.etat = Etat::EnCours { depuis: maintenant, vu };
                    return Action::Lancer;
                }
                self.etat = Etat::Armee { depuis, vu };
                Action::Attendre(Some((delai - ecoule.min(delai)).clamp(Duration::from_millis(1), SONDE)))
            }
            Etat::EnCours { depuis, vu: avant } => {
                if vu.parle || vu.saisie != avant.saisie || vu.parole != avant.parole {
                    self.etat = Etat::Repos;
                    return Action::Annuler;
                }
                if maintenant.saturating_duration_since(depuis) >= EN_COURS_MAX {
                    self.etat = Etat::Repos;
                    return Action::Attendre(None);
                }
                Action::Attendre(Some(SONDE))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn calme(saisie: u64, parole: Option<Instant>) -> Observation {
        Observation { saisie, parole, parle: false }
    }

    /// Avance de `SONDE` en `SONDE` jusqu'à une action autre qu'attendre (ou `max`).
    fn jusqu_a(m: &mut Minuterie, t0: Instant, de: u64, max: u64, vu: Observation, d: Duration) -> Option<(u64, Action)> {
        let mut t = de;
        while t <= max {
            match m.tic(t0 + ms(t), vu, d) {
                Action::Attendre(Some(_)) => t += 50,
                a => return Some((t, a)),
            }
        }
        None
    }

    #[test]
    fn bornes_du_delai() {
        assert_eq!(delai(0), Duration::from_secs(1));
        assert_eq!(delai(2), Duration::from_secs(2));
        assert_eq!(delai(99), Duration::from_secs(10));
    }

    #[test]
    fn repos_sans_phrase() {
        let t0 = Instant::now();
        let mut m = Minuterie::default();
        assert_eq!(m.tic(t0 + ms(5_000), calme(0, None), delai(2)), Action::Attendre(None));
    }

    /// Phrase tapée puis silence : correction lancée au bout du délai, pas avant.
    #[test]
    fn silence_puis_correction() {
        let t0 = Instant::now();
        let p = Some(t0);
        let mut m = Minuterie::default();
        m.phrase_tapee(t0, calme(7, p));
        let a = m.tic(t0 + ms(500), calme(7, p), delai(2));
        assert_eq!(a, Action::Attendre(Some(SONDE)));
        assert_eq!(m.tic(t0 + ms(1_950), calme(7, p), delai(2)), Action::Attendre(Some(ms(50))));
        assert_eq!(m.tic(t0 + ms(2_000), calme(7, p), delai(2)), Action::Lancer);
        assert!(m.en_cours());
        // Pas de seconde correction tant que la première n'a pas répondu.
        assert_eq!(m.tic(t0 + ms(2_100), calme(7, p), delai(2)), Action::Attendre(Some(SONDE)));
        m.terminee();
        assert_eq!(m.tic(t0 + ms(9_000), calme(7, p), delai(2)), Action::Attendre(None), "une seule fois");
    }

    /// Délai réglé à 5 s.
    #[test]
    fn delai_regle() {
        let t0 = Instant::now();
        let mut m = Minuterie::default();
        m.phrase_tapee(t0, calme(0, None));
        assert_eq!(jusqu_a(&mut m, t0, 0, 20_000, calme(0, None), delai(5)), Some((5_000, Action::Lancer)));
    }

    /// Une frappe ou un clic pendant l'attente désarme, sans rien lancer.
    #[test]
    fn frappe_desarme() {
        let t0 = Instant::now();
        let mut m = Minuterie::default();
        m.phrase_tapee(t0, calme(3, None));
        assert_eq!(m.tic(t0 + ms(800), calme(4, None), delai(2)), Action::Attendre(None));
        assert!(!m.armee());
        assert_eq!(m.tic(t0 + ms(5_000), calme(4, None), delai(2)), Action::Attendre(None));
    }

    /// Une parole sans phrase (toux) : la minuterie repart à la fin de la parole.
    #[test]
    fn parole_fait_repartir() {
        let t0 = Instant::now();
        let mut m = Minuterie::default();
        m.phrase_tapee(t0, calme(0, Some(t0)));
        let p2 = Some(t0 + ms(1_500));
        // Parole de 1,5 s à 2,5 s : jamais de correction pendant.
        for t in (1_500..=2_500).step_by(100) {
            let a = m.tic(t0 + ms(t), Observation { saisie: 0, parole: p2, parle: true }, delai(2));
            assert_eq!(a, Action::Attendre(Some(SONDE)), "à {t} ms");
        }
        // Fin de la parole à 2,5 s : 2 s de silence à compter de là.
        assert_eq!(jusqu_a(&mut m, t0, 2_500, 10_000, calme(0, p2), delai(2)), Some((4_500, Action::Lancer)));
    }

    /// Nouvelle parole détectée entre deux tics (déjà finie) : le silence recommence aussi.
    #[test]
    fn parole_entre_deux_tics() {
        let t0 = Instant::now();
        let mut m = Minuterie::default();
        m.phrase_tapee(t0, calme(0, Some(t0)));
        let p2 = Some(t0 + ms(1_000));
        assert_eq!(m.tic(t0 + ms(1_900), calme(0, p2), delai(2)), Action::Attendre(Some(SONDE)));
        assert_eq!(jusqu_a(&mut m, t0, 2_000, 10_000, calme(0, p2), delai(2)), Some((3_900, Action::Lancer)));
    }

    /// Correction en cours : parole, frappe ou clic l'annulent.
    #[test]
    fn annulation_pendant_le_calcul() {
        let t0 = Instant::now();
        for interruption in [
            Observation { saisie: 0, parole: None, parle: true },
            calme(1, None),
            calme(0, Some(t0 + ms(2_050))),
        ] {
            let mut m = Minuterie::default();
            m.phrase_tapee(t0, calme(0, None));
            assert_eq!(m.tic(t0 + ms(2_000), calme(0, None), delai(2)), Action::Lancer);
            assert_eq!(m.tic(t0 + ms(2_100), interruption, delai(2)), Action::Annuler, "{interruption:?}");
            assert!(!m.en_cours());
            // Rien de relancé tant qu'aucune phrase n'est tapée.
            assert_eq!(m.tic(t0 + ms(9_000), interruption, delai(2)), Action::Attendre(None));
        }
    }

    /// Une nouvelle phrase pendant le calcul réarme (la phrase a déjà annulé la correction).
    #[test]
    fn nouvelle_phrase_pendant_le_calcul() {
        let t0 = Instant::now();
        let mut m = Minuterie::default();
        m.phrase_tapee(t0, calme(0, None));
        assert_eq!(m.tic(t0 + ms(2_000), calme(0, None), delai(2)), Action::Lancer);
        let p = Some(t0 + ms(2_100));
        m.phrase_tapee(t0 + ms(3_000), calme(0, p));
        assert!(m.armee());
        m.terminee(); // réponse (annulée) de la première : sans effet sur la minuterie armée
        assert!(m.armee());
        assert_eq!(jusqu_a(&mut m, t0, 3_000, 10_000, calme(0, p), delai(2)), Some((5_000, Action::Lancer)));
    }

    /// Commande ou phrase non tapée : désarme, sans toucher à une correction en cours.
    #[test]
    fn autre_phrase() {
        let t0 = Instant::now();
        let mut m = Minuterie::default();
        m.phrase_tapee(t0, calme(0, None));
        m.autre_phrase();
        assert_eq!(m.tic(t0 + ms(5_000), calme(0, None), delai(2)), Action::Attendre(None));
        m.phrase_tapee(t0, calme(0, None));
        assert_eq!(m.tic(t0 + ms(2_000), calme(0, None), delai(2)), Action::Lancer);
        m.autre_phrase();
        assert!(m.en_cours());
    }

    /// Mode coupé : tout s'arrête ; une correction en cours est à annuler.
    #[test]
    fn couper() {
        let t0 = Instant::now();
        let mut m = Minuterie::default();
        m.phrase_tapee(t0, calme(0, None));
        assert!(!m.couper());
        assert_eq!(m.tic(t0 + ms(5_000), calme(0, None), delai(2)), Action::Attendre(None));
        m.phrase_tapee(t0, calme(0, None));
        assert_eq!(m.tic(t0 + ms(2_000), calme(0, None), delai(2)), Action::Lancer);
        assert!(m.couper());
        assert!(!m.en_cours());
    }

    /// Correction sans réponse (service arrêté) : oubliée au bout de `EN_COURS_MAX`.
    #[test]
    fn reponse_jamais_venue() {
        let t0 = Instant::now();
        let mut m = Minuterie::default();
        m.phrase_tapee(t0, calme(0, None));
        assert_eq!(m.tic(t0 + ms(2_000), calme(0, None), delai(2)), Action::Lancer);
        assert_eq!(m.tic(t0 + ms(2_000) + EN_COURS_MAX, calme(0, None), delai(2)), Action::Attendre(None));
        assert!(!m.en_cours());
    }
}

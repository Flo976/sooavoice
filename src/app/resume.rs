//! Résumé des réunions, côté App : quand il part, la file, ce que la page en montre.
//!
//! [`Resumes`] est la file elle-même, sans fenêtre ni fil. Un résumé à la fois ; le modèle et
//! l'écriture sont dans `meeting::redacteur`.

use super::page::{Reponse, fait, refus};
use super::*;
use crate::meeting::redacteur::{self, Echec, Lieux, Nouvelle, Signaux};
use crate::ui::principale::{Evenement, donnees, etat, pont, resume as vue};
use std::collections::VecDeque;
use std::path::Path;

/// Mots à vérifier proposés par une bulle et jamais ouverts : le résumé n'attend pas plus longtemps.
const PATIENCE: Duration = Duration::from_secs(10 * 60);

struct EnCours {
    dossier: PathBuf,
    signaux: Arc<Signaux>,
    fil: Option<std::thread::JoinHandle<()>>,
    /// None : il attend la fin d'une réunion.
    part: Option<u8>,
    /// Demandé par un bouton, et non à la fin d'une réunion.
    demande: bool,
}

#[derive(Default)]
pub(crate) struct Resumes {
    /// Réunion finie dont les mots sont peut-être encore à vérifier, et depuis quand.
    a_venir: Option<(PathBuf, Instant)>,
    file: VecDeque<(PathBuf, bool)>,
    en_cours: Option<EnCours>,
    /// Dernier échec d'une réunion, montré jusqu'au prochain essai.
    echecs: Vec<(PathBuf, Echec)>,
}

impl Resumes {
    /// Compte rendu écrit avec ses noms.
    pub(super) fn prevoir(&mut self, dossier: PathBuf, maintenant: Instant) {
        // La réunion d'avant n'attend plus ses mots : sa liste vient d'être rangée.
        if let Some((d, _)) = self.a_venir.take() {
            self.ajouter(d, false);
        }
        self.a_venir = Some((dossier, maintenant));
    }

    /// `mots_en_cours` : l'étape des mots de cette réunion n'est pas finie.
    fn mots_finis(&mut self, mots_en_cours: impl FnOnce(&Path) -> bool, maintenant: Instant) {
        let pret = self.a_venir.as_ref().is_some_and(|(d, depuis)| !mots_en_cours(d) || maintenant.duration_since(*depuis) >= PATIENCE);
        if pret && let Some((d, _)) = self.a_venir.take() {
            self.ajouter(d, false);
        }
    }

    /// Faux : il est déjà demandé.
    fn ajouter(&mut self, dossier: PathBuf, demande: bool) -> bool {
        if self.a_venir.as_ref().is_some_and(|(d, _)| *d == dossier) {
            self.a_venir = None;
        }
        if self.en_cours.as_ref().is_some_and(|e| e.dossier == dossier) || self.file.iter().any(|(d, _)| *d == dossier) {
            return false;
        }
        self.echecs.retain(|(d, _)| *d != dossier);
        self.file.push_back((dossier, demande));
        true
    }

    /// Réglage coupé : ce qui est parti seul et n'a pas commencé est oublié.
    fn couper(&mut self) {
        self.a_venir = None;
        self.file.retain(|(_, demande)| *demande);
    }

    fn echouer(&mut self, dossier: PathBuf, e: Echec) {
        self.echecs.retain(|(d, _)| *d != dossier);
        self.echecs.push((dossier, e));
    }

    /// Arrêt de l'application : le fil coupe sa demande et arrête son serveur.
    pub(super) fn quitter(&mut self) {
        self.a_venir = None;
        self.file.clear();
        let Some(mut e) = self.en_cours.take() else { return };
        e.signaux.arret.store(true, Ordering::SeqCst);
        // Au-delà, le job Windows arrête le serveur avec l'application.
        let fin = Instant::now() + Duration::from_secs(2);
        if let Some(f) = e.fil.take() {
            while !f.is_finished() && Instant::now() < fin {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    /// Un résumé est en cours, ou va partir.
    pub(super) fn occupes(&self) -> bool {
        self.en_cours.is_some() || !self.file.is_empty() || self.a_venir.is_some()
    }

    pub(super) fn etat(&self) -> Vec<etat::Resume> {
        let nom = |d: &Path| d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut v = Vec::new();
        if let Some(e) = &self.en_cours {
            v.push(etat::Resume { dossier: nom(&e.dossier), etape: if e.part.is_some() { "redaction" } else { "attente" }, part: e.part.unwrap_or(0), ..Default::default() });
        }
        v.extend(self.file.iter().map(|(d, _)| etat::Resume { dossier: nom(d), etape: "file", ..Default::default() }));
        v.extend(self.echecs.iter().map(|(d, e)| etat::Resume {
            dossier: nom(d),
            etape: if matches!(e, Echec::ModeleAbsent(_)) { "modele" } else { "echec" },
            texte: e.texte(),
            ..Default::default()
        }));
        v
    }
}

impl App {
    /// Après chaque événement : la réunion garde la place, et le prochain résumé part.
    pub(super) fn suivre_resumes(&mut self) {
        let occupee = self.meeting.live.is_some() || self.meeting.running_final;
        let (r, mots) = (&mut self.meeting.resumes, &self.meeting.mots);
        r.mots_finis(|d| mots.en_verification(d), Instant::now());
        if let Some(e) = &r.en_cours {
            e.signaux.suspendu.store(occupee, Ordering::SeqCst);
            return;
        }
        if occupee {
            return;
        }
        let Some((dossier, demande)) = r.file.pop_front() else { return };
        let signaux = Arc::new(Signaux::default());
        let (sink, d) = (self.sink.clone(), dossier.clone());
        let fil = Lieux::reels(&self.cfg.correcteur).and_then(|l| {
            Ok(redacteur::lancer(dossier.clone(), l, signaux.clone(), move |quoi| sink.send(AppEvent::Resume { dossier: d.clone(), quoi }))?)
        });
        match fil {
            Ok(f) => r.en_cours = Some(EnCours { dossier, signaux, fil: Some(f), part: Some(0), demande }),
            Err(e) => {
                error!("résumé : {e:#}");
                r.echouer(dossier, Echec::Panne(e.to_string()));
            }
        }
    }

    pub(super) fn on_resume(&mut self, dossier: PathBuf, quoi: Nouvelle) {
        let r = &mut self.meeting.resumes;
        if r.en_cours.as_ref().is_none_or(|e| e.dossier != dossier) {
            return;
        }
        match quoi {
            Nouvelle::Avance(part) => {
                if let Some(e) = &mut r.en_cours {
                    e.part = part;
                }
            }
            Nouvelle::Fini(issue) => {
                let demande = r.en_cours.take().is_some_and(|e| e.demande);
                match issue {
                    Ok(()) => {
                        info!("résumé de réunion rédigé");
                        self.donner_resume(dossier.clone());
                        // Une fenêtre ouverte le montre déjà, ou vient d'être utilisée pour autre chose.
                        if !demande && self.fenetre.is_none() && self.meeting.live.is_none() && !self.sans_webview2 {
                            self.annoncer(&dossier);
                        }
                    }
                    Err(e) => r.echouer(dossier, e),
                }
            }
        }
    }

    fn annoncer(&self, dossier: &Path) {
        let Some(nom) = dossier.file_name().map(|n| n.to_string_lossy().into_owned()) else { return };
        let sink = self.sink.clone();
        let action = ToastAction { label: "Lire".into(), run: Arc::new(move || sink.send(AppEvent::LireReunion(nom.clone()))) };
        toast::show_action("Le résumé de la réunion est prêt.", ToastKind::Info, action);
    }

    /// Compte rendu corrigé : le fichier du résumé et la page le disent, même fenêtre fermée.
    pub(super) fn resume_perime(&self, dossier: PathBuf) {
        let d = dossier.clone();
        let r = std::thread::Builder::new().name("sv-resume-perime".into()).spawn(move || {
            if let Err(e) = crate::meeting::resume::signaler(&d) {
                warn!("résumé à refaire non signalé dans son fichier : {}", e.root_cause());
            }
        });
        if let Err(e) = r {
            warn!("résumé : {e}");
        }
        self.donner_resume(dossier);
    }

    /// Envoie le résumé à la page, sur un autre fil.
    pub(super) fn donner_resume(&self, dossier: PathBuf) {
        if self.fenetre.is_some() {
            let sink = self.sink.clone();
            self.lire_a_part(move || {
                if let Some(v) = vue::lire(&dossier) {
                    sink.send(AppEvent::Principale(Evenement::Donnees(pont::donnees("resume", &v))));
                }
                Evenement::Donnees(pont::donnees("resume_lu", &true))
            });
        }
    }

    /// Dit à la page ce qui manque pour rédiger (vide : rien).
    pub(super) fn donner_aide_resume(&self) {
        match Lieux::reels(&self.cfg.correcteur) {
            Ok(l) => self.lire_a_part(move || Evenement::Donnees(pont::donnees("resume_aide", &l.manque().unwrap_or_default()))),
            Err(e) => warn!("résumé : {e:#}"),
        }
    }

    pub(super) fn rediger_resume(&mut self, nom: &str) -> Reponse {
        let Ok(dossier) = donnees::dossier(&self.racine_de(nom), nom) else {
            return refus(&Echec::Illisible.texte());
        };
        if !self.meeting.resumes.ajouter(dossier, true) {
            return fait("Résumé déjà en cours");
        }
        self.suivre_resumes();
        fait(if self.meeting.live.is_some() || self.meeting.running_final { "Le résumé attendra la fin de la réunion" } else { "" })
    }

    pub(super) fn regler_resumer(&mut self, on: bool) -> bool {
        self.cfg.meeting.resumer = on;
        if !on {
            self.meeting.resumes.couper();
        }
        self.save_config()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(n: &str) -> PathBuf {
        PathBuf::from(n)
    }
    fn file(r: &Resumes) -> Vec<&str> {
        r.file.iter().map(|(d, _)| d.to_str().unwrap()).collect()
    }

    #[test]
    fn part_apres_les_mots() {
        let t = Instant::now();
        let mut r = Resumes::default();
        r.prevoir(d("a"), t);
        r.mots_finis(|_| true, t);
        assert!(file(&r).is_empty(), "les mots ne sont pas encore vérifiés");
        r.mots_finis(|x| x != Path::new("a"), t);
        assert_eq!(file(&r), ["a"]);
        r.mots_finis(|_| false, t);
        assert_eq!(file(&r), ["a"], "une seule fois");
        // Bulle ignorée : il part quand même après un moment.
        let mut r = Resumes::default();
        r.prevoir(d("a"), t);
        r.mots_finis(|_| true, t + PATIENCE);
        assert_eq!(file(&r), ["a"]);
        // Deuxième réunion avant la fin des mots de la première : aucune n'est oubliée.
        let mut r = Resumes::default();
        r.prevoir(d("a"), t);
        r.prevoir(d("b"), t);
        r.mots_finis(|_| false, t);
        assert_eq!(file(&r), ["a", "b"]);
    }

    #[test]
    fn file_sans_doublon() {
        let t = Instant::now();
        let mut r = Resumes::default();
        r.prevoir(d("a"), t);
        assert!(r.ajouter(d("a"), true), "demandé avant l'heure : il part tout de suite");
        r.mots_finis(|_| false, t);
        assert!(!r.ajouter(d("a"), true), "double clic");
        assert_eq!(file(&r), ["a"]);
        r.file.clear();
        r.en_cours = Some(EnCours { dossier: d("a"), signaux: Arc::default(), fil: None, part: Some(10), demande: false });
        assert!(!r.ajouter(d("a"), true));
        assert!(r.ajouter(d("b"), false) && r.ajouter(d("c"), true));
        r.couper();
        assert_eq!(file(&r), ["c"], "un résumé demandé reste");
    }

    #[test]
    fn echec_montre_puis_oublie() {
        let mut r = Resumes::default();
        r.echouer(d("a"), Echec::Panne("x".into()));
        r.echouer(d("a"), Echec::ModeleAbsent("aide".into()));
        let e = r.etat();
        assert_eq!(e.iter().map(|x| (x.dossier.as_str(), x.etape, x.texte.as_str())).collect::<Vec<_>>(), [("a", "modele", "aide")]);
        assert!(r.ajouter(d("a"), true));
        assert_eq!(r.etat().iter().map(|x| x.etape).collect::<Vec<_>>(), ["file"]);
    }

    #[test]
    fn quitter_previent_le_fil() {
        let s = Arc::new(Signaux::default());
        let mut r = Resumes { en_cours: Some(EnCours { dossier: d("a"), signaux: s.clone(), fil: None, part: None, demande: false }), ..Default::default() };
        r.ajouter(d("b"), true);
        r.quitter();
        assert!(s.arret.load(Ordering::SeqCst) && r.file.is_empty() && r.en_cours.is_none());
    }
}

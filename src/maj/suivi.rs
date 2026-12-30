//! Où en est la mise à jour. Tenu par l'App ; ni fenêtre, ni réseau, ni horloge ici.

use super::publication::Publication;
use super::relais::Attente;
use super::{Annule, Echec};
use crate::ui::principale::etat;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Première recherche, une fois le démarrage passé.
const APRES_DEMARRAGE: Duration = Duration::from_secs(120);
const PERIODE: Duration = Duration::from_secs(24 * 3600);
/// Après un échec (PC pas encore connecté, par exemple).
const NOUVEL_ESSAI: Duration = Duration::from_secs(3600);

#[derive(Debug, Default)]
enum Etape {
    #[default]
    Repos,
    Recherche,
    Telechargement {
        recu: u64,
        annule: Annule,
    },
    /// Vérifiée, relais prêt. `seule` : elle s'installe dès que possible ; faux, une réunion l'a
    /// retardée et l'utilisateur doit la redemander.
    Prete {
        relais: Arc<Attente>,
        seule: bool,
    },
    Installation {
        relais: Arc<Attente>,
    },
}

/// Travail à lancer sur un autre fil.
#[derive(Debug)]
pub enum Travail {
    Chercher { op: u64 },
    Telecharger { op: u64, publication: Publication, annule: Annule },
}

#[derive(Debug)]
pub struct Suivi {
    /// Cette copie peut être remplacée par l'installateur.
    installable: bool,
    etape: Etape,
    /// Numéro de l'opération en cours : les réponses des précédentes sont ignorées.
    op: u64,
    publication: Option<Publication>,
    prochaine: Instant,
    /// Dernière recherche, en une phrase.
    resultat: String,
    /// Échec de la dernière mise à jour.
    erreur: String,
    plus_tard: bool,
    /// Demande de la page (« Chercher maintenant ») qui attend sa réponse.
    demande: Option<u64>,
}

impl Suivi {
    pub fn nouveau(installable: bool, maintenant: Instant) -> Self {
        Self {
            installable,
            etape: Etape::Repos,
            op: 0,
            publication: None,
            prochaine: maintenant + APRES_DEMARRAGE,
            resultat: String::new(),
            erreur: String::new(),
            plus_tard: false,
            demande: None,
        }
    }

    pub fn publication(&self) -> Option<&Publication> {
        self.publication.as_ref()
    }
    /// L'installateur va arrêter Sooavoice d'un instant à l'autre.
    pub fn en_installation(&self) -> bool {
        matches!(self.etape, Etape::Installation { .. })
    }
    /// Prête, et à installer sans rien redemander.
    pub fn a_installer(&self) -> bool {
        matches!(self.etape, Etape::Prete { seule: true, .. })
    }

    /// Recherche automatique, si son heure est venue.
    pub fn tic(&mut self, active: bool, maintenant: Instant) -> Option<Travail> {
        if !active || maintenant < self.prochaine || !matches!(self.etape, Etape::Repos) {
            return None;
        }
        Some(self.lancer_recherche(maintenant))
    }

    /// « Chercher maintenant ». None : déjà occupé ; la page n'attend rien de plus.
    pub fn chercher(&mut self, demande: u64, maintenant: Instant) -> Option<Travail> {
        match self.etape {
            Etape::Repos => {
                self.demande = Some(demande);
                Some(self.lancer_recherche(maintenant))
            }
            // Une recherche automatique est en cours : son résultat répond aussi à la page.
            Etape::Recherche if self.demande.is_none() => {
                self.demande = Some(demande);
                None
            }
            _ => None,
        }
    }

    pub fn demande_en_attente(&self, demande: u64) -> bool {
        self.demande == Some(demande)
    }

    fn lancer_recherche(&mut self, maintenant: Instant) -> Travail {
        self.op += 1;
        self.etape = Etape::Recherche;
        // Repoussée par le résultat ; ainsi, une recherche perdue ne se répète pas chaque minute.
        self.prochaine = maintenant + NOUVEL_ESSAI;
        Travail::Chercher { op: self.op }
    }

    /// Résultat d'une recherche. Rend la réponse attendue par la page, s'il y en a une.
    pub fn trouve(&mut self, op: u64, r: Result<Option<Publication>, Echec>, heure: &str, maintenant: Instant) -> Option<(u64, bool, String)> {
        if op != self.op || !matches!(self.etape, Etape::Recherche) {
            return None;
        }
        self.etape = Etape::Repos;
        let ok = r.is_ok();
        match r {
            Ok(p) => {
                self.prochaine = maintenant + PERIODE;
                self.resultat = match &p {
                    Some(p) => format!("Sooavoice {} est disponible.", p.version),
                    None => format!("Sooavoice est à jour. Vérifié à {heure}."),
                };
                // À jour, ou une autre version : l'ancien échec ne compte plus.
                if p.is_none() || self.publication.is_some() && p.as_ref().map(|p| &p.version) != self.publication.as_ref().map(|p| &p.version) {
                    self.erreur.clear();
                }
                // Un jour après « Plus tard », elle est proposée à nouveau.
                self.plus_tard = false;
                self.publication = p;
            }
            // La version déjà trouvée reste proposée.
            Err(e) => self.resultat = e.to_string(),
        }
        self.demande.take().map(|d| (d, ok, self.resultat.clone()))
    }

    /// « Mettre à jour ». `empeche` : pourquoi pas maintenant (vide : rien ne l'empêche).
    pub fn mettre_a_jour(&mut self, empeche: &str) -> Result<Option<Travail>, String> {
        if !empeche.is_empty() {
            return Err(empeche.into());
        }
        match &mut self.etape {
            Etape::Prete { seule, .. } => {
                *seule = true;
                return Ok(None);
            }
            Etape::Repos => {}
            Etape::Recherche => return Err("Une recherche est en cours. Réessayez dans un instant.".into()),
            Etape::Telechargement { .. } | Etape::Installation { .. } => return Ok(None),
        }
        let Some(p) = self.publication.clone().filter(|p| self.installable && p.taille.is_some()) else {
            return Err("Cette copie de Sooavoice ne peut pas se mettre à jour seule.".into());
        };
        self.op += 1;
        self.erreur.clear();
        self.plus_tard = false;
        let annule = Annule::default();
        self.etape = Etape::Telechargement { recu: 0, annule: annule.clone() };
        Ok(Some(Travail::Telecharger { op: self.op, publication: p, annule }))
    }

    pub fn progression(&mut self, op: u64, n: u64) {
        if let Etape::Telechargement { recu, .. } = &mut self.etape
            && op == self.op
        {
            *recu = n;
        }
    }

    /// Abandonnée entre-temps, le relais est lâché : il s'arrête sans rien installer.
    pub fn prete(&mut self, op: u64, relais: Arc<Attente>) {
        if op == self.op && matches!(self.etape, Etape::Telechargement { .. }) {
            self.etape = Etape::Prete { relais, seule: true };
        }
    }

    pub fn echoue(&mut self, op: u64, e: Echec) {
        if op == self.op && !matches!(self.etape, Etape::Repos | Etape::Recherche) {
            self.etape = Etape::Repos;
            self.erreur = e.to_string();
        }
    }

    /// Une réunion a commencé pendant le téléchargement : la mise à jour attend d'être redemandée.
    pub fn retarder(&mut self) {
        if let Etape::Prete { seule, .. } = &mut self.etape {
            *seule = false;
        }
    }

    /// Donne l'ordre au relais. Faux : il a disparu.
    pub fn installer(&mut self) -> bool {
        let Etape::Prete { relais, .. } = &self.etape else { return false };
        let relais = relais.clone();
        if relais.installer() {
            self.etape = Etape::Installation { relais };
            true
        } else {
            self.echoue(self.op, Echec::Relais("le programme d'aide s'est arrêté".into()));
            false
        }
    }

    /// L'installateur a fini sans arrêter cette application : c'est qu'il n'a rien pu faire.
    pub fn fini(&mut self, op: u64, code: u32) {
        if op != self.op {
            return;
        }
        if let Etape::Installation { relais } = &self.etape {
            relais.vu();
            self.erreur = if code == 0 { "Quittez Sooavoice puis relancez-le pour finir la mise à jour.".into() } else { installation_ratee(code) };
            self.etape = Etape::Repos;
        }
    }

    /// « Annuler ». Sans effet une fois l'installation commencée.
    pub fn annuler(&mut self) -> bool {
        match &self.etape {
            Etape::Telechargement { annule, .. } => annule.demander(),
            Etape::Prete { .. } => {}
            _ => return false,
        }
        self.op += 1;
        self.etape = Etape::Repos;
        true
    }

    /// Le bandeau disparaît jusqu'à la prochaine recherche ; Réglages garde l'information.
    pub fn plus_tard(&mut self) {
        self.plus_tard = true;
        self.erreur.clear();
    }
    pub fn montrer(&mut self) {
        self.plus_tard = false;
    }

    /// Réglage éteint : plus aucune requête, en cours comprise ; rien n'est plus proposé.
    pub fn eteindre(&mut self) -> Option<u64> {
        // Une installation commencée va au bout ; si elle échoue, rien ne sera retéléchargé.
        if !self.en_installation() {
            self.annuler();
            self.op += 1;
            self.etape = Etape::Repos;
        }
        self.publication = None;
        self.resultat.clear();
        self.erreur.clear();
        self.demande.take()
    }
    pub fn allumer(&mut self, maintenant: Instant) {
        self.prochaine = maintenant;
    }

    /// Au redémarrage, l'installation n'a pas réussi.
    pub fn noter_echec(&mut self, code: u32) {
        self.erreur = installation_ratee(code);
    }

    pub fn etat(&self, active: bool, empeche: &'static str) -> etat::Maj {
        let taille = self.publication.as_ref().and_then(|p| p.taille);
        let (etape, pourcent) = match &self.etape {
            Etape::Repos => ("", 0),
            Etape::Recherche => ("recherche", 0),
            Etape::Telechargement { recu, .. } => ("telechargement", taille.map_or(0, |t| (recu.saturating_mul(100) / t.max(1)).min(100) as u32)),
            Etape::Prete { .. } => ("prete", 100),
            Etape::Installation { .. } => ("installation", 100),
        };
        let p = self.publication.as_ref();
        etat::Maj {
            active,
            etape,
            version: p.map(|p| p.version.to_string()).unwrap_or_default(),
            nouveautes: p.map(|p| p.nouveautes.clone()).unwrap_or_default(),
            taille: taille.map_or(0, |t| (t / 1_000_000).max(1)),
            pourcent,
            installable: self.installable && taille.is_some(),
            plus_tard: self.plus_tard,
            empeche,
            resultat: self.resultat.clone(),
            erreur: self.erreur.clone(),
        }
    }
}

pub fn installation_ratee(code: u32) -> String {
    format!("La nouvelle version n'a pas pu s'installer (code {code}). Rien n'est perdu : vous pouvez réessayer.")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Banc {
        s: Suivi,
        t: Instant,
    }
    impl Banc {
        fn nouveau() -> Self {
            let t = Instant::now();
            Self { s: Suivi::nouveau(true, t), t }
        }
        fn apres(&mut self, d: Duration) -> Option<u64> {
            self.t += d;
            self.s.tic(true, self.t).map(|x| match x {
                Travail::Chercher { op } => op,
                Travail::Telecharger { .. } => panic!("{x:?}"),
            })
        }
        /// Une version trouvée par la recherche automatique.
        fn disponible() -> Self {
            let mut b = Self::nouveau();
            let op = b.apres(APRES_DEMARRAGE).unwrap();
            b.s.trouve(op, Ok(Some(Publication::essai("9.2.0", Some(200)))), "14:05", b.t);
            b
        }
        fn telecharger(&mut self) -> (u64, Annule) {
            match self.s.mettre_a_jour("") {
                Ok(Some(Travail::Telecharger { op, annule, .. })) => (op, annule),
                x => panic!("{x:?}"),
            }
        }
        fn etat(&self) -> etat::Maj {
            self.s.etat(true, "")
        }
    }
    const MIN: Duration = Duration::from_secs(60);

    #[test]
    fn rythme_des_recherches() {
        let mut b = Banc::nouveau();
        assert_eq!(b.apres(MIN), None, "pas pendant le démarrage");
        let op = b.apres(MIN).unwrap();
        assert_eq!(b.apres(MIN), None, "une seule à la fois");
        b.s.trouve(op, Err(Echec::HorsLigne), "", b.t);
        assert_eq!(b.apres(30 * MIN), None);
        let op = b.apres(30 * MIN).expect("nouvel essai une heure après un échec");
        b.s.trouve(op, Ok(None), "14:05", b.t);
        assert_eq!(b.apres(23 * 60 * MIN), None);
        assert!(b.apres(60 * MIN).is_some(), "une fois par jour");
    }

    #[test]
    fn reglage_eteint_aucune_requete() {
        let mut b = Banc::nouveau();
        b.t += PERIODE * 3;
        assert!(b.s.tic(false, b.t).is_none());
        // Éteint pendant un téléchargement : il s'arrête, et rien n'est plus proposé.
        let mut b = Banc::disponible();
        let (op, annule) = b.telecharger();
        b.s.eteindre();
        assert!(annule.verifier().is_err());
        b.s.progression(op, 100);
        assert_eq!((b.etat().etape, b.etat().version.as_str()), ("", ""));
        // Éteint pendant une recherche : son résultat est ignoré.
        let mut b = Banc::nouveau();
        let Some(Travail::Chercher { op }) = b.s.chercher(3, b.t) else { panic!() };
        assert_eq!(b.s.eteindre(), Some(3), "la page n'attend plus");
        assert_eq!(b.s.trouve(op, Ok(Some(Publication::essai("9.2.0", Some(1)))), "", b.t), None);
        assert!(b.s.publication().is_none());
        b.s.allumer(b.t);
        assert!(b.s.tic(true, b.t).is_some(), "rallumé : recherche tout de suite");
    }

    #[test]
    fn recherche_demandee() {
        let mut b = Banc::nouveau();
        let Some(Travail::Chercher { op }) = b.s.chercher(8, b.t) else { panic!() };
        assert!(b.s.chercher(9, b.t).is_none() && !b.s.demande_en_attente(9), "double clic");
        assert_eq!(b.s.trouve(op, Ok(None), "14:05", b.t), Some((8, true, "Sooavoice est à jour. Vérifié à 14:05.".into())));
        let Some(Travail::Chercher { op }) = b.s.chercher(10, b.t) else { panic!() };
        let (_, ok, texte) = b.s.trouve(op, Err(Echec::HorsLigne), "14:06", b.t).unwrap();
        assert!(!ok && texte.contains("connexion"));
        // Pendant une recherche automatique : son résultat répond aussi.
        let op = b.apres(PERIODE).unwrap();
        assert!(b.s.chercher(11, b.t).is_none() && b.s.demande_en_attente(11));
        assert_eq!(b.s.trouve(op, Ok(None), "", b.t).unwrap().0, 11);
    }

    #[test]
    fn hors_ligne_la_version_trouvee_reste_proposee() {
        let mut b = Banc::disponible();
        let op = b.apres(PERIODE).unwrap();
        b.s.trouve(op, Err(Echec::HorsLigne), "", b.t);
        assert_eq!(b.etat().version, "9.2.0");
    }

    #[test]
    fn plus_tard_jusqu_au_lendemain() {
        let mut b = Banc::disponible();
        assert!(!b.etat().plus_tard);
        b.s.plus_tard();
        assert!(b.etat().plus_tard);
        let op = b.apres(PERIODE).unwrap();
        b.s.trouve(op, Ok(Some(Publication::essai("9.2.0", Some(200)))), "", b.t);
        assert!(!b.etat().plus_tard);
    }

    #[test]
    fn telechargement_et_annulation() {
        let mut b = Banc::disponible();
        let (op, annule) = b.telecharger();
        assert!(matches!(b.s.mettre_a_jour(""), Ok(None)), "double clic : un seul téléchargement");
        b.s.progression(op, 84);
        assert_eq!((b.etat().etape, b.etat().pourcent), ("telechargement", 42));
        assert!(b.apres(PERIODE).is_none(), "pas de recherche pendant ce temps");
        assert!(b.s.annuler() && annule.verifier().is_err());
        assert_eq!((b.etat().etape, b.etat().erreur.as_str()), ("", ""));
        b.s.echoue(op, Echec::Annule);
        assert_eq!(b.etat().erreur, "", "l'annulation voulue n'est pas une erreur");
        let (op2, _) = b.telecharger();
        b.s.echoue(op, Echec::HorsLigne);
        assert_eq!(b.etat().etape, "telechargement", "l'ancien ne touche pas le nouveau");
        b.s.echoue(op2, Echec::Empreinte);
        assert!(b.etat().erreur.contains("rien n'a été installé"));
        assert_eq!(b.etat().version, "9.2.0", "peut être retentée");
    }

    #[test]
    fn refus_pendant_une_reunion() {
        let mut b = Banc::disponible();
        assert_eq!(b.s.mettre_a_jour("Une réunion est en cours.").unwrap_err(), "Une réunion est en cours.");
        assert_eq!(b.etat().etape, "");
    }

    /// Ce que le relais reçoit ; `casse` : il a disparu.
    #[derive(Clone, Default)]
    struct Relais {
        recu: Arc<std::sync::Mutex<Vec<u8>>>,
        casse: bool,
    }
    impl std::io::Write for Relais {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if self.casse {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            self.recu.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Relais {
        fn dit(&self) -> String {
            String::from_utf8(self.recu.lock().unwrap().clone()).unwrap()
        }
    }

    #[cfg(windows)]
    #[test]
    fn installation() {
        let mut b = Banc::disponible();
        let (op, _) = b.telecharger();
        let r = Relais::default();
        b.s.prete(op, Attente::essai(r.clone()));
        assert!(b.s.a_installer() && r.dit().is_empty(), "l'App donne l'ordre, après un dernier contrôle");
        assert!(b.s.installer() && b.s.en_installation());
        assert_eq!(r.dit(), "installer\n");
        assert!(!b.s.annuler(), "trop tard");
        assert_eq!(b.s.eteindre(), None);
        assert!(b.s.en_installation());
        // L'installateur a renoncé sans arrêter l'application.
        b.s.fini(op, 5);
        assert_eq!(r.dit(), "installer\nvu\n");
        assert!(b.etat().etape.is_empty() && b.etat().erreur.contains("code 5"));
    }

    /// Réglage éteint pendant une installation qui échoue ensuite : « Réessayer » ferait des requêtes.
    #[cfg(windows)]
    #[test]
    fn eteint_pendant_l_installation_rien_a_reessayer() {
        let mut b = Banc::disponible();
        let (op, _) = b.telecharger();
        b.s.prete(op, Attente::essai(Relais::default()));
        assert!(b.s.installer());
        b.s.eteindre();
        b.s.fini(op, 5);
        assert!(!b.etat().installable && b.etat().erreur.contains("code 5"));
        assert!(b.s.mettre_a_jour("").is_err());
    }

    /// Après un échec, plus rien à installer : le bandeau ne propose pas de réessayer pour toujours.
    #[test]
    fn echec_oublie_si_a_jour() {
        let mut b = Banc::nouveau();
        b.s.noter_echec(5);
        let op = b.apres(APRES_DEMARRAGE).unwrap();
        b.s.trouve(op, Err(Echec::HorsLigne), "", b.t);
        assert!(!b.etat().erreur.is_empty());
        let op = b.apres(NOUVEL_ESSAI).unwrap();
        b.s.trouve(op, Ok(None), "14:05", b.t);
        assert_eq!(b.etat().erreur, "");
    }

    #[cfg(windows)]
    #[test]
    fn reunion_commencee_pendant_le_telechargement() {
        let mut b = Banc::disponible();
        let (op, _) = b.telecharger();
        b.s.prete(op, Attente::essai(Relais::default()));
        b.s.retarder();
        assert!(!b.s.a_installer() && b.etat().etape == "prete", "proposée, jamais lancée seule après la réunion");
        assert!(b.s.mettre_a_jour("Une réunion est en cours.").is_err() && !b.s.a_installer());
        assert!(b.s.mettre_a_jour("").unwrap().is_none() && b.s.a_installer());
    }

    #[cfg(windows)]
    #[test]
    fn relais_abandonne_ou_disparu() {
        // Annulé pendant la préparation : le relais est lâché (son tube se ferme) sans recevoir l'ordre.
        let mut b = Banc::disponible();
        let (op, _) = b.telecharger();
        b.s.annuler();
        let r = Relais::default();
        b.s.prete(op, Attente::essai(r.clone()));
        assert!(b.etat().etape.is_empty() && !b.s.installer());
        assert_eq!((Arc::strong_count(&r.recu), r.dit().as_str()), (1, ""));
        let (op, _) = b.telecharger();
        b.s.prete(op, Attente::essai(Relais { casse: true, ..Default::default() }));
        assert!(!b.s.installer() && b.etat().erreur.contains("Rien n'a changé"));
    }

    #[test]
    fn copie_non_installee_ou_sans_installateur() {
        let t = Instant::now();
        for (installable, taille) in [(false, Some(200)), (true, None)] {
            let mut s = Suivi::nouveau(installable, t);
            let Some(Travail::Chercher { op }) = s.chercher(1, t) else { panic!() };
            s.trouve(op, Ok(Some(Publication::essai("9.2.0", taille))), "", t);
            assert!(!s.etat(true, "").installable && s.mettre_a_jour("").is_err());
        }
    }
}

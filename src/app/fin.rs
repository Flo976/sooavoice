//! Fin de réunion après la validation des noms : étape « Mots à vérifier », puis « Terminé ».
//!
//! [`Parcours`] est l'étape elle-même, sans fenêtre : la liste ouverte, ce que la page en montre, les
//! réunions en attente. L'App l'affiche dans une petite fenêtre (`Genre::Fin`) à la place de l'écran
//! des noms, et dans Vocabulaire > À vérifier de la grande fenêtre.

use super::page::{Reponse, fait, ouvert, refus};
use super::*;
use crate::ui::principale::{
    Evenement, Genre, Place, donnees, etat,
    pont::{self, Action, ActionFin, Demande as DemandePage, Vue},
};
use mots::Sort;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Etape {
    /// Les mots douteux sont cherchés, sur un autre fil.
    Recherche,
    Mots,
    Fini,
}

/// La réunion qui se termine.
struct Fin {
    etape: Etape,
    titre: String,
    /// « 42 min, 3 personnes ».
    detail: String,
    dossier: PathBuf,
    corriges: usize,
    retenus: usize,
    restants: usize,
    /// Noms ajoutés par « Un autre nom à retenir ».
    ajoutes: usize,
}

/// Mots à vérifier : au plus une liste ouverte, montrée par une fenêtre ou par l'autre.
#[derive(Default)]
pub(crate) struct Parcours {
    v: mots::Verification,
    /// Ce qui est affiché de la liste ouverte, mots déjà traités compris.
    montree: Option<etat::Mots>,
    restes: Vec<mots::Reste>,
    fin: Option<Fin>,
}

fn nom_du_dossier(d: &Path) -> String {
    d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Jour d'une réunion, d'après le nom de son dossier (« 2026-12-29 14h03 - … »).
fn quand(dossier: &Path, aujourdhui: chrono::NaiveDate) -> String {
    let nom = nom_du_dossier(dossier);
    let date = nom.get(..10).and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    date.map(|d| donnees::jour(d, aujourdhui).to_lowercase()).unwrap_or_default()
}

fn pluriel(n: usize, un: &str, des: &str) -> String {
    format!("{n} {}", if n > 1 { des } else { un })
}

impl Parcours {
    pub(crate) fn liste(&self) -> Option<&mots::ListeMots> {
        self.v.liste()
    }

    /// Les mots de cette réunion sont cherchés, ou en train d'être vérifiés.
    pub(crate) fn en_verification(&self, dossier: &Path) -> bool {
        self.liste().is_some_and(|l| l.dossier == dossier) || self.fin.as_ref().is_some_and(|f| f.etape == Etape::Recherche && f.dossier == dossier)
    }

    pub(crate) fn garder_son(&mut self, son: meeting::recorder::Recorded, maintenant: Instant) -> u64 {
        self.v.garder_son(son, maintenant)
    }

    pub(crate) fn effacer_son(&mut self) {
        self.v.effacer_son();
    }

    pub(crate) fn tic(&mut self, maintenant: Instant) {
        self.v.tic(maintenant);
    }

    pub(crate) fn nouvelle_reunion(&mut self) {
        self.v.nouvelle_reunion();
    }

    pub(crate) fn quitter(&mut self) {
        self.v.quitter();
    }

    /// Dossier qui contient la dernière réunion finie, si c'est elle : le dossier des réunions a pu
    /// changer depuis, ou être sur un autre disque.
    pub(crate) fn racine_de(&self, nom: &str) -> Option<PathBuf> {
        let d = &self.fin.as_ref()?.dossier;
        (nom_du_dossier(d) == nom && d.is_dir()).then(|| d.parent().map(Into::into))?
    }

    // ------------------------------------------------------------------ fin de réunion

    /// Les noms viennent d'être validés. `cherche` : les mots douteux vont être cherchés.
    pub(crate) fn commencer(&mut self, titre: String, detail: String, dossier: PathBuf, cherche: bool) {
        self.plus_tard();
        let etape = if cherche { Etape::Recherche } else { Etape::Fini };
        self.fin = Some(Fin { etape, titre, detail, dossier, corriges: 0, retenus: 0, restants: 0, ajoutes: 0 });
    }

    /// Ouvre la liste trouvée ; faux s'il n'y a rien à vérifier.
    pub(crate) fn ouvrir(&mut self, t: mots::Trouves) -> bool {
        let ouverte = self.v.ouvrir(t);
        if ouverte {
            self.montrer_la_liste();
        }
        if let Some(f) = &mut self.fin
            && f.etape == Etape::Recherche
        {
            f.etape = if ouverte { Etape::Mots } else { Etape::Fini };
        }
        ouverte
    }

    /// Dernière étape : ce qui n'est pas vérifié est remis à plus tard, et le son est effacé.
    pub(crate) fn finir(&mut self) {
        let lignes = self.montree.as_ref().map(|m| m.lignes.as_slice()).unwrap_or_default();
        let bilan = (
            lignes.iter().filter(|l| l.sort == "corrige").count(),
            lignes.iter().filter(|l| l.retenu).count(),
            lignes.iter().filter(|l| l.sort.is_empty()).count(),
        );
        self.plus_tard();
        if let Some(f) = &mut self.fin
            && f.etape != Etape::Fini
        {
            f.etape = Etape::Fini;
            (f.corriges, f.retenus, f.restants) = (bilan.0, bilan.1 + f.ajoutes, bilan.2);
        }
    }

    // ------------------------------------------------------------------ liste

    /// Range la liste ouverte dans le dossier de sa réunion et efface son son.
    pub(crate) fn plus_tard(&mut self) {
        self.v.plus_tard();
        self.montree = None;
    }

    /// Rouvre la liste d'une réunion, sans son. Celle qui est déjà ouverte le reste : son son aussi.
    pub(crate) fn reprendre(&mut self, dossier: &Path) -> Result<()> {
        if self.liste().is_none_or(|l| l.dossier != dossier) {
            self.v.reprendre(dossier)?;
            self.montrer_la_liste();
        }
        Ok(())
    }

    fn montrer_la_liste(&mut self) {
        self.montree = self.v.liste().map(|l| etat::Mots {
            dossier: nom_du_dossier(&l.dossier),
            titre: l.titre.clone(),
            quand: quand(&l.dossier, chrono::Local::now().date_naive()),
            lignes: l
                .mots
                .iter()
                .map(|m| etat::LigneMot {
                    id: m.id,
                    entendu: m.entendu.clone(),
                    proposition: m.proposition.clone().unwrap_or_default(),
                    fois: m.fois,
                    avant: m.avant.clone(),
                    apres: m.apres.clone(),
                    courant: m.courant,
                    deja_corrige: m.deja_corrige,
                    remplacable: m.remplacable,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        });
        self.compter();
    }

    /// Le compteur de la réunion ouverte suit la liste, sans relire le disque.
    fn compter(&mut self) {
        let Some((m, l)) = self.montree.as_ref().zip(self.v.liste()) else {
            if let Some(m) = &self.montree {
                self.restes.retain(|r| nom_du_dossier(&r.dossier) != m.dossier);
            }
            return;
        };
        match self.restes.iter_mut().find(|r| r.dossier == l.dossier) {
            Some(r) => r.mots = l.mots.len(),
            None => {
                self.restes.push(mots::Reste { titre: m.titre.clone(), dossier: l.dossier.clone(), mots: l.mots.len() });
                self.restes.sort_by(|a, b| b.dossier.cmp(&a.dossier));
            }
        }
    }

    /// Réunions en attente, relues sur le disque. La liste ouverte est plus à jour que lui.
    pub(crate) fn noter_restes(&mut self, r: Vec<mots::Reste>) {
        self.restes = r;
        self.compter();
    }

    /// Applique une action ; rend ce que l'App doit faire, et la réponse à la page.
    pub(crate) fn agir(&mut self, a: ActionMots, o: &mut mots::Outils<'_>) -> (mots::Suite, Reponse) {
        let liste_utile = !matches!(a, ActionMots::AjouterNom { .. });
        if liste_utile && self.liste().is_none() {
            return (Default::default(), refus("Cette liste est déjà terminée."));
        }
        let mut suite = self.v.agir(a.clone(), o);
        if let Some(m) = &mut self.montree {
            for l in &mut m.lignes {
                match &suite.traite {
                    Some(t) if t.id == l.id => {
                        l.sort = match t.sort {
                            Sort::Corrige => "corrige",
                            Sort::Juste => "juste",
                            Sort::Ignore => "ignore",
                        };
                        (l.bon, l.retenu) = (t.bon.clone(), t.retenu);
                    }
                    _ if a == ActionMots::ToutIgnorer && l.sort.is_empty() => l.sort = "ignore",
                    // Une correction peut changer les phrases montrées des autres mots.
                    _ => {
                        if let Some(x) = self.v.liste().and_then(|v| v.mots.iter().find(|x| x.id == l.id)) {
                            (l.avant, l.apres) = (x.avant.clone(), x.apres.clone());
                        }
                    }
                }
            }
        }
        self.compter();
        let ok = match &a {
            ActionMots::Corriger { .. } | ActionMots::Juste { .. } | ActionMots::Ignorer { .. } => suite.traite.is_some(),
            ActionMots::Ecouter { .. } => suite.ecouter.is_some(),
            ActionMots::AjouterNom { .. } => suite.vocabulaire,
            ActionMots::Retenir(_) | ActionMots::ToutIgnorer => suite.message.is_none(),
        };
        if ok && matches!(a, ActionMots::AjouterNom { .. }) && let Some(f) = &mut self.fin {
            f.ajoutes += 1;
        }
        // Un avertissement sur une action faite reste une bulle : la page n'en ferait qu'un « réussi ».
        let texte = match &suite.message {
            Some((t, genre)) if !ok || *genre == ToastKind::Info => {
                let t = t.clone();
                suite.message = None;
                t
            }
            _ => match (&a, &suite.traite) {
                (_, Some(t)) => match t.sort {
                    Sort::Corrige => format!("Corrigé : {}", t.bon),
                    Sort::Juste => format!("Correct : {}", t.bon),
                    Sort::Ignore => format!("Ignoré : {}", t.bon),
                },
                (ActionMots::AjouterNom { nom }, _) if ok => format!("Retenu : {}", nom.trim()),
                _ => String::new(),
            },
        };
        (suite, (ok, texte))
    }

    // ------------------------------------------------------------------ pour la page

    pub(crate) fn etat_mots(&self) -> Option<etat::Mots> {
        let ecoute = self.liste().is_some_and(|l| l.ecoute);
        self.montree.clone().map(|m| etat::Mots { ecoute, retenir: self.v.retenir(), ..m })
    }

    pub(crate) fn etat_fin(&self) -> Option<etat::Fin> {
        self.fin.as_ref().map(|f| etat::Fin {
            etape: match f.etape {
                Etape::Recherche => "recherche",
                Etape::Mots => "mots",
                Etape::Fini => "fini",
            },
            titre: f.titre.clone(),
            detail: f.detail.clone(),
            corriges: f.corriges,
            retenus: f.retenus,
            restants: f.restants,
            son_efface: self.v.son_efface(),
        })
    }

    pub(crate) fn a_verifier(&self, aujourdhui: chrono::NaiveDate) -> etat::AVerifier {
        let restes: Vec<etat::Reste> = self
            .restes
            .iter()
            .map(|r| etat::Reste { dossier: nom_du_dossier(&r.dossier), titre: r.titre.clone(), quand: quand(&r.dossier, aujourdhui), nombre: r.mots })
            .collect();
        etat::AVerifier {
            nombre: restes.iter().map(|r| r.nombre).sum(),
            titre: match restes.as_slice() {
                [] => String::new(),
                [seule] => seule.titre.clone(),
                plusieurs => format!("{} réunions", plusieurs.len()),
            },
            restes,
        }
    }
}

/// Ce que la grande fenêtre doit montrer dès qu'elle est prête.
pub(super) enum Destination {
    /// Compte rendu (nom de son dossier).
    Lire(String),
    Verifier,
    /// « Signaler un problème ».
    Rapport,
}

impl App {
    /// Compte rendu écrit avec ses noms : la suite s'ouvre à la place de l'écran des noms, s'il a été
    /// validé par son bouton. Vrai si cette fenêtre est ouverte.
    pub(super) fn apres_les_noms(&mut self, fin: meeting::session::Finished, dossier: PathBuf, place: Option<Place>) -> bool {
        let doc = &fin.out.doc;
        let personnes = pluriel(doc.active_speakers().len(), "personne", "personnes");
        let detail = format!("{}, {personnes}", crate::meeting::doc::format_duration(doc.meeting.duration));
        let cherche = self.cfg.meeting.verifier_mots;
        self.stop_sound();
        self.meeting.mots.commencer(doc.meeting.title.clone(), detail, dossier.clone(), cherche);
        if self.cfg.meeting.resumer {
            self.meeting.resumes.prevoir(dossier.clone(), Instant::now());
        }
        if cherche {
            self.chercher_mots(fin, dossier);
        } else {
            meeting::recorder::delete_recording(&fin.recorded.dir);
        }
        self.fin = None;
        place.is_some() && self.ouvrir_fin(place)
    }

    /// Cherche les mots douteux du compte rendu, hors du fil principal (des milliers de questions au
    /// dictionnaire). Le résultat arrive en `AppEvent::MotsTrouves`.
    fn chercher_mots(&mut self, fin: meeting::session::Finished, dossier: PathBuf) {
        let doc = fin.out.doc;
        let tour = self.meeting.mots.garder_son(fin.recorded, Instant::now());
        let vocabulaire = mots::noms_du_vocabulaire(&self.vocab);
        let appris = self.vocab.appris();
        let (commandes, pilote) = (self.cfg.commands.clone(), self.cfg.pilot.clone());
        let sink = self.sink.clone();
        let r = std::thread::Builder::new().name("sv-mots".into()).spawn(move || {
            let t0 = Instant::now();
            let dico: Box<dyn sooavoice_correcteur::Dictionnaire> = match win::orthographe::francais() {
                Some(d) => Box::new(win::orthographe::Patient::new(d)),
                None => Box::new(win::orthographe::Absent),
            };
            let trouves = {
                let lexique = mots::Lexique::new(&*dico, mots::noms_connus(&doc, &vocabulaire), &commandes, &pilote);
                mots::trouver(&doc, &vocabulaire, &appris, &lexique)
            };
            info!(mots = trouves.len(), ms = t0.elapsed().as_millis() as u64, "mots à vérifier cherchés");
            let t = mots::Trouves { titre: doc.meeting.title, dossier, mots: trouves, tour };
            sink.send(AppEvent::MotsTrouves(Opaque(Arc::new(Mutex::new(Some(t))))));
        });
        if let Err(e) = r {
            error!("thread des mots à vérifier : {e}");
            self.meeting.mots.effacer_son();
            self.meeting.mots.finir();
        }
    }

    pub(super) fn on_mots_trouves(&mut self, o: &Opaque) {
        let Some(t) = o.0.downcast_ref::<Mutex<Option<mots::Trouves>>>().and_then(|m| m.lock().ok()?.take()) else { return };
        let n = t.mots.len();
        if !self.meeting.mots.ouvrir(t) {
            return;
        }
        let etape = self.meeting.mots.fin.as_ref().map(|f| f.etape);
        if self.fin.is_some() && etape == Some(Etape::Mots) {
            // La fenêtre attendait ces mots.
        } else if self.fin.is_some() || self.meeting.live.is_some() || self.sans_webview2 {
            // Étape déjà quittée, nouvelle réunion commencée, ou rien pour les montrer : plus tard.
            self.meeting.mots.plus_tard();
            if let Some(f) = &mut self.meeting.mots.fin {
                f.restants = n;
            }
        } else {
            let sink = self.sink.clone();
            let action = ToastAction { label: "Vérifier".into(), run: Arc::new(move || sink.send(AppEvent::VoirMots)) };
            toast::show_action(&format!("Compte rendu enregistré. {} à vérifier, si vous le souhaitez.", pluriel(n, "mot", "mots")), ToastKind::Info, action);
        }
    }

    /// Bouton « Vérifier » de la bulle.
    pub(super) fn voir_les_mots(&mut self) {
        let m = &self.meeting.mots;
        // Autre liste ouverte entre-temps, ou aucune : la grande fenêtre sait les montrer toutes.
        if m.liste().is_none_or(|l| m.fin.as_ref().is_none_or(|f| f.dossier != l.dossier)) {
            self.aller_a(Destination::Verifier);
        } else if !self.ouvrir_fin(None) {
            self.meeting.mots.plus_tard();
        }
    }

    fn ouvrir_fin(&mut self, place: Option<Place>) -> bool {
        if self.sans_webview2 {
            return false;
        }
        match self.ouvrir_navigateur(Genre::Fin, place) {
            Ok(f) => {
                self.fin = Some(f);
                true
            }
            Err(e) => {
                error!("fin de réunion : {e:#}");
                false
            }
        }
    }

    /// Fenêtre fermée, par sa croix ou par un de ses boutons : la liste attend dans son dossier.
    fn fermer_fin(&mut self) {
        if self.fin.take().is_some() {
            self.stop_sound();
            // Pendant la recherche, rien n'est ouvert : la liste sera proposée par une bulle.
            self.meeting.mots.plus_tard();
        }
    }

    pub(super) fn on_fin(&mut self, e: Evenement) {
        match e {
            Evenement::Prete => self.montrer_etat(),
            Evenement::Fermee => self.fermer_fin(),
            Evenement::Panne(p) if self.fin.is_some() => {
                error!("fin de réunion : {p}");
                self.fermer_fin();
                toast::show("La fenêtre de fin de réunion s'est arrêtée. Le compte rendu est bien enregistré.", ToastKind::Warning);
            }
            Evenement::Demande { id, quoi } => {
                let r = match quoi {
                    DemandePage::Agir(Action::Mots(a)) => {
                        let tout = a == ActionMots::ToutIgnorer;
                        let r = self.agir_mots(a);
                        if tout {
                            self.meeting.mots.finir();
                        }
                        r
                    }
                    DemandePage::Agir(Action::Fin(a)) => self.agir_fin(a),
                    _ => refus("Demande refusée."),
                };
                self.montrer_etat();
                if let Some(f) = &self.fin {
                    f.repondre(id, r.0, &r.1);
                }
            }
            _ => {}
        }
    }

    fn agir_fin(&mut self, a: ActionFin) -> Reponse {
        let Some(dossier) = self.meeting.mots.fin.as_ref().map(|f| f.dossier.clone()) else { return refus("") };
        match a {
            ActionFin::Terminer => {
                self.stop_sound();
                self.meeting.mots.finir();
                fait("")
            }
            ActionFin::OuvrirDossier => ouvert(&dossier),
            ActionFin::Lire => {
                self.fermer_fin();
                self.aller_a(Destination::Lire(nom_du_dossier(&dossier)));
                fait("")
            }
            ActionFin::Restants => {
                self.fermer_fin();
                self.aller_a(Destination::Verifier);
                fait("")
            }
        }
    }

    /// Action sur la liste ouverte, d'où qu'elle vienne.
    pub(super) fn agir_mots(&mut self, a: ActionMots) -> Reponse {
        let garde_le_son = matches!(a, ActionMots::Ecouter { .. } | ActionMots::Retenir(_) | ActionMots::AjouterNom { .. });
        // Le dictionnaire peut mettre un moment à s'ouvrir : demandé seulement quand on apprend.
        let apprend = matches!(a, ActionMots::Corriger { .. } | ActionMots::Juste { .. } | ActionMots::AjouterNom { .. });
        let dico: Arc<dyn sooavoice_correcteur::Dictionnaire> = match apprend.then(win::orthographe::francais).flatten() {
            Some(d) => d,
            None => Arc::new(win::orthographe::Absent),
        };
        let mut outils = mots::Outils {
            vocab: &mut self.vocab,
            dico: &*dico,
            commandes: &self.cfg.commands,
            pilote: &self.cfg.pilot,
            date: chrono::Local::now().format("%Y-%m-%d").to_string(),
        };
        let corrige = matches!(a, ActionMots::Corriger { .. });
        let dossier = self.meeting.mots.liste().map(|l| l.dossier.clone());
        let (suite, reponse) = self.meeting.mots.agir(a, &mut outils);
        if let Some(d) = dossier.filter(|_| corrige && reponse.0) {
            // Un résumé déjà écrit n'est plus à jour.
            self.resume_perime(d);
        }
        if suite.vocabulaire {
            self.push_vocab();
            let words: Vec<String> = self.vocab.words().iter().rev().cloned().collect();
            dialogs::refresh_words(&words);
            dialogs::refresh_replacements(self.vocab.replacements());
        }
        if let Some((piste, debut, fin)) = suite.ecouter {
            self.jouer(&piste, debut, fin);
        } else if !garde_le_son && reponse.0 && self.meeting.playing.is_some() {
            // Le mot est traité, ou la liste finie : l'extrait n'a plus lieu d'être.
            self.stop_sound();
        }
        if let Some((texte, genre)) = suite.message {
            toast::show(&texte, genre);
        }
        reponse
    }

    // ------------------------------------------------------------------ grande fenêtre

    /// Relit les réunions en attente, sur un autre fil.
    pub(super) fn donner_restes(&self) {
        let racine = self.dossier_reunions();
        self.lire_a_part(move || Evenement::Restes(mots::restes(&racine)));
    }

    pub(super) fn on_restes(&mut self, r: Vec<mots::Reste>) {
        self.meeting.mots.noter_restes(r);
        if self.page.vue == Vue::Mots && self.fin.is_none() && self.meeting.mots.liste().is_none() {
            // Page « À vérifier » : la plus récente s'ouvre d'elle-même.
            self.meeting.mots.montree = None;
            if let Some(d) = self.meeting.mots.restes.first().map(|r| r.dossier.clone()) {
                self.reprendre_mots(&d);
            }
        }
    }

    /// Rouvre la liste d'une réunion remise à plus tard, sans écoute.
    fn reprendre_mots(&mut self, dossier: &Path) -> Reponse {
        match self.meeting.mots.reprendre(dossier) {
            Ok(()) => {
                // Dictionnaire ouvert d'avance, pour que la première correction n'attende pas.
                let _ = std::thread::Builder::new().name("sv-mots".into()).spawn(win::orthographe::francais);
                fait("")
            }
            Err(e) => {
                warn!("mots à vérifier : {}", e.root_cause());
                self.meeting.mots.restes.retain(|r| r.dossier != dossier);
                refus("Cette liste de mots n'est plus disponible.")
            }
        }
    }

    pub(super) fn reprendre_la_reunion(&mut self, nom: &str) -> Reponse {
        let Ok(dossier) = donnees::dossier(&self.racine_de(nom), nom) else {
            return refus("Cette liste de mots n'est plus disponible.");
        };
        // La fenêtre de fin de réunion montre déjà une liste : elle ne doit pas changer sous les yeux.
        let occupee = self.meeting.mots.liste().is_some_and(|l| l.dossier != dossier);
        if occupee && let Some(f) = &self.fin {
            f.devant();
            return refus("Finissez d'abord la réunion ouverte dans l'autre fenêtre.");
        }
        self.reprendre_mots(&dossier)
    }

    /// Ouvre la grande fenêtre à cet endroit, dès que sa page est prête.
    pub(super) fn aller_a(&mut self, d: Destination) {
        self.destination = Some(d);
        self.ouvrir_fenetre();
        if self.fenetre.is_none() {
            self.destination = None;
        } else if self.page.prete {
            self.suivre_destination();
        }
    }

    pub(super) fn suivre_destination(&mut self) {
        let Some(d) = self.destination.take() else { return };
        // La page ne dessine rien avant son premier état.
        self.montrer_etat();
        let aller = |page: &str, nom: &str| pont::donnees("aller", &serde_json::json!({ "page": page, "nom": nom }));
        let Some(f) = &self.fenetre else { return };
        match d {
            Destination::Verifier => f.donner(&aller("vocabulaire", "Mots à vérifier")),
            Destination::Rapport => f.donner(&aller("rapport", "")),
            Destination::Lire(nom) => {
                f.donner(&aller("reunions", ""));
                // Numéro 0 : la page n'attend pas de réponse, elle affiche seulement un échec.
                self.lire_reunion(0, nom);
            }
        }
    }
}

//! Grande fenêtre, côté App : ouverture, demandes de la page, état affiché.
//!
//! Les demandes venues de la page n'appellent jamais `restore_foreground_after_menu` (la fenêtre
//! passerait derrière) et répondent dans la page au lieu d'une bulle.

use super::*;
use super::reglages::{refus_de_raccourci, risque_du_dictionnaire, risque_immediat};
use crate::ui::principale::{
    self, Evenement, Fenetre, Genre, Place, donnees, etat,
    pont::{self, Action, Cible, Demande as DemandePage, Moteur as MoteurVoulu, Reglage as ReglagePage, Vue},
};
use crate::win::hotkeys::Touches;

/// Ce que la page montre en ce moment, et les saisies en cours. Oublié à la fermeture.
#[derive(Default)]
pub(super) struct Suivi {
    /// La page a demandé son premier état.
    pub(super) prete: bool,
    pub(super) vue: Vue,
    /// Réunion dont la liste de mots a été montrée ici : fermer la fenêtre la remet à plus tard. Une
    /// liste arrivée ensuite, jamais montrée, garde son son.
    mots_vus: Option<PathBuf>,
    /// La liste des réunions est relue quand la réunion change d'état.
    reunion: &'static str,
    saisie: Option<SaisieRaccourci>,
    /// Recherche dans les réunions : son fil et son index, le temps de la fenêtre.
    pub(super) recherche: Option<meeting::recherche::Fil>,
    /// Remplacement risqué déjà signalé : la même demande, refaite, est acceptée.
    a_confirmer: Option<(Option<String>, Replacement)>,
}

impl Suivi {
    /// À appeler à chaque envoi de l'état. `ouverte` : réunion de la liste de mots ouverte.
    fn noter_les_mots(&mut self, ouverte: Option<&std::path::Path>) {
        if self.vue == Vue::Mots && ouverte.is_some() {
            self.mots_vus = ouverte.map(Into::into);
        }
    }

    fn a_montre(&self, ouverte: Option<&std::path::Path>) -> bool {
        ouverte.is_some() && self.mots_vus.as_deref() == ouverte
    }
}

struct SaisieRaccourci {
    action: HotkeyAction,
    /// Raccourci lu et accepté, prêt à être enregistré.
    pret: Option<String>,
    touches: String,
    erreur: String,
}

const ENREGISTRE: &str = "Enregistré";
/// Réglage lu seulement au lancement.
const PROCHAIN: &str = "Au prochain démarrage";
const NON_ENREGISTRE: &str = "Le réglage n'a pas pu être enregistré.";

/// Réponse à la page : réussi ou non, et ce qu'elle affiche (vide : rien).
pub(super) type Reponse = (bool, String);

fn enregistre(ok: bool) -> Reponse {
    (ok, if ok { ENREGISTRE } else { NON_ENREGISTRE }.into())
}

fn au_prochain(ok: bool) -> Reponse {
    (ok, if ok { PROCHAIN } else { NON_ENREGISTRE }.into())
}

pub(super) fn refus(texte: &str) -> Reponse {
    (false, texte.into())
}

pub(super) fn fait(texte: &str) -> Reponse {
    (true, texte.into())
}

const ILLISIBLE: &str = "Ce compte rendu n'est plus lisible, ou a été déplacé.";

pub(super) fn ouvert(d: &std::path::Path) -> Reponse {
    match ouvrir_dossier(d) {
        Ok(()) => fait(""),
        Err(e) => refus(&e),
    }
}

/// Ce que la page affiche des touches lues, et le raccourci (forme de config.toml) s'il convient.
fn controler_touches(
    t: Touches,
    accepte: impl FnOnce(&str) -> Result<(), &'static str>,
) -> (String, Result<String, &'static str>) {
    match hotkeys::depuis_touches(t) {
        Ok(spec) => {
            let r = accepte(&spec);
            (hotkeys::display_hotkey(&spec), r.map(|()| spec))
        }
        Err(_) => {
            let noms = [(t.ctrl, "Ctrl"), (t.alt, "Alt"), (t.maj, "Maj"), (t.win, "Win")];
            let touches = noms.iter().filter(|(on, _)| *on).map(|(_, n)| format!("{n}+")).collect::<String>() + "…";
            let seule = !(t.ctrl || t.alt || t.win);
            (touches, Err(if seule { textes::AJOUTER_UNE_TOUCHE } else { "Cette touche ne convient pas. Essayez-en une autre." }))
        }
    }
}

/// Où en est la réunion, pour la page.
fn etat_reunion(en_cours: bool, en_pause: bool, compte_rendu: bool, noms: bool) -> &'static str {
    match (en_cours, en_pause, compte_rendu, noms) {
        (true, false, ..) => "en_cours",
        (true, true, ..) => "pause",
        (_, _, true, _) => "preparation",
        (_, _, _, true) => "noms",
        _ => "aucune",
    }
}

/// Dossier du navigateur, distinct en administrateur : deux navigateurs de droits différents ne
/// peuvent pas partager le même.
fn dossier_navigateur(base: &std::path::Path, eleve: bool) -> PathBuf {
    base.join("interface").join(if eleve { "administrateur" } else { "normal" })
}

impl App {
    /// Ouvre la grande fenêtre, ou l'amène devant. Sans WebView2 : une bulle le dit, et le menu de
    /// l'icône garde ses dialogues.
    pub(super) fn ouvrir_fenetre(&mut self) {
        if let Some(f) = &self.fenetre {
            f.devant();
            return;
        }
        self.sans_webview2 = principale::version_installee().is_none();
        if self.sans_webview2 {
            #[cfg(windows)]
            warn!("WebView2 absent : grande fenêtre indisponible");
            #[cfg(not(windows))]
            warn!("navigateur absent : grande fenêtre indisponible");
            toast::show(
                textes::SANS_NAVIGATEUR,
                ToastKind::Warning,
            );
            return;
        }
        match self.ouvrir_navigateur(Genre::Principale, self.cfg.ui.fenetre) {
            Ok(f) => {
                info!(webview2 = principale::version_installee(), "grande fenêtre ouverte");
                self.fenetre = Some(f);
            }
            Err(e) => self.panne_fenetre(&format!("{e:#}")),
        }
    }

    pub(super) fn ouvrir_navigateur(&self, genre: Genre, place: Option<Place>) -> Result<Fenetre> {
        let d = dossier_navigateur(&config::local_data_dir()?, foreground::current_process_elevated());
        Fenetre::ouvrir(genre, place, &d, self.sink.clone())
    }

    /// Ferme la fenêtre et son navigateur, et retient sa place.
    pub(super) fn fermer_fenetre(&mut self) {
        self.finir_la_saisie();
        let Some(f) = self.fenetre.take() else { return };
        let page = std::mem::take(&mut self.page);
        if self.fin.is_none() && page.a_montre(self.meeting.mots.liste().map(|l| l.dossier.as_path())) {
            // La liste de mots était montrée ici.
            self.stop_sound();
            self.meeting.mots.plus_tard();
        }
        let place = Some(f.place());
        drop(f);
        self.dernieres = Vec::new();
        info!("grande fenêtre fermée");
        if self.cfg.ui.fenetre != place {
            self.cfg.ui.fenetre = place;
            self.save_config();
        }
    }

    fn panne_fenetre(&mut self, pourquoi: &str) {
        error!("grande fenêtre : {pourquoi}");
        self.fermer_fenetre();
        // Le menu de l'icône reprend les réglages courants, jusqu'à ce que la fenêtre remarche.
        self.sans_webview2 = true;
        toast::show(
            "La grande fenêtre s'est arrêtée. Rouvrez-la, ou utilisez « Réglages » dans le menu de l'icône (clic droit).",
            ToastKind::Error,
        );
    }

    pub(super) fn on_principale(&mut self, e: Evenement) {
        match e {
            Evenement::Prete => {
                // Page rechargée après une panne : sa saisie de raccourci n'existe plus.
                self.finir_la_saisie();
                self.page = Suivi { prete: true, ..Default::default() };
                self.sans_webview2 = false;
                self.refresh_devices();
                self.autre_pc = crate::distant::Distant::nouveau().and_then(|d| d.nom().map(str::to_string));
                self.relire_dictees();
                self.donner_vocabulaire();
                self.donner_restes();
                self.suivre_destination();
            }
            Evenement::Restes(r) => self.on_restes(r),
            Evenement::Vue(v) => {
                self.page.vue = v;
                match v {
                    Vue::Historique => self.relire_dictees(),
                    Vue::Reunions => {
                        self.donner_voix();
                        self.donner_reunions();
                        self.donner_restes();
                        self.donner_aide_resume();
                    }
                    Vue::Mots => self.donner_restes(),
                    Vue::Autre => {}
                }
            }
            Evenement::Donnees(m) => {
                if let Some(f) = &self.fenetre {
                    f.donner(&m);
                }
            }
            Evenement::Controle { id, mot, regle, risque } => {
                let r = match risque {
                    Some(r) => {
                        *self.a_confirmer(id) = Some((mot, regle));
                        refus(&r)
                    }
                    None => self.remplacer(mot, regle),
                };
                match id {
                    Some(id) => self.repondre(id, r),
                    None => dialogs::reponse_remplacement(r.0, &r.1),
                }
            }
            Evenement::DossierChoisi { id, dossier } => {
                let r = match dossier {
                    Some(d) => self.regler_dossier_reunions(Some(d)),
                    None => fait(""),
                };
                self.montrer_etat();
                self.repondre(id, r);
            }
            // Le thème est relu par `refresh_ui`, après chaque événement.
            Evenement::ThemeWindows => {}
            Evenement::Fermee => self.fermer_fenetre(),
            // Fenêtre refermée entre-temps : panne attendue, rien à dire.
            Evenement::Panne(p) if self.fenetre.is_some() => self.panne_fenetre(&p),
            Evenement::Panne(_) => {}
            Evenement::Reponse { id, ok, texte } => self.repondre(id, (ok, texte)),
            Evenement::Demande { id, quoi } => {
                let r = match quoi {
                    DemandePage::Regler(r) => Some(self.regler_depuis_la_page(r)),
                    DemandePage::Agir(a) => self.agir_depuis_la_page(id, a),
                };
                if let Some(r) = r {
                    // L'état d'abord : la réponse fait redessiner la page.
                    self.montrer_etat();
                    self.repondre(id, r);
                }
            }
        }
    }

    /// Contrôle les touches lues par la page, pour l'action dont on change le raccourci.
    fn lire_les_touches(&mut self, t: Touches) -> Reponse {
        let Some(action) = self.page.saisie.as_ref().map(|s| s.action) else { return refus("") };
        let (touches, r) = controler_touches(t, |spec| {
            hotkeys::Hotkeys::validate(spec).map_err(|e| refus_de_raccourci(&e))?;
            match self.hotkeys.as_ref().and_then(|h| h.deja_pris(action, spec)) {
                Some(_) => Err("Déjà utilisé par une autre action de Sooavoice."),
                None => Ok(()),
            }
        });
        let erreur = r.as_ref().err().map(|e| e.to_string()).unwrap_or_default();
        self.page.saisie = Some(SaisieRaccourci { action, pret: r.ok(), touches, erreur });
        fait("")
    }

    /// Fin de la saisie d'un raccourci, quelle qu'en soit la raison : les raccourcis reprennent.
    fn finir_la_saisie(&mut self) {
        if self.page.saisie.take().is_some() {
            self.reprendre_les_raccourcis();
        }
    }

    // ------------------------------------------------------------------ vocabulaire

    pub(super) fn donner_vocabulaire(&self) {
        if let Some(f) = &self.fenetre {
            f.donner(&pont::donnees("vocabulaire", &donnees::Vocabulaire::nouveau(self.vocab.words(), self.vocab.replacements())));
        }
    }

    /// Remplacement risqué déjà signalé, à la page (`id`) ou dans le dialogue.
    fn a_confirmer(&mut self, id: Option<u64>) -> &mut Option<(Option<String>, Replacement)> {
        if id.is_some() { &mut self.page.a_confirmer } else { &mut self.regle_a_confirmer }
    }

    /// Remplacement demandé par la page (et le mot du vocabulaire, s'il est donné), ou par le dialogue
    /// « Remplacements » (sans `id`). Risqué, il est
    /// signalé une première fois, puis accepté si la même demande revient. None : la réponse vient
    /// d'un autre fil, le dictionnaire pouvant être lent.
    pub(super) fn demander_remplacement(&mut self, id: Option<u64>, mot: Option<String>, regle: Replacement) -> Option<Reponse> {
        if let Err(e) = dialogs::validate_replacement(&regle.from, &regle.to, self.vocab.replacements()) {
            return Some(refus(&e));
        }
        let demande = (mot, regle);
        if self.a_confirmer(id).take().as_ref() == Some(&demande) {
            return Some(self.remplacer(demande.0, demande.1));
        }
        if let Some(risque) = risque_immediat(&demande.1, self.vocab.replacements(), &self.cfg.commands, &self.cfg.pilot) {
            *self.a_confirmer(id) = Some(demande);
            return Some(refus(&risque));
        }
        let sink = self.sink.clone();
        let (mot, regle) = demande;
        let r = std::thread::Builder::new().name("sv-controle".into()).spawn(move || {
            use sooavoice_correcteur::Dictionnaire;
            let dico = win::orthographe::francais();
            let risque = risque_du_dictionnaire(&regle.from, &|m| dico.as_ref().and_then(|d| d.est_francais(m)));
            sink.send(AppEvent::Principale(Evenement::Controle { id, mot, regle, risque }));
        });
        if r.is_ok() { None } else { Some(refus("Remplacement non ajouté.")) }
    }

    fn remplacer(&mut self, mot: Option<String>, regle: Replacement) -> Reponse {
        if let Some(m) = &mot
            && let Err(e) = self.ajouter_mot(m)
        {
            return refus(&e);
        }
        match self.vocab.add_replacement(regle) {
            Ok(()) => {
                self.push_vocab();
                dialogs::refresh_replacements(self.vocab.replacements());
                info!(regles = self.vocab.replacements().len(), "remplacement ajouté");
                fait("Ajouté")
            }
            Err(e) => refus(&format!("Remplacement non ajouté : {e:#}")),
        }
    }

    // ------------------------------------------------------------------ réunions

    /// Relit la liste des réunions (autre fil : le dossier peut être grand ou lent).
    fn donner_reunions(&mut self) {
        self.preparer_recherche();
        let racine = self.dossier_reunions();
        self.lire_a_part(move || {
            let l = donnees::reunions(&racine, chrono::Local::now().date_naive());
            Evenement::Donnees(pont::donnees("reunions", &l))
        });
    }

    /// Lit un fichier sur un autre fil. Une lecture à la fois : la dernière demandée arrive en
    /// dernier, avec l'état le plus récent.
    pub(super) fn lire_a_part(&self, f: impl FnOnce() -> Evenement + Send + 'static) {
        static UNE: Mutex<()> = Mutex::new(());
        let sink = self.sink.clone();
        let r = std::thread::Builder::new().name("sv-lecture".into()).spawn(move || {
            let _une = UNE.lock().unwrap_or_else(|e| e.into_inner());
            sink.send(AppEvent::Principale(f()));
        });
        if let Err(e) = r {
            warn!("lecture pour la grande fenêtre : {e}");
        }
    }

    /// Où est le dossier de cette réunion (nom venu de la page).
    pub(super) fn racine_de(&self, nom: &str) -> PathBuf {
        self.meeting.mots.racine_de(nom).unwrap_or_else(|| self.dossier_reunions())
    }

    /// Envoie un compte rendu à la page, puis la réponse à sa demande `id`.
    pub(super) fn lire_reunion(&self, id: u64, nom: String) {
        let racine = self.racine_de(&nom);
        let sink = self.sink.clone();
        self.lire_a_part(move || {
            let r = donnees::compte_rendu(&racine, &nom, chrono::Local::now().date_naive());
            let (ok, texte) = match r {
                Ok(c) => {
                    sink.send(AppEvent::Principale(Evenement::Donnees(pont::donnees("compte_rendu", &c))));
                    (true, String::new())
                }
                Err(e) => {
                    warn!("compte rendu : {e:#}");
                    (false, ILLISIBLE.to_string())
                }
            };
            Evenement::Reponse { id, ok, texte }
        });
    }

    /// La liste arrive par événement : le trousseau peut attendre son mot de passe.
    #[cfg(unix)]
    fn donner_voix(&self) {
        let sink = self.sink.clone();
        let fil = std::thread::Builder::new().name("sv-voix-liste".into()).spawn(move || {
            match meeting::voiceprint::default_dir().and_then(|d| meeting::voiceprint::VoiceprintStore::open(&d)) {
                Ok(s) => {
                    let d = pont::donnees("voix", &donnees::voix(&s.list().0, chrono::Local::now().date_naive()));
                    sink.send(AppEvent::Principale(Evenement::Donnees(d)));
                }
                Err(e) => warn!("voix mémorisées : {e:#}"),
            }
        });
        if let Err(e) = fil {
            warn!("voix mémorisées : {e}");
        }
    }

    #[cfg(windows)]
    fn donner_voix(&self) {
        let Some(f) = &self.fenetre else { return };
        let r = meeting::voiceprint::default_dir().and_then(|d| meeting::voiceprint::VoiceprintStore::open(&d));
        match r {
            Ok(s) => f.donner(&pont::donnees("voix", &donnees::voix(&s.list().0, chrono::Local::now().date_naive()))),
            Err(e) => warn!("voix mémorisées : {e:#}"),
        }
    }

    /// Choix d'un dossier par la fenêtre de Windows, sur son propre fil : elle bloque.
    fn choisir_dossier(&self, id: u64) -> Option<Reponse> {
        let Some(f) = &self.fenetre else { return Some(refus("")) };
        let (proprietaire, depart, sink) = (f.id(), self.dossier_reunions(), self.sink.clone());
        let r = std::thread::Builder::new().name("sv-dossier".into()).spawn(move || {
            let dossier = crate::sys::bureau::choisir_dossier(proprietaire, &depart);
            sink.send(AppEvent::Principale(Evenement::DossierChoisi { id, dossier }));
        });
        if r.is_ok() { None } else { Some(refus("Choix du dossier impossible.")) }
    }

    fn regler_dossier_reunions(&mut self, d: Option<PathBuf>) -> Reponse {
        if let Some(d) = &d
            && !d.is_dir()
        {
            return refus("Ce dossier n'existe pas.");
        }
        self.cfg.meeting.output_dir = d;
        info!("dossier des réunions changé");
        self.donner_reunions();
        self.donner_restes();
        enregistre(self.save_config())
    }

    /// Met un texte dans le presse-papiers. Sur un autre fil : un collage en cours le tient, et rend
    /// l'ancien ; le texte peut aussi être long à lire.
    fn copier(&self, id: u64, fini: &'static str, texte: impl FnOnce() -> Result<String, String> + Send + 'static) -> Option<Reponse> {
        let sink = self.sink.clone();
        let r = std::thread::Builder::new().name("sv-copie".into()).spawn(move || {
            let r = texte().and_then(|t| {
                let _g = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                crate::win::clipboard::set_text_private(&t).map_err(|_| "Copie impossible : le presse-papiers est occupé.".to_string())
            });
            let (ok, texte) = match r {
                Ok(_) => (true, fini.to_string()),
                Err(e) => (false, e),
            };
            sink.send(AppEvent::Principale(Evenement::Reponse { id, ok, texte }));
        });
        if r.is_ok() { None } else { Some(refus("Copie impossible.")) }
    }

    pub(super) fn repondre(&self, id: u64, (ok, texte): Reponse) {
        if let Some(f) = &self.fenetre {
            f.repondre(id, ok, &texte);
        }
    }

    fn regler_depuis_la_page(&mut self, r: ReglagePage) -> Reponse {
        match r {
            ReglagePage::Mode(_) if self.meeting.live.is_some() => refus("La dictée reprendra à la fin de la réunion."),
            ReglagePage::Mode(m) => {
                self.set_mode(m);
                // Refusé : une bulle vient de dire pourquoi.
                if self.mode == m { fait("") } else { refus("Impossible pour le moment.") }
            }
            ReglagePage::CorrectionAuto(on) => enregistre(self.regler_correction_auto(on)),
            ReglagePage::Apparence(a) => {
                self.cfg.ui.apparence = a;
                crate::ui::theme::set_apparence(a);
                principale::prevenir_du_theme();
                enregistre(self.save_config())
            }
            ReglagePage::BoutonVisible(on) => enregistre(self.montrer_bouton(on)),
            ReglagePage::BoutonTaille(n) => {
                self.cfg.ui.float_size = n;
                // La taille est fixée à la création du bouton : il est refait à la même place.
                if let Some(f) = self.float.take() {
                    self.cfg.ui.float_pos = Some(f.position());
                    drop(f);
                    if self.cfg.ui.float_visible {
                        self.ensure_float();
                    }
                }
                enregistre(self.save_config())
            }
            ReglagePage::Demarrage(on) => match self.regler_demarrage(on) {
                Ok(()) => fait(ENREGISTRE),
                Err(e) => refus(&e),
            },
            ReglagePage::Transcrire(m) => {
                let (qualite, processeur) = (self.cfg.engine.gpu_slow_ms == 0, !self.cfg.engine.prefer_gpu);
                let mut ok = true;
                // Un seuil personnel de config.toml n'est remplacé que si le choix l'exige.
                if m != MoteurVoulu::Cpu && qualite != (m == MoteurVoulu::Gpu) {
                    ok &= self.regler_priorite_qualite(m == MoteurVoulu::Gpu);
                }
                if processeur != (m == MoteurVoulu::Cpu) {
                    ok &= self.regler_processeur_seul(m == MoteurVoulu::Cpu);
                }
                enregistre(ok)
            }
            ReglagePage::Micro(d) => {
                if d.as_ref().is_some_and(|d| !self.devices.iter().any(|x| x.id == *d)) {
                    return refus("Ce micro n'est plus branché.");
                }
                enregistre(self.choisir_micro(d))
            }
            ReglagePage::ApercuDirect(on) => enregistre(self.regler_apercu(on)),
            ReglagePage::DelaiSilence(n) => enregistre(self.regler_delai_silence(n)),
            ReglagePage::Commande(c, on) => enregistre(self.regler_commande(c, on)),
            ReglagePage::MotsEffaces(n) => enregistre(self.regler_mots_effaces(n)),
            ReglagePage::Terminaux(on) => enregistre(self.regler_saisie(|i| i.allow_terminals = on)),
            ReglagePage::SuiteSansMajuscule(on) => {
                enregistre(self.regler_saisie(|i| i.continuation_case = if on { "smart" } else { "keep" }.into()))
            }
            ReglagePage::VerifierMots(on) => {
                self.cfg.meeting.verifier_mots = on;
                enregistre(self.save_config())
            }
            ReglagePage::Resumer(on) => enregistre(self.regler_resumer(on)),
            ReglagePage::MonNom(n) => {
                self.cfg.meeting.self_name = n;
                enregistre(self.save_config())
            }
            ReglagePage::PersonnesDistance(n) => {
                self.cfg.meeting.remote_speakers = n;
                enregistre(self.save_config())
            }
            ReglagePage::ReunionDessus(on) => enregistre(self.regler_reunion_dessus(on)),
            ReglagePage::PiloteMainsLibres(on) => enregistre(self.regler_ecoute(on)),
            ReglagePage::PiloteTouche(t) => enregistre(self.regler_touche(t)),
            ReglagePage::PiloteVoix(on) => enregistre(self.regler_voix(on)),
            ReglagePage::VoixNom(n) => enregistre(self.regler_voix_nom(n)),
            ReglagePage::VoixVitesse(v) => enregistre(self.regler_voix_vitesse(v)),
            // Le fil du pilote et la base de connaissance prennent ces trois réglages à leur création.
            ReglagePage::Confirmations(m) => {
                self.cfg.pilot.confirmations = m;
                au_prochain(self.save_config())
            }
            ReglagePage::Cerveau(c) => {
                self.cfg.pilot.cerveau = c;
                au_prochain(self.save_config())
            }
            ReglagePage::Connaissance(on) => {
                self.cfg.pilot.connaissance = on;
                au_prochain(self.save_config())
            }
            ReglagePage::HistoriqueActif(on) => {
                let ok = self.regler_historique(on);
                self.relire_dictees();
                enregistre(ok)
            }
            ReglagePage::HistoriqueJours(n) => {
                let ok = self.regler_conservation(n);
                self.relire_dictees();
                enregistre(ok)
            }
            ReglagePage::Malgache(on) if on == crate::malgache::wants_malagasy(&self.cfg.engine.dictation_language) => fait(""),
            ReglagePage::Maj(on) => enregistre(self.regler_maj(on)),
            // Le chargement se voit dans l'état (« Chargement… ») : rien n'est encore enregistré.
            ReglagePage::Malgache(on) => match self.regler_malgache(on) {
                Ok(_) => fait(if self.mg_menu.awaiting_load() { "" } else { ENREGISTRE }),
                Err(e) => refus(e),
            },
        }
    }

    /// None : la réponse viendra d'un autre fil.
    fn agir_depuis_la_page(&mut self, id: u64, a: Action) -> Option<Reponse> {
        Some(match a {
            Action::Reessayer if self.meeting.live.is_some() => refus("Réessayez après la réunion."),
            Action::Reessayer => match self.engine.as_ref() {
                Some(e) => {
                    e.retry_gpu();
                    fait("Nouvel essai en cours")
                }
                None => refus("Le moteur est arrêté. Relancez Sooavoice."),
            },
            // Déjà en cours (deuxième clic) : on la montre, on ne l'arrête pas.
            Action::DemarrerReunion if self.meeting.live.is_some() => return self.agir_depuis_la_page(id, Action::AfficherReunion),
            Action::DemarrerReunion if self.meeting.finishing() => refus("La réunion précédente n'est pas terminée."),
            Action::DemarrerReunion => {
                self.start_meeting();
                if self.meeting.live.is_some() { fait("") } else { refus("La réunion n'a pas pu démarrer.") }
            }
            Action::AfficherReunion => {
                if self.meeting.finished.is_some() {
                    self.nommer();
                } else if let Some(w) = &self.meeting.window {
                    w.show();
                } else {
                    return Some(refus("Aucune réunion en cours."));
                }
                fait("")
            }
            Action::ReprendreInterrompue(d) => match self.reprendre_interrompue(&d) {
                Ok(()) => fait("Compte rendu en préparation"),
                Err(e) => refus(e),
            },
            Action::PreparerRapport => return self.preparer_rapport(id),
            Action::CreerRapport(commentaire) => return self.creer_rapport(id, commentaire),
            Action::OublierInterrompue(d) if self.oublier_interrompue(&d) => fait("Enregistrement supprimé"),
            Action::OublierInterrompue(_) => refus("Cette réunion n'est plus disponible."),
            Action::Maj(a) => return self.agir_maj(id, a),
            Action::AjouterMot { mot, regle: Some(r) } => return self.demander_remplacement(Some(id), Some(mot), r),
            Action::AjouterMot { mot, regle: None } => match self.ajouter_mot(&mot) {
                Ok(AddOutcome::Added) => fait("Ajouté au vocabulaire"),
                Ok(AddOutcome::AlreadyPresent) => fait("Déjà dans le vocabulaire"),
                Err(e) => refus(&e),
            },
            Action::RetirerMot(m) => match self.vocab.remove_word(&m) {
                Ok(_) => {
                    self.push_vocab();
                    info!("mot retiré du vocabulaire");
                    let words: Vec<String> = self.vocab.words().iter().rev().cloned().collect();
                    dialogs::refresh_words(&words);
                    fait(&format!("Retiré : {m}"))
                }
                Err(e) => refus(&format!("Mot non retiré : {e:#}")),
            },
            Action::Remplacer(r) => return self.demander_remplacement(Some(id), None, r),
            Action::RetirerRemplacement(de) => match self.vocab.remove_replacement(&de) {
                Ok(_) => {
                    self.push_vocab();
                    dialogs::refresh_replacements(self.vocab.replacements());
                    fait("Retiré")
                }
                Err(e) => refus(&format!("Remplacement non retiré : {e:#}")),
            },
            Action::Copier(cle) => {
                let Some(texte) = self.dernieres.iter().find(|e| etat::cle(e) == cle).map(|e| e.text.clone()) else {
                    return Some(refus("Cette dictée n'est plus dans l'historique."));
                };
                return self.copier(id, "Dictée copiée", move || Ok(texte));
            }
            Action::CopierHistorique => {
                let h = self.history.clone();
                return self.copier(id, "Toutes les dictées sont copiées", move || {
                    h.recent(dialogs::HISTORY_MAX).map(|e| dialogs::history_text(&e)).map_err(|e| format!("Historique illisible : {e:#}"))
                });
            }
            Action::SaisirRaccourci(action) => match self.suspendre_les_raccourcis() {
                Ok(()) => {
                    self.page.saisie = Some(SaisieRaccourci { action, pret: None, touches: String::new(), erreur: String::new() });
                    fait("")
                }
                Err(e) => refus(e),
            },
            Action::Touches(t) => self.lire_les_touches(t),
            Action::ValiderRaccourci => {
                let Some((action, pret)) = self.page.saisie.as_ref().map(|s| (s.action, s.pret.clone())) else {
                    return Some(refus(""));
                };
                let Some(spec) = pret else { return Some(refus("Choisissez d'abord un raccourci.")) };
                // Repris d'abord : en cas de refus, l'ancien est donc de nouveau actif.
                self.finir_la_saisie();
                match self.regler_raccourcis(&[(action, spec)]) {
                    Ok(true) => fait("Raccourci changé"),
                    Ok(false) => refus(NON_ENREGISTRE),
                    Err(e) => refus(&e),
                }
            }
            Action::AnnulerRaccourci => {
                self.finir_la_saisie();
                fait("")
            }
            Action::RaccourcisOrigine => {
                self.finir_la_saisie();
                let mut d = Config::default();
                let voulus = pont::RACCOURCIS.map(|(_, a)| (a, super::reglages::dans_la_config(&mut d, a).clone()));
                match self.regler_raccourcis(&voulus) {
                    Ok(true) => fait("Raccourcis d'origine remis"),
                    Ok(false) => refus(NON_ENREGISTRE),
                    Err(e) => refus(&e),
                }
            }
            Action::SupprimerVoix(v) => {
                let r = meeting::voiceprint::default_dir()
                    .and_then(|d| meeting::voiceprint::VoiceprintStore::open(&d))
                    .and_then(|s| s.delete(&v));
                self.donner_voix();
                match r {
                    Ok(_) => {
                        info!("empreinte vocale supprimée");
                        fait("Voix supprimée")
                    }
                    Err(e) => refus(&format!("Suppression impossible : {e:#}")),
                }
            }
            Action::ChoisirDossierReunions => return self.choisir_dossier(id),
            Action::DossierReunionsOrigine => self.regler_dossier_reunions(None),
            Action::Mots(a) => self.agir_mots(a),
            Action::ReprendreMots(nom) => self.reprendre_la_reunion(&nom),
            // Boutons de l'autre fenêtre.
            Action::Fin(_) => refus("Demande refusée."),
            Action::ChercherReunions(r) => if self.chercher_reunions(r) { fait("") } else { refus("Recherche impossible.") },
            Action::LireReunion(nom) => {
                self.lire_reunion(id, nom);
                return None;
            }
            Action::CopierReunion(nom) => {
                let racine = self.racine_de(&nom);
                return self.copier(id, "Texte copié", move || {
                    donnees::compte_rendu(&racine, &nom, chrono::Local::now().date_naive()).map(|c| c.texte()).map_err(|_| ILLISIBLE.into())
                });
            }
            Action::RedigerResume(nom) => self.rediger_resume(&nom),
            Action::CopierResume(nom) => {
                let racine = self.racine_de(&nom);
                return self.copier(id, "Résumé copié", move || {
                    donnees::dossier(&racine, &nom).and_then(|d| meeting::resume::texte(&d)).map_err(|_| "Ce résumé n'est plus lisible.".into())
                });
            }
            Action::OuvrirReunion(nom) => match donnees::dossier(&self.racine_de(&nom), &nom) {
                Ok(d) => ouvert(&d),
                Err(_) => refus(ILLISIBLE),
            },
            Action::Ouvrir(Cible::DossierDonnees) => ouvert(&self.data_dir),
            Action::Ouvrir(Cible::DossierHistorique) => ouvert(self.history.dir()),
            Action::Ouvrir(Cible::DossierReunions) => {
                let d = self.dossier_reunions();
                let _ = std::fs::create_dir_all(&d);
                ouvert(&d)
            }
            Action::Ouvrir(Cible::DossierRapports) => {
                let d = crate::rapport::dossier();
                let _ = std::fs::create_dir_all(&d);
                ouvert(&d)
            }
            Action::Ouvrir(Cible::Commandes) if self.meeting.live.is_some() || self.meeting.finishing() => {
                refus("Terminez d'abord la réunion.")
            }
            Action::Ouvrir(Cible::Commandes) => {
                self.learn_commands();
                fait("")
            }
            Action::Ouvrir(Cible::Linux) => {
                self.open_pairing();
                fait("")
            }
        })
    }

    /// Dernières dictées de l'Accueil, ou toutes celles de la page Historique. Relues seulement quand
    /// la fenêtre est ouverte.
    pub(super) fn relire_dictees(&mut self) {
        let Some(f) = &self.fenetre else { return };
        let tout = self.page.vue == Vue::Historique;
        match self.history.recent(if tout { dialogs::HISTORY_MAX } else { 2 * etat::DERNIERES }) {
            Ok(d) => self.dernieres = d,
            Err(e) => {
                warn!("historique illisible : {e:#}");
                self.dernieres = Vec::new();
            }
        }
        if tout {
            f.donner(&pont::donnees("historique", &donnees::historique(&self.dernieres, chrono::Local::now().date_naive())));
        }
    }

    pub(super) fn montrer_etat(&mut self) {
        if self.fenetre.is_none() && self.fin.is_none() {
            return;
        }
        let e = self.etat_page();
        if let Some(f) = &self.fin {
            f.montrer(&e);
        }
        let Some(f) = &self.fenetre else { return };
        f.montrer(&e);
        self.page.noter_les_mots(self.meeting.mots.liste().map(|l| l.dossier.as_path()));
        // Compte rendu écrit, renommé ou abandonné : la liste montrée est relue.
        if std::mem::replace(&mut self.page.reunion, e.reunion.etat) != e.reunion.etat && self.page.vue == Vue::Reunions {
            self.donner_reunions();
            self.donner_voix();
        }
    }

    fn etat_page(&self) -> etat::Etat {
        let c = &self.cfg;
        let m = &self.meeting;
        let charge = self.mg_menu.awaiting_load();
        let malgache = crate::malgache::wants_malagasy(&c.engine.dictation_language);
        let active = |s: &str| if s.trim().is_empty() { String::new() } else { hotkeys::display_hotkey(s) };
        // Lue dans les réglages : la touche est suspendue pendant la saisie d'un raccourci.
        let touche = if self.pilot.is_some() { crate::win::ptt::parse_key(&c.pilot.touche).map(|k| k.0) } else { None }.unwrap_or_default();
        etat::Etat {
            version: etat::VERSION,
            systeme: textes::CODE,
            capacites: crate::win::capacites(),
            textes: etat::Textes::du_systeme(),
            mode: etat::mode(self.mode),
            sombre: crate::ui::theme::sombre(),
            apparence: etat::apparence(c.ui.apparence),
            moteur: (&self.backend).into(),
            erreur: self.error.clone(),
            micro: etat::Micro::nouveau(c.audio.device.as_ref(), &self.devices),
            malgache: malgache && !charge,
            malgache_charge: malgache && charge,
            correction_auto: c.correcteur.correction_auto,
            delai_silence: c.correcteur.delai_silence_s,
            apercu_direct: c.ui.apercu_direct,
            apercu_empeche: etat::apercu_empeche(&self.backend, malgache && !charge, self.autre_pc.is_some()),
            commandes: etat::Commandes {
                colle: c.commands.paste_enabled,
                efface: c.commands.clean_enabled,
                efface_tout: c.commands.clean_all_enabled,
                entree: c.commands.enter_enabled,
                corrige: c.commands.correct_enabled,
                mots: c.commands.clean_words,
            },
            terminaux: c.injection.allow_terminals,
            suite_sans_majuscule: c.injection.continuation_case.eq_ignore_ascii_case("smart"),
            reunions: etat::ReglagesReunions {
                verifier_mots: c.meeting.verifier_mots,
                resumer: c.meeting.resumer,
                mon_nom: c.meeting.self_name.clone(),
                dossier: self.dossier_reunions().display().to_string(),
                dossier_choisi: c.meeting.output_dir.is_some(),
                personnes: c.meeting.remote_speakers,
                dessus: c.meeting.always_on_top,
            },
            reunion: etat::Reunion {
                etat: etat_reunion(m.live.is_some(), m.live.as_ref().is_some_and(|l| l.is_paused()), m.running_final, m.finished.is_some()),
                titre: m.live.as_ref().map(|l| l.title.trim().to_string()).unwrap_or_default(),
            },
            interrompue: m.interrompues.first().map(|i| etat::Interrompue {
                id: i.id(),
                titre: i.fiche.titre.trim().to_string(),
                detail: format!("{}, {} enregistrées", i.fiche.debut.format("%d/%m/%Y à %H:%M"), crate::meeting::doc::format_duration(i.recorded.seconds)),
            }),
            maj: self.maj.etat(c.maj.chercher, self.maj_empechee()),
            bouton_visible: c.ui.float_visible,
            bouton_taille: c.ui.float_size,
            demarrage: self.autostart,
            transcrire: etat::transcrire(&c.engine),
            raccourcis: etat::Raccourcis {
                dictee: active(&self.active_hotkeys.toggle),
                ajout: active(&self.active_hotkeys.add_selection),
                reunion: m.hotkey_toggle.clone(),
                pause: m.hotkey_pause.clone(),
                pilote: self.pilot_hotkey.clone(),
                touche: touche.clone(),
            },
            saisie: self.page.saisie.as_ref().map(|s| etat::Saisie {
                quoi: pont::RACCOURCIS.iter().find(|(_, a)| *a == s.action).map_or("", |(n, _)| n),
                touches: s.touches.clone(),
                erreur: s.erreur.clone(),
            }),
            pilote: etat::Pilote {
                disponible: self.pilot.is_some(),
                // Sans touche utilisable, il écoute tout (`apply_pilot_listen`).
                mains_libres: c.pilot.ecoute == PilotListen::MainsLibres || touche.is_empty(),
                touches: crate::win::ptt::noms(),
                voix: c.pilot.voix,
                voix_nom: c.pilot.voix_nom.clone(),
                voix_vitesse: c.pilot.voix_vitesse,
                confirmations: c.pilot.confirmations.as_str(),
                cerveau: c.pilot.cerveau.as_str(),
                connaissance: c.pilot.connaissance,
            },
            historique_actif: c.history.enabled,
            historique_jours: c.history.retention_days,
            dictees: etat::dictees(&self.dernieres, chrono::Local::now().date_naive()),
            a_verifier: m.mots.a_verifier(chrono::Local::now().date_naive()),
            mots: m.mots.etat_mots(),
            fin: m.mots.etat_fin(),
            resumes: m.resumes.etat(),
            linux: c.relays.iter().map(|r| r.screen.clone()).collect(),
            distant: self.autre_pc.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etats_de_la_reunion() {
        assert_eq!(etat_reunion(false, false, false, false), "aucune");
        assert_eq!(etat_reunion(true, false, false, false), "en_cours");
        assert_eq!(etat_reunion(true, true, false, false), "pause");
        assert_eq!(etat_reunion(false, false, true, false), "preparation");
        assert_eq!(etat_reunion(false, false, false, true), "noms");
    }

    /// Seule la liste réellement montrée est remise à plus tard à la fermeture.
    #[test]
    fn liste_de_mots_montree() {
        let (a, b) = (std::path::Path::new("a"), std::path::Path::new("b"));
        let mut s = Suivi { vue: Vue::Mots, ..Default::default() };
        s.noter_les_mots(None);
        assert!(!s.a_montre(None) && !s.a_montre(Some(a)));
        s.noter_les_mots(Some(a));
        s.vue = Vue::Autre;
        s.noter_les_mots(Some(b));
        assert!(s.a_montre(Some(a)) && !s.a_montre(Some(b)), "arrivée après la visite de l'onglet");
    }

    #[test]
    fn touches_controlees() {
        let t = |ctrl, maj, vk| Touches { ctrl, alt: false, maj, win: false, vk };
        assert_eq!(controler_touches(t(true, true, 0x4D), |_| Ok(())), ("Ctrl+Maj+M".into(), Ok("Ctrl+Shift+M".into())));
        assert_eq!(controler_touches(t(true, false, 0x4D), |_| Err("pris")), ("Ctrl+M".into(), Err("pris")));
        assert_eq!(controler_touches(t(false, true, 0x4D), |_| Ok(())), ("Maj+…".into(), Err(textes::AJOUTER_UNE_TOUCHE)));
        assert!(controler_touches(t(true, false, 0xBE), |_| Ok(())).1.is_err());
    }

    #[test]
    fn navigateurs_normal_et_administrateur_separes() {
        let b = std::path::Path::new(r"C:\d");
        assert_eq!(dossier_navigateur(b, false), b.join("interface").join("normal"));
        assert_ne!(dossier_navigateur(b, false), dossier_navigateur(b, true));
    }
}

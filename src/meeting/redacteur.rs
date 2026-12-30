//! Rédaction d'un résumé de réunion en arrière-plan : le fil, le choix du modèle et de la carte, et la
//! place laissée au reste.
//!
//! Le modèle a son propre serveur (celui du correcteur a un contexte trop petit, et ne doit pas
//! attendre), lancé pour un résumé et arrêté dès qu'il est fini. Tout passe avant lui :
//! - une dictée ou une correction coupe la demande en cours, reprise après un moment de calme ;
//! - une réunion, ou son compte rendu en préparation, arrête le serveur jusqu'à la fin ;
//! - le correcteur qui manque de mémoire sur la carte la récupère ([`ceder_la_carte`]).

use super::output;
use super::resume::{self, Ecrit, Fiche};
use crate::correct::{self, Integrite, Lanceur, LanceurLlama, MODELE_GRAND, MODELE_PETIT, Materiel, Palier, Peripherique, Plan, Serveur, Systeme};
use crate::types::CorrectorSettings;
use sooavoice_correcteur::resume::{Erreur, Modele, Reglages, Resume, Suivi, rediger, redaction};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tracing::{info, warn};

/// Contexte du serveur : un morceau de réunion, les consignes et la réponse.
const CONTEXTE: u32 = 8192;
/// Le même, quand la mémoire est juste : morceaux plus courts.
const CONTEXTE_PETIT: u32 = 4096;
/// Mémoire (Mio) laissée libre sur la carte en plus du besoin du correcteur : Whisper, jeux, dessin.
const MARGE_CARTE: u64 = 1024;
/// Mémoire vive libre (Mio) demandée pour le modèle sur le processeur.
const RAM_GRAND: u64 = 6 * 1024;
/// En plus, pour le grand contexte.
const RAM_CONTEXTE: u64 = 1024;
/// Silence demandé après une dictée ou une correction.
const CALME: Duration = Duration::from_millis(1500);
const PAS: Duration = Duration::from_millis(50);
/// Après avoir cédé la carte : le correcteur a le temps de s'y installer avant une nouvelle mesure.
const APRES_CESSION: Duration = Duration::from_secs(10);
/// Transcription modifiée pendant la rédaction : nouveaux essais.
const ESSAIS: usize = 3;
/// Serveur mort ou muet : relances pour un même résumé.
const RELANCES: usize = 2;

static SUR_LA_CARTE: AtomicBool = AtomicBool::new(false);
static CEDER: AtomicBool = AtomicBool::new(false);

/// Demande au résumé en cours de libérer la carte, et l'attend un instant. Faux s'il n'y était pas.
pub fn ceder_la_carte() -> bool {
    if !SUR_LA_CARTE.load(Ordering::SeqCst) {
        return false;
    }
    CEDER.store(true, Ordering::SeqCst);
    let fin = Instant::now() + Duration::from_secs(3);
    while SUR_LA_CARTE.load(Ordering::SeqCst) && Instant::now() < fin {
        std::thread::sleep(PAS);
    }
    !SUR_LA_CARTE.load(Ordering::SeqCst)
}

/// Ce que l'application dit au fil.
#[derive(Default)]
pub struct Signaux {
    pub arret: AtomicBool,
    /// Réunion en cours, ou compte rendu en préparation.
    pub suspendu: AtomicBool,
}

impl Signaux {
    fn arrete(&self) -> bool {
        self.arret.load(Ordering::SeqCst)
    }
    fn suspendu(&self) -> bool {
        self.suspendu.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Echec {
    /// Arrêt de l'application.
    Interrompu,
    /// Dossier déplacé, supprimé, ou transcription illisible.
    Illisible,
    /// La transcription change sans cesse.
    Change,
    /// Rien n'est installé ; comment l'obtenir.
    ModeleAbsent(String),
    /// Trop peu de mémoire libre pour le moment.
    Memoire,
    Panne(String),
}

impl Echec {
    /// Ce que la page affiche.
    pub fn texte(&self) -> String {
        match self {
            Echec::Interrompu => "Le résumé n'est pas fini.".into(),
            Echec::Illisible => "Ce compte rendu n'est plus lisible, ou a été déplacé.".into(),
            Echec::Change => "Le compte rendu changeait pendant la rédaction. Refaites le résumé.".into(),
            Echec::ModeleAbsent(aide) => aide.clone(),
            Echec::Memoire => "Pas assez de mémoire libre pour le moment. Fermez quelques applications, puis réessayez.".into(),
            Echec::Panne(_) => "Le résumé n'a pas pu être rédigé. Réessayez dans un moment.".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Nouvelle {
    /// Part faite, sur 100. None : il attend que la dictée ou la réunion soit finie.
    Avance(Option<u8>),
    Fini(Result<(), Echec>),
}

// ---------------------------------------------------------------- choix du modèle

/// Mesures du poste au moment de lancer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Place {
    /// Carte NVIDIA dédiée utilisable, et sa mémoire libre (Mio).
    pub carte: Option<u64>,
    /// Mac : la carte est utilisable et travaille dans la mémoire vive.
    pub partagee: bool,
    /// Mémoire vive libre (Mio).
    pub ram: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choix {
    pub sur_carte: bool,
    /// Faux : le petit modèle, pour la mesure seulement.
    pub grand: bool,
    pub contexte: u32,
}

/// Toujours le grand modèle, même plus lent : le petit écrit des phrases fausses (docs/MESURES.md). La
/// carte NVIDIA seulement s'il y reste de la place après lui ; celle d'un Mac, dès que la mémoire vive
/// suffit. None : pas assez de mémoire.
pub fn choisir(p: &Place) -> Option<Choix> {
    if p.carte.is_some_and(|l| l >= correct::besoin_vram_mio(MODELE_GRAND) + MARGE_CARTE) {
        return Some(Choix { sur_carte: true, grand: true, contexte: CONTEXTE });
    }
    let contexte = if p.ram >= RAM_GRAND + RAM_CONTEXTE { CONTEXTE } else { CONTEXTE_PETIT };
    (p.ram >= RAM_GRAND).then_some(Choix { sur_carte: p.partagee, grand: true, contexte })
}

/// Où sont llama-server et les modèles.
#[derive(Debug, Clone)]
pub struct Lieux {
    pub systeme: Systeme,
    pub llama: PathBuf,
    pub modeles: PathBuf,
    pub reglages: CorrectorSettings,
}

impl Lieux {
    pub fn reels(r: &CorrectorSettings) -> anyhow::Result<Self> {
        let llama = correct::dossier_llama(r, &correct::dossier_app());
        Ok(Self { systeme: Systeme::ICI, llama, modeles: crate::config::models_dir()?, reglages: r.clone() })
    }

    fn exe(&self, sur_carte: bool) -> PathBuf {
        correct::llama_server(self.systeme, &self.llama, sur_carte)
    }

    fn modele(&self, grand: bool) -> PathBuf {
        self.modeles.join(if grand { MODELE_GRAND } else { MODELE_PETIT })
    }

    /// Le raccourci du menu Démarrer choisit le modèle d'après le poste : le grand, avec une carte NVIDIA.
    fn par_le_menu(&self) -> bool {
        self.systeme == Systeme::Windows && self.palier(&correct::materiel_detecte()) == Palier::Nvidia
    }

    fn palier(&self, m: &Materiel) -> Palier {
        correct::choisir_palier(self.systeme, self.reglages.materiel, m)
    }

    /// Ce qui manque pour rédiger, et comment l'obtenir. None : tout est là. Lit le disque.
    pub fn manque(&self) -> Option<String> {
        if self.reglages.materiel == crate::types::CorrectorHardware::SansModele {
            return Some("Le correcteur est réglé « sans modèle » dans config.toml.".into());
        }
        if !self.exe(true).is_file() && !self.exe(false).is_file() {
            return Some("Un composant manque. Réinstallez Sooavoice.".into());
        }
        if self.modele(true).is_file() {
            return None;
        }
        Some(correct::aide_modele(MODELE_GRAND, self.par_le_menu(), &self.modeles))
    }
}

// ---------------------------------------------------------------- moteur

/// Ce qui répond : le vrai serveur, ou un faux dans les tests.
pub trait Moteur {
    /// Serveur prêt, lancé s'il le faut. Rend le contexte et le nom du modèle, les mêmes jusqu'à
    /// [`Moteur::oublier`].
    fn pret(&mut self) -> Result<Prise, Echec>;
    fn demander(&mut self, systeme: &str, message: &str, schema: &str, jetons: u32, arret: &dyn Fn() -> bool) -> Result<String, Erreur>;
    fn arreter(&mut self);
    /// Le serveur est tombé pendant une demande ; appelé une fois arrêté.
    fn tombe(&mut self) {}
    /// Une dictée ou une correction est en cours.
    fn occupe(&self) -> bool;
    /// Fin du résumé : le modèle pourra être choisi de nouveau.
    fn oublier(&mut self);
}

#[derive(Debug, Clone, PartialEq)]
pub struct Prise {
    pub contexte: u32,
    pub modele: String,
    pub simple: bool,
}

pub struct Reel {
    lieux: Lieux,
    journal: Option<PathBuf>,
    /// None : pas encore sondée.
    materiel: Option<Materiel>,
    serveur: Option<Serveur>,
    /// Modèle et contexte de ce résumé, gardés d'une relance à l'autre.
    choix: Option<Choix>,
    verifies: Vec<PathBuf>,
    /// Pas sur la carte avant cet instant.
    carte_rendue: Option<Instant>,
    /// Mesure : modèle et matériel imposés.
    impose: Option<Choix>,
}

impl Reel {
    pub fn nouveau(lieux: Lieux) -> Self {
        let journal = crate::config::logs_dir().ok().map(|d| d.join("resume-serveur.log"));
        Self { lieux, journal, materiel: None, serveur: None, choix: None, verifies: Vec::new(), carte_rendue: None, impose: None }
    }

    fn place(&mut self) -> Place {
        let l = &self.lieux;
        let m = self.materiel.get_or_insert_with(correct::materiel_detecte);
        let palier = l.palier(m);
        let libre = l.exe(true).is_file() && self.carte_rendue.is_none_or(|t| t.elapsed() > APRES_CESSION);
        let nvidia = m.carte.as_ref().filter(|_| libre && palier == Palier::Nvidia);
        Place {
            carte: nvidia.and_then(|c| correct::vram_libre(&c.nom)),
            partagee: libre && l.systeme == Systeme::Mac && palier == Palier::Carte,
            ram: if l.exe(false).is_file() { crate::sys::processus::ram_libre() } else { 0 },
        }
    }

    fn plan(&self, c: Choix) -> Plan {
        let carte = self.materiel.as_ref().and_then(|m| m.carte.as_ref());
        let systeme = self.lieux.systeme;
        Plan {
            systeme,
            palier: match (c.sur_carte, systeme) {
                (false, _) => Palier::Processeur,
                (true, Systeme::Mac) => Palier::Carte,
                (true, _) => Palier::Nvidia,
            },
            exe: self.lieux.exe(c.sur_carte),
            modele: self.lieux.modele(c.grand),
            ngl: if c.sur_carte { 99 } else { 0 },
            peripherique: Peripherique::choisir(systeme, c.sur_carte, &self.lieux.reglages.carte, carte),
            delai: Duration::ZERO,
        }
    }

    fn prise(c: Choix) -> Prise {
        Prise { contexte: c.contexte, modele: if c.grand { MODELE_GRAND } else { MODELE_PETIT }.into(), simple: !c.grand }
    }
}

impl Moteur for Reel {
    fn pret(&mut self) -> Result<Prise, Echec> {
        if let (Some(_), Some(c)) = (&self.serveur, self.choix) {
            return Ok(Self::prise(c));
        }
        if let Some(aide) = self.lieux.manque() {
            return Err(Echec::ModeleAbsent(aide));
        }
        let place = self.place();
        let mut c = match self.impose {
            Some(c) => c,
            None => choisir(&place).ok_or(Echec::Memoire)?,
        };
        if let Some(avant) = self.choix {
            c.contexte = avant.contexte;
        }
        let plan = self.plan(c);
        if !self.verifies.contains(&plan.modele) {
            let nom = if c.grand { MODELE_GRAND } else { MODELE_PETIT };
            if let Integrite::Abime(raison) = correct::verifier_modele(&plan.modele, correct::empreinte_connue(nom).as_ref()) {
                warn!(modele = nom, motif = %raison, "résumé : modèle abîmé");
                return Err(Echec::ModeleAbsent(format!("Le modèle est abîmé ou incomplet. {}", correct::aide_modele(nom, self.lieux.par_le_menu(), &self.lieux.modeles))));
            }
            self.verifies.push(plan.modele.clone());
        }
        CEDER.store(false, Ordering::SeqCst);
        SUR_LA_CARTE.store(c.sur_carte, Ordering::SeqCst);
        let lance = LanceurLlama { journal: self.journal.clone(), contexte: c.contexte, discret: !c.sur_carte }.lancer(&plan);
        match lance {
            Ok(s) => {
                info!(sur_carte = c.sur_carte, grand = c.grand, contexte = c.contexte, pid = ?s.client.pid(), "résumé : serveur du modèle prêt");
                self.serveur = Some(s);
                self.choix = Some(c);
                Ok(Self::prise(c))
            }
            Err(e) => {
                SUR_LA_CARTE.store(false, Ordering::SeqCst);
                if c.sur_carte {
                    // La carte refuse : le prochain essai se fera sur le processeur.
                    self.carte_rendue = Some(Instant::now() + Duration::from_secs(600));
                }
                Err(Echec::Panne(e))
            }
        }
    }

    fn demander(&mut self, systeme: &str, message: &str, schema: &str, jetons: u32, arret: &dyn Fn() -> bool) -> Result<String, Erreur> {
        let Some(s) = &self.serveur else { return Err(Erreur::Modele("pas de serveur".into())) };
        redaction::demander(&s.client, systeme, message, schema, jetons, &|| arret() || CEDER.load(Ordering::SeqCst))
    }

    fn arreter(&mut self) {
        if let Some(mut s) = self.serveur.take() {
            s.client.arreter();
            info!("résumé : serveur du modèle arrêté");
        }
        if CEDER.swap(false, Ordering::SeqCst) {
            self.carte_rendue = Some(Instant::now());
        }
        SUR_LA_CARTE.store(false, Ordering::SeqCst);
    }

    /// Hors de Windows, un pilote qui tombe retomberait : la relance se fait sur le processeur.
    fn tombe(&mut self) {
        if self.lieux.systeme != Systeme::Windows && self.choix.is_some_and(|c| c.sur_carte) {
            self.carte_rendue = Some(Instant::now() + Duration::from_secs(600));
        }
    }

    fn occupe(&self) -> bool {
        crate::engine::transcription_en_cours() || correct::correction_en_cours() || CEDER.load(Ordering::SeqCst)
    }

    fn oublier(&mut self) {
        self.arreter();
        self.choix = None;
    }
}

impl Drop for Reel {
    fn drop(&mut self) {
        self.arreter();
    }
}

// ---------------------------------------------------------------- fil

/// Le modèle vu par la rédaction : il attend son tour, et relance son serveur.
struct Patient<'a> {
    moteur: &'a mut dyn Moteur,
    signaux: &'a Signaux,
    /// Dit à l'application que le résumé attend (vrai) ou reprend (faux).
    attente: &'a dyn Fn(bool),
    relances: usize,
    echec: Option<Echec>,
}

impl Patient<'_> {
    /// Attend une réunion, une dictée ou une correction. Faux : l'application s'arrête.
    fn attendre(&mut self) -> bool {
        let mut calme: Option<Instant> = None;
        let mut dit = false;
        loop {
            if self.signaux.arrete() {
                return false;
            }
            if self.signaux.suspendu() {
                self.moteur.arreter();
                calme = None;
                if !dit {
                    dit = true;
                    (self.attente)(true);
                }
            } else if self.moteur.occupe() {
                if CEDER.load(Ordering::SeqCst) {
                    self.moteur.arreter();
                }
                calme = Some(Instant::now());
            } else if calme.is_none_or(|t| t.elapsed() >= CALME) {
                if dit {
                    (self.attente)(false);
                }
                return true;
            }
            std::thread::sleep(PAS);
        }
    }

    fn pret(&mut self) -> Result<Prise, Erreur> {
        loop {
            if !self.attendre() {
                return Err(Erreur::Interrompue);
            }
            match self.moteur.pret() {
                Ok(p) => return Ok(p),
                Err(Echec::Panne(e)) if self.relances < RELANCES => {
                    warn!(motif = %e, "résumé : serveur non lancé, nouvel essai");
                    self.relances += 1;
                }
                Err(e) => {
                    let texte = format!("{e:?}");
                    self.echec = Some(e);
                    return Err(Erreur::Modele(texte));
                }
            }
        }
    }
}

impl Modele for Patient<'_> {
    fn demander(&mut self, systeme: &str, message: &str, schema: &str, jetons: u32) -> Result<String, Erreur> {
        loop {
            self.pret()?;
            let r = {
                let (s, occupe) = (self.signaux, self.moteur.occupe());
                if occupe {
                    continue;
                }
                let gene = || s.arrete() || s.suspendu() || crate::engine::transcription_en_cours() || correct::correction_en_cours();
                self.moteur.demander(systeme, message, schema, jetons, &gene)
            };
            match r {
                // Dictée, correction, réunion : la même demande reprend après.
                Err(Erreur::Interrompue) => {}
                // Le contenu ne va pas : la rédaction s'en occupe.
                Err(Erreur::Modele(e)) if !e.contains("réseau") && !e.contains("délai") && !e.contains("pas de serveur") => return Err(Erreur::Modele(e)),
                Err(Erreur::Modele(e)) => {
                    warn!(motif = %e, "résumé : serveur muet, relancé");
                    self.moteur.arreter();
                    self.moteur.tombe();
                    self.relances += 1;
                    if self.relances > RELANCES {
                        return Err(Erreur::Modele(e));
                    }
                }
                r => return r,
            }
        }
    }
}

/// Rédige et écrit le résumé d'un dossier.
pub fn resumer(dossier: &Path, moteur: &mut dyn Moteur, signaux: &Signaux, dire: &dyn Fn(Nouvelle)) -> Result<(), Echec> {
    let part = std::cell::Cell::new(0);
    // À la reprise, la page ne doit plus dire qu'il attend.
    let attente = |a: bool| dire(Nouvelle::Avance((!a).then(|| part.get())));
    let mut m = Patient { moteur, signaux, attente: &attente, relances: 0, echec: None };
    for _ in 0..ESSAIS {
        let doc = output::lire(dossier).map_err(|_| Echec::Illisible)?;
        let l = resume::repliques(&doc);
        let mut fiche = Fiche {
            version: resume::VERSION,
            redige_le: chrono::Local::now().fixed_offset(),
            modele: String::new(),
            transcription: resume::empreinte(&doc),
            markdown: String::new(),
            trop_courte: false,
            contenu: Resume::default(),
        };
        if l.iter().map(|r| r.texte.split_whitespace().count()).sum::<usize>() < redaction::MOTS_MIN {
            fiche.trop_courte = true;
        } else {
            let debut = Instant::now();
            let r = m.pret().and_then(|p| {
                fiche.modele = p.modele;
                let mut avance = |fait: usize, total: usize| {
                    part.set((fait * 100 / total.max(1)).min(100) as u8);
                    dire(Nouvelle::Avance(Some(part.get())));
                };
                let mut suivi = Suivi { avance: Some(&mut avance), ..Default::default() };
                let r = rediger(&l, Reglages::pour_contexte(p.contexte, p.simple), &mut m, &mut suivi);
                info!(retires = suivi.retires.len(), secondes = debut.elapsed().as_secs(), "résumé : rédaction terminée");
                r
            });
            fiche.contenu = match r {
                Ok(c) => c,
                Err(Erreur::Interrompue) => return Err(Echec::Interrompu),
                Err(e) => return Err(m.echec.take().unwrap_or(Echec::Panne(e.to_string()))),
            };
        }
        if signaux.arrete() {
            return Err(Echec::Interrompu);
        }
        match resume::ecrire(dossier, fiche) {
            Ok(Ecrit::Oui) => return Ok(()),
            Ok(Ecrit::Change) => info!("résumé : la transcription a changé pendant la rédaction, nouvel essai"),
            Err(e) if !dossier.is_dir() => {
                warn!("résumé : {}", e.root_cause());
                return Err(Echec::Illisible);
            }
            Err(e) => return Err(Echec::Panne(format!("{}", e.root_cause()))),
        }
    }
    Err(Echec::Change)
}

/// Lance la rédaction sur son fil. `dire` reçoit toujours [`Nouvelle::Fini`], une fois.
pub fn lancer(dossier: PathBuf, lieux: Lieux, signaux: Arc<Signaux>, dire: impl Fn(Nouvelle) + Send + 'static) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name("sv-resume".into()).spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut moteur = Reel::nouveau(lieux);
            let r = resumer(&dossier, &mut moteur, &signaux, &dire);
            moteur.oublier();
            r
        }));
        let r = r.unwrap_or_else(|_| Err(Echec::Panne("erreur interne".into())));
        if let Err(e) = &r {
            warn!(motif = ?e, "résumé : non rédigé");
        }
        dire(Nouvelle::Fini(r));
    })
}

/// Mesure sur des réunions inventées (sous-commande `bench-resume`), par le même chemin que
/// l'application. Rien n'est écrit, pas même le journal du serveur.
pub fn mesurer(cas: &Path, lieux: Lieux, grand: bool, sur_carte: bool, detail: bool) -> Result<(), String> {
    use sooavoice_correcteur::resume::banc;
    let cas = banc::lire(cas)?;
    let mut moteur = Reel::nouveau(lieux);
    (moteur.journal, moteur.impose) = (None, Some(Choix { sur_carte, grand, contexte: CONTEXTE }));
    let signaux = Signaux::default();
    let r = {
        let mut m = Patient { moteur: &mut moteur, signaux: &signaux, attente: &|_| {}, relances: 0, echec: None };
        match m.pret() {
            Ok(p) => banc::mesurer(&cas, Reglages::pour_contexte(p.contexte, p.simple), &mut m, detail, &mut |l| println!("{l}")),
            Err(e) => Err(m.echec.take().map_or(e.to_string(), |e| e.texte())),
        }
    };
    moteur.oublier();
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// Faux moteur : une fonction répond.
    struct Faux<'a> {
        repondre: Box<dyn FnMut(usize, &str) -> Result<String, Erreur> + 'a>,
        demandes: usize,
        lances: usize,
        arrets: usize,
        en_marche: bool,
        pret: Result<Prise, Echec>,
    }
    impl<'a> Faux<'a> {
        fn nouveau(f: impl FnMut(usize, &str) -> Result<String, Erreur> + 'a) -> Self {
            let prise = Prise { contexte: 8192, modele: "essai".into(), simple: false };
            Self { repondre: Box::new(f), demandes: 0, lances: 0, arrets: 0, en_marche: false, pret: Ok(prise) }
        }
    }
    impl Moteur for Faux<'_> {
        fn pret(&mut self) -> Result<Prise, Echec> {
            if !self.en_marche {
                self.lances += 1;
                self.en_marche = self.pret.is_ok();
            }
            self.pret.clone()
        }
        fn demander(&mut self, _: &str, message: &str, _: &str, _: u32, _: &dyn Fn() -> bool) -> Result<String, Erreur> {
            self.demandes += 1;
            (self.repondre)(self.demandes, message)
        }
        fn arreter(&mut self) {
            self.arrets += usize::from(self.en_marche);
            self.en_marche = false;
        }
        fn occupe(&self) -> bool {
            false
        }
        fn oublier(&mut self) {
            self.arreter();
        }
    }

    const PAROLES: &str = "On remonte le bouton de contact en haut de la page, tout le monde est d'accord, et on garde le reste de la maquette \
        comme elle est aujourd'hui parce que les clients la trouvent claire et que personne ne s'est plaint depuis le mois dernier.";

    fn reunion(nom: &str) -> (PathBuf, PathBuf) {
        let (racine, d) = crate::meeting::resume::tests::reunion(&format!("fil-{nom}"));
        output::corriger(&d, "On remonte le bouton", PAROLES, output::Portee::Partout).unwrap();
        let mut doc = output::lire(&d).unwrap();
        doc.segments[0].text = PAROLES.into();
        std::fs::write(d.join(output::JSON_FILE), doc.to_json()).unwrap();
        (racine, d)
    }

    fn bon(message: &str) -> String {
        if message.starts_with("Extrait") {
            r#"{"points":[{"passages":[1],"texte":"Place du bouton de contact"}],"decisions":[{"passages":[1],"texte":"Remonter le bouton de contact"}],"actions":[],"questions":[]}"#.into()
        } else if message.contains("rubrique décision") {
            r#"{"lignes":"x","verdict":"arretee"}"#.into()
        } else if message.contains("rubrique") {
            r#"{"lignes":"x","verdict":"exacte"}"#.into()
        } else {
            r#"{"phrases":[{"notes":[1,2],"texte":"Le bouton de contact remonte en haut de la page."}]}"#.into()
        }
    }

    #[test]
    fn redaction_ecrite_et_avancement() {
        let (racine, d) = reunion("bon");
        let vus = RefCell::new(Vec::new());
        let mut f = Faux::nouveau(|_, m| Ok(bon(m)));
        assert_eq!(resumer(&d, &mut f, &Signaux::default(), &|n| vus.borrow_mut().push(n)), Ok(()));
        let r = resume::lire(&d).unwrap();
        assert_eq!((r.contenu.decisions.len(), r.contenu.resume.len(), r.modele.as_str()), (1, 1, "essai"));
        assert_eq!(vus.borrow().last(), Some(&Nouvelle::Avance(Some(100))));
        let _ = std::fs::remove_dir_all(&racine);
    }

    /// Un mot corrigé pendant la rédaction : tout est refait sur le nouveau texte.
    #[test]
    fn transcription_corrigee_pendant_la_redaction() {
        let (racine, d) = reunion("change");
        let mut f = Faux::nouveau(|n, m| {
            if n == 2 {
                output::corriger(&d, "maquette", "page", output::Portee::Partout).unwrap();
            }
            Ok(bon(m))
        });
        assert_eq!(resumer(&d, &mut f, &Signaux::default(), &|_| {}), Ok(()));
        assert!(f.demandes > 5, "refait");
        drop(f);
        assert_eq!(resume::lire(&d).unwrap().transcription, resume::empreinte(&output::lire(&d).unwrap()));
        // Elle change à chaque fois : rien n'est écrit.
        std::fs::remove_file(d.join(resume::JSON_FILE)).unwrap();
        let n = Cell::new(0);
        let mut f = Faux::nouveau(|_, m| {
            n.set(n.get() + 1);
            let mut doc = output::lire(&d).unwrap();
            doc.segments[1].text = format!("Essai {}", n.get());
            std::fs::write(d.join(output::JSON_FILE), doc.to_json()).unwrap();
            Ok(bon(m))
        });
        assert_eq!(resumer(&d, &mut f, &Signaux::default(), &|_| {}), Err(Echec::Change));
        assert!(!d.join(resume::JSON_FILE).exists());
        let _ = std::fs::remove_dir_all(&racine);
    }

    #[test]
    fn dossier_supprime_et_arret_de_l_application() {
        let (racine, d) = reunion("supprime");
        let mut f = Faux::nouveau(|_, m| {
            let _ = std::fs::remove_dir_all(&d);
            Ok(bon(m))
        });
        assert_eq!(resumer(&d, &mut f, &Signaux::default(), &|_| {}), Err(Echec::Illisible));
        assert!(!d.exists());
        drop(f);
        let _ = std::fs::remove_dir_all(&racine);

        let (racine, d) = reunion("quitter");
        let s = Signaux::default();
        let mut f = Faux::nouveau(|_, m| {
            s.arret.store(true, Ordering::SeqCst);
            Ok(bon(m))
        });
        assert_eq!(resumer(&d, &mut f, &s, &|_| {}), Err(Echec::Interrompu));
        assert!(!d.join(resume::JSON_FILE).exists());
        drop(f);
        let _ = std::fs::remove_dir_all(&racine);
    }

    /// Serveur mort : relancé, la même demande reprend. Toujours mort : une panne, pas une boucle.
    #[test]
    fn serveur_mort_en_route() {
        let (racine, d) = reunion("mort");
        let mut f = Faux::nouveau(|n, m| if n == 2 { Err(Erreur::Modele("réseau : fermé".into())) } else { Ok(bon(m)) });
        assert_eq!(resumer(&d, &mut f, &Signaux::default(), &|_| {}), Ok(()));
        assert_eq!((f.lances, f.arrets), (2, 1));
        let mut f = Faux::nouveau(|_, _| Err(Erreur::Modele("réseau : fermé".into())));
        assert!(matches!(resumer(&d, &mut f, &Signaux::default(), &|_| {}), Err(Echec::Panne(_))));
        assert_eq!(f.demandes, RELANCES + 1);
        // Modèle absent : dit tel quel, sans nouvel essai.
        let mut f = Faux::nouveau(|_, m| Ok(bon(m)));
        f.pret = Err(Echec::ModeleAbsent("aide".into()));
        assert_eq!(resumer(&d, &mut f, &Signaux::default(), &|_| {}), Err(Echec::ModeleAbsent("aide".into())));
        assert_eq!((f.lances, f.demandes), (1, 0));
        let _ = std::fs::remove_dir_all(&racine);
    }

    /// Une réunion commence : le serveur s'arrête, et la rédaction reprend où elle en était.
    #[test]
    fn suspendu_pendant_une_reunion() {
        let (racine, d) = reunion("suspendu");
        let s = Arc::new(Signaux::default());
        let vus = RefCell::new(Vec::new());
        let mut f = Faux::nouveau(|n, m| {
            if n == 2 {
                s.suspendu.store(true, Ordering::SeqCst);
                let s = s.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(300));
                    s.suspendu.store(false, Ordering::SeqCst);
                });
                return Err(Erreur::Interrompue);
            }
            Ok(bon(m))
        });
        assert_eq!(resumer(&d, &mut f, &s, &|n| vus.borrow_mut().push(n)), Ok(()));
        assert_eq!((f.lances, f.arrets), (2, 1));
        let i = vus.borrow().iter().position(|n| *n == Nouvelle::Avance(None)).unwrap();
        assert_eq!(vus.borrow()[i + 1], vus.borrow()[i - 1], "la reprise est dite avant la réponse suivante");
        drop(f);
        let _ = std::fs::remove_dir_all(&racine);
    }

    #[test]
    fn reunion_trop_courte_sans_modele() {
        let (racine, d) = crate::meeting::resume::tests::reunion("fil-courte");
        let mut f = Faux::nouveau(|_, m| Ok(bon(m)));
        assert_eq!(resumer(&d, &mut f, &Signaux::default(), &|_| {}), Ok(()));
        assert_eq!((f.lances, f.demandes), (0, 0));
        assert!(resume::lire(&d).unwrap().trop_courte);
        let _ = std::fs::remove_dir_all(&racine);
    }

    #[test]
    fn choix_du_modele_selon_la_place() {
        let p = |carte: Option<u64>, ram| choisir(&Place { carte, partagee: false, ram });
        let c = |sur_carte, contexte| Some(Choix { sur_carte, grand: true, contexte });
        assert_eq!(p(Some(12_000), 16_000), c(true, CONTEXTE));
        // Carte occupée : le processeur.
        assert_eq!(p(Some(4_000), 16_000), c(false, CONTEXTE));
        assert_eq!(p(None, 6_500), c(false, CONTEXTE_PETIT));
        assert_eq!(p(Some(4_000), 4_500), None);
        // Mac : la carte, selon la mémoire vive.
        let mac = |ram| choisir(&Place { carte: None, partagee: true, ram });
        assert_eq!((mac(16_000), mac(6_500), mac(4_500)), (c(true, CONTEXTE), c(true, CONTEXTE_PETIT), None));
    }

    /// Metal d'abord ; s'il a refusé, le même programme sans la carte.
    #[test]
    fn resume_sur_mac() {
        let racine = std::env::temp_dir().join(format!("sooavoice-test-resume-mac-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&racine);
        std::fs::create_dir_all(&racine).unwrap();
        std::fs::write(racine.join("llama-server"), "").unwrap();
        let lieux = Lieux { systeme: Systeme::Mac, llama: racine.clone(), modeles: racine.clone(), reglages: CorrectorSettings::default() };
        let mut r = Reel::nouveau(lieux);
        r.materiel = Some(Materiel { carte: Some(correct::Carte { nom: "Apple M2".into(), integree: true }) });
        let place = r.place();
        assert!(place.partagee && place.carte.is_none(), "{place:?}");
        let choix = |sur_carte| Choix { sur_carte, grand: true, contexte: CONTEXTE };
        let p = r.plan(choix(true));
        assert_eq!((p.palier, p.ngl, p.peripherique, p.exe), (Palier::Carte, 99, Peripherique::Aucun, racine.join("llama-server")));
        r.carte_rendue = Some(Instant::now() + Duration::from_secs(600));
        assert!(!r.place().partagee);
        let p = r.plan(choix(false));
        assert_eq!((p.palier, p.ngl, p.peripherique, p.exe), (Palier::Processeur, 0, Peripherique::Force("none".into()), racine.join("llama-server")));
        // Tombé pendant la rédaction : la carte est laissée, sauf sous Windows où rien ne change.
        r.carte_rendue = None;
        r.choix = Some(choix(false));
        r.tombe();
        assert!(r.place().partagee, "le processeur n'accuse pas la carte");
        r.choix = Some(choix(true));
        r.tombe();
        assert!(!r.place().partagee);
        r.carte_rendue = None;
        r.lieux.systeme = Systeme::Windows;
        r.tombe();
        assert!(r.carte_rendue.is_none());
        let _ = std::fs::remove_dir_all(&racine);
    }

    #[test]
    fn ce_qui_manque_est_dit() {
        let racine = std::env::temp_dir().join(format!("sooavoice-test-resume-lieux-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&racine);
        let mut l = Lieux { systeme: Systeme::ICI, llama: racine.join("llama"), modeles: racine.join("modeles"), reglages: CorrectorSettings::default() };
        assert!(l.manque().unwrap().contains("Réinstallez"));
        let exe = correct::llama_server(l.systeme, &l.llama, false);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&l.modeles).unwrap();
        std::fs::write(&exe, "").unwrap();
        assert!(l.manque().unwrap().contains(".gguf") || l.manque().unwrap().contains("télécharger"));
        // Le petit modèle ne suffit pas.
        std::fs::write(l.modeles.join(MODELE_PETIT), "").unwrap();
        assert!(l.manque().is_some());
        std::fs::write(l.modeles.join(MODELE_GRAND), "").unwrap();
        assert_eq!(l.manque(), None);
        l.reglages.materiel = crate::types::CorrectorHardware::SansModele;
        assert!(l.manque().is_some());
        let _ = std::fs::remove_dir_all(&racine);
    }

    #[test]
    fn carte_non_prise_rien_a_ceder() {
        assert!(!ceder_la_carte());
    }
}

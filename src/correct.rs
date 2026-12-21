//! Service de correction (« Amboary », mode correction auto) : thread `sv-correct`, à part de
//! `sv-output` pour ne jamais retarder la dictée des phrases suivantes (contrat §3.5 :
//! docs/superpowers/specs/2026-12-21-correcteur-design.md). La chaîne elle-même (passe sans modèle,
//! modèle, gardien) est dans le crate `sooavoice-correcteur`.
//!
//! - **Palier** selon la machine (sonde de `engine`) : carte NVIDIA dédiée → Qwen3.5-4B sur la carte
//!   (llama-server Vulkan, ~0,13 s par phrase mesuré) ; circuit intégré ou processeur seul →
//!   Qwen3.5-2B sur le processeur (llama-server CPU, ~0,38 s ; l'iGPU Intel était deux fois plus
//!   lent que le processeur). `[correcteur] materiel` force « gpu » (Radeon 880M : non mesurée),
//!   « cpu » ou « sans-modele » ; `modele` choisit un autre fichier.
//! - **Serveur** : llama-server, livré dans `llama\vulkan` et `llama\cpu` à côté de l'exe, lancé à la
//!   demande (première correction, ou [`CorrectHandle::prechauffer`] à l'allumage du mode auto), sans
//!   fenêtre, sur un port libre de 127.0.0.1, dans un job Windows KILL_ON_JOB_CLOSE (il meurt avec
//!   Sooavoice, même brutalement), chauffé par une phrase factice, arrêté après `arret_minutes` sans
//!   usage et à la fermeture.
//! - **Repli sur la passe sans modèle** : modèle absent (une seule bulle, qui dit comment le
//!   télécharger), serveur qui ne démarre pas, ou trop lent ([`LENTS_AVANT_REPLI`] phrases de suite hors
//!   délai) ; le modèle est réessayé [`REESSAI`] plus tard.
//! - **Délai** : 4 s par correction (2 s sur NVIDIA), compté une fois le serveur prêt (le premier
//!   chargement, 1 à 4 s mesurés, n'en fait pas partie) ; une phrase non finie à temps garde la
//!   sortie de la passe. **Annulable** à tout moment ([`Annulation`]) : la réponse est alors marquée
//!   annulée et ne doit rien écrire. Une requête HTTP déjà partie n'est pas interrompue (une phrase,
//!   0,4 s au plus sur le processeur) : l'annulation est vue avant chaque phrase et à la fin.
//! - **Portée** : au plus les [`MAX_PHRASES`] dernières phrases du texte reçu ([`Reponse::debut`]).
//!
//! **Coexistence avec Whisper** : quand le correcteur partage le calcul avec la transcription (tout
//! palier sauf la carte NVIDIA dédiée, qui a sa propre mémoire et ses propres unités), aucune phrase
//! n'est envoyée au modèle pendant qu'une transcription de dictée tourne : la correction attend,
//! dans son délai. L'inverse n'est jamais fait : la dictée garde la priorité et n'attend jamais le
//! correcteur. Une phrase qui arrive pendant le calcul abandonne d'ailleurs la correction (contrat
//! §1 bis).
//!
//! Rien du texte dicté n'est écrit dans le journal (comptes et durées seulement). Le journal de
//! llama-server (`correcteur-serveur.log`) est à sa verbosité par défaut, qui ne contient pas le texte
//! des requêtes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use sooavoice_correcteur::llama::Erreur;
use sooavoice_correcteur::{self as corr, Client, ConfigServeur, Edition, Issue, Verdict, Vocab};
use tracing::{debug, info, warn};

use crate::app::SharedVocab;
use crate::erase::TypingContext;
use crate::types::{AppEvent, CorrectorHardware, CorrectorSettings, EventSink, ToastKind, VocabSnapshot};

/// Portée d'une correction : les dernières phrases seulement (contrat §6).
pub const MAX_PHRASES: usize = 3;
/// Modèle du palier NVIDIA (2,7 Go).
pub const MODELE_GRAND: &str = "Qwen3.5-4B-Q4_K_M.gguf";
/// Modèle des autres paliers (1,3 Go).
pub const MODELE_PETIT: &str = "Qwen3.5-2B-Q4_K_M.gguf";
/// Abandon d'une correction (contrat §6) : 2 s sur NVIDIA, 4 s ailleurs.
pub const DELAI_NVIDIA: Duration = Duration::from_secs(2);
pub const DELAI_AUTRE: Duration = Duration::from_secs(4);
/// Attente maximale du chargement du modèle (mesuré : 1 à 4 s ; un disque lent peut faire plus).
const ATTENTE_CHARGEMENT: Duration = Duration::from_secs(60);
/// Délai de la phrase de chauffe (le premier appel a pris jusqu'à 19,5 s en Vulkan).
const DELAI_CHAUFFE: Duration = Duration::from_secs(30);
/// Phrase factice de la chauffe (met la consigne fixe dans le cache du serveur).
const PHRASE_CHAUFFE: &str = "Bonjour, ceci est un essai du correcteur.";
/// Phrases de suite hors délai avant de couper le modèle.
pub const LENTS_AVANT_REPLI: u32 = 3;
/// Après une panne (lancement raté, chauffe ratée, trop lent) : passe seule, nouvel essai ensuite.
pub const REESSAI: Duration = Duration::from_secs(10 * 60);
/// Pas d'attente de la fin d'une transcription (coexistence).
const PAS_ATTENTE: Duration = Duration::from_millis(20);
/// En deçà, plus le temps d'une phrase : elle garde la sortie de la passe.
const RESTE_MIN: Duration = Duration::from_millis(50);

// ------------------------------------------------------------------ palier

/// Carte graphique vue par la sonde du moteur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carte {
    pub nom: String,
    /// Circuit intégré au processeur.
    pub integree: bool,
}

impl Carte {
    pub fn nvidia_dediee(&self) -> bool {
        let n = self.nom.to_lowercase();
        !self.integree && (n.contains("nvidia") || n.contains("geforce") || n.contains("quadro") || n.contains("rtx"))
    }
}

/// Ce que la machine offre au correcteur.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Materiel {
    /// None : pas de carte, ou binaire compilé sans GPU.
    pub carte: Option<Carte>,
}

/// Sonde réelle (ggml, comme pour Whisper) : CUDA voit la carte NVIDIA, Vulkan la carte dédiée
/// d'abord, puis le circuit intégré.
pub fn materiel_detecte() -> Materiel {
    Materiel { carte: crate::engine::probe_gpu().map(|p| Carte { nom: p.name, integree: p.integrated }) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Palier {
    /// Carte NVIDIA dédiée : Qwen3.5-4B sur la carte (Vulkan).
    Nvidia,
    /// Autre carte, circuit intégré compris, sur demande (« gpu ») : Qwen3.5-2B sur la carte.
    Carte,
    /// Processeur seul : Qwen3.5-2B.
    Processeur,
    /// Passe sans modèle seule.
    SansModele,
}

impl Palier {
    pub fn label(self) -> &'static str {
        match self {
            Palier::Nvidia => "carte NVIDIA",
            Palier::Carte => "carte graphique",
            Palier::Processeur => "processeur",
            Palier::SansModele => "sans modèle",
        }
    }

    /// Le modèle partage-t-il le calcul avec Whisper ? (Tout sauf la carte NVIDIA dédiée.)
    pub fn partage_le_calcul(self) -> bool {
        matches!(self, Palier::Carte | Palier::Processeur)
    }
}

/// Choix du palier. « auto » : NVIDIA dédiée → carte, tout le reste → processeur (mesure du
/// 21/12/2026 : l'iGPU Intel deux fois plus lent que le processeur ; une Radeon ou une Arc n'a
/// pas été mesurée, « gpu » la force).
pub fn choisir_palier(force: CorrectorHardware, m: &Materiel) -> Palier {
    let nvidia = m.carte.as_ref().is_some_and(Carte::nvidia_dediee);
    match force {
        CorrectorHardware::SansModele => Palier::SansModele,
        CorrectorHardware::Cpu => Palier::Processeur,
        CorrectorHardware::Gpu if nvidia => Palier::Nvidia,
        CorrectorHardware::Gpu if m.carte.is_some() => Palier::Carte,
        CorrectorHardware::Gpu => Palier::Processeur,
        CorrectorHardware::Auto if nvidia => Palier::Nvidia,
        CorrectorHardware::Auto => Palier::Processeur,
    }
}

/// Périphérique de llama-server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Peripherique {
    /// Choix de llama.cpp (processeur seul : aucun).
    Aucun,
    /// Réglage `carte` (« Vulkan1 »…), passé tel quel.
    Force(String),
    /// Carte à retrouver par son nom dans `llama-server --list-devices` (sinon llama.cpp
    /// répartirait le modèle sur toutes les cartes, circuit intégré compris).
    Nomme(String),
}

/// Tout ce qu'il faut pour lancer le serveur.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub palier: Palier,
    pub exe: PathBuf,
    pub modele: PathBuf,
    /// Couches sur la carte (0 = processeur).
    pub ngl: u32,
    pub peripherique: Peripherique,
    pub delai: Duration,
}

/// Plan du serveur. `dossier_llama` contient `vulkan\` et `cpu\` ; `modeles` : `models_dir()`.
pub fn planifier(s: &CorrectorSettings, m: &Materiel, dossier_llama: &Path, modeles: &Path) -> Plan {
    let palier = choisir_palier(s.materiel, m);
    let sur_carte = matches!(palier, Palier::Nvidia | Palier::Carte);
    let exe = dossier_llama.join(if sur_carte { "vulkan" } else { "cpu" }).join("llama-server.exe");
    let nom = s.modele.trim();
    let modele = if nom.is_empty() {
        modeles.join(if palier == Palier::Nvidia { MODELE_GRAND } else { MODELE_PETIT })
    } else if Path::new(nom).is_absolute() {
        PathBuf::from(nom)
    } else {
        modeles.join(nom)
    };
    let peripherique = match (sur_carte, s.carte.trim(), &m.carte) {
        (false, _, _) => Peripherique::Aucun,
        (true, f, _) if !f.is_empty() => Peripherique::Force(f.to_string()),
        (true, _, Some(c)) => Peripherique::Nomme(c.nom.clone()),
        (true, _, None) => Peripherique::Aucun,
    };
    let delai = match s.delai_ms {
        0 if palier == Palier::Nvidia => DELAI_NVIDIA,
        0 => DELAI_AUTRE,
        ms => Duration::from_millis(ms as u64),
    };
    Plan { palier, exe, modele, ngl: if sur_carte { 99 } else { 0 }, peripherique, delai }
}

/// Le périphérique de `llama-server --list-devices` (« Vulkan0: NVIDIA GeForce RTX 5070 Ti (15995 MiB,
/// …) ») qui porte ce nom : même nom d'abord, sinon l'un contenant l'autre.
pub fn peripherique_nomme(liste: &str, nom: &str) -> Option<String> {
    let voulu = nom.trim().to_lowercase();
    if voulu.is_empty() {
        return None;
    }
    let devices: Vec<(String, String)> = liste
        .lines()
        .filter_map(|l| {
            let (id, reste) = l.trim().split_once(": ")?;
            if id.is_empty() || id.contains(' ') {
                return None;
            }
            let desc = reste.rsplit_once(" (").map_or(reste, |(d, _)| d).trim().to_lowercase();
            Some((id.to_string(), desc))
        })
        .collect();
    devices
        .iter()
        .find(|(_, d)| *d == voulu)
        .or_else(|| devices.iter().find(|(_, d)| d.contains(&voulu) || voulu.contains(d.as_str())))
        .map(|(id, _)| id.clone())
}

fn nom_du_modele(plan: &Plan) -> String {
    plan.modele.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Taille annoncée et commande de téléchargement d'un modèle livré par fetch-models.ps1.
fn telechargement(nom: &str, dossier_app: &Path) -> Option<(&'static str, String)> {
    let variante = match nom {
        MODELE_GRAND => ("4B", "2,7 Go"),
        MODELE_PETIT => ("2B", "1,3 Go"),
        _ => return None,
    };
    let script = dossier_app.join("scripts").join("fetch-models.ps1");
    Some((
        variante.1,
        format!("powershell -ExecutionPolicy Bypass -File \"{}\" -Correcteur {} -CorrecteurSeul", script.display(), variante.0),
    ))
}

/// Bulle unique quand le modèle manque.
pub fn message_modele_absent(plan: &Plan, dossier_app: &Path) -> String {
    let nom = nom_du_modele(plan);
    match telechargement(&nom, dossier_app) {
        Some((go, commande)) => format!(
            "Correcteur : modèle {nom} absent, seule la correction simple s'applique. Pour le télécharger ({go}) : \
             menu Démarrer « Sooavoice - télécharger le correcteur », ou {commande}"
        ),
        None => format!(
            "Correcteur : modèle {nom} absent, seule la correction simple s'applique. Placez le fichier dans {}.",
            plan.modele.parent().map(|p| p.display().to_string()).unwrap_or_default()
        ),
    }
}

/// Bulle quand le modèle est abîmé (taille ou SHA-256 faux) : fetch-models.ps1 le remplace.
pub fn message_modele_abime(plan: &Plan, dossier_app: &Path, raison: &str) -> String {
    let nom = nom_du_modele(plan);
    let refaire = telechargement(&nom, dossier_app)
        .map(|(go, commande)| format!(" Pour le télécharger de nouveau ({go}) : {commande}"))
        .unwrap_or_default();
    format!("Correcteur : modèle {nom} abîmé ou incomplet ({raison}), seule la correction simple s'applique.{refaire}")
}

// ------------------------------------------------------------------ intégrité du modèle

/// Taille et SHA-256 attendus d'un modèle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Empreinte {
    pub taille: u64,
    /// En minuscules.
    pub sha256: String,
}

/// Empreintes des modèles de scripts/fetch-models.ps1 (API Hugging Face, LFS). Un autre fichier
/// (réglage `modele`) n'est pas vérifié.
pub fn empreinte_connue(nom: &str) -> Option<Empreinte> {
    let (taille, sha) = match nom {
        MODELE_GRAND => (2_740_937_888, "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4"),
        MODELE_PETIT => (1_280_835_840, "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223"),
        _ => return None,
    };
    Some(Empreinte { taille, sha256: sha.into() })
}

/// Issue de la vérification d'un modèle avant son premier chargement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Integrite {
    /// Fichier inconnu (choisi par le réglage `modele`) : chargé tel quel.
    NonVerifie,
    /// Déjà vérifié : même taille, même date que lors du dernier calcul (mémo).
    Memo,
    /// SHA-256 calculé et juste (mémo écrit).
    Calcule,
    /// Taille ou SHA-256 faux, ou fichier illisible : pas de chargement.
    Abime(String),
}

/// Taille et date de modification (ns depuis 1970) : ce qui invalide le mémo.
pub fn etat_fichier(chemin: &Path) -> std::io::Result<(u64, u128)> {
    let m = std::fs::metadata(chemin)?;
    let date = m.modified()?.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    Ok((m.len(), date))
}

/// Mémo d'une vérification réussie, à côté du modèle : `<modèle>.verifie`.
pub fn chemin_memo(modele: &Path) -> PathBuf {
    let mut nom = modele.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    nom.push(".verifie");
    modele.with_file_name(nom)
}

pub fn texte_memo(taille: u64, date_ns: u128, sha256: &str) -> String {
    format!("taille={taille}\ndate={date_ns}\nsha256={sha256}\n")
}

/// Le mémo vaut pour ce fichier (même taille, même date) et pour cette empreinte.
pub fn memo_valide(memo: &str, taille: u64, date_ns: u128, sha256: &str) -> bool {
    let (mut t, mut d, mut s) = (None, None, None);
    for ligne in memo.lines() {
        match ligne.split_once('=') {
            Some(("taille", v)) => t = v.trim().parse::<u64>().ok(),
            Some(("date", v)) => d = v.trim().parse::<u128>().ok(),
            Some(("sha256", v)) => s = Some(v.trim().to_ascii_lowercase()),
            _ => {}
        }
    }
    t == Some(taille) && d == Some(date_ns) && s.as_deref() == Some(sha256)
}

/// SHA-256 d'un fichier, en minuscules (lecture par blocs de 1 Mio).
pub fn sha256_fichier(chemin: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(chemin)?;
    let mut h = Sha256::new();
    let mut tampon = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut tampon)?;
        if n == 0 {
            break;
        }
        h.update(&tampon[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}

/// Vérifie le modèle contre son empreinte : la taille d'abord, puis le mémo, sinon le SHA-256
/// (une fois : quelques secondes pour 1,3 à 2,7 Go), mémorisé avec la taille et la date.
pub fn verifier_modele(chemin: &Path, attendu: Option<&Empreinte>) -> Integrite {
    let Some(e) = attendu else { return Integrite::NonVerifie };
    let (taille, date) = match etat_fichier(chemin) {
        Ok(x) => x,
        Err(err) => return Integrite::Abime(format!("illisible : {err}")),
    };
    if taille != e.taille {
        return Integrite::Abime(format!("{taille} octets au lieu de {}", e.taille));
    }
    let memo = chemin_memo(chemin);
    if std::fs::read_to_string(&memo).is_ok_and(|m| memo_valide(&m, taille, date, &e.sha256)) {
        return Integrite::Memo;
    }
    match sha256_fichier(chemin) {
        Ok(s) if s == e.sha256 => {
            if let Err(err) = std::fs::write(&memo, texte_memo(taille, date, &s)) {
                warn!(fichier = %memo.display(), "correcteur : mémo de vérification non écrit ({err}) : recalcul au prochain lancement");
            }
            Integrite::Calcule
        }
        Ok(_) => Integrite::Abime("SHA-256 incorrect".into()),
        Err(err) => Integrite::Abime(format!("illisible : {err}")),
    }
}

// ------------------------------------------------------------------ vocabulaire

/// Vocabulaire du correcteur, construit sur l'instantané de l'appli (mêmes mots, mêmes
/// remplacements, table de base comprise), sans relire les fichiers.
pub fn vocab_depuis(snap: &VocabSnapshot) -> Vocab {
    Vocab::new(&snap.words, snap.replacements.iter().map(|r| (r.from.as_str(), r.to.as_str())))
}

// ------------------------------------------------------------------ annulation

/// Jeton d'annulation d'une correction : son propre drapeau, ou `annuler_tout` (nouvelle phrase,
/// frappe, clic) passé après sa création.
#[derive(Debug, Clone)]
pub struct Annulation {
    propre: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    depart: u64,
}

impl Annulation {
    fn new(generation: &Arc<AtomicU64>) -> Self {
        Self { propre: Arc::default(), generation: generation.clone(), depart: generation.load(Ordering::SeqCst) }
    }

    pub fn annuler(&self) {
        self.propre.store(true, Ordering::SeqCst);
    }

    pub fn est_annulee(&self) -> bool {
        self.propre.load(Ordering::SeqCst) || self.generation.load(Ordering::SeqCst) != self.depart
    }
}

// ------------------------------------------------------------------ santé du serveur

/// Pannes et lenteurs : quand passer à la passe seule, et quand réessayer le modèle.
#[derive(Debug, Default)]
struct Sante {
    /// Phrases de suite hors délai.
    lents: u32,
    /// Raison de la panne et heure du nouvel essai.
    panne: Option<(String, Instant)>,
}

impl Sante {
    /// La raison de la passe seule, tant que la panne dure.
    fn en_panne(&self, maintenant: Instant) -> Option<&str> {
        self.panne.as_ref().filter(|(_, reprise)| maintenant < *reprise).map(|(r, _)| r.as_str())
    }

    fn panne(&mut self, raison: impl Into<String>, maintenant: Instant) {
        self.panne = Some((raison.into(), maintenant + REESSAI));
        self.lents = 0;
    }

    fn retablie(&mut self) {
        self.panne = None;
        self.lents = 0;
    }

    /// Une phrase passée au modèle. Vrai : trop lent, couper le modèle.
    fn phrase(&mut self, hors_delai: bool) -> bool {
        if hors_delai {
            self.lents += 1;
            self.lents >= LENTS_AVANT_REPLI
        } else {
            self.lents = 0;
            false
        }
    }
}

// ------------------------------------------------------------------ une correction

/// Octet où commencent les `max` dernières phrases de `texte` (blancs de tête compris dans ce qui
/// précède).
pub fn portee(texte: &str, max: usize) -> usize {
    let toutes = corr::decouper(texte);
    let pleines = toutes.iter().filter(|p| !p.texte.is_empty()).count();
    if pleines <= max {
        return 0;
    }
    let mut a_sauter = pleines - max;
    let mut octet = 0;
    for p in &toutes {
        if a_sauter == 0 {
            break;
        }
        if !p.texte.is_empty() {
            a_sauter -= 1;
        }
        octet += p.texte.len() + p.separateur.len();
    }
    octet
}

/// Vrai si un texte qui suit `avant` continue une phrase : `avant` ne finit pas par . ! ? ….
/// `avant` vide (début du tampon : ce qui précède dans le champ est inconnu, souvent tapé par
/// l'utilisateur) compte comme une suite : la casse posée par Sooavoice à la jonction est gardée.
pub fn continue_une_phrase(avant: &str) -> bool {
    !avant.trim_end().ends_with(['.', '!', '?', '…'])
}

/// `finale` dont la première lettre reprend la minuscule de `source` quand le modèle l'a
/// seulement mise en majuscule (fragment au milieu d'une phrase, jugé seul : la minuscule de la
/// jonction est voulue, `vocab::smart_case`).
pub fn garder_minuscule_initiale(source: &str, finale: &str) -> String {
    let premiere = |t: &str| t.char_indices().find(|(_, c)| c.is_alphabetic());
    let (Some((_, a)), Some((j, b))) = (premiere(source), premiere(finale)) else {
        return finale.to_string();
    };
    if a.is_lowercase() && b != a && b.to_lowercase().eq(std::iter::once(a)) {
        format!("{}{a}{}", &finale[..j], &finale[j + b.len_utf8()..])
    } else {
        finale.to_string()
    }
}

/// Une phrase après correction.
#[derive(Debug, Clone)]
pub struct PhraseCorrigee {
    pub source: String,
    pub finale: String,
    /// Blancs qui la suivent (inchangés).
    pub separateur: String,
    /// Écarts acceptés par le gardien entre `source` et `finale` (bulle « Annuler »).
    pub editions: Vec<Edition>,
    pub issue: Issue,
}

/// Ce qui a corrigé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moteur {
    Modele(Palier),
    /// Passe sans modèle seule, et pourquoi.
    PasseSeule(String),
}

/// Réponse à une requête.
#[derive(Debug, Clone)]
pub struct Reponse {
    pub id: u64,
    /// Contexte de frappe de la requête, rendu tel quel (l'écriture le revérifie).
    pub contexte: Option<TypingContext>,
    /// Octet du texte reçu où commence la partie corrigée ; ce qui précède ne change pas.
    pub debut: usize,
    /// Partie corrigée, avant.
    pub source: String,
    /// Partie corrigée, après.
    pub texte: String,
    pub phrases: Vec<PhraseCorrigee>,
    pub moteur: Moteur,
    pub duree: Duration,
    /// Annulée en route : rien ne doit être écrit.
    pub annulee: bool,
}

impl Reponse {
    /// Y a-t-il quelque chose à réécrire ?
    pub fn change(&self) -> bool {
        !self.annulee && self.texte != self.source
    }

    /// Propositions du modèle refusées par le gardien.
    pub fn refus(&self) -> usize {
        self.phrases.iter().filter(|p| matches!(p.issue, Issue::Refuse(_))).count()
    }

    /// Propositions du modèle acceptées.
    pub fn acceptees(&self) -> usize {
        self.phrases.iter().filter(|p| matches!(p.issue, Issue::Accepte)).count()
    }

    /// Erreurs ou délais du modèle.
    pub fn erreurs(&self) -> usize {
        self.phrases.iter().filter(|p| matches!(p.issue, Issue::Erreur(_))).count()
    }
}

/// Résultat brut d'un passage, avant la réponse.
struct Passage {
    debut: usize,
    source: String,
    phrases: Vec<PhraseCorrigee>,
    /// Phrases dont le modèle a dépassé le délai.
    hors_delai: u32,
    /// Phrases menées à terme par le modèle (réponse reçue).
    repondues: u32,
    annulee: bool,
}

/// Corrige les `MAX_PHRASES` dernières phrases de `texte`, phrase par phrase, dans `delai`.
/// `occupe` : attendre qu'il soit faux avant chaque phrase (coexistence avec Whisper).
/// `suite` : `texte` commence au milieu d'une phrase ([`continue_une_phrase`] de ce qui le précède).
fn passer(
    texte: &str,
    suite: bool,
    vocab: &Vocab,
    mut client: Option<&mut Client>,
    delai: Duration,
    annulation: &Annulation,
    occupe: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> Passage {
    let debut = portee(texte, MAX_PHRASES);
    let region = &texte[debut..];
    let fin = Instant::now() + delai;
    let delai_depasse = Erreur::Delai.to_string();
    let mut p = Passage { debut, source: region.to_string(), phrases: Vec::new(), hors_delai: 0, repondues: 0, annulee: false };
    let mut octet = debut;
    for ph in corr::decouper(region) {
        // Phrase qui continue celle d'avant (fragment, saut de ligne sans ponctuation) : jugée
        // seule, elle n'y prend pas de majuscule.
        let avant = &texte[..octet];
        let milieu = if avant.trim().is_empty() { suite } else { continue_une_phrase(avant) };
        octet += ph.texte.len() + ph.separateur.len();
        if annulation.est_annulee() {
            p.annulee = true;
        }
        let mut d = if p.annulee || ph.texte.is_empty() {
            None
        } else {
            let reste = attendre_libre(occupe, fin, annulation);
            match client.as_deref_mut() {
                Some(c) if reste >= RESTE_MIN && !annulation.est_annulee() => {
                    c.delai = reste;
                    let d = corr::corriger_une(&ph.texte, vocab, Some(c));
                    match &d.issue {
                        Issue::Erreur(e) if *e == delai_depasse => p.hors_delai += 1,
                        Issue::Erreur(_) => {}
                        _ => p.repondues += 1,
                    }
                    Some(d)
                }
                Some(_) => {
                    // Plus le temps (ou annulée pendant l'attente) : la passe seule.
                    let mut d = corr::corriger_une(&ph.texte, vocab, None);
                    d.issue = Issue::Erreur(delai_depasse.clone());
                    Some(d)
                }
                None => Some(corr::corriger_une(&ph.texte, vocab, None)),
            }
        };
        if annulation.est_annulee() {
            p.annulee = true;
            d = None;
        }
        let (mut finale, mut issue) = match d {
            Some(d) => (d.finale, d.issue),
            None => (ph.texte.clone(), Issue::SansModele),
        };
        if milieu && finale != ph.texte {
            finale = garder_minuscule_initiale(&ph.texte, &finale);
            if finale == ph.texte && matches!(issue, Issue::Accepte) {
                issue = Issue::Inchange;
            }
        }
        let editions = if finale == ph.texte {
            Vec::new()
        } else {
            match corr::verifier(&ph.texte, &finale, vocab) {
                Verdict::Accepte { editions, .. } => editions,
                Verdict::Refuse { .. } => Vec::new(),
            }
        };
        p.phrases.push(PhraseCorrigee { source: ph.texte, finale, separateur: ph.separateur, editions, issue });
    }
    p
}

/// Attend que `occupe` soit faux (ou la fin du délai, ou l'annulation). Renvoie le temps restant.
fn attendre_libre(occupe: Option<&(dyn Fn() -> bool + Send + Sync)>, fin: Instant, annulation: &Annulation) -> Duration {
    if let Some(occupe) = occupe {
        while occupe() && Instant::now() < fin && !annulation.est_annulee() {
            std::thread::sleep(PAS_ATTENTE);
        }
    }
    fin.saturating_duration_since(Instant::now())
}

// ------------------------------------------------------------------ serveur

/// Serveur lancé : le client l'arrête en disparaissant ; le job le tue si Sooavoice meurt.
pub struct Serveur {
    pub client: Client,
    _job: Option<crate::pilot::freefall::KillJob>,
}

impl Serveur {
    /// Point d'accès existant (tests) : rien à arrêter.
    #[cfg(test)]
    pub fn distant(client: Client) -> Self {
        Self { client, _job: None }
    }
}

/// Lance le serveur d'un plan (remplacé par un faux dans les tests).
pub trait Lanceur: Send {
    fn lancer(&mut self, plan: &Plan) -> std::result::Result<Serveur, String>;
}

/// Le vrai : `llama-server.exe` en sous-processus, dans un job Windows.
pub struct LanceurLlama {
    /// Journal du serveur (sans texte dicté) ; None = jeté.
    pub journal: Option<PathBuf>,
}

impl Lanceur for LanceurLlama {
    fn lancer(&mut self, plan: &Plan) -> std::result::Result<Serveur, String> {
        if !plan.exe.is_file() {
            return Err(format!("llama-server absent ({})", plan.exe.display()));
        }
        let device = match &plan.peripherique {
            Peripherique::Aucun => None,
            Peripherique::Force(d) => Some(d.clone()),
            Peripherique::Nomme(nom) => {
                let d = lister_peripheriques(&plan.exe).and_then(|l| peripherique_nomme(&l, nom));
                if d.is_none() {
                    warn!(carte = %nom, "correcteur : carte introuvable dans llama-server --list-devices, choix de llama.cpp");
                }
                d
            }
        };
        let job = crate::pilot::freefall::KillJob::new()
            .map_err(|e| warn!("correcteur : job Windows impossible ({e}) : llama-server survivrait à un arrêt brutal"))
            .ok();
        let mut cfg = ConfigServeur::new(&plan.exe, &plan.modele);
        cfg.ngl = plan.ngl;
        cfg.device = device;
        cfg.attente_chargement = ATTENTE_CHARGEMENT;
        cfg.journal = self.journal.clone();
        let client = Client::lancer_avec(&cfg, |enfant| {
            if let Some(j) = job.as_ref()
                && let Err(e) = j.assign(enfant)
            {
                warn!("correcteur : llama-server hors du job Windows ({e}) : il survivrait à un arrêt brutal");
            }
        })
        .map_err(|e| e.to_string())?;
        Ok(Serveur { client, _job: job })
    }
}

/// Sortie de `llama-server --list-devices` (sans fenêtre, 20 s au plus).
fn lister_peripheriques(exe: &Path) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--list-devices")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = cmd.spawn().ok()?;
    let fin = Instant::now() + Duration::from_secs(20);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < fin => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    Some(format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

// ------------------------------------------------------------------ thread sv-correct

/// Temps restant avant l'arrêt du serveur inutilisé (None : pas de serveur, ou `minutes` = 0).
fn attente_arret(serveur: bool, dernier_usage: Instant, minutes: u32, maintenant: Instant) -> Option<Duration> {
    (serveur && minutes > 0).then(|| (dernier_usage + Duration::from_secs(minutes as u64 * 60)).saturating_duration_since(maintenant))
}

type Repondre = Box<dyn FnOnce(Reponse) + Send>;
type Occupe = Arc<dyn Fn() -> bool + Send + Sync>;

struct Requete {
    id: u64,
    texte: String,
    /// `texte` commence au milieu d'une phrase (voir [`continue_une_phrase`]).
    suite: bool,
    contexte: Option<TypingContext>,
    annulation: Annulation,
    repondre: Repondre,
}

enum Ordre {
    Corriger(Requete),
    Prechauffer,
    Arreter,
}

/// Accès au service depuis n'importe quel thread (clonable).
#[derive(Clone)]
pub struct CorrectHandle {
    tx: Sender<Ordre>,
    generation: Arc<AtomicU64>,
    ids: Arc<AtomicU64>,
}

impl CorrectHandle {
    /// Met une correction en file. `repondre` est appelé sur le thread `sv-correct`, toujours une fois
    /// (même annulée, même service arrêté : alors jamais). `suite` : `texte` continue une phrase
    /// commencée avant lui ([`continue_une_phrase`]).
    pub fn corriger(
        &self,
        texte: String,
        suite: bool,
        contexte: Option<TypingContext>,
        repondre: impl FnOnce(Reponse) + Send + 'static,
    ) -> Annulation {
        let annulation = Annulation::new(&self.generation);
        let id = self.ids.fetch_add(1, Ordering::Relaxed) + 1;
        let r = Requete { id, texte, suite, contexte, annulation: annulation.clone(), repondre: Box::new(repondre) };
        let _ = self.tx.send(Ordre::Corriger(r));
        annulation
    }

    /// Poignée sans service derrière (tests : les annulations, rien n'est jamais corrigé).
    #[cfg(test)]
    pub fn detachee() -> Self {
        let (tx, _) = crossbeam_channel::unbounded();
        Self { tx, generation: Arc::default(), ids: Arc::default() }
    }

    /// Lance le serveur sans attendre de requête (allumage du mode auto).
    pub fn prechauffer(&self) {
        let _ = self.tx.send(Ordre::Prechauffer);
    }

    /// Annule toutes les corrections en file ou en cours (nouvelle phrase, frappe, clic).
    pub fn annuler_tout(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }
}

/// Le service : son thread et le serveur qu'il tient.
pub struct CorrectService {
    handle: CorrectHandle,
    thread: Option<std::thread::JoinHandle<()>>,
    fini: Receiver<()>,
}

/// Ce que le thread reçoit de l'appli (remplacé dans les tests).
pub struct Environnement {
    pub materiel: Box<dyn FnOnce() -> Materiel + Send>,
    pub lanceur: Box<dyn Lanceur>,
    pub occupe: Occupe,
    pub dossier_llama: PathBuf,
    pub dossier_app: PathBuf,
    pub modeles: PathBuf,
    /// Empreinte attendue d'un modèle, d'après son nom ([`empreinte_connue`] dans l'appli).
    pub empreintes: Box<dyn Fn(&str) -> Option<Empreinte> + Send>,
}

impl Environnement {
    /// L'appli : sonde du moteur, llama-server à côté de l'exe (ou `dossier_llama`).
    pub fn reel(s: &CorrectorSettings) -> Result<Self> {
        let dossier_app = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        let dossier_llama = if s.dossier_llama.trim().is_empty() { dossier_app.join("llama") } else { PathBuf::from(s.dossier_llama.trim()) };
        Ok(Self {
            materiel: Box::new(materiel_detecte),
            lanceur: Box::new(LanceurLlama { journal: crate::config::logs_dir().ok().map(|d| d.join("correcteur-serveur.log")) }),
            occupe: Arc::new(crate::engine::transcription_en_cours),
            dossier_llama,
            dossier_app,
            modeles: crate::config::models_dir()?,
            empreintes: Box::new(empreinte_connue),
        })
    }
}

impl CorrectService {
    pub fn spawn(reglages: CorrectorSettings, vocab: SharedVocab, events: EventSink) -> Result<Self> {
        let env = Environnement::reel(&reglages)?;
        Self::spawn_avec(reglages, vocab, events, env)
    }

    pub fn spawn_avec(reglages: CorrectorSettings, vocab: SharedVocab, events: EventSink, env: Environnement) -> Result<Self> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (fini_tx, fini) = crossbeam_channel::bounded(1);
        let thread = std::thread::Builder::new()
            .name("sv-correct".into())
            .spawn(move || {
                Boucle::new(reglages, vocab, events, env).tourner(rx);
                let _ = fini_tx.send(());
            })
            .context("création du thread sv-correct")?;
        let handle = CorrectHandle { tx, generation: Arc::default(), ids: Arc::default() };
        Ok(Self { handle, thread: Some(thread), fini })
    }

    pub fn handle(&self) -> CorrectHandle {
        self.handle.clone()
    }

    /// Arrête le serveur et le thread. N'attend pas plus de 3 s (un chargement de modèle en
    /// cours) : au-delà, le job Windows tue le serveur à la fin du processus.
    pub fn shutdown(mut self) {
        self.handle.annuler_tout();
        let _ = self.handle.tx.send(Ordre::Arreter);
        if self.fini.recv_timeout(Duration::from_secs(3)).is_ok()
            && let Some(t) = self.thread.take()
        {
            let _ = t.join();
        }
    }
}

impl Drop for CorrectService {
    fn drop(&mut self) {
        let _ = self.handle.tx.send(Ordre::Arreter);
    }
}

struct Boucle {
    reglages: CorrectorSettings,
    env_materiel: Option<Box<dyn FnOnce() -> Materiel + Send>>,
    lanceur: Box<dyn Lanceur>,
    occupe: Occupe,
    dossier_llama: PathBuf,
    dossier_app: PathBuf,
    modeles: PathBuf,
    empreintes: Box<dyn Fn(&str) -> Option<Empreinte> + Send>,
    /// Modèle vérifié (taille et SHA-256) dans cette session.
    modele_sain: bool,
    /// Taille et date du modèle refusé : pas de nouveau calcul tant que le fichier n'a pas changé.
    modele_refuse: Option<(u64, u128)>,
    plan: Option<Plan>,
    serveur: Option<Serveur>,
    sante: Sante,
    dernier_usage: Instant,
    /// Bulles déjà montrées (une par session).
    bulle_modele: bool,
    bulle_panne: bool,
    vocab_src: SharedVocab,
    vocab: Option<(Arc<VocabSnapshot>, Arc<Vocab>)>,
    events: EventSink,
}

impl Boucle {
    fn new(reglages: CorrectorSettings, vocab_src: SharedVocab, events: EventSink, env: Environnement) -> Self {
        Self {
            reglages,
            env_materiel: Some(env.materiel),
            lanceur: env.lanceur,
            occupe: env.occupe,
            dossier_llama: env.dossier_llama,
            dossier_app: env.dossier_app,
            modeles: env.modeles,
            empreintes: env.empreintes,
            modele_sain: false,
            modele_refuse: None,
            plan: None,
            serveur: None,
            sante: Sante::default(),
            dernier_usage: Instant::now(),
            bulle_modele: false,
            bulle_panne: false,
            vocab_src,
            vocab: None,
            events,
        }
    }

    fn tourner(mut self, rx: Receiver<Ordre>) {
        loop {
            let ordre = match self.attente_avant_arret() {
                Some(d) => rx.recv_timeout(d),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match ordre {
                Ok(Ordre::Corriger(r)) => self.corriger(r),
                Ok(Ordre::Prechauffer) => {
                    if let Err(raison) = self.assurer_serveur() {
                        debug!(motif = %raison, "correcteur : préchauffage sans modèle");
                    }
                    self.dernier_usage = Instant::now();
                }
                Err(RecvTimeoutError::Timeout) => self.arreter_serveur("inutilisé"),
                Ok(Ordre::Arreter) | Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        self.arreter_serveur("fermeture");
        debug!("sv-correct terminé");
    }

    fn attente_avant_arret(&self) -> Option<Duration> {
        attente_arret(self.serveur.is_some(), self.dernier_usage, self.reglages.arret_minutes, Instant::now())
    }

    fn arreter_serveur(&mut self, pourquoi: &str) {
        if let Some(mut s) = self.serveur.take() {
            let pid = s.client.pid();
            s.client.arreter();
            info!(pid = ?pid, motif = pourquoi, "correcteur : serveur du modèle arrêté");
        }
    }

    fn plan(&mut self) -> &Plan {
        if self.plan.is_none() {
            let m = self.env_materiel.take().map(|f| f()).unwrap_or_default();
            let p = planifier(&self.reglages, &m, &self.dossier_llama, &self.modeles);
            info!(
                palier = p.palier.label(),
                carte = m.carte.as_ref().map_or("aucune", |c| c.nom.as_str()),
                modele = %p.modele.display(),
                delai_ms = p.delai.as_millis() as u64,
                "correcteur : palier choisi"
            );
            self.plan = Some(p);
        }
        self.plan.as_ref().expect("plan calculé")
    }

    /// Vocabulaire à jour (reconstruit seulement quand l'instantané de l'appli change).
    fn vocab(&mut self) -> Arc<Vocab> {
        let snap = self.vocab_src.lock().map(|v| v.clone()).unwrap_or_default();
        match &self.vocab {
            Some((s, v)) if Arc::ptr_eq(s, &snap) => v.clone(),
            _ => {
                let v = Arc::new(vocab_depuis(&snap));
                self.vocab = Some((snap, v.clone()));
                v
            }
        }
    }

    fn bulle(&self, text: String) {
        self.events.send(AppEvent::Notify { text, kind: ToastKind::Warning });
    }

    /// Serveur prêt (lancé et chauffé si besoin) ; sinon la raison de la passe seule.
    fn assurer_serveur(&mut self) -> std::result::Result<(), String> {
        let plan = self.plan().clone();
        if plan.palier == Palier::SansModele {
            return Err("sans modèle (réglage)".into());
        }
        if self.serveur.is_some() {
            return Ok(());
        }
        if let Some(r) = self.sante.en_panne(Instant::now()) {
            return Err(r.to_string());
        }
        if !plan.modele.is_file() {
            if !self.bulle_modele {
                self.bulle_modele = true;
                warn!(modele = %plan.modele.display(), "correcteur : modèle absent, passe sans modèle seule");
                self.bulle(message_modele_absent(&plan, &self.dossier_app));
            }
            return Err("modèle absent".into());
        }
        if !self.modele_sain {
            self.verifier_modele(&plan)?;
        }
        let vocab = self.vocab();
        let debut = Instant::now();
        let mut serveur = match self.lanceur.lancer(&plan) {
            Ok(s) => s,
            Err(e) => return Err(self.en_panne(format!("lancement impossible : {e}"))),
        };
        let chargement = debut.elapsed();
        serveur.client.delai = DELAI_CHAUFFE;
        let chauffe = Instant::now();
        if let Err(e) = serveur.client.corriger_phrase_brut(PHRASE_CHAUFFE, &vocab) {
            serveur.client.arreter();
            return Err(self.en_panne(format!("chauffe ratée : {e}")));
        }
        info!(
            palier = plan.palier.label(),
            pid = ?serveur.client.pid(),
            port = serveur.client.port(),
            chargement_ms = chargement.as_millis() as u64,
            chauffe_ms = chauffe.elapsed().as_millis() as u64,
            "correcteur : serveur du modèle prêt"
        );
        self.sante.retablie();
        self.serveur = Some(serveur);
        Ok(())
    }

    /// Taille et SHA-256 du modèle avant son premier chargement. Un modèle abîmé n'est pas chargé :
    /// une bulle par fichier refusé, et rien n'est recalculé tant qu'il n'a pas changé (nouveau
    /// téléchargement).
    fn verifier_modele(&mut self, plan: &Plan) -> std::result::Result<(), String> {
        let etat = etat_fichier(&plan.modele).ok();
        if etat.is_some() && etat == self.modele_refuse {
            return Err("modèle abîmé".into());
        }
        let attendu = (self.empreintes)(&nom_du_modele(plan));
        let debut = Instant::now();
        match verifier_modele(&plan.modele, attendu.as_ref()) {
            Integrite::Abime(raison) => {
                warn!(modele = %plan.modele.display(), motif = %raison, "correcteur : modèle abîmé, passe sans modèle seule");
                self.modele_refuse = etat;
                self.bulle(message_modele_abime(plan, &self.dossier_app, &raison));
                Err(format!("modèle abîmé ({raison})"))
            }
            issue => {
                info!(issue = ?issue, ms = debut.elapsed().as_millis() as u64, "correcteur : modèle vérifié");
                self.modele_sain = true;
                Ok(())
            }
        }
    }

    /// Panne : passe seule pour un temps, bulle la première fois. Renvoie la raison.
    fn en_panne(&mut self, raison: String) -> String {
        warn!(motif = %raison, "correcteur : passe sans modèle seule (nouvel essai dans {} min)", REESSAI.as_secs() / 60);
        if !self.bulle_panne {
            self.bulle_panne = true;
            self.bulle(format!("Correcteur : modèle indisponible ({raison}), seule la correction simple s'applique."));
        }
        self.sante.panne(raison.clone(), Instant::now());
        raison
    }

    fn corriger(&mut self, r: Requete) {
        let debut = Instant::now();
        let vocab = self.vocab();
        let (moteur, passage) = if r.annulation.est_annulee() {
            (Moteur::PasseSeule("annulée".into()), None)
        } else {
            let moteur = match self.assurer_serveur() {
                Ok(()) => Moteur::Modele(self.plan().palier),
                Err(raison) => Moteur::PasseSeule(raison),
            };
            let plan = self.plan().clone();
            let occupe = plan.palier.partage_le_calcul().then_some(&*self.occupe);
            let client = self.serveur.as_mut().map(|s| &mut s.client);
            let p = passer(&r.texte, r.suite, &vocab, client, plan.delai, &r.annulation, occupe);
            (moteur, Some(p))
        };
        let passage = passage.unwrap_or_else(|| Passage {
            debut: r.texte.len(),
            source: String::new(),
            phrases: Vec::new(),
            hors_delai: 0,
            repondues: 0,
            annulee: true,
        });
        if self.serveur.is_some() {
            let mut trop_lent = false;
            for _ in 0..passage.hors_delai {
                trop_lent |= self.sante.phrase(true);
            }
            if passage.repondues > 0 && passage.hors_delai == 0 {
                self.sante.phrase(false);
            }
            if trop_lent {
                self.arreter_serveur("trop lent");
                self.en_panne(format!("{LENTS_AVANT_REPLI} phrases de suite hors délai"));
            }
        }
        self.dernier_usage = Instant::now();
        let texte: String = passage.phrases.iter().map(|p| format!("{}{}", p.finale, p.separateur)).collect();
        let reponse = Reponse {
            id: r.id,
            contexte: r.contexte,
            debut: passage.debut,
            source: passage.source,
            texte,
            phrases: passage.phrases,
            moteur,
            duree: debut.elapsed(),
            annulee: passage.annulee || r.annulation.est_annulee(),
        };
        info!(
            requete = reponse.id,
            phrases = reponse.phrases.iter().filter(|p| !p.source.is_empty()).count(),
            acceptees = reponse.acceptees(),
            refusees = reponse.refus(),
            erreurs = reponse.erreurs(),
            modifiee = reponse.change(),
            annulee = reponse.annulee,
            moteur = match &reponse.moteur {
                Moteur::Modele(p) => p.label().to_string(),
                Moteur::PasseSeule(r) => format!("passe seule ({r})"),
            },
            ms = reponse.duree.as_millis() as u64,
            "correcteur : correction calculée"
        );
        (r.repondre)(reponse);
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Replacement;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;

    fn carte(nom: &str, integree: bool) -> Materiel {
        Materiel { carte: Some(Carte { nom: nom.into(), integree }) }
    }

    #[test]
    fn palier_selon_la_machine_et_le_reglage() {
        use CorrectorHardware::*;
        let rtx = carte("NVIDIA GeForce RTX 5070 Ti", false);
        let igpu = carte("Intel(R) Graphics", true);
        let radeon = carte("AMD Radeon(TM) 880M Graphics", true);
        let rx = carte("AMD Radeon RX 7600", false);
        let rien = Materiel::default();
        assert_eq!(choisir_palier(Auto, &rtx), Palier::Nvidia);
        assert_eq!(choisir_palier(Auto, &igpu), Palier::Processeur);
        assert_eq!(choisir_palier(Auto, &radeon), Palier::Processeur);
        assert_eq!(choisir_palier(Auto, &rx), Palier::Processeur, "non mesurée : processeur, « gpu » la force");
        assert_eq!(choisir_palier(Auto, &rien), Palier::Processeur);
        assert_eq!(choisir_palier(Gpu, &radeon), Palier::Carte);
        assert_eq!(choisir_palier(Gpu, &rtx), Palier::Nvidia);
        assert_eq!(choisir_palier(Gpu, &rien), Palier::Processeur, "pas de carte : le processeur");
        assert_eq!(choisir_palier(Cpu, &rtx), Palier::Processeur);
        assert_eq!(choisir_palier(SansModele, &rtx), Palier::SansModele);
        // Une NVIDIA vue comme intégrée (cas limite) n'est pas « dédiée ».
        assert_eq!(choisir_palier(Auto, &carte("NVIDIA Tegra", true)), Palier::Processeur);
        assert!(!Palier::Nvidia.partage_le_calcul() && Palier::Processeur.partage_le_calcul() && Palier::Carte.partage_le_calcul());
    }

    #[test]
    fn plan_chemins_modele_peripherique_delai() {
        let llama = Path::new(r"C:\App\llama");
        let modeles = Path::new(r"C:\M");
        let s = CorrectorSettings::default();
        let p = planifier(&s, &carte("NVIDIA GeForce RTX 4060", false), llama, modeles);
        assert_eq!(p.palier, Palier::Nvidia);
        assert_eq!(p.exe, llama.join("vulkan").join("llama-server.exe"));
        assert_eq!(p.modele, modeles.join(MODELE_GRAND));
        assert_eq!((p.ngl, p.delai), (99, DELAI_NVIDIA));
        assert_eq!(p.peripherique, Peripherique::Nomme("NVIDIA GeForce RTX 4060".into()));
        let p = planifier(&s, &carte("Intel(R) Graphics", true), llama, modeles);
        assert_eq!(p.exe, llama.join("cpu").join("llama-server.exe"));
        assert_eq!(p.modele, modeles.join(MODELE_PETIT));
        assert_eq!((p.ngl, p.delai, p.peripherique), (0, DELAI_AUTRE, Peripherique::Aucun));
        // Forcé sur le circuit intégré, avec un périphérique et un modèle choisis.
        let s = CorrectorSettings {
            materiel: CorrectorHardware::Gpu,
            carte: " Vulkan1 ".into(),
            modele: "autre.gguf".into(),
            delai_ms: 6_000,
            ..Default::default()
        };
        let p = planifier(&s, &carte("AMD Radeon(TM) 880M Graphics", true), llama, modeles);
        assert_eq!(p.palier, Palier::Carte);
        assert_eq!(p.exe, llama.join("vulkan").join("llama-server.exe"));
        assert_eq!(p.modele, modeles.join("autre.gguf"));
        assert_eq!((p.ngl, p.delai), (99, Duration::from_secs(6)));
        assert_eq!(p.peripherique, Peripherique::Force("Vulkan1".into()));
        let s = CorrectorSettings { modele: r"D:\modeles\x.gguf".into(), ..Default::default() };
        assert_eq!(planifier(&s, &Materiel::default(), llama, modeles).modele, PathBuf::from(r"D:\modeles\x.gguf"));
    }

    #[test]
    fn peripherique_retrouve_par_son_nom() {
        let liste = "ggml_vulkan: Found 2 Vulkan devices:\nAvailable devices:\n  Vulkan0: NVIDIA GeForce RTX 5070 Ti (15995 MiB, 15227 MiB free)\n  Vulkan1: Intel(R) Graphics (36929 MiB, 36929 MiB free)\n";
        assert_eq!(peripherique_nomme(liste, "NVIDIA GeForce RTX 5070 Ti").as_deref(), Some("Vulkan0"));
        assert_eq!(peripherique_nomme(liste, "intel(r) graphics").as_deref(), Some("Vulkan1"));
        // Nom de CUDA plus court ou plus long : l'un contient l'autre.
        assert_eq!(peripherique_nomme(liste, "RTX 5070 Ti").as_deref(), Some("Vulkan0"));
        assert_eq!(peripherique_nomme(liste, "AMD Radeon"), None);
        assert_eq!(peripherique_nomme(liste, ""), None);
        assert_eq!(peripherique_nomme("Available devices:\n  (none)\n", "Intel"), None);
    }

    #[test]
    fn bulle_du_modele_absent() {
        let plan = planifier(&CorrectorSettings::default(), &Materiel::default(), Path::new("l"), Path::new(r"C:\M"));
        let m = message_modele_absent(&plan, Path::new(r"C:\Program Files\Sooavoice"));
        assert!(m.contains(MODELE_PETIT) && m.contains("1,3 Go") && m.contains("-Correcteur 2B"), "{m}");
        assert!(m.contains(r"C:\Program Files\Sooavoice\scripts\fetch-models.ps1"), "{m}");
        assert!(m.contains("-CorrecteurSeul") && m.contains("Sooavoice - télécharger le correcteur"), "{m}");
        let s = CorrectorSettings { modele: "perso.gguf".into(), ..Default::default() };
        let m = message_modele_absent(&planifier(&s, &Materiel::default(), Path::new("l"), Path::new(r"C:\M")), Path::new("a"));
        assert!(m.contains("perso.gguf") && m.contains(r"C:\M"), "{m}");
    }

    #[test]
    fn vocabulaire_construit_sur_l_instantane() {
        let snap = VocabSnapshot {
            prompt: String::new(),
            words: vec!["Sooavoice".into(), "Claude Code".into()],
            replacements: vec![Replacement { from: "soit voice".into(), to: "Sooavoice".into() }],
        };
        let v = vocab_depuis(&snap);
        assert!(v.contient("Claude Code") && v.contient("Sooavoice"));
        assert_eq!(corr::passe("j'utilise soit voice tous les jours", &v), "j'utilise Sooavoice tous les jours");
        assert!(vocab_depuis(&VocabSnapshot::default()).est_vide());
    }

    #[test]
    fn portee_trois_dernieres_phrases() {
        assert_eq!(portee("", 3), 0);
        assert_eq!(portee(" Un. Deux. Trois.", 3), 0);
        let t = " Un. Deux. Trois. Quatre. Cinq.";
        let d = portee(t, 3);
        assert_eq!(&t[d..], "Trois. Quatre. Cinq.");
        assert_eq!(&t[portee(t, 1)..], "Cinq.");
        let t = "Un.\nDeux ?  Trois ! Quatre";
        assert_eq!(&t[portee(t, 3)..], "Deux ?  Trois ! Quatre");
    }

    #[test]
    fn annulation_propre_et_generale() {
        let g = Arc::new(AtomicU64::new(0));
        let a = Annulation::new(&g);
        let b = Annulation::new(&g);
        assert!(!a.est_annulee() && !b.est_annulee());
        a.annuler();
        assert!(a.est_annulee() && !b.est_annulee());
        g.fetch_add(1, Ordering::SeqCst);
        assert!(b.est_annulee(), "annuler_tout");
        assert!(!Annulation::new(&g).est_annulee(), "une requête faite après n'est pas annulée");
    }

    #[test]
    fn sante_repli_et_reessai() {
        let t0 = Instant::now();
        let mut s = Sante::default();
        assert!(s.en_panne(t0).is_none());
        assert!(!s.phrase(true) && !s.phrase(true));
        assert!(!s.phrase(false), "une phrase à temps remet le compte à zéro");
        assert!(!s.phrase(true) && !s.phrase(true) && s.phrase(true), "trois de suite");
        s.panne("trop lent", t0);
        assert_eq!(s.en_panne(t0 + Duration::from_secs(60)), Some("trop lent"));
        assert!(s.en_panne(t0 + REESSAI).is_none(), "nouvel essai");
        s.retablie();
        assert!(s.en_panne(t0).is_none());
    }

    #[test]
    fn arret_apres_inactivite() {
        let t0 = Instant::now();
        assert_eq!(attente_arret(false, t0, 10, t0), None);
        assert_eq!(attente_arret(true, t0, 0, t0), None, "0 = jamais");
        assert_eq!(attente_arret(true, t0, 10, t0 + Duration::from_secs(60)), Some(Duration::from_secs(540)));
        assert_eq!(attente_arret(true, t0, 1, t0 + Duration::from_secs(120)), Some(Duration::ZERO));
    }

    // ------------------------------------------------------------ faux serveur

    /// Faux serveur compatible OpenAI : \`f(phrase)\` donne la réponse et le temps de réflexion.
    /// Renvoie l'adresse et le nombre de requêtes reçues.
    fn faux_serveur(f: impl Fn(&str) -> (String, Duration) + Send + Sync + 'static) -> (String, Arc<AtomicU64>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}/v1", l.local_addr().unwrap());
        let n = Arc::new(AtomicU64::new(0));
        let compte = n.clone();
        let f = Arc::new(f);
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { return };
                let f = f.clone();
                let compte = compte.clone();
                std::thread::spawn(move || {
                    let mut req = Vec::new();
                    let mut buf = [0u8; 4096];
                    let complete = |req: &[u8]| {
                        let Some(i) = req.windows(4).position(|w| w == b"\r\n\r\n") else { return None };
                        let head = String::from_utf8_lossy(&req[..i]).to_ascii_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|n| n.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        (req.len() >= i + 4 + len).then_some(i + 4)
                    };
                    let corps = loop {
                        if let Some(i) = complete(&req) {
                            break String::from_utf8_lossy(&req[i..]).into_owned();
                        }
                        match c.read(&mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(k) => req.extend_from_slice(&buf[..k]),
                        }
                    };
                    compte.fetch_add(1, Ordering::SeqCst);
                    let v: serde_json::Value = serde_json::from_str(&corps).unwrap_or_default();
                    let msg = v["messages"][1]["content"].as_str().unwrap_or("");
                    let phrase = msg.rsplit_once("Phrase : ").map_or(msg, |(_, p)| p);
                    let (sortie, attente) = f(phrase);
                    std::thread::sleep(attente);
                    let body = serde_json::json!({"choices": [{"message": {"content": sortie}}], "usage": {"completion_tokens": 5}}).to_string();
                    let _ = c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
                });
            }
        });
        (addr, n)
    }

    /// Réponses du faux modèle : quelques corrections fixes, sinon la phrase recopiée.
    fn modele_factice(phrase: &str) -> (String, Duration) {
        let sortie = match phrase.trim_end_matches('.') {
            "les fichiers sont prets" => "Les fichiers sont prêts.",
            "il part demain" => "Il part lundi.",
            "lent" => return ("Lent.".into(), Duration::from_millis(1_500)),
            _ => phrase,
        };
        (sortie.to_string(), Duration::ZERO)
    }

    fn client(addr: &str) -> Client {
        Client::distant(addr, "faux").unwrap()
    }

    #[test]
    fn passage_accepte_refuse_et_portee() {
        let (addr, _) = faux_serveur(modele_factice);
        let mut c = client(&addr);
        let g = Arc::new(AtomicU64::new(0));
        let v = Vocab::vide();
        let t = " Zéro. Un. les fichiers sont prets. il part demain";
        let p = passer(t, false, &v, Some(&mut c), Duration::from_secs(4), &Annulation::new(&g), None);
        assert!(!p.annulee);
        assert_eq!(&t[p.debut..], "Un. les fichiers sont prets. il part demain");
        assert_eq!(p.phrases.len(), 3);
        assert!(matches!(p.phrases[0].issue, Issue::Inchange), "{:?}", p.phrases[0].issue);
        assert!(matches!(p.phrases[1].issue, Issue::Accepte), "{:?}", p.phrases[1].issue);
        assert_eq!(p.phrases[1].finale, "Les fichiers sont prêts.");
        assert!(!p.phrases[1].editions.is_empty());
        // « demain » → « lundi » change le sens : la phrase entière est refusée.
        assert!(matches!(p.phrases[2].issue, Issue::Refuse(_)), "{:?}", p.phrases[2].issue);
        assert_eq!(p.phrases[2].finale, "il part demain");
        assert_eq!((p.repondues, p.hors_delai), (3, 0));
        let texte: String = p.phrases.iter().map(|x| format!("{}{}", x.finale, x.separateur)).collect();
        assert_eq!(texte, "Un. Les fichiers sont prêts. il part demain");
    }

    #[test]
    fn passage_delai_occupation_annulation() {
        let (addr, n) = faux_serveur(modele_factice);
        let mut c = client(&addr);
        let g = Arc::new(AtomicU64::new(0));
        let v = Vocab::vide();
        // Délai dépassé : la phrase garde la sortie de la passe.
        let debut = Instant::now();
        let p = passer("lent", false, &v, Some(&mut c), Duration::from_millis(300), &Annulation::new(&g), None);
        assert!(debut.elapsed() < Duration::from_millis(1_200), "abandon au délai");
        assert_eq!(p.hors_delai, 1);
        assert_eq!(p.phrases[0].finale, "lent");
        // Transcription en cours tout du long : aucune phrase n'est envoyée au modèle.
        let avant = n.load(Ordering::SeqCst);
        let toujours: &(dyn Fn() -> bool + Send + Sync) = &|| true;
        let p = passer("les fichiers sont prets", false, &v, Some(&mut c), Duration::from_millis(200), &Annulation::new(&g), Some(toujours));
        assert_eq!(n.load(Ordering::SeqCst), avant, "rien envoyé pendant la transcription");
        assert!(matches!(p.phrases[0].issue, Issue::Erreur(_)));
        assert_eq!(p.phrases[0].finale, "les fichiers sont prets");
        // Transcription finie à temps : la phrase part.
        let fin = Instant::now() + Duration::from_millis(100);
        let bientot: &(dyn Fn() -> bool + Send + Sync) = &move || Instant::now() < fin;
        let p = passer("les fichiers sont prets", false, &v, Some(&mut c), Duration::from_secs(3), &Annulation::new(&g), Some(bientot));
        assert!(matches!(p.phrases[0].issue, Issue::Accepte));
        // Annulée avant : rien ne change, rien n'est envoyé.
        let a = Annulation::new(&g);
        a.annuler();
        let avant = n.load(Ordering::SeqCst);
        let p = passer("les fichiers sont prets", false, &v, Some(&mut c), Duration::from_secs(3), &a, None);
        assert!(p.annulee);
        assert_eq!(p.phrases[0].finale, "les fichiers sont prets");
        assert_eq!(n.load(Ordering::SeqCst), avant);
        // Sans modèle : la passe seule (doublon retiré).
        let p = passer("je je pense", false, &v, None, Duration::from_secs(3), &Annulation::new(&g), None);
        assert_eq!(p.phrases[0].finale, "je pense");
        assert!(matches!(p.phrases[0].issue, Issue::SansModele));
    }

    #[test]
    fn minuscule_de_jonction_gardee() {
        assert!(continue_une_phrase(" Je pense que"));
        assert!(continue_une_phrase(""), "début du tampon : ce qui précède est inconnu");
        assert!(continue_une_phrase("Bonjour Paul,"));
        assert!(!continue_une_phrase(" Il pleut. "));
        assert!(!continue_une_phrase("Vraiment ?"));
        assert_eq!(garder_minuscule_initiale(" la réunion est mardi.", " La réunion est mardi."), " la réunion est mardi.");
        assert_eq!(garder_minuscule_initiale("éte bien", "Éte bien"), "éte bien");
        assert_eq!(garder_minuscule_initiale("il viens", "Il vient"), "il vient", "le reste de la correction est gardé");
        assert_eq!(garder_minuscule_initiale("Il viens", "Il vient"), "Il vient");
        assert_eq!(garder_minuscule_initiale("euh il viens", "Il vient"), "Il vient", "autre mot en tête : rien à reprendre");
        // Le modèle met la majuscule à toute phrase jugée seule.
        let majuscule = |p: &str| {
            let mut c = p.chars();
            (c.next().map_or(String::new(), |x| x.to_uppercase().chain(c).collect()), Duration::ZERO)
        };
        let (addr, _) = faux_serveur(majuscule);
        let mut c = client(&addr);
        let g = Arc::new(AtomicU64::new(0));
        let v = Vocab::vide();
        let a = Annulation::new(&g);
        // Fragment au milieu d'une phrase : la minuscule reste, rien à réécrire.
        let p = passer("la réunion est mardi.", true, &v, Some(&mut c), Duration::from_secs(4), &a, None);
        assert_eq!(p.phrases[0].finale, "la réunion est mardi.");
        assert!(matches!(p.phrases[0].issue, Issue::Inchange), "{:?}", p.phrases[0].issue);
        // Début de phrase : la majuscule passe.
        let p = passer("la réunion est mardi.", false, &v, Some(&mut c), Duration::from_secs(4), &a, None);
        assert_eq!(p.phrases[0].finale, "La réunion est mardi.");
        // Espace de jonction en tête : même chose.
        let p = passer(" la réunion est mardi.", true, &v, Some(&mut c), Duration::from_secs(4), &a, None);
        assert_eq!(p.phrases[1].finale, "la réunion est mardi.");
        let p = passer(" la réunion est mardi.", false, &v, Some(&mut c), Duration::from_secs(4), &a, None);
        assert_eq!(p.phrases[1].finale, "La réunion est mardi.");
        // Saut de ligne sans ponctuation : la ligne suivante continue la phrase.
        let p = passer("Bonjour Paul,\nje viens demain. il pleut", false, &v, Some(&mut c), Duration::from_secs(4), &a, None);
        let f: Vec<&str> = p.phrases.iter().map(|x| x.finale.as_str()).collect();
        assert_eq!(f, ["Bonjour Paul,", "je viens demain.", "Il pleut"]);
    }

    // ------------------------------------------------------------ service complet

    /// Lanceur factice : un point d'accès existant, ou une erreur ; compte les lancements.
    struct FauxLanceur {
        addr: Option<String>,
        lancements: Arc<AtomicU64>,
    }

    impl Lanceur for FauxLanceur {
        fn lancer(&mut self, _plan: &Plan) -> std::result::Result<Serveur, String> {
            self.lancements.fetch_add(1, Ordering::SeqCst);
            match &self.addr {
                Some(a) => Ok(Serveur::distant(client(a))),
                None => Err("llama-server absent".into()),
            }
        }
    }

    struct Banc {
        service: CorrectService,
        events: Receiver<AppEvent>,
        lancements: Arc<AtomicU64>,
        dossier: PathBuf,
    }

    fn banc(nom: &str, addr: Option<String>, avec_modele: bool) -> Banc {
        banc_avec(nom, addr, avec_modele, CorrectorSettings::default())
    }

    fn banc_avec(nom: &str, addr: Option<String>, avec_modele: bool, reglages: CorrectorSettings) -> Banc {
        banc_complet(nom, addr, avec_modele, reglages, Box::new(|_| None))
    }

    fn banc_complet(
        nom: &str,
        addr: Option<String>,
        avec_modele: bool,
        reglages: CorrectorSettings,
        empreintes: Box<dyn Fn(&str) -> Option<Empreinte> + Send>,
    ) -> Banc {
        let dossier = std::env::temp_dir().join(format!("sooavoice-test-correct-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dossier);
        std::fs::create_dir_all(&dossier).unwrap();
        if avec_modele {
            std::fs::write(dossier.join(MODELE_PETIT), b"faux").unwrap();
        }
        let lancements = Arc::new(AtomicU64::new(0));
        let env = Environnement {
            materiel: Box::new(Materiel::default),
            lanceur: Box::new(FauxLanceur { addr, lancements: lancements.clone() }),
            occupe: Arc::new(|| false),
            dossier_llama: dossier.join("llama"),
            dossier_app: dossier.clone(),
            modeles: dossier.clone(),
            empreintes,
        };
        let (tx, events) = crossbeam_channel::unbounded();
        let vocab: SharedVocab = Arc::new(Mutex::new(Arc::new(VocabSnapshot::default())));
        let service = CorrectService::spawn_avec(reglages, vocab, EventSink::detached(tx), env).unwrap();
        Banc { service, events, lancements, dossier }
    }

    fn demander(h: &CorrectHandle, texte: &str) -> Reponse {
        let (tx, rx) = crossbeam_channel::bounded(1);
        h.corriger(texte.into(), false, None, move |r| {
            let _ = tx.send(r);
        });
        rx.recv_timeout(Duration::from_secs(10)).expect("réponse")
    }

    #[test]
    fn service_corrige_avec_le_modele() {
        let (addr, n) = faux_serveur(modele_factice);
        let b = banc("modele", Some(addr), true);
        let h = b.service.handle();
        let ctx = TypingContext { hwnd: 1, focus: 2, input_seq: 3, epoch: 4 };
        let (tx, rx) = crossbeam_channel::bounded(1);
        h.corriger(" les fichiers sont prets".into(), false, Some(ctx), move |r| {
            let _ = tx.send(r);
        });
        let r = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(r.moteur, Moteur::Modele(Palier::Processeur));
        assert_eq!((r.debut, r.source.as_str(), r.texte.as_str()), (0, " les fichiers sont prets", " Les fichiers sont prêts"));
        assert!(r.change() && !r.annulee && r.acceptees() == 1);
        assert_eq!(r.contexte, Some(ctx));
        // Chauffe + une phrase ; le serveur reste lancé pour la suite.
        assert_eq!(n.load(Ordering::SeqCst), 2);
        let r2 = demander(&h, "il part demain");
        assert_eq!((r2.refus(), r2.change()), (1, false));
        assert_eq!(b.lancements.load(Ordering::SeqCst), 1);
        assert!(r2.id > r.id);
        // Annulée en file : réponse annulée, rien envoyé au modèle.
        let avant = n.load(Ordering::SeqCst);
        let (tx, rx) = crossbeam_channel::bounded(1);
        let a = h.corriger("les fichiers sont prets".into(), false, None, move |r| {
            let _ = tx.send(r);
        });
        a.annuler();
        h.annuler_tout();
        let r3 = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(r3.annulee && !r3.change());
        assert!(n.load(Ordering::SeqCst) <= avant + 1);
        assert!(b.events.try_iter().next().is_none(), "aucune bulle");
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);
    }

    #[test]
    fn service_modele_absent_une_bulle() {
        let b = banc("absent", Some("http://127.0.0.1:9/v1".into()), false);
        let h = b.service.handle();
        let r = demander(&h, "je je pense");
        assert_eq!(r.moteur, Moteur::PasseSeule("modèle absent".into()));
        assert_eq!(r.texte, "je pense", "la passe seule corrige quand même");
        let _ = demander(&h, "euh oui");
        let bulles: Vec<_> = b.events.try_iter().collect();
        assert_eq!(bulles.len(), 1, "une seule bulle");
        assert!(matches!(&bulles[0], AppEvent::Notify { text, .. } if text.contains("-Correcteur 2B")));
        assert_eq!(b.lancements.load(Ordering::SeqCst), 0);
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);
    }

    /// Empreinte de « faux » (le modèle factice des bancs), juste ou non.
    fn empreinte_du_faux(juste: bool) -> Box<dyn Fn(&str) -> Option<Empreinte> + Send> {
        let sha = if juste { "21ebf8e646dbe76bf6365c4f0050f6235b3a59296a400fe0c1c5223c86b0908e".to_string() } else { "0".repeat(64) };
        Box::new(move |nom| (nom == MODELE_PETIT).then(|| Empreinte { taille: 4, sha256: sha.clone() }))
    }

    #[test]
    fn service_modele_abime_refuse_sans_le_lancer() {
        let b = banc_complet("abime", Some("http://127.0.0.1:9/v1".into()), true, CorrectorSettings::default(), empreinte_du_faux(false));
        let h = b.service.handle();
        let r = demander(&h, "je je pense");
        assert!(matches!(&r.moteur, Moteur::PasseSeule(m) if m.contains("abîmé")), "{:?}", r.moteur);
        assert_eq!(r.texte, "je pense", "la passe seule corrige quand même");
        let r = demander(&h, "oui");
        assert_eq!(r.moteur, Moteur::PasseSeule("modèle abîmé".into()), "pas de nouveau calcul");
        let bulles: Vec<_> = b.events.try_iter().collect();
        assert_eq!(bulles.len(), 1, "une seule bulle");
        assert!(matches!(&bulles[0], AppEvent::Notify { text, .. } if text.contains("abîmé") && text.contains("-Correcteur 2B")));
        assert_eq!(b.lancements.load(Ordering::SeqCst), 0);
        assert!(!chemin_memo(&b.dossier.join(MODELE_PETIT)).exists());
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);
    }

    #[test]
    fn service_modele_verifie_puis_charge() {
        let b = banc_complet("verifie", None, true, CorrectorSettings::default(), empreinte_du_faux(true));
        let h = b.service.handle();
        let r = demander(&h, "je je pense");
        // Vérifié puis lancé (le faux lanceur échoue ici : c'est le lancement qui compte).
        assert_eq!(b.lancements.load(Ordering::SeqCst), 1);
        assert!(matches!(&r.moteur, Moteur::PasseSeule(m) if m.contains("llama-server absent")), "{:?}", r.moteur);
        assert!(chemin_memo(&b.dossier.join(MODELE_PETIT)).is_file(), "mémo écrit");
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);
    }

    #[test]
    fn empreintes_des_modeles_livres() {
        assert_eq!(empreinte_connue(MODELE_PETIT).map(|e| e.taille), Some(1_280_835_840));
        assert_eq!(empreinte_connue(MODELE_GRAND).map(|e| e.taille), Some(2_740_937_888));
        for e in [empreinte_connue(MODELE_PETIT).unwrap(), empreinte_connue(MODELE_GRAND).unwrap()] {
            assert!(e.sha256.len() == 64 && e.sha256.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        }
        assert_eq!(empreinte_connue("perso.gguf"), None);
        // Les mêmes valeurs que scripts/fetch-models.ps1.
        let script = include_str!("../scripts/fetch-models.ps1");
        for e in [empreinte_connue(MODELE_PETIT).unwrap(), empreinte_connue(MODELE_GRAND).unwrap()] {
            assert!(script.contains(&format!("Size = {}; Sha = '{}'", e.taille, e.sha256)), "{e:?}");
        }
    }

    #[test]
    fn memo_de_verification() {
        let m = texte_memo(4, 1_700_000_000_123_456_789, "ab12");
        assert!(memo_valide(&m, 4, 1_700_000_000_123_456_789, "ab12"));
        assert!(!memo_valide(&m, 5, 1_700_000_000_123_456_789, "ab12"), "autre taille");
        assert!(!memo_valide(&m, 4, 1_700_000_000_123_456_790, "ab12"), "autre date");
        assert!(!memo_valide(&m, 4, 1_700_000_000_123_456_789, "ab13"), "autre empreinte");
        assert!(memo_valide("sha256=AB12\r\ndate=9\r\ntaille=4\r\n", 4, 9, "ab12"), "ordre, CRLF, majuscules");
        assert!(!memo_valide("", 4, 9, "ab12") && !memo_valide("taille=4\ndate=9\n", 4, 9, "ab12"));
        assert_eq!(chemin_memo(Path::new(r"C:\M\Qwen3.5-2B-Q4_K_M.gguf")), PathBuf::from(r"C:\M\Qwen3.5-2B-Q4_K_M.gguf.verifie"));
    }

    #[test]
    fn verification_du_modele() {
        let dossier = std::env::temp_dir().join(format!("sooavoice-test-integrite-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dossier);
        std::fs::create_dir_all(&dossier).unwrap();
        let f = dossier.join("m.gguf");
        std::fs::write(&f, b"faux").unwrap();
        let sha = sha256_fichier(&f).unwrap();
        // Valeur connue (sha256sum) : la constante des bancs est juste.
        assert_eq!(sha, "21ebf8e646dbe76bf6365c4f0050f6235b3a59296a400fe0c1c5223c86b0908e");
        let juste = Empreinte { taille: 4, sha256: sha.clone() };
        assert_eq!(verifier_modele(&f, None), Integrite::NonVerifie);
        assert!(matches!(verifier_modele(&f, Some(&Empreinte { taille: 5, ..juste.clone() })), Integrite::Abime(r) if r.contains("4 octets au lieu de 5")));
        assert_eq!(verifier_modele(&f, Some(&Empreinte { taille: 4, sha256: "0".repeat(64) })), Integrite::Abime("SHA-256 incorrect".into()));
        assert!(!chemin_memo(&f).exists(), "pas de mémo pour un refus");
        assert_eq!(verifier_modele(&f, Some(&juste)), Integrite::Calcule);
        assert!(chemin_memo(&f).is_file());
        // Mémo valide : pas de recalcul, même si le contenu a changé sans changer taille ni date.
        let date = std::fs::metadata(&f).unwrap().modified().unwrap();
        std::fs::write(&f, b"FAUX").unwrap();
        std::fs::File::options().write(true).open(&f).unwrap().set_modified(date).unwrap();
        assert_eq!(verifier_modele(&f, Some(&juste)), Integrite::Memo);
        // Date changée : recalcul, qui voit le changement.
        std::fs::File::options().write(true).open(&f).unwrap().set_modified(date + Duration::from_secs(1)).unwrap();
        assert_eq!(verifier_modele(&f, Some(&juste)), Integrite::Abime("SHA-256 incorrect".into()));
        assert!(matches!(verifier_modele(&dossier.join("absent.gguf"), Some(&juste)), Integrite::Abime(r) if r.starts_with("illisible")));
        let _ = std::fs::remove_dir_all(&dossier);
    }

    #[test]
    fn bulle_du_modele_abime() {
        let plan = planifier(&CorrectorSettings::default(), &Materiel::default(), Path::new("l"), Path::new(r"C:\M"));
        let m = message_modele_abime(&plan, Path::new(r"C:\App"), "SHA-256 incorrect");
        assert!(m.contains("abîmé") && m.contains("SHA-256 incorrect") && m.contains("1,3 Go"), "{m}");
        assert!(m.contains(r"C:\App\scripts\fetch-models.ps1") && m.contains("-Correcteur 2B -CorrecteurSeul"), "{m}");
        let s = CorrectorSettings { modele: "perso.gguf".into(), ..Default::default() };
        let m = message_modele_abime(&planifier(&s, &Materiel::default(), Path::new("l"), Path::new(r"C:\M")), Path::new("a"), "x");
        assert!(m.contains("perso.gguf") && !m.contains("fetch-models"), "{m}");
    }

    #[test]
    fn service_lancement_rate_passe_seule() {
        let b = banc("rate", None, true);
        let h = b.service.handle();
        let r = demander(&h, "je je pense");
        assert!(matches!(&r.moteur, Moteur::PasseSeule(m) if m.contains("llama-server absent")), "{:?}", r.moteur);
        assert_eq!(r.texte, "je pense");
        let r = demander(&h, "oui");
        assert!(matches!(r.moteur, Moteur::PasseSeule(_)));
        assert_eq!(b.lancements.load(Ordering::SeqCst), 1, "pas de nouvel essai avant {REESSAI:?}");
        assert_eq!(b.events.try_iter().count(), 1, "une seule bulle");
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);
    }

    #[test]
    fn service_trop_lent_coupe_le_modele() {
        let (addr, _) = faux_serveur(|p| if p.starts_with("Bonjour") { (p.into(), Duration::ZERO) } else { ("x".into(), Duration::from_secs(2)) });
        let reglages = CorrectorSettings { delai_ms: 300, ..Default::default() };
        let b = banc_avec("lent", Some(addr), true, reglages);
        let h = b.service.handle();
        // Une phrase hors délai, puis la suivante n'a plus le temps (non comptée contre le serveur).
        let r = demander(&h, "un deux. trois quatre");
        assert!(matches!(r.moteur, Moteur::Modele(_)));
        assert!(r.duree < Duration::from_millis(1_500), "{:?}", r.duree);
        assert_eq!((r.texte.as_str(), r.erreurs()), ("un deux. trois quatre", 2));
        let r = demander(&h, "cinq");
        assert!(matches!(r.moteur, Moteur::Modele(_)));
        // Troisième phrase de suite hors délai : le modèle est coupé, passe seule ensuite.
        let r = demander(&h, "six");
        assert!(matches!(r.moteur, Moteur::Modele(_)));
        let r = demander(&h, "sept");
        assert!(matches!(&r.moteur, Moteur::PasseSeule(m) if m.contains("hors délai")), "{:?}", r.moteur);
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);
    }

    /// Essai réel : llama-server CPU et Qwen3.5-2B de %USERPROFILE%\dev\correcteur-modeles, trois
    /// phrases inventées, serveur arrêté à la fin (vérifié par son PID).
    /// \`cargo test --release --bin sooavoice correct::tests::essai_reel -- --ignored --nocapture\`
    #[test]
    #[ignore]
    fn essai_reel_llama_cpu() {
        let base = PathBuf::from(std::env::var("USERPROFILE").unwrap()).join(r"dev\correcteur-modeles");
        let plan = Plan {
            palier: Palier::Processeur,
            exe: base.join(r"llama-cpu\llama-server.exe"),
            modele: base.join(MODELE_PETIT),
            ngl: 0,
            peripherique: Peripherique::Aucun,
            delai: DELAI_AUTRE,
        };
        let journal = std::env::temp_dir().join(format!("sooavoice-essai-correcteur-{}.log", std::process::id()));
        let debut = Instant::now();
        let mut s = LanceurLlama { journal: Some(journal.clone()) }.lancer(&plan).expect("lancement");
        let pid = s.client.pid().expect("pid");
        println!("serveur prêt en {:?} (pid {pid})", debut.elapsed());
        let snap = VocabSnapshot {
            prompt: String::new(),
            words: vec!["Sooavoice".into(), "Claude Code".into()],
            replacements: vec![Replacement { from: "soit voice".into(), to: "Sooavoice".into() }],
        };
        let v = vocab_depuis(&snap);
        s.client.delai = DELAI_CHAUFFE;
        s.client.corriger_phrase_brut(PHRASE_CHAUFFE, &v).expect("chauffe");
        let g = Arc::new(AtomicU64::new(0));
        let texte = " euh les dossier que tu ma envoyer sont arrivé. je pense que cloud code peut le faire. la réunion est le 12 mars à 10 heures";
        let t = Instant::now();
        let p = passer(texte, false, &v, Some(&mut s.client), DELAI_AUTRE, &Annulation::new(&g), None);
        println!("3 phrases en {:?}", t.elapsed());
        for ph in &p.phrases {
            println!("{:?}\n  {:?}\n  -> {:?}", ph.issue, ph.source, ph.finale);
        }
        assert_eq!(p.phrases.iter().filter(|x| !x.source.is_empty()).count(), 3);
        assert_eq!(p.hors_delai, 0);
        drop(s);
        // Le processus n'existe plus.
        let out = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().unwrap();
        let liste = String::from_utf8_lossy(&out.stdout);
        assert!(!liste.contains("llama-server"), "serveur encore vivant : {liste}");
        // Le journal du serveur ne contient pas le texte des phrases.
        let j = std::fs::read_to_string(&journal).unwrap_or_default();
        assert!(!j.contains("dossier que tu") && !j.contains("réunion"), "texte dicté dans le journal");
        let _ = std::fs::remove_file(&journal);
    }
}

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
//!   Mac : la puce graphique (Metal) avec le 2B. Hors de Windows, une carte qui refuse le modèle est
//!   remplacée par le processeur ([`Boucle::renoncer_a_la_carte`]).
//! - **Serveur** : llama-server, livré dans `llama\vulkan` et `llama\cpu` à côté de l'exe ([`llama_server`]),
//!   lancé à la demande (première correction, ou [`CorrectHandle::prechauffer`] à l'allumage du mode auto),
//!   sans fenêtre, sur un port libre de 127.0.0.1, lié à Sooavoice ([`crate::sys::processus::LienEnfants`] : il
//!   meurt avec elle, même brutalement), chauffé par une phrase factice, arrêté après `arret_minutes` sans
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

/// Système dont dépendent les fichiers livrés, le choix de la carte et les messages. En paramètre : les
/// trois s'essaient partout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Systeme {
    Windows,
    Linux,
    Mac,
}

impl Systeme {
    pub const ICI: Self = if cfg!(windows) {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::Mac
    } else {
        Self::Linux
    };
}

/// Où est llama-server dans le dossier livré `llama`. Mac : un seul programme, pour Metal et le processeur.
pub fn llama_server(systeme: Systeme, llama: &Path, sur_carte: bool) -> PathBuf {
    let variante = llama.join(if sur_carte { "vulkan" } else { "cpu" });
    match systeme {
        Systeme::Windows => variante.join("llama-server.exe"),
        Systeme::Linux => variante.join("llama-server"),
        Systeme::Mac => llama.join("llama-server"),
    }
}

/// Le dossier `llama` : celui des réglages, sinon à côté du programme.
pub fn dossier_llama(s: &CorrectorSettings, dossier_app: &Path) -> PathBuf {
    match s.dossier_llama.trim() {
        "" => dossier_app.join("llama"),
        d => PathBuf::from(d),
    }
}

/// Dossier du programme.
pub fn dossier_app() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_default()
}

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
/// d'abord, puis le circuit intégré, Metal la puce du Mac.
pub fn materiel_detecte() -> Materiel {
    Materiel { carte: crate::engine::probe_gpu().map(|p| Carte { nom: p.name, integree: p.integrated }) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Palier {
    /// Carte NVIDIA dédiée : Qwen3.5-4B sur la carte (Vulkan).
    Nvidia,
    /// Autre carte, circuit intégré compris, sur demande (« gpu »), et puce des Mac : Qwen3.5-2B sur la carte.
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
/// pas été mesurée, « gpu » la force). Mac : la puce graphique, supposée plus rapide que le
/// processeur (non mesuré).
pub fn choisir_palier(systeme: Systeme, force: CorrectorHardware, m: &Materiel) -> Palier {
    let nvidia = m.carte.as_ref().is_some_and(Carte::nvidia_dediee);
    match force {
        CorrectorHardware::Auto if systeme == Systeme::Mac && m.carte.is_some() => Palier::Carte,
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

impl Peripherique {
    /// `force` : réglage `carte`.
    pub fn choisir(systeme: Systeme, sur_carte: bool, force: &str, carte: Option<&Carte>) -> Self {
        match (systeme, sur_carte, force.trim(), carte) {
            // Le seul programme du Mac prendrait Metal, même sans aucune couche dessus.
            (Systeme::Mac, false, ..) => Self::Force("none".into()),
            (_, false, ..) => Self::Aucun,
            (_, true, f, _) if !f.is_empty() => Self::Force(f.into()),
            // Mac : une seule carte, rien à chercher.
            (Systeme::Windows | Systeme::Linux, true, _, Some(c)) => Self::Nomme(c.nom.clone()),
            _ => Self::Aucun,
        }
    }
}

/// Tout ce qu'il faut pour lancer le serveur.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub systeme: Systeme,
    pub palier: Palier,
    pub exe: PathBuf,
    pub modele: PathBuf,
    /// Couches sur la carte (0 = processeur).
    pub ngl: u32,
    pub peripherique: Peripherique,
    pub delai: Duration,
}

/// Plan du serveur. `llama` : voir [`llama_server`] ; `modeles` : `models_dir()`.
pub fn planifier(systeme: Systeme, s: &CorrectorSettings, m: &Materiel, llama: &Path, modeles: &Path) -> Plan {
    let palier = choisir_palier(systeme, s.materiel, m);
    let sur_carte = matches!(palier, Palier::Nvidia | Palier::Carte);
    let exe = llama_server(systeme, llama, sur_carte);
    let nom = s.modele.trim();
    let modele = if nom.is_empty() {
        modeles.join(if palier == Palier::Nvidia { MODELE_GRAND } else { MODELE_PETIT })
    } else if Path::new(nom).is_absolute() {
        PathBuf::from(nom)
    } else {
        modeles.join(nom)
    };
    let peripherique = Peripherique::choisir(systeme, sur_carte, &s.carte, m.carte.as_ref());
    let delai = match s.delai_ms {
        0 if palier == Palier::Nvidia => DELAI_NVIDIA,
        0 => DELAI_AUTRE,
        ms => Duration::from_millis(ms as u64),
    };
    Plan { systeme, palier, exe, modele, ngl: if sur_carte { 99 } else { 0 }, peripherique, delai }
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

/// Comment obtenir un modèle livré : le raccourci du menu Démarrer (`raccourci` : il existe) et
/// fetch-models.ps1, chacun seulement s'il est présent sur ce poste (une copie par
/// scripts\install.ps1 n'a pas le raccourci). None : ni l'un ni l'autre, ou modèle non livré.
/// Linux et Mac : la sous-commande `modeles` du programme.
fn comment_telecharger(systeme: Systeme, nom: &str, dossier_app: &Path, raccourci: bool) -> Option<String> {
    let (go, commande) = telechargement(nom, dossier_app)?;
    if systeme != Systeme::Windows {
        let exe = dossier_app.join("sooavoice");
        return exe.is_file().then(|| format!("({go}) : \"{}\" modeles", exe.display()));
    }
    let script = dossier_app.join("scripts").join("fetch-models.ps1").is_file();
    let menu = "menu Démarrer « Sooavoice - télécharger le correcteur »";
    match (raccourci, script) {
        (true, true) => Some(format!("({go}) : {menu}, ou {commande}")),
        (true, false) => Some(format!("({go}) : {menu}.")),
        (false, true) => Some(format!("({go}) : {commande}")),
        (false, false) => None,
    }
}

fn dossier_du_modele(plan: &Plan) -> String {
    plan.modele.parent().map(|p| p.display().to_string()).unwrap_or_default()
}

/// Bulle unique quand le modèle manque.
pub fn message_modele_absent(plan: &Plan, dossier_app: &Path, raccourci: bool) -> String {
    let nom = nom_du_modele(plan);
    match comment_telecharger(plan.systeme, &nom, dossier_app, raccourci) {
        Some(comment) => format!("Correcteur : modèle {nom} absent, seule la correction simple s'applique. Pour le télécharger {comment}"),
        None => format!(
            "Correcteur : modèle {nom} absent, seule la correction simple s'applique. Placez le fichier {nom} dans {}.",
            dossier_du_modele(plan)
        ),
    }
}

/// Bulle unique quand il manque llama-server, le modèle, ou les deux (llama-server est regardé
/// d'abord : une seule bulle dit tout ce qui manque).
pub fn message_installation(plan: &Plan, dossier_app: &Path, raccourci: bool, exe_absent: bool, modele_absent: bool) -> String {
    if !exe_absent {
        return message_modele_absent(plan, dossier_app, raccourci);
    }
    let mut m = format!("Correcteur : llama-server absent ({}), seule la correction simple s'applique. Réinstallez Sooavoice", plan.exe.display());
    m.push_str(match plan.systeme {
        Systeme::Windows => " (installateur, ou scripts\\install.ps1 du dépôt) : il pose llama\\vulkan et llama\\cpu à côté de sooavoice.exe.",
        Systeme::Linux | Systeme::Mac => ".",
    });
    if modele_absent {
        let nom = nom_du_modele(plan);
        match comment_telecharger(plan.systeme, &nom, dossier_app, raccourci) {
            Some(comment) => m.push_str(&format!(" Le modèle {nom} manque aussi ; pour le télécharger {comment}")),
            None => m.push_str(&format!(" Le modèle {nom} manque aussi : placez-le dans {}.", dossier_du_modele(plan))),
        }
    }
    m
}

/// Bulle quand le modèle est abîmé (taille ou SHA-256 faux) : un nouveau téléchargement le remplace.
pub fn message_modele_abime(plan: &Plan, dossier_app: &Path, raison: &str, raccourci: bool) -> String {
    let nom = nom_du_modele(plan);
    let refaire = match comment_telecharger(plan.systeme, &nom, dossier_app, raccourci) {
        Some(comment) => format!(" Pour le télécharger de nouveau {comment}"),
        None => format!(" Remplacez-le dans {}.", dossier_du_modele(plan)),
    };
    format!("Correcteur : modèle {nom} abîmé ou incomplet ({raison}), seule la correction simple s'applique.{refaire}")
}

/// Le plan avec l'autre modèle livré quand celui du palier manque et que l'autre est présent
/// (téléchargé par un autre choix, ex. le raccourci « auto », qui ne voit que le nom de la carte) :
/// le 2B sur la carte NVIDIA, ou le 4B sur le processeur (non mesuré : plus lent que le 2B, la
/// coupure après trois délais dépassés s'applique). None : réglage `modele` posé, ou autre absent.
pub fn plan_autre_modele(plan: &Plan, s: &CorrectorSettings) -> Option<Plan> {
    if !s.modele.trim().is_empty() {
        return None;
    }
    let autre = match nom_du_modele(plan).as_str() {
        MODELE_GRAND => MODELE_PETIT,
        MODELE_PETIT => MODELE_GRAND,
        _ => return None,
    };
    let modele = plan.modele.with_file_name(autre);
    modele.is_file().then(|| Plan { modele, ..plan.clone() })
}

// ------------------------------------------------------------------ mémoire de la carte

/// Marge laissée libre sur la carte en plus du modèle (tampons de calcul, Whisper, autres modèles).
pub const MARGE_VRAM_MIO: u64 = 1024;

/// VRAM qu'il faut libre pour mettre ce modèle sur la carte : mesure du dépôt (contexte 4096,
/// docs/MESURES-correcteur.md : ~3,5 Gio pour le 4B, ~1,4 Gio pour le 2B) plus la marge. Modèle
/// inconnu : comme le 4B.
pub fn besoin_vram_mio(nom: &str) -> u64 {
    (if nom == MODELE_PETIT { 1434 } else { 3584 }) + MARGE_VRAM_MIO
}

/// Mémoire libre (Mio) de la carte `nom` dans la sortie de
/// `nvidia-smi --query-gpu=name,memory.free --format=csv,noheader,nounits` : la carte de ce nom
/// (ou dont le nom contient l'autre), sinon la seule carte listée. None : rien de sûr.
pub fn vram_dans(sortie: &str, nom: &str) -> Option<u64> {
    let cartes: Vec<(String, u64)> = sortie
        .lines()
        .filter_map(|l| {
            let (n, libre) = l.rsplit_once(',')?;
            Some((n.trim().to_lowercase(), libre.trim().parse().ok()?))
        })
        .collect();
    let voulu = nom.trim().to_lowercase();
    if !voulu.is_empty() {
        let trouve = cartes
            .iter()
            .find(|(n, _)| *n == voulu)
            .or_else(|| cartes.iter().find(|(n, _)| n.contains(&voulu) || voulu.contains(n.as_str())));
        if let Some((_, l)) = trouve {
            return Some(*l);
        }
    }
    (cartes.len() == 1).then(|| cartes[0].1)
}

/// Mémoire libre de la carte NVIDIA `nom`, lue juste avant le lancement par nvidia-smi (livré
/// avec le pilote), sans fenêtre, 5 s au plus. None : outil absent, muet, ou carte introuvable.
pub fn vram_libre_nvidia(nom: &str) -> Option<u64> {
    let systeme = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("nvidia-smi.exe"));
    let exe = systeme.filter(|p| p.is_file()).unwrap_or_else(|| PathBuf::from("nvidia-smi"));
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["--query-gpu=name,memory.free", "--format=csv,noheader,nounits"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    crate::sys::processus::sans_fenetre(&mut cmd);
    let out = sonder(cmd, Duration::from_secs(5), |_, _| {})?;
    if !out.status.success() {
        return None;
    }
    vram_dans(&String::from_utf8_lossy(&out.stdout), nom)
}

/// Mémoire libre (Mio) de la carte `nom`. Hors de Windows, nvidia-smi manque avec le pilote libre et parfois
/// dans le PATH d'une application : ggml la mesure alors, et la carte n'est pas refusée sans raison.
pub fn vram_libre(nom: &str) -> Option<u64> {
    vram_libre_nvidia(nom).or_else(|| if cfg!(windows) { None } else { crate::engine::memoire_libre(nom) })
}

/// Comment obtenir un modèle, pour la page Réunions. `menu` : le raccourci du menu Démarrer donnerait
/// bien celui-là sur ce poste.
pub fn aide_modele(nom: &str, menu: bool, modeles: &Path) -> String {
    match comment_telecharger(Systeme::ICI, nom, &dossier_app(), menu && raccourci_correcteur().is_some_and(|p| p.is_file())) {
        Some(c) => format!("Pour le télécharger {c}"),
        None => format!("Placez le fichier {nom} dans {}.", modeles.display()),
    }
}

/// Corrections en cours : le résumé de réunion leur laisse la place.
static CORRECTIONS: AtomicU64 = AtomicU64::new(0);

pub fn correction_en_cours() -> bool {
    CORRECTIONS.load(Ordering::Relaxed) > 0
}

struct EnCours;

impl EnCours {
    fn commence() -> Self {
        CORRECTIONS.fetch_add(1, Ordering::Relaxed);
        Self
    }
}

impl Drop for EnCours {
    fn drop(&mut self) {
        CORRECTIONS.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Raccourci « Sooavoice - télécharger le correcteur » du menu Démarrer (créé par l'installateur).
fn raccourci_correcteur() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Sooavoice - télécharger le correcteur.lnk"))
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
/// remplacements, table de base comprise), sans relire les fichiers. Chaque forme garde son
/// origine : les termes des listes personnelles et les remplacements ajoutés par l'utilisateur sont
/// à lui ; les listes de base et les remplacements de la table de base (copiée dans
/// remplacements.tsv au premier lancement) sont de base. Sans dictionnaire (voir
/// [`vocab_du_poste`]), plusieurs mots ne vont jamais vers une forme de base. Les paires de base
/// faites de vrais mots français (assets/remplacements-base-vrais-mots.tsv : « soit voix », « IA
/// acte ») ne sont jamais reprises, même copiées dans remplacements.tsv.
pub fn vocab_depuis(snap: &VocabSnapshot) -> Vocab {
    let base = crate::vocab::base_replacements();
    let vrais_mots = crate::vocab::base_replacements_vrais_mots();
    let meme = |a: &crate::types::Replacement, b: &crate::types::Replacement| a.from.eq_ignore_ascii_case(&b.from) && a.to == b.to;
    let de_base = |r: &&crate::types::Replacement| base.iter().any(|b| meme(b, r));
    let paire = |r: &crate::types::Replacement| (r.from.clone(), r.to.clone());
    let n = snap.personnels.min(snap.words.len());
    let gardees: Vec<&crate::types::Replacement> = snap.replacements.iter().filter(|r| !vrais_mots.iter().any(|b| meme(b, r))).collect();
    let mut v = Vocab::vide();
    v.ajouter(&snap.words[..n], gardees.iter().filter(|r| !de_base(r)).map(|r| paire(r)), corr::Origine::Utilisateur);
    v.ajouter(&snap.words[n..], gardees.iter().filter(|r| de_base(r)).map(|r| paire(r)), corr::Origine::Base);
    v
}

/// [`vocab_depuis`], avec le dictionnaire français du poste quand il y en a un (sinon sans).
fn vocab_du_poste(snap: &VocabSnapshot) -> Vocab {
    let v = vocab_depuis(snap);
    match crate::win::orthographe::francais() {
        Some(d) => v.avec_dictionnaire(d),
        None => v,
    }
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
/// jonction est voulue, `vocab::smart_case`). Seulement si le premier mot est le même des deux
/// côtés, casse ignorée : une hésitation retirée en tête (« euh, Eric vient » → « Eric vient »)
/// laisserait sinon un autre mot prendre la minuscule (« eric »).
pub fn garder_minuscule_initiale(source: &str, finale: &str) -> String {
    let premier_mot = |t: &str| {
        let (i, c) = t.char_indices().find(|(_, c)| c.is_alphabetic())?;
        let fin = t[i..].char_indices().find(|(_, c)| !c.is_alphanumeric()).map_or(t.len(), |(k, _)| i + k);
        Some((i, c, t[i..fin].to_lowercase()))
    };
    let (Some((_, a, mot_a)), Some((j, b, mot_b))) = (premier_mot(source), premier_mot(finale)) else {
        return finale.to_string();
    };
    if a.is_lowercase() && b != a && b.to_lowercase().eq(std::iter::once(a)) && mot_a == mot_b {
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
    /// Phrases en erreur (connexion refusée, réponse illisible…), hors délai.
    en_echec: u32,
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
    let mut p = Passage { debut, source: region.to_string(), phrases: Vec::new(), hors_delai: 0, repondues: 0, en_echec: 0, annulee: false };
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
                        Issue::Erreur(_) => p.en_echec += 1,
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
            // La minuscule de jonction passe AVANT l'écriture, et seulement si le gardien accepte
            // le texte ajusté tel quel ; sinon la sortie qu'il a déjà acceptée reste.
            let ajustee = garder_minuscule_initiale(&ph.texte, &finale);
            if ajustee != finale && (ajustee == ph.texte || accepte_tel_quel(&ph.texte, &ajustee, vocab)) {
                finale = ajustee;
                if finale == ph.texte && matches!(issue, Issue::Accepte) {
                    issue = Issue::Inchange;
                }
            }
        }
        // Dernier mot au gardien : rien n'est tapé qu'il n'ait accepté tel quel.
        let editions = if finale == ph.texte {
            Vec::new()
        } else {
            match corr::verifier(&ph.texte, &finale, vocab) {
                Verdict::Accepte { texte, editions } if texte == finale => editions,
                verdict => {
                    // Phrase non jugée par le modèle (délai, erreur) : elle le reste.
                    if matches!(issue, Issue::Accepte | Issue::Inchange) {
                        issue = Issue::Refuse(match verdict {
                            Verdict::Refuse { raison } => raison,
                            Verdict::Accepte { .. } => "texte final retouché par le gardien".into(),
                        });
                    }
                    finale = ph.texte.clone();
                    Vec::new()
                }
            }
        };
        p.phrases.push(PhraseCorrigee { source: ph.texte, finale, separateur: ph.separateur, editions, issue });
    }
    p
}

/// Le gardien accepte `finale` sans la retoucher.
fn accepte_tel_quel(source: &str, finale: &str, vocab: &Vocab) -> bool {
    matches!(corr::verifier(source, finale, vocab), Verdict::Accepte { texte, .. } if texte == finale)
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

/// llama-server n'est pas lié à Sooavoice. Les messages de Windows sont ceux que `rapport::journal` connaît.
fn avertir_sans_lien(e: &std::io::Error, cree: bool) {
    match (cfg!(windows), cree) {
        (true, false) => warn!("correcteur : job Windows impossible ({e}) : llama-server survivrait à un arrêt brutal"),
        (true, true) => warn!("correcteur : llama-server hors du job Windows ({e}) : il survivrait à un arrêt brutal"),
        (false, _) => warn!("correcteur : llama-server non surveillé ({e}) : il survivrait à un arrêt brutal"),
    }
}

/// La même chose pour une sonde.
fn noter_sonde_sans_lien(e: &std::io::Error, cree: bool) {
    match (cfg!(windows), cree) {
        (true, false) => debug!("correcteur : job Windows impossible pour une sonde ({e})"),
        (true, true) => debug!("correcteur : sonde hors du job Windows ({e})"),
        (false, _) => debug!("correcteur : sonde non surveillée ({e})"),
    }
}

/// Serveur lancé : le client l'arrête en disparaissant ; le lien le tue si Sooavoice meurt.
pub struct Serveur {
    pub client: Client,
    _job: Option<crate::sys::processus::LienEnfants>,
    /// Tests : processus simulé, « mort » quand le drapeau est levé.
    #[cfg(test)]
    mort: Option<Arc<AtomicBool>>,
}

impl Serveur {
    /// Point d'accès existant (tests) : rien à arrêter.
    #[cfg(test)]
    pub fn distant(client: Client) -> Self {
        Self { client, _job: None, mort: None }
    }

    /// Le processus du serveur tourne-t-il encore ?
    fn vivant(&mut self) -> bool {
        #[cfg(test)]
        if self.mort.as_ref().is_some_and(|m| m.load(Ordering::SeqCst)) {
            return false;
        }
        self.client.vivant()
    }
}

/// Lance le serveur d'un plan (remplacé par un faux dans les tests).
pub trait Lanceur: Send {
    fn lancer(&mut self, plan: &Plan) -> std::result::Result<Serveur, String>;
}

/// Le vrai : llama-server en sous-processus, lié à Sooavoice.
pub struct LanceurLlama {
    /// Journal du serveur (sans texte dicté) ; None = jeté.
    pub journal: Option<PathBuf>,
    /// Contexte en jetons ; 0 : celui du correcteur.
    pub contexte: u32,
    /// Serveur de fond : sur le processeur, il ne prend que ce que les autres laissent.
    pub discret: bool,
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
        let job = crate::sys::processus::LienEnfants::new()
            .map_err(|e| avertir_sans_lien(&e, false))
            .ok();
        let mut cfg = ConfigServeur::new(&plan.exe, &plan.modele);
        cfg.ngl = plan.ngl;
        cfg.device = device;
        cfg.attente_chargement = ATTENTE_CHARGEMENT;
        cfg.journal = self.journal.clone();
        cfg.discret = self.discret;
        if self.contexte > 0 {
            cfg.contexte = self.contexte;
            cfg.sans_cache = true;
        }
        let client = Client::lancer_avec(&cfg, |enfant| {
            if let Some(j) = job.as_ref()
                && let Err(e) = j.assign(enfant)
            {
                avertir_sans_lien(&e, true);
            }
        })
        .map_err(|e| e.to_string())?;
        Ok(Serveur {
            client,
            _job: job,
            #[cfg(test)]
            mort: None,
        })
    }
}

/// Sonde sans fenêtre (`llama-server --list-devices`, nvidia-smi) : liée à Sooavoice (elle meurt avec
/// elle, même tuée en plein milieu), arrêtée au-delà de `delai`. `lancee` voit le job et le processus juste après le lancement (tests). None : non
/// lancée, ou arrêtée faute de fin à temps.
fn sonder(mut cmd: std::process::Command, delai: Duration, lancee: impl FnOnce(Option<&crate::sys::processus::LienEnfants>, &std::process::Child)) -> Option<std::process::Output> {
    let job = crate::sys::processus::LienEnfants::new().map_err(|e| noter_sonde_sans_lien(&e, false)).ok();
    let mut child = cmd.spawn().ok()?;
    let job = job.filter(|j| j.assign(&child).map_err(|e| noter_sonde_sans_lien(&e, true)).is_ok());
    lancee(job.as_ref(), &child);
    let fin = Instant::now() + delai;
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
    child.wait_with_output().ok()
}

/// Sortie de `llama-server --list-devices` (sans fenêtre, 20 s au plus).
fn lister_peripheriques(exe: &Path) -> Option<String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--list-devices")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    crate::sys::processus::sans_fenetre(&mut cmd);
    let out = sonder(cmd, Duration::from_secs(20), |_, _| {})?;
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
    pub systeme: Systeme,
    pub materiel: Box<dyn FnOnce() -> Materiel + Send>,
    pub lanceur: Box<dyn Lanceur>,
    pub occupe: Occupe,
    pub dossier_llama: PathBuf,
    pub dossier_app: PathBuf,
    pub modeles: PathBuf,
    /// Empreinte attendue d'un modèle, d'après son nom ([`empreinte_connue`] dans l'appli).
    pub empreintes: Box<dyn Fn(&str) -> Option<Empreinte> + Send>,
    /// Mémoire libre (Mio) de la carte nommée, mesurée au moment de lancer ([`vram_libre`]).
    pub vram_libre: Box<dyn Fn(&str) -> Option<u64> + Send>,
    /// Le raccourci du menu Démarrer qui télécharge le modèle existe.
    pub raccourci: bool,
}

impl Environnement {
    /// L'appli : sonde du moteur, llama-server à côté de l'exe (ou `dossier_llama`).
    pub fn reel(s: &CorrectorSettings) -> Result<Self> {
        let dossier_app = dossier_app();
        Ok(Self {
            systeme: Systeme::ICI,
            materiel: Box::new(materiel_detecte),
            lanceur: Box::new(LanceurLlama { journal: crate::config::logs_dir().ok().map(|d| d.join("correcteur-serveur.log")), contexte: 0, discret: false }),
            occupe: Arc::new(crate::engine::transcription_en_cours),
            dossier_llama: dossier_llama(s, &dossier_app),
            dossier_app,
            modeles: crate::config::models_dir()?,
            empreintes: Box::new(empreinte_connue),
            vram_libre: Box::new(vram_libre),
            raccourci: raccourci_correcteur().is_some_and(|p| p.is_file()),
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
    /// cours) : au-delà, le lien entre les deux tue le serveur à la fin du processus.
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
    systeme: Systeme,
    reglages: CorrectorSettings,
    env_materiel: Option<Box<dyn FnOnce() -> Materiel + Send>>,
    lanceur: Box<dyn Lanceur>,
    occupe: Occupe,
    dossier_llama: PathBuf,
    dossier_app: PathBuf,
    modeles: PathBuf,
    empreintes: Box<dyn Fn(&str) -> Option<Empreinte> + Send>,
    vram_libre: Box<dyn Fn(&str) -> Option<u64> + Send>,
    raccourci: bool,
    /// Modèles vérifiés (taille et SHA-256) dans cette session.
    sains: Vec<PathBuf>,
    /// Taille et date du modèle refusé : pas de nouveau calcul tant que le fichier n'a pas changé.
    modele_refuse: Option<(u64, u128)>,
    plan: Option<Plan>,
    /// Nom de la carte vue par la sonde (mesure de sa mémoire libre).
    carte: Option<String>,
    serveur: Option<Serveur>,
    /// Plan du serveur lancé (celui du palier, ou son repli : autre modèle, processeur).
    actif: Option<Plan>,
    /// Le serveur, mort en cours de session, a déjà été relancé une fois.
    relance_faite: bool,
    /// La carte a échoué dans cette session : processeur ([`Boucle::renoncer_a_la_carte`]).
    carte_refusee: bool,
    sante: Sante,
    dernier_usage: Instant,
    /// Bulles déjà montrées (une par session).
    bulle_modele: bool,
    bulle_panne: bool,
    bulle_vram: bool,
    vocab_src: SharedVocab,
    vocab: Option<(Arc<VocabSnapshot>, Arc<Vocab>)>,
    events: EventSink,
}

impl Boucle {
    fn new(reglages: CorrectorSettings, vocab_src: SharedVocab, events: EventSink, env: Environnement) -> Self {
        Self {
            systeme: env.systeme,
            reglages,
            env_materiel: Some(env.materiel),
            lanceur: env.lanceur,
            occupe: env.occupe,
            dossier_llama: env.dossier_llama,
            dossier_app: env.dossier_app,
            modeles: env.modeles,
            empreintes: env.empreintes,
            vram_libre: env.vram_libre,
            raccourci: env.raccourci,
            sains: Vec::new(),
            modele_refuse: None,
            plan: None,
            carte: None,
            serveur: None,
            actif: None,
            relance_faite: false,
            carte_refusee: false,
            sante: Sante::default(),
            dernier_usage: Instant::now(),
            bulle_modele: false,
            bulle_panne: false,
            bulle_vram: false,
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
        self.actif = None;
        if let Some(mut s) = self.serveur.take() {
            let pid = s.client.pid();
            s.client.arreter();
            info!(pid = ?pid, motif = pourquoi, "correcteur : serveur du modèle arrêté");
        }
    }

    fn plan(&mut self) -> &Plan {
        if self.plan.is_none() {
            let m = self.env_materiel.take().map(|f| f()).unwrap_or_default();
            let p = planifier(self.systeme, &self.reglages, &m, &self.dossier_llama, &self.modeles);
            self.carte = m.carte.as_ref().map(|c| c.nom.clone());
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

    /// Vocabulaire à jour (reconstruit quand l'instantané de l'appli change, ou quand le
    /// dictionnaire du poste, absent à la construction, s'ouvre enfin).
    fn vocab(&mut self) -> Arc<Vocab> {
        let snap = self.vocab_src.lock().map(|v| v.clone()).unwrap_or_default();
        match &self.vocab {
            Some((s, v)) if Arc::ptr_eq(s, &snap) && (v.a_un_dictionnaire() || crate::win::orthographe::francais().is_none()) => v.clone(),
            _ => {
                let v = Arc::new(vocab_du_poste(&snap));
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
        if let Some(s) = self.serveur.as_mut() {
            if s.vivant() {
                return Ok(());
            }
            // Mort en cours de session (pilote graphique réinitialisé, mémoire perdue, processus
            // tué) : vu à la requête suivante, relancé une fois ; s'il meurt de nouveau, passe
            // seule annoncée, nouvel essai après REESSAI.
            let pid = s.client.pid();
            warn!(pid = ?pid, "correcteur : llama-server s'est arrêté en cours de session");
            let actif = self.actif.clone().unwrap_or_else(|| plan.clone());
            self.arreter_serveur("arrêté de lui-même");
            if !self.relance_faite {
                self.relance_faite = true;
            } else if !self.renoncer_a_la_carte(&actif, "llama-server s'y arrête de lui-même") {
                self.bulle_panne = false;
                return Err(self.en_panne("llama-server arrêté de lui-même en cours de session, deux fois".into()));
            }
        }
        if let Some(r) = self.sante.en_panne(Instant::now()) {
            return Err(r.to_string());
        }
        let mut plan = self.plan_de_lancement(&plan)?;
        self.verifier_modele(&plan)?;
        let mut essai = self.demarrer(&plan);
        if let Err(e) = &essai
            && self.renoncer_a_la_carte(&plan, e)
        {
            plan = self.plan_de_lancement(&plan)?;
            self.verifier_modele(&plan)?;
            essai = self.demarrer(&plan);
        }
        let serveur = essai.map_err(|e| self.en_panne(e))?;
        self.sante.retablie();
        self.serveur = Some(serveur);
        self.actif = Some(plan);
        Ok(())
    }

    /// Lance le serveur et le chauffe.
    fn demarrer(&mut self, plan: &Plan) -> std::result::Result<Serveur, String> {
        let vocab = self.vocab();
        let debut = Instant::now();
        let mut serveur = self.lanceur.lancer(plan).map_err(|e| format!("lancement impossible : {e}"))?;
        let chargement = debut.elapsed();
        serveur.client.delai = DELAI_CHAUFFE;
        let chauffe = Instant::now();
        if let Err(e) = serveur.client.corriger_phrase_brut(PHRASE_CHAUFFE, &vocab) {
            serveur.client.arreter();
            return Err(format!("chauffe ratée : {e}"));
        }
        info!(
            palier = plan.palier.label(),
            pid = ?serveur.client.pid(),
            port = serveur.client.port(),
            chargement_ms = chargement.as_millis() as u64,
            chauffe_ms = chauffe.elapsed().as_millis() as u64,
            "correcteur : serveur du modèle prêt"
        );
        Ok(serveur)
    }

    /// Hors de Windows : la carte refuse le modèle, le fait planter ou va trop lentement ; la suite de la
    /// session se fait sur le processeur. Faux : le plan n'était pas sur la carte, ou rien n'est prêt pour
    /// le processeur.
    fn renoncer_a_la_carte(&mut self, plan: &Plan, raison: &str) -> bool {
        if self.systeme == Systeme::Windows || plan.ngl == 0 {
            return false;
        }
        let Some(cpu) = self.plan_processeur() else { return false };
        warn!(motif = raison, modele = %nom_du_modele(&cpu), "correcteur : carte graphique abandonnée, modèle sur le processeur");
        self.carte_refusee = true;
        self.relance_faite = false;
        self.bulle_carte(format!(
            "Correcteur : la carte graphique n'a pas pu faire tourner le modèle ; {} tourne sur le processeur (plus lent).",
            nom_du_modele(&cpu)
        ));
        true
    }

    /// Le modèle sur le processeur, si tout y est installé.
    fn plan_processeur(&self) -> Option<Plan> {
        let s = CorrectorSettings { materiel: CorrectorHardware::Cpu, ..self.reglages.clone() };
        let cpu = planifier(self.systeme, &s, &Materiel::default(), &self.dossier_llama, &self.modeles);
        let cpu = if cpu.modele.is_file() { Some(cpu) } else { plan_autre_modele(&cpu, &self.reglages) };
        cpu.filter(|c| c.exe.is_file() && c.modele.is_file())
    }

    /// Le modèle quitte la carte : dit une fois par session.
    fn bulle_carte(&mut self, texte: String) {
        if !std::mem::replace(&mut self.bulle_vram, true) {
            self.bulle(texte);
        }
    }

    /// Le plan à lancer : llama-server d'abord, puis le modèle du palier (ou l'autre modèle livré
    /// s'il est seul présent), une seule bulle pour ce qui manque ; sur la carte NVIDIA, la mémoire
    /// libre est mesurée ([`Boucle::selon_vram`]). Err : raison de la passe seule.
    fn plan_de_lancement(&mut self, plan: &Plan) -> std::result::Result<Plan, String> {
        if self.carte_refusee
            && let Some(cpu) = self.plan_processeur()
        {
            return Ok(cpu);
        }
        let mut p = plan.clone();
        if !p.modele.is_file()
            && let Some(autre) = plan_autre_modele(&p, &self.reglages)
        {
            info!(attendu = %nom_du_modele(plan), pris = %nom_du_modele(&autre), "correcteur : modèle du palier absent, l'autre modèle livré est pris");
            p = autre;
        }
        let exe_absent = !p.exe.is_file();
        let modele_absent = !p.modele.is_file();
        if exe_absent || modele_absent {
            if !self.bulle_modele {
                self.bulle_modele = true;
                warn!(exe = %p.exe.display(), exe_absent, modele = %p.modele.display(), modele_absent, "correcteur : installation incomplète, passe sans modèle seule");
                self.bulle(message_installation(&p, &self.dossier_app, self.raccourci, exe_absent, modele_absent));
            }
            return Err(if exe_absent { format!("llama-server absent ({})", p.exe.display()) } else { "modèle absent".into() });
        }
        if p.palier == Palier::Nvidia {
            p = self.selon_vram(p)?;
        }
        Ok(p)
    }

    /// Carte NVIDIA : le modèle n'y va que si sa mémoire libre, mesurée maintenant, suffit
    /// ([`besoin_vram_mio`]). Sinon, ou si elle est illisible, le petit modèle sur le processeur ;
    /// rien n'est jamais déchargé de la carte (Whisper, modèle de Freefall). Sans modèle pour le
    /// processeur : passe seule, nouvel essai (et nouvelle mesure) après REESSAI.
    fn selon_vram(&mut self, p: Plan) -> std::result::Result<Plan, String> {
        let besoin = besoin_vram_mio(&nom_du_modele(&p));
        let mut libre = (self.vram_libre)(self.carte.as_deref().unwrap_or(""));
        // Un résumé de réunion en cours sur la carte la rend : la correction passe devant.
        if libre.is_some_and(|l| l < besoin) && crate::meeting::redacteur::ceder_la_carte() {
            libre = (self.vram_libre)(self.carte.as_deref().unwrap_or(""));
        }
        if libre.is_some_and(|l| l >= besoin) {
            return Ok(p);
        }
        let constat = match libre {
            Some(l) => format!("mémoire de la carte occupée : {l} Mo libres, {besoin} Mo nécessaires"),
            None => "mémoire libre de la carte illisible".to_string(),
        };
        match self.plan_processeur() {
            Some(c) => {
                warn!(libre_mio = ?libre, besoin_mio = besoin, modele = %nom_du_modele(&c), "correcteur : carte trop occupée, modèle sur le processeur");
                self.bulle_carte(format!(
                    "Correcteur : {constat} ; {} tourne sur le processeur (plus lent), rien n'est retiré de la carte.",
                    nom_du_modele(&c)
                ));
                Ok(c)
            }
            None => Err(self.en_panne(format!("{constat}, et rien pour le processeur (llama-server CPU ou {MODELE_PETIT} absent)"))),
        }
    }

    /// Plan du serveur en marche, sinon celui du palier.
    fn plan_courant(&mut self) -> Plan {
        match &self.actif {
            Some(p) if self.serveur.is_some() => p.clone(),
            _ => self.plan().clone(),
        }
    }

    /// Taille et SHA-256 du modèle avant son premier chargement. Un modèle abîmé n'est pas chargé :
    /// une bulle par fichier refusé, et rien n'est recalculé tant qu'il n'a pas changé (nouveau
    /// téléchargement).
    fn verifier_modele(&mut self, plan: &Plan) -> std::result::Result<(), String> {
        if self.sains.contains(&plan.modele) {
            return Ok(());
        }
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
                self.bulle(message_modele_abime(plan, &self.dossier_app, &raison, self.raccourci));
                Err(format!("modèle abîmé ({raison})"))
            }
            issue => {
                info!(issue = ?issue, ms = debut.elapsed().as_millis() as u64, "correcteur : modèle vérifié");
                self.sains.push(plan.modele.clone());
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
        self.relance_faite = false;
        raison
    }

    fn corriger(&mut self, r: Requete) {
        let _en_cours = EnCours::commence();
        let debut = Instant::now();
        let vocab = self.vocab();
        let (moteur, passage) = if r.annulation.est_annulee() {
            (Moteur::PasseSeule("annulée".into()), None)
        } else {
            let moteur = match self.assurer_serveur() {
                Ok(()) => Moteur::Modele(self.plan_courant().palier),
                Err(raison) => Moteur::PasseSeule(raison),
            };
            let plan = self.plan_courant();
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
            en_echec: 0,
            annulee: true,
        });
        if self.serveur.is_some() {
            let mut trop_lent = false;
            // Une erreur (serveur qui ne répond plus, réponse illisible) compte comme un délai
            // dépassé : trois de suite coupent le modèle.
            for _ in 0..passage.hors_delai + passage.en_echec {
                trop_lent |= self.sante.phrase(true);
            }
            if passage.repondues > 0 && passage.hors_delai + passage.en_echec == 0 {
                self.sante.phrase(false);
            }
            if trop_lent {
                let actif = self.plan_courant();
                self.arreter_serveur("trop lent");
                let raison = format!("{LENTS_AVANT_REPLI} phrases de suite hors délai ou en erreur");
                if self.renoncer_a_la_carte(&actif, &raison) {
                    self.sante.retablie();
                } else {
                    self.en_panne(raison);
                }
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


#[cfg(all(test, windows))]
mod tests_sonde {
    use super::*;

    /// Relecture M6 : une sonde (`llama-server --list-devices`, nvidia-smi) tourne dans un job
    /// Windows KILL_ON_JOB_CLOSE (elle ne survit pas à Sooavoice), et une sonde muette est arrêtée
    /// au bout du délai.
    #[test]
    fn sonde_dans_le_job_et_bornee() {
        use std::os::windows::process::CommandExt;
        let systeme = PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot")).join("System32");
        let commande = |exe: &str, args: &[&str]| {
            let mut c = std::process::Command::new(systeme.join(exe));
            c.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).creation_flags(0x0800_0000);
            c
        };
        let mut dans_le_job = false;
        let out = sonder(commande("cmd.exe", &["/c", "echo sonde"]), Duration::from_secs(10), |j, c| dans_le_job = j.is_some_and(|j| j.contient(c))).expect("sonde lancée");
        assert!(dans_le_job, "sonde hors du job Windows");
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("sonde"));
        let t = Instant::now();
        assert!(sonder(commande("PING.EXE", &["-n", "30", "127.0.0.1"]), Duration::from_millis(300), |_, _| {}).is_none());
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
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

    // Sans autre précision, un essai porte sur Windows, où qu'il soit lancé.
    fn choisir_palier(force: CorrectorHardware, m: &Materiel) -> Palier {
        super::choisir_palier(Systeme::Windows, force, m)
    }

    fn planifier(s: &CorrectorSettings, m: &Materiel, llama: &Path, modeles: &Path) -> Plan {
        super::planifier(Systeme::Windows, s, m, llama, modeles)
    }

    #[test]
    fn llama_server_des_trois_systemes() {
        let l = Path::new("app").join("llama");
        let chemins = |s| [true, false].map(|carte| llama_server(s, &l, carte));
        assert_eq!(chemins(Systeme::Windows), [l.join("vulkan").join("llama-server.exe"), l.join("cpu").join("llama-server.exe")]);
        assert_eq!(chemins(Systeme::Linux), [l.join("vulkan").join("llama-server"), l.join("cpu").join("llama-server")]);
        // Mac : un seul programme.
        assert_eq!(chemins(Systeme::Mac), [l.join("llama-server"), l.join("llama-server")]);
        // Le nom est celui que ce système donne à ses programmes.
        assert_eq!(llama_server(Systeme::ICI, &l, false).file_name().unwrap(), crate::sys::processus::nom_exe("llama-server").as_str());
        let mut s = CorrectorSettings::default();
        assert_eq!(dossier_llama(&s, Path::new("app")), l);
        s.dossier_llama = " ailleurs ".into();
        assert_eq!(dossier_llama(&s, Path::new("app")), PathBuf::from("ailleurs"));
    }

    #[test]
    fn plan_sur_mac_et_linux() {
        use CorrectorHardware::*;
        let (l, m) = (Path::new("llama"), Path::new("modeles"));
        let m2 = carte("Apple M2", true);
        let plan = |systeme, materiel, c: &Materiel| super::planifier(systeme, &CorrectorSettings { materiel, ..Default::default() }, c, l, m);
        // Mac : Metal avec le petit modèle, sans rien demander.
        for materiel in [Auto, Gpu] {
            let p = plan(Systeme::Mac, materiel, &m2);
            assert_eq!((p.palier, p.ngl, p.exe, p.modele), (Palier::Carte, 99, l.join("llama-server"), m.join(MODELE_PETIT)));
            assert_eq!((p.peripherique, p.delai), (Peripherique::Aucun, DELAI_AUTRE));
        }
        // Processeur : le même programme, à qui Metal est interdit.
        for p in [plan(Systeme::Mac, Cpu, &m2), plan(Systeme::Mac, Auto, &Materiel::default())] {
            assert_eq!((p.palier, p.ngl, p.exe), (Palier::Processeur, 0, l.join("llama-server")));
            assert_eq!(p.peripherique, Peripherique::Force("none".into()));
        }
        assert_eq!(super::choisir_palier(Systeme::Mac, SansModele, &m2), Palier::SansModele);
        // Linux : les choix de Windows.
        let p = plan(Systeme::Linux, Auto, &carte("NVIDIA GeForce RTX 3060 (NVK GA106)", false));
        assert_eq!((p.palier, p.exe, p.modele), (Palier::Nvidia, l.join("vulkan").join("llama-server"), m.join(MODELE_GRAND)));
        let p = plan(Systeme::Linux, Auto, &carte("Intel(R) Graphics (ADL GT2)", true));
        assert_eq!((p.palier, p.exe, p.ngl), (Palier::Processeur, l.join("cpu").join("llama-server"), 0));
        assert_eq!(p.peripherique, Peripherique::Aucun);
        let p = plan(Systeme::Linux, Gpu, &carte("AMD Radeon 780M (RADV PHOENIX)", true));
        assert_eq!((p.palier, p.peripherique), (Palier::Carte, Peripherique::Nomme("AMD Radeon 780M (RADV PHOENIX)".into())));
        // Le nom de Mesa contient des parenthèses, comme les tailles qui le suivent.
        let liste = "Available devices:\n  Vulkan0: AMD Radeon 780M (RADV PHOENIX) (15995 MiB, 15227 MiB free)\n";
        assert_eq!(peripherique_nomme(liste, "AMD Radeon 780M (RADV PHOENIX)").as_deref(), Some("Vulkan0"));
    }

    /// Hors de Windows, aucun message ne parle de PowerShell, de .exe ni du menu Démarrer.
    #[test]
    fn messages_sans_windows() {
        let app = dossier_app("messages", true);
        for systeme in [Systeme::Linux, Systeme::Mac] {
            let plan = super::planifier(systeme, &CorrectorSettings::default(), &Materiel::default(), Path::new("l"), Path::new("modeles"));
            let messages = |app: &Path| {
                [message_modele_absent(&plan, app, true), message_installation(&plan, app, true, true, true), message_modele_abime(&plan, app, "x", true)]
            };
            let _ = std::fs::remove_file(app.join("sooavoice"));
            for m in messages(&app) {
                assert!(m.contains(MODELE_PETIT) && m.contains("dans modeles"), "{m}");
            }
            std::fs::write(app.join("sooavoice"), b"").unwrap();
            for m in messages(&app) {
                assert!(m.contains("1,3 Go") && m.contains(&format!("\"{}\" modeles", app.join("sooavoice").display())), "{m}");
                for mot in ["powershell", ".ps1", ".exe", "menu Démarrer", "installateur", "Windows"] {
                    assert!(!m.contains(mot), "{mot} : {m}");
                }
            }
        }
        let _ = std::fs::remove_dir_all(&app);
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
        let absolu = if cfg!(windows) { r"D:\modeles\x.gguf" } else { "/modeles/x.gguf" };
        let s = CorrectorSettings { modele: absolu.into(), ..Default::default() };
        assert_eq!(planifier(&s, &Materiel::default(), llama, modeles).modele, PathBuf::from(absolu));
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

    /// Dossier d'appli de test, avec ou sans scripts\fetch-models.ps1.
    fn dossier_app(nom: &str, avec_script: bool) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sooavoice-test-app-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("scripts")).unwrap();
        if avec_script {
            std::fs::write(d.join("scripts").join("fetch-models.ps1"), b"").unwrap();
        }
        d
    }

    #[test]
    fn bulle_du_modele_absent() {
        let plan = planifier(&CorrectorSettings::default(), &Materiel::default(), Path::new("l"), Path::new(r"C:\M"));
        let app = dossier_app("absent-script", true);
        let m = message_modele_absent(&plan, &app, true);
        assert!(m.contains(MODELE_PETIT) && m.contains("1,3 Go") && m.contains("-Correcteur 2B"), "{m}");
        assert!(m.contains(&app.join("scripts").join("fetch-models.ps1").display().to_string()), "{m}");
        assert!(m.contains("-CorrecteurSeul") && m.contains("Sooavoice - télécharger le correcteur"), "{m}");
        // Sans raccourci du menu Démarrer (copie par install.ps1) : il n'est pas cité.
        let m = message_modele_absent(&plan, &app, false);
        assert!(m.contains("-Correcteur 2B") && !m.contains("menu Démarrer"), "{m}");
        // Ni raccourci ni script : seulement où placer le fichier, aucune commande qui n'existe pas.
        let nu = dossier_app("absent-nu", false);
        let m = message_modele_absent(&plan, &nu, false);
        assert!(!m.contains("fetch-models") && !m.contains("menu Démarrer") && m.contains(r"C:\M") && m.contains(MODELE_PETIT), "{m}");
        let s = CorrectorSettings { modele: "perso.gguf".into(), ..Default::default() };
        let m = message_modele_absent(&planifier(&s, &Materiel::default(), Path::new("l"), Path::new(r"C:\M")), Path::new("a"), true);
        assert!(m.contains("perso.gguf") && m.contains(r"C:\M"), "{m}");
        // llama-server absent : dit d'abord, dans la même bulle que le modèle s'il manque aussi.
        let m = message_installation(&plan, &app, false, true, true);
        assert!(m.contains("llama-server absent") && m.contains("llama\\vulkan") && m.contains(MODELE_PETIT) && m.contains("-Correcteur 2B"), "{m}");
        let m = message_installation(&plan, &app, false, true, false);
        assert!(m.contains("llama-server absent") && !m.contains(MODELE_PETIT), "{m}");
        let _ = std::fs::remove_dir_all(&app);
        let _ = std::fs::remove_dir_all(&nu);
    }

    #[test]
    fn autre_modele_livre_accepte() {
        let d = dossier_app("autre-modele", false);
        let s = CorrectorSettings::default();
        // Carte NVIDIA, seul le 2B est là (raccourci « auto » ou choix manuel) : il est pris.
        let p = planifier(&s, &carte("NVIDIA GeForce RTX 4060", false), Path::new("l"), &d);
        assert_eq!(plan_autre_modele(&p, &s), None, "rien de présent");
        std::fs::write(d.join(MODELE_PETIT), b"x").unwrap();
        let a = plan_autre_modele(&p, &s).expect("2B pris");
        assert_eq!((a.modele, a.palier, a.ngl), (d.join(MODELE_PETIT), Palier::Nvidia, 99));
        // Processeur (réglage « cpu » sur une NVIDIA), seul le 4B est là : il est pris.
        let s_cpu = CorrectorSettings { materiel: CorrectorHardware::Cpu, ..Default::default() };
        std::fs::remove_file(d.join(MODELE_PETIT)).unwrap();
        std::fs::write(d.join(MODELE_GRAND), b"x").unwrap();
        let p = planifier(&s_cpu, &carte("NVIDIA GeForce RTX 4060", false), Path::new("l"), &d);
        let a = plan_autre_modele(&p, &s_cpu).expect("4B pris");
        assert_eq!((a.modele, a.ngl, a.delai), (d.join(MODELE_GRAND), 0, DELAI_AUTRE));
        // Modèle choisi par le réglage : jamais remplacé.
        let s_perso = CorrectorSettings { modele: MODELE_PETIT.into(), ..Default::default() };
        let p = planifier(&s_perso, &Materiel::default(), Path::new("l"), &d);
        assert_eq!(plan_autre_modele(&p, &s_perso), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn memoire_libre_de_la_carte() {
        let sortie = "NVIDIA GeForce RTX 5070 Ti, 4351\nNVIDIA RTX A2000, 6000\n";
        assert_eq!(vram_dans(sortie, "NVIDIA GeForce RTX 5070 Ti"), Some(4351));
        assert_eq!(vram_dans(sortie, "RTX A2000"), Some(6000));
        assert_eq!(vram_dans(sortie, "AMD"), None, "deux cartes, aucune de ce nom");
        assert_eq!(vram_dans("NVIDIA GeForce RTX 4060, 7000\r\n", ""), Some(7000), "une seule carte");
        assert_eq!(vram_dans("", "x"), None);
        assert_eq!(vram_dans("NVIDIA-SMI has failed", "x"), None);
        // Besoin : la mesure du dépôt plus la marge ; un 35B qui laisse 4,3 Go ne laisse pas la place au 4B.
        assert_eq!(besoin_vram_mio(MODELE_GRAND), 3584 + MARGE_VRAM_MIO);
        assert!(besoin_vram_mio(MODELE_PETIT) < besoin_vram_mio(MODELE_GRAND));
        assert!(4351 < besoin_vram_mio(MODELE_GRAND));
    }

    #[test]
    fn vocabulaire_construit_sur_l_instantane() {
        let snap = VocabSnapshot {
            prompt: String::new(),
            words: vec!["Sooavoice".into(), "Claude Code".into()],
            personnels: 0,
            replacements: vec![Replacement { from: "soit voice".into(), to: "Sooavoice".into() }],
        };
        let v = vocab_depuis(&snap);
        assert!(v.contient("Claude Code") && v.contient("Sooavoice"));
        assert_eq!(corr::passe("j'utilise soit voice tous les jours", &v), "j'utilise Sooavoice tous les jours");
        assert!(vocab_depuis(&VocabSnapshot::default()).est_vide());
        // Troisième relecture : plus aucun à-peu-près, ni vers « Claude Code » de base ni ajouté par
        // l'utilisateur (en tête de la liste) ; seule une paire exacte le fait.
        assert_eq!(corr::passe("j'utilise cloude code", &v), "j'utilise cloude code");
        let perso = VocabSnapshot { personnels: 1, words: vec!["Claude Code".into(), "Sooavoice".into()], ..snap.clone() };
        assert_eq!(corr::passe("j'utilise cloude code", &vocab_depuis(&perso)), "j'utilise cloude code");
        // Une paire ajoutée par l'utilisateur rend sa bonne forme à lui, et s'applique exactement.
        let paire = VocabSnapshot { replacements: vec![Replacement { from: "klod code".into(), to: "Claude Code".into() }], ..snap.clone() };
        assert_eq!(corr::passe("j'utilise cloude code", &vocab_depuis(&paire)), "j'utilise cloude code");
        assert_eq!(corr::passe("j'utilise klod code", &vocab_depuis(&paire)), "j'utilise Claude Code");
        // Une paire de la table de base (copiée dans remplacements.tsv) reste de base, mais exacte.
        let base = VocabSnapshot { replacements: vec![Replacement { from: "clode code".into(), to: "Claude Code".into() }], ..snap.clone() };
        assert_eq!(corr::passe("j'utilise cloude code", &vocab_depuis(&base)), "j'utilise cloude code");
        assert_eq!(corr::passe("j'utilise clode code", &vocab_depuis(&base)), "j'utilise Claude Code");
        // Contre-relecture A1 : une paire de base faite de vrais mots n'est jamais reprise, même
        // copiée dans remplacements.tsv ; une paire de casse seule suit les règles de la casse.
        let vrais = VocabSnapshot {
            replacements: vec![
                Replacement { from: "soit voix".into(), to: "Sooavoice".into() },
                Replacement { from: "IA acte".into(), to: "AI Act".into() },
                Replacement { from: "claude code".into(), to: "Claude Code".into() },
            ],
            words: vec!["Sooavoice".into(), "AI Act".into(), "Claude Code".into()],
            ..snap.clone()
        };
        for p in ["Il choisit soit voix soit texte.", "Cette IA acte la décision.", "Claude code sans relâche.", "Pendant que Claude code, je lis."] {
            assert_eq!(corr::passe(p, &vocab_depuis(&vrais)), p);
        }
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
        // Hésitation retirée en tête : le mot suivant ne prend pas la minuscule de « euh ».
        assert_eq!(garder_minuscule_initiale("euh, Eric vient demain.", "Eric vient demain."), "Eric vient demain.");
        assert_eq!(garder_minuscule_initiale("hum, HTML", "HTML"), "HTML");
        assert_eq!(garder_minuscule_initiale("heu, Hugo", "Hugo"), "Hugo");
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
        // Au milieu d'une phrase, hésitation retirée en tête : le nom garde sa majuscule, et ce qui
        // est rendu a été accepté tel quel par le gardien.
        let p = passer("euh, Eric vient demain.", true, &v, Some(&mut c), Duration::from_secs(4), &a, None);
        let f = &p.phrases[0].finale;
        assert!(f.starts_with("Eric"), "{f}");
        assert!(accepte_tel_quel("euh, Eric vient demain.", f, &v) || f == "euh, Eric vient demain.", "{f}");
    }

    // ------------------------------------------------------------ service complet

    /// Lanceur factice : un point d'accès existant, ou une erreur ; compte les lancements.
    struct FauxLanceur {
        addr: Option<String>,
        lancements: Arc<AtomicU64>,
        /// Plans reçus, dans l'ordre.
        plans: Arc<Mutex<Vec<Plan>>>,
        /// Levé par le test : le serveur lancé « meurt » (baissé à chaque lancement).
        mort: Arc<AtomicBool>,
        refuse_la_carte: bool,
    }

    impl Lanceur for FauxLanceur {
        fn lancer(&mut self, plan: &Plan) -> std::result::Result<Serveur, String> {
            self.lancements.fetch_add(1, Ordering::SeqCst);
            self.plans.lock().unwrap().push(plan.clone());
            if self.refuse_la_carte && plan.ngl > 0 {
                return Err("pas de Metal".into());
            }
            match &self.addr {
                Some(a) => {
                    self.mort.store(false, Ordering::SeqCst);
                    Ok(Serveur { mort: Some(self.mort.clone()), ..Serveur::distant(client(a)) })
                }
                None => Err("llama-server absent".into()),
            }
        }
    }

    struct Banc {
        service: CorrectService,
        events: Receiver<AppEvent>,
        lancements: Arc<AtomicU64>,
        plans: Arc<Mutex<Vec<Plan>>>,
        mort: Arc<AtomicBool>,
        dossier: PathBuf,
    }

    /// Ce qui change d'un banc à l'autre en plus des réglages.
    struct Options {
        materiel: Materiel,
        vram: Option<u64>,
        /// llama-server (factice) posé dans llama\cpu et llama\vulkan.
        llama: bool,
        systeme: Systeme,
        /// Le serveur ne démarre pas sur la carte.
        refuse_la_carte: bool,
    }

    impl Default for Options {
        fn default() -> Self {
            // Les essais du Mac le demandent : ailleurs, une carte NVIDIA garde son sens.
            let systeme = if Systeme::ICI == Systeme::Mac { Systeme::Linux } else { Systeme::ICI };
            Self { materiel: Materiel::default(), vram: None, llama: true, systeme, refuse_la_carte: false }
        }
    }

    /// Extrait du message qui dit comment télécharger le petit modèle.
    const TELECHARGER_LE_2B: &str = if cfg!(windows) { "-Correcteur 2B" } else { "sooavoice\" modeles" };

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
        banc_options(nom, addr, avec_modele.then_some(MODELE_PETIT), reglages, empreintes, Options::default())
    }

    fn banc_options(
        nom: &str,
        addr: Option<String>,
        modele: Option<&str>,
        reglages: CorrectorSettings,
        empreintes: Box<dyn Fn(&str) -> Option<Empreinte> + Send>,
        o: Options,
    ) -> Banc {
        let dossier = std::env::temp_dir().join(format!("sooavoice-test-correct-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dossier);
        std::fs::create_dir_all(dossier.join("scripts")).unwrap();
        std::fs::write(dossier.join("scripts").join("fetch-models.ps1"), b"").unwrap();
        std::fs::write(dossier.join("sooavoice"), b"").unwrap();
        if let Some(m) = modele {
            std::fs::write(dossier.join(m), b"faux").unwrap();
        }
        if o.llama {
            for sur_carte in [false, true] {
                let exe = llama_server(o.systeme, &dossier.join("llama"), sur_carte);
                std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
                std::fs::write(exe, b"").unwrap();
            }
        }
        let lancements = Arc::new(AtomicU64::new(0));
        let plans = Arc::new(Mutex::new(Vec::new()));
        let mort = Arc::new(AtomicBool::new(false));
        let (materiel, vram) = (o.materiel, o.vram);
        let env = Environnement {
            systeme: o.systeme,
            materiel: Box::new(move || materiel),
            lanceur: Box::new(FauxLanceur { addr, lancements: lancements.clone(), plans: plans.clone(), mort: mort.clone(), refuse_la_carte: o.refuse_la_carte }),
            occupe: Arc::new(|| false),
            dossier_llama: dossier.join("llama"),
            dossier_app: dossier.clone(),
            modeles: dossier.clone(),
            empreintes,
            vram_libre: Box::new(move |_| vram),
            raccourci: false,
        };
        let (tx, events) = crossbeam_channel::unbounded();
        let vocab: SharedVocab = Arc::new(Mutex::new(Arc::new(VocabSnapshot::default())));
        let service = CorrectService::spawn_avec(reglages, vocab, EventSink::detached(tx), env).unwrap();
        Banc { service, events, lancements, plans, mort, dossier }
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
        assert!(matches!(&bulles[0], AppEvent::Notify { text, .. } if text.contains(TELECHARGER_LE_2B)));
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
        assert!(matches!(&bulles[0], AppEvent::Notify { text, .. } if text.contains("abîmé") && text.contains(TELECHARGER_LE_2B)));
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
        let app = dossier_app("abime", true);
        let m = message_modele_abime(&plan, &app, "SHA-256 incorrect", false);
        assert!(m.contains("abîmé") && m.contains("SHA-256 incorrect") && m.contains("1,3 Go"), "{m}");
        assert!(m.contains(&app.join("scripts").join("fetch-models.ps1").display().to_string()) && m.contains("-Correcteur 2B -CorrecteurSeul"), "{m}");
        let s = CorrectorSettings { modele: "perso.gguf".into(), ..Default::default() };
        let m = message_modele_abime(&planifier(&s, &Materiel::default(), Path::new("l"), Path::new(r"C:\M")), Path::new("a"), "x", true);
        assert!(m.contains("perso.gguf") && !m.contains("fetch-models"), "{m}");
        let _ = std::fs::remove_dir_all(&app);
    }

    /// llama-server mort en cours de session : vu à la requête suivante, relancé une fois ; mort
    /// de nouveau, passe seule annoncée par une bulle.
    #[test]
    fn service_serveur_mort_relance_une_fois() {
        let (addr, _) = faux_serveur(modele_factice);
        let b = banc("mort", Some(addr), true);
        let h = b.service.handle();
        let r = demander(&h, "les fichiers sont prets");
        assert_eq!((r.moteur.clone(), b.lancements.load(Ordering::SeqCst)), (Moteur::Modele(Palier::Processeur), 1));
        b.mort.store(true, Ordering::SeqCst);
        let r = demander(&h, "les fichiers sont prets");
        assert_eq!(r.moteur, Moteur::Modele(Palier::Processeur), "relancé");
        assert_eq!((r.acceptees(), b.lancements.load(Ordering::SeqCst)), (1, 2));
        assert!(b.events.try_iter().next().is_none(), "relance silencieuse");
        b.mort.store(true, Ordering::SeqCst);
        let r = demander(&h, "les fichiers sont prets");
        assert!(matches!(&r.moteur, Moteur::PasseSeule(m) if m.contains("arrêté")), "{:?}", r.moteur);
        assert_eq!(b.lancements.load(Ordering::SeqCst), 2, "pas de troisième lancement avant {REESSAI:?}");
        let bulles: Vec<_> = b.events.try_iter().collect();
        assert!(matches!(&bulles[..], [AppEvent::Notify { text, .. }] if text.contains("indisponible")), "{} bulles", bulles.len());
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);
    }

    /// Serveur qui ferme la connexion sans répondre : chaque phrase est comptée en erreur (le
    /// service la compte comme un délai dépassé), la phrase reste telle quelle.
    #[test]
    fn passage_compte_les_erreurs() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}/v1", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in l.incoming() {
                drop(c);
            }
        });
        let mut c = client(&addr);
        let g = Arc::new(AtomicU64::new(0));
        let p = passer("les fichiers sont prets. il vient", false, &Vocab::vide(), Some(&mut c), Duration::from_secs(3), &Annulation::new(&g), None);
        assert_eq!((p.en_echec, p.repondues, p.hors_delai), (2, 0, 0));
        assert!(p.phrases.iter().all(|x| matches!(x.issue, Issue::Erreur(_)) && x.finale == x.source));
    }

    /// Carte NVIDIA trop occupée (modèle de Freefall chargé) : le 2B sur le processeur, une bulle,
    /// rien de lancé sur la carte ; mémoire suffisante : le 4B sur la carte.
    #[test]
    fn service_carte_occupee_processeur() {
        let (addr, _) = faux_serveur(modele_factice);
        let rtx = || carte("NVIDIA GeForce RTX 5070 Ti", false);
        let o = Options { materiel: rtx(), vram: Some(4351), ..Options::default() };
        let b = banc_options("vram", Some(addr.clone()), Some(MODELE_GRAND), CorrectorSettings::default(), Box::new(|_| None), o);
        std::fs::write(b.dossier.join(MODELE_PETIT), b"faux").unwrap();
        let r = demander(&b.service.handle(), "les fichiers sont prets");
        assert_eq!(r.moteur, Moteur::Modele(Palier::Processeur));
        let plans = b.plans.lock().unwrap().clone();
        assert_eq!(plans.len(), 1);
        assert_eq!((plans[0].ngl, plans[0].modele.clone(), plans[0].delai), (0, b.dossier.join(MODELE_PETIT), DELAI_AUTRE));
        let cpu = Path::new("cpu").join(if cfg!(windows) { "llama-server.exe" } else { "llama-server" });
        assert!(plans[0].exe.ends_with(cpu), "{:?}", plans[0].exe);
        let bulles: Vec<_> = b.events.try_iter().collect();
        assert!(matches!(&bulles[..], [AppEvent::Notify { text, .. }] if text.contains("4351 Mo libres")), "{} bulles", bulles.len());
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);
        // Mémoire illisible, seul le 4B est là : rien sur la carte, le 4B sur le processeur.
        let o = Options { materiel: rtx(), vram: None, ..Options::default() };
        let b = banc_options("vram-nu", Some(addr.clone()), Some(MODELE_GRAND), CorrectorSettings::default(), Box::new(|_| None), o);
        let r = demander(&b.service.handle(), "les fichiers sont prets");
        assert_eq!(r.moteur, Moteur::Modele(Palier::Processeur));
        let p = b.plans.lock().unwrap()[0].clone();
        assert_eq!((p.ngl, p.modele), (0, b.dossier.join(MODELE_GRAND)));
        assert!(matches!(&b.events.try_iter().collect::<Vec<_>>()[..], [AppEvent::Notify { text, .. }] if text.contains("illisible")));
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);
        // Mémoire insuffisante et rien pour le processeur (llama-server CPU absent) : passe seule.
        let o = Options { materiel: rtx(), vram: Some(100), ..Options::default() };
        let b = banc_options("vram-rien", Some(addr.clone()), Some(MODELE_GRAND), CorrectorSettings::default(), Box::new(|_| None), o);
        std::fs::remove_file(llama_server(Options::default().systeme, &b.dossier.join("llama"), false)).unwrap();
        let r = demander(&b.service.handle(), "je je pense");
        assert!(matches!(&r.moteur, Moteur::PasseSeule(m) if m.contains("100 Mo libres")), "{:?}", r.moteur);
        assert_eq!(b.lancements.load(Ordering::SeqCst), 0);
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);
        // Assez de place : le 4B sur la carte.
        let o = Options { materiel: rtx(), vram: Some(12_000), ..Options::default() };
        let b = banc_options("vram-ok", Some(addr), Some(MODELE_GRAND), CorrectorSettings::default(), Box::new(|_| None), o);
        let r = demander(&b.service.handle(), "les fichiers sont prets");
        assert_eq!(r.moteur, Moteur::Modele(Palier::Nvidia));
        let p = b.plans.lock().unwrap()[0].clone();
        assert_eq!((p.ngl, p.modele), (99, b.dossier.join(MODELE_GRAND)));
        assert!(b.events.try_iter().next().is_none());
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);
    }

    /// Mac : Metal sans mesurer sa mémoire. Il refuse : le processeur, dit une fois, et pour toute la session.
    #[test]
    fn service_mac_metal_puis_processeur() {
        let (addr, _) = faux_serveur(modele_factice);
        let banc_mac = |nom: &str, refuse_la_carte| {
            let o = Options { materiel: carte("Apple M2", true), systeme: Systeme::Mac, refuse_la_carte, ..Options::default() };
            banc_options(nom, Some(addr.clone()), Some(MODELE_PETIT), CorrectorSettings::default(), Box::new(|_| None), o)
        };
        let b = banc_mac("mac", false);
        assert_eq!(demander(&b.service.handle(), "les fichiers sont prets").moteur, Moteur::Modele(Palier::Carte));
        assert!(b.events.try_iter().next().is_none());
        // Mort deux fois sur la carte : le processeur, qui a lui aussi droit à une relance.
        for palier in [Palier::Carte, Palier::Processeur, Palier::Processeur] {
            b.mort.store(true, Ordering::SeqCst);
            assert_eq!(demander(&b.service.handle(), "les fichiers sont prets").moteur, Moteur::Modele(palier));
        }
        assert_eq!(b.plans.lock().unwrap().iter().map(|p| p.ngl).collect::<Vec<_>>(), [99, 99, 0, 0]);
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);

        let b = banc_mac("mac-refus", true);
        let h = b.service.handle();
        let r = demander(&h, "les fichiers sont prets");
        assert_eq!((r.moteur.clone(), r.acceptees()), (Moteur::Modele(Palier::Processeur), 1));
        b.mort.store(true, Ordering::SeqCst);
        assert_eq!(demander(&h, "les fichiers sont prets").moteur, Moteur::Modele(Palier::Processeur));
        let plans = b.plans.lock().unwrap().clone();
        assert_eq!(plans.iter().map(|p| p.ngl).collect::<Vec<_>>(), [99, 0, 0], "la carte n'est essayée qu'une fois");
        assert!(plans.iter().all(|p| p.exe == b.dossier.join("llama").join("llama-server")));
        let bulles: Vec<_> = b.events.try_iter().collect();
        assert!(matches!(&bulles[..], [AppEvent::Notify { text, .. }] if text.contains("processeur")), "{} bulles", bulles.len());
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);
    }

    /// Une carte qui refuse le modèle : processeur sous Linux ; sous Windows, passe seule comme toujours.
    #[test]
    fn service_carte_en_echec() {
        let (addr, _) = faux_serveur(modele_factice);
        for (systeme, ngl) in [(Systeme::Linux, vec![99, 0]), (Systeme::Windows, vec![99])] {
            let o = Options { materiel: carte("NVIDIA GeForce RTX 4060", false), vram: Some(12_000), systeme, refuse_la_carte: true, ..Options::default() };
            let b = banc_options(&format!("echec-{systeme:?}"), Some(addr.clone()), Some(MODELE_PETIT), CorrectorSettings::default(), Box::new(|_| None), o);
            let r = demander(&b.service.handle(), "les fichiers sont prets");
            assert_eq!(matches!(r.moteur, Moteur::Modele(Palier::Processeur)), systeme == Systeme::Linux, "{:?}", r.moteur);
            assert_eq!(b.plans.lock().unwrap().iter().map(|p| p.ngl).collect::<Vec<_>>(), ngl);
            assert_eq!(b.events.try_iter().count(), 1, "une seule bulle");
            b.service.shutdown();
            let _ = std::fs::remove_dir_all(&b.dossier);
        }
    }

    /// llama-server absent : dit avant le modèle, dans une seule bulle, sans rien lancer.
    #[test]
    fn service_llama_absent_une_bulle() {
        let o = Options { llama: false, ..Options::default() };
        let b = banc_options("sans-llama", Some("http://127.0.0.1:9/v1".into()), None, CorrectorSettings::default(), Box::new(|_| None), o);
        let h = b.service.handle();
        let r = demander(&h, "je je pense");
        assert!(matches!(&r.moteur, Moteur::PasseSeule(m) if m.contains("llama-server absent")), "{:?}", r.moteur);
        let _ = demander(&h, "oui");
        let bulles: Vec<_> = b.events.try_iter().collect();
        assert!(
            matches!(&bulles[..], [AppEvent::Notify { text, .. }] if text.contains("llama-server absent") && text.contains(MODELE_PETIT)),
            "{} bulles",
            bulles.len()
        );
        assert_eq!(b.lancements.load(Ordering::SeqCst), 0);
        b.service.shutdown();
        let _ = std::fs::remove_dir_all(&b.dossier);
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

    /// Essai réel du service entier : sonde de la carte, choix, vérification du modèle, llama-server livré, puis
    /// deux corrections. `SOOAVOICE_ESSAI_LLAMA` : dossier `llama` ; modèles : ceux de l'application.
    #[test]
    #[ignore = "nécessite llama-server et le petit modèle"]
    fn essai_reel_du_service() {
        let dossier_llama = std::env::var("SOOAVOICE_ESSAI_LLAMA").expect("SOOAVOICE_ESSAI_LLAMA");
        let reglages = CorrectorSettings { dossier_llama, delai_ms: 20_000, ..Default::default() };
        let (tx, events) = crossbeam_channel::unbounded();
        let vocab: SharedVocab = Arc::new(Mutex::new(Arc::new(VocabSnapshot::default())));
        let service = CorrectService::spawn(reglages, vocab, EventSink::detached(tx)).unwrap();
        let h = service.handle();
        for (texte, attendu) in [
            ("les document sont prets pour demain", "Les documents sont prêts pour demain"),
            // Le reste dépend de l'avis du gardien : seule la passe est sûre.
            ("euh je je pense que oui", "je pense que oui"),
        ] {
            let (tx, rx) = crossbeam_channel::bounded(1);
            h.corriger(texte.into(), false, None, move |r| {
                let _ = tx.send(r);
            });
            let r = rx.recv_timeout(Duration::from_secs(180)).expect("réponse");
            println!("{:?} en {:?} : {texte:?} -> {:?} {:?}", r.moteur, r.duree, r.texte, r.phrases.iter().map(|p| &p.issue).collect::<Vec<_>>());
            let bulles: Vec<_> = events.try_iter().filter_map(|e| if let AppEvent::Notify { text, .. } = e { Some(text) } else { None }).collect();
            assert!(matches!(r.moteur, Moteur::Modele(_)), "{:?} {bulles:?}", r.moteur);
            assert_eq!(r.erreurs(), 0, "le modèle a répondu");
            assert_eq!(r.texte.trim_end_matches('.').to_lowercase(), attendu.to_lowercase());
        }
        service.shutdown();
    }

    /// Essai réel : llama-server CPU et Qwen3.5-2B de %USERPROFILE%\dev\correcteur-modeles, trois
    /// phrases inventées, serveur arrêté à la fin (vérifié par son PID). Hors de Windows : `llama-server` de
    /// `SOOAVOICE_ESSAI_LLAMA`, modèle de l'application.
    /// \`cargo test --release --bin sooavoice correct::tests::essai_reel -- --ignored --nocapture\`
    #[test]
    #[ignore]
    fn essai_reel_llama_cpu() {
        let (exe, modeles) = if cfg!(windows) {
            let base = PathBuf::from(std::env::var("USERPROFILE").unwrap()).join(r"dev\correcteur-modeles");
            (base.join(r"llama-cpu\llama-server.exe"), base)
        } else {
            let llama = PathBuf::from(std::env::var("SOOAVOICE_ESSAI_LLAMA").expect("SOOAVOICE_ESSAI_LLAMA"));
            (llama_server(Systeme::ICI, &llama, false), crate::engine::models_dir())
        };
        let plan = Plan {
            systeme: Systeme::ICI,
            palier: Palier::Processeur,
            exe,
            modele: modeles.join(MODELE_PETIT),
            ngl: 0,
            peripherique: Peripherique::Aucun,
            delai: DELAI_AUTRE,
        };
        let journal = std::env::temp_dir().join(format!("sooavoice-essai-correcteur-{}.log", std::process::id()));
        let debut = Instant::now();
        let mut s = LanceurLlama { journal: Some(journal.clone()), contexte: 0, discret: false }.lancer(&plan).expect("lancement");
        let pid = s.client.pid().expect("pid");
        println!("serveur prêt en {:?} (pid {pid})", debut.elapsed());
        let snap = VocabSnapshot {
            prompt: String::new(),
            words: vec!["Sooavoice".into(), "Claude Code".into()],
            personnels: 0,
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
        if cfg!(windows) {
            let out = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().unwrap();
            let liste = String::from_utf8_lossy(&out.stdout);
            assert!(!liste.contains("llama-server"), "serveur encore vivant : {liste}");
        } else {
            assert!(!crate::sys::processus::vivant(pid), "serveur encore vivant");
        }
        // Le journal du serveur ne contient pas le texte des phrases.
        let j = std::fs::read_to_string(&journal).unwrap_or_default();
        assert!(!j.contains("dossier que tu") && !j.contains("réunion"), "texte dicté dans le journal");
        let _ = std::fs::remove_file(&journal);
    }
}

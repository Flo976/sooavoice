//! Mode pilote : chaque phrase est un ORDRE exécuté sur l'écran au lieu d'être tapée
//! (docs/superpowers/specs/2026-12-17-mode-pilote-design.md).
//!
//! Le thread `sv-pilote` reçoit les phrases marquées « pilote » à la capture (`Transcript::pilot`)
//! et, dans l'ordre :
//! 1. mots de contrôle malgaches prononcés seuls (`voicecmd::PilotWords`) : « Ajanony » arrête la
//!    tâche en cours, « Eny » / « Tsia » répondent oui / non à la confirmation demandée ;
//! 2. une tâche Freefall tourne : toute autre phrase est ignorée, avec une bulle (Sooavoice
//!    n'injecte RIEN pendant une tâche : Freefall prendrait ces frappes pour l'utilisateur) ;
//! 3. mot-clé en tête (« Claude, … », « ChatGPT, … ») : demande déléguée (`delegate`) ; pendant
//!    une tâche Freefall, la tâche est arrêtée d'abord et la demande part à sa fin ;
//! 4. rangement des fenêtres et onglets (`arrange` : « range l'écran », « mets X et Y côte à
//!    côte », « va sur l'onglet X », « annule le rangement ») : tout de suite, sans modèle ;
//! 5. ordre simple (`quick`) : exécuté tout de suite, sans modèle ;
//! 6. sinon : tâche Freefall (`freefall`), après vérification du modèle local (`magnitude`).
//!    Avec `cerveau = "claude"`, une tâche non finie passe à la conversation Claude (`relay`).
//!
//! Hors du mode pilote (`Msg::SetActive`, envoyé dans l'ordre des phrases), une phrase arrivée en
//! retard (la dernière, transcrite après la sortie) ne lance rien : seuls les mots de contrôle
//! restent acceptés. Une phrase coupée de force (trop longue) ne lance rien non plus : l'ordre
//! serait tronqué.
//!
//! Une seule tâche à la fois. Arrêt : Échap deux fois (le « kill switch » de Freefall, qui relâche
//! les touches tenues), puis fin forcée du processus après `stop_grace_s` ; après une fin forcée,
//! Sooavoice relâche lui-même Ctrl, Alt, Maj, Windows et les boutons de la souris restés enfoncés
//! (Freefall n'a pas pu le faire). Freefall tourne dans un job Windows : il meurt avec Sooavoice.
//! Une panique du thread ne laisse ni Freefall seul ni la dictée bloquée (`task_active`).

pub mod arrange;
pub mod canal;
pub mod chatgpt;
pub mod claude;
pub mod confirm;
pub mod delegate;
pub mod freefall;
pub mod kb;
pub mod magnitude;
pub mod outils;
pub mod parole;
pub mod quick;
pub mod verrou;
pub mod verrou_hook;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender, unbounded};
use tracing::{debug, error, info, warn};

use crate::types::{AppEvent, BackendKind, EventSink, HistoryEntry, PilotBrain, PilotEvent, PilotPhase, PilotSettings, ToastKind};
use crate::voicecmd::{PilotControl, PilotWords};
use confirm::{Foreground, Policy};

/// Attente maximale d'une réponse à la voix (Freefall abandonne la question au bout de 60 s).
const MAX_CONFIRM_WAIT_S: u32 = 55;
/// Délai avant la seconde lecture de la fenêtre au premier plan (confirmation d'office).
const FOREGROUND_SETTLE: Duration = Duration::from_millis(150);
use freefall::{FfLine, FfResult, RunMsg, Running};
use outils::souris::capture;
use quick::QuickCommand;

/// Pas de la boucle du thread pendant une tâche (délais de confirmation, d'arrêt, fin du
/// processus). Sans tâche, le thread dort jusqu'au prochain message ou à la prochaine
/// vérification du modèle.
const TICK: Duration = Duration::from_millis(100);
/// Attente sans rien à surveiller (ni tâche, ni vérification prévue).
const IDLE_WAIT: Duration = Duration::from_secs(3600);
/// En mode pilote, sans tâche : nouvelle vérification du modèle (l'icône suit Magnitude).
const RECHECK_EVERY: Duration = if cfg!(test) { Duration::from_secs(2) } else { Duration::from_secs(20) };
/// Un « Eny » dont la parole s'est terminée avant la question (plus cette marge) répondait à une
/// question précédente (dit deux fois, transcrit en retard) : ignoré.
pub const YES_AFTER_QUESTION: Duration = Duration::from_millis(250);
/// Paniques du thread rattrapées au plus (au-delà, le thread s'arrête).
const MAX_PANICS: u32 = 5;
/// Relance de la tâche planifiée du modèle : au plus une fois par période.
const RESTART_EVERY: Duration = Duration::from_secs(120);
/// Préchauffage du modèle au plus une fois par intervalle (entrées répétées dans le mode pilote).
const WARM_UP_EVERY: Duration = Duration::from_secs(300);
/// Sortie fermée mais processus encore vivant (ou l'inverse) : fin forcée après ce délai.
const EXIT_WAIT: Duration = Duration::from_secs(3);
/// Motif d'arrêt posé par Sooavoice lui-même : le seul qui ne vient pas de l'utilisateur.
const TASK_TOO_LONG: &str = "délai de la tâche dépassé";
/// Ajouté à la bulle d'une tâche que Claude reprend.
const TAKEN_OVER: &str = "\nClaude prend la suite.";
/// Dit alors à voix haute : le résultat viendra de Claude.
const TAKEN_OVER_SAID: &str = "Freefall n'a pas fini. Claude prend la suite.";
/// Dit quand un ordre direct a échoué et que Claude le reprend.
const ORDER_TAKEN_OVER_SAID: &str = "Ça n'a pas marché. Claude regarde et reprend.";
/// Statut d'une tâche finie parce que l'utilisateur n'a pas permis un geste.
const NOT_GRANTED: &str = "non accordé";
/// Dernières étapes de Freefall transmises à Claude.
const STEPS_KEPT: usize = 8;
/// Fin de tâche : attente de la fin de la sortie d'erreur (motif d'un refus).
const STDERR_WAIT: Duration = Duration::from_millis(500);
/// Bulle pendant l'attente de la réponse de ChatGPT, si rien n'arrive après quelques secondes.
const CHATGPT_THINKING: &str = "ChatGPT réfléchit…";
/// Dit avant la lecture de la réponse de ChatGPT.
const CHATGPT_REPLIES_SAID: &str = "ChatGPT répond :";
/// Bulle d'une attente abandonnée parce qu'une autre demande part dans ChatGPT.
const REPLY_DROPPED: &str = "ChatGPT : réponse précédente non lue (nouvelle demande).";
/// Bulle d'une demande envoyée dont la réponse sera lue (l'essai en ligne de commande l'attend).
const REPLY_AWAITED: &str = "réponse attendue";
/// Début de la réponse de ChatGPT montré en bulle.
const CHATGPT_BUBBLE_CHARS: usize = 400;

/// Ce que devient une phrase dite en mode pilote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Control(PilotControl),
    Quick(QuickCommand),
    /// « Retiens : X, c'est Y » / « Oublie X » (base de connaissance).
    Learn(kb::learn::LearnOrder),
    /// « Claude, … » / « ChatGPT, … » : demande déléguée (`delegate`).
    Delegate(delegate::Delegation),
    /// Rangement des fenêtres et des onglets (`arrange`).
    Arrange(arrange::ArrangeOrder),
    /// Conversation Claude permanente (`claude`), avec `[pilot] cerveau = "claude"`.
    Session(claude::Cmd),
    Task(String),
    /// Moins de `MIN_TASK_WORDS` mots, ni mot de contrôle ni ordre simple : jamais envoyé à
    /// Freefall (un mot de contrôle mal transcrit, « Annie ? », « Ciao. », lancerait une tâche).
    TooShort(String),
    Empty,
}

/// « Ouvre X et … » : attente de la fenêtre de X ouverte par Sooavoice avant Freefall.
const OPEN_FIRST_WAIT: Duration = if cfg!(test) { Duration::from_millis(600) } else { Duration::from_secs(5) };
const OPEN_FIRST_POLL: Duration = Duration::from_millis(150);
const OPEN_FIRST_SETTLE: Duration = if cfg!(test) { Duration::from_millis(10) } else { Duration::from_millis(800) };

/// Phrase passée à Freefall quand Sooavoice a déjà ouvert `name` (« ouvre X et … »).
pub fn open_first_text(text: &str, name: &str) -> String {
    let t = text.trim();
    let sep = if t.ends_with(['.', '!', '?', '…']) { " " } else { ". " };
    format!("{t}{sep}Déjà fait : {name} vient d'être ouvert et est au premier plan, ne l'ouvre pas une deuxième fois.")
}

/// Mots au moins d'un ordre envoyé à Freefall (« Ouvre X », « Défile »… sont des ordres simples).
pub const MIN_TASK_WORDS: usize = 3;

/// Classement d'une phrase (pur, sans état), sans base de connaissance.
#[cfg(test)]
pub fn classify(text: &str, words: &PilotWords, quick_enabled: bool) -> Decision {
    classify_with(text, words, quick_enabled, &quick::Resolver::default())
}

/// Classement d'une phrase avec la base de connaissance (`r`) : « ouvre X » résolu par elle.
pub fn classify_with(text: &str, words: &PilotWords, quick_enabled: bool, r: &quick::Resolver) -> Decision {
    let t = text.trim();
    if crate::voicecmd::normalize(t).is_empty() {
        return Decision::Empty;
    }
    if let Some(c) = words.matches(t) {
        return Decision::Control(c);
    }
    // Mot-clé en tête de phrase : avant les ordres simples (« Claude, ouvre X » va à Claude).
    if let Some(d) = delegate::parse(t, r.kb, r.threshold) {
        return Decision::Delegate(d);
    }
    // Rangement : après la délégation, avant les ordres simples (« annule le rangement » n'est pas
    // Ctrl+Z) et Freefall.
    if quick_enabled && let Some(o) = arrange::parse(t) {
        return Decision::Arrange(o);
    }
    if quick_enabled && let Some(o) = kb::learn::parse(t) {
        return Decision::Learn(o);
    }
    if quick_enabled && let Some(q) = quick::match_quick_with(t, r) {
        return Decision::Quick(q);
    }
    if crate::voicecmd::normalize(t).split(' ').filter(|w| !w.is_empty()).count() < MIN_TASK_WORDS {
        return Decision::TooShort(t.to_string());
    }
    Decision::Task(t.to_string())
}

/// Verbes d'envoi, de paiement ou de suppression : jamais confiés à Freefall, qui clique d'après
/// l'image de l'écran.
const RISKY: &[&str] = &[
    "envoie", "envoies", "envoyer", "envoyez", "envoi", "reponds", "repondre", "paie", "paye", "payer", "paiement", "achete",
    "acheter", "commande", "commander", "supprime", "supprimer", "efface", "effacer", "publie", "publier", "transfere", "transferer",
];

pub fn risky(text: &str) -> bool {
    crate::voicecmd::normalize(text).split(' ').any(|w| RISKY.contains(&w))
}

/// « Freefall, … » : la demande sans le mot-clé.
fn freefall_request(text: &str) -> Option<String> {
    let t = text.trim();
    let n = ["freefall", "free fall"].iter().map(|k| k.len()).find(|n| {
        t.get(..*n).is_some_and(|h| matches!(h.to_lowercase().as_str(), "freefall" | "free fall"))
    })?;
    let rest = t[n..].trim_start_matches([',', ':', '.', '!', ' ']);
    (!rest.is_empty() && !t[n..].starts_with(char::is_alphanumeric)).then(|| rest.to_string())
}

/// « Demande à ChatGPT … et copie / envoie … » : la suite demande d'agir sur la réponse, ce que
/// l'ouverture de l'application ChatGPT ne fait pas. La seule suite « et lis-moi la réponse »
/// (`delegate::read_aloud`) n'en est pas une : Sooavoice lit lui-même la réponse.
fn chained(text: &str) -> bool {
    const AFTER: &[&str] = &[
        "copie", "copies", "colle", "envoie", "envoies", "mets", "met", "ecris", "enregistre", "sauvegarde", "ajoute", "transmets", "dis",
        "donne", "reponds", "ouvre", "cree", "resume", "traduis", "explique", "compare", "corrige", "range", "classe",
    ];
    let text = delegate::read_aloud(text).unwrap_or_else(|| text.to_string());
    let n = crate::voicecmd::normalize(&text);
    let w: Vec<&str> = n.split(' ').collect();
    w.windows(2).any(|p| matches!(p[0], "et" | "puis" | "ensuite") && AFTER.contains(&p[1]))
}

/// `cerveau = "claude"` : tout ce qui n'est pas un ordre simple va à la conversation Claude.
/// `ptt` : dit touche maintenue, donc adressé au pilote, même en un ou deux mots.
fn to_claude(d: Decision, text: &str, ptt: bool) -> Decision {
    let t = text.trim();
    let say = |s: &str| Decision::Session(claude::Cmd::Say(s.to_string()));
    if matches!(d, Decision::Empty | Decision::Control(_)) {
        return d;
    }
    if let Some(c) = claude::parse_order(t) {
        return Decision::Session(c);
    }
    match d {
        Decision::Delegate(g) if g.agent == delegate::Agent::ChatGpt && chained(&g.text) => say(t),
        Decision::Quick(QuickCommand::Refused { .. } | QuickCommand::Unknown { .. }) => say(t),
        Decision::TooShort(_) if ptt => say(t),
        Decision::Task(_) => match freefall_request(t) {
            Some(r) if !risky(&r) => Decision::Task(r),
            _ => say(t),
        },
        d => d,
    }
}

/// Dossier de la conversation Claude et chemin de PC.md.
pub fn claude_paths(env: &PilotEnv) -> (PathBuf, PathBuf) {
    let pc_md = env
        .kb
        .as_ref()
        .and_then(|k| k.pc_md_path())
        .or_else(|| crate::config::local_data_dir().ok().map(|d| d.join("connaissance").join("PC.md")))
        .unwrap_or_else(|| PathBuf::from("PC.md"));
    (env.work_dir.join("claude"), pc_md)
}

/// Actions sur le bureau (enregistreur dans les tests, description seule dans l'essai `--sans-action`).
pub trait Desktop: Send {
    /// Ordre simple : exécuté, et son effet constaté quand il peut l'être (`quick::Effet`).
    fn quick(&mut self, cmd: &QuickCommand) -> Result<quick::Effet, String>;
    /// Échap deux fois : arrêt propre d'une tâche Freefall.
    fn escape_twice(&mut self);
    /// Fenêtre visible au premier plan (programme et titre), si elle est connue.
    fn foreground(&mut self) -> Option<Foreground> {
        None
    }
    /// Faux si le bureau de saisie n'est pas celui de l'utilisateur (session verrouillée, UAC) :
    /// aucune touche ne l'atteindrait.
    fn input_ready(&mut self) -> bool {
        true
    }
    /// Relâche les modificateurs et boutons de la souris restés enfoncés (après une fin forcée de
    /// Freefall). Faux si ce n'est pas encore possible (bureau verrouillé) : réessayé plus tard.
    fn release_held(&mut self) -> bool {
        true
    }
    /// Claude Code tourne DANS la fenêtre au premier plan (continuité dans un terminal Claude
    /// Code ; `delegate::claude_in_window`).
    fn claude_in_foreground(&mut self) -> bool {
        false
    }
    /// Où en est le texte numéro `n` confié à la voix de l'application (question d'un accord) : ce
    /// qui est réellement sorti. Sans voix : perdu.
    fn voix_suivi(&mut self, _n: u64) -> crate::voix::Suivi {
        crate::voix::Suivi::Perdu
    }
    /// Délégation à Claude Code ou ChatGPT (`delegate::execute` sur le vrai bureau).
    fn delegate(&mut self, _plan: &delegate::Plan) -> Result<(), String> {
        Err("délégation impossible ici".into())
    }
    /// Lecteur de la réponse à la demande que `delegate` vient d'envoyer à ChatGPT, à lancer dans
    /// un fil à part (`delegate::chatgpt_reader` sur le vrai bureau).
    fn chatgpt_reader(&mut self) -> Result<delegate::Lecteur, String> {
        Err("lecture de la réponse impossible ici".into())
    }
    /// Conversation Claude permanente ; None : la bulle suivra (fil `sv-claude`).
    fn session(&mut self, _cmd: &claude::Cmd, _dir: PathBuf, _pc_md: PathBuf) -> Result<Option<String>, String> {
        Err("conversation Claude impossible ici".into())
    }
    /// Rangement des fenêtres (`arrange::execute` sur le vrai bureau) : rend la bulle de succès et
    /// si l'effet a été constaté.
    fn arrange(&mut self, _order: &arrange::ArrangeOrder, _ctx: &arrange::Ctx) -> Result<arrange::Outcome, String> {
        Err("rangement impossible ici".into())
    }
}

/// Le vrai bureau : SendInput, ShellExecute.
pub struct RealDesktop;

impl Desktop for RealDesktop {
    fn quick(&mut self, cmd: &QuickCommand) -> Result<quick::Effet, String> {
        quick::execute(cmd)
    }
    fn escape_twice(&mut self) {
        quick::escape_twice();
    }
    fn foreground(&mut self) -> Option<Foreground> {
        quick::visible_foreground()
    }
    fn input_ready(&mut self) -> bool {
        crate::win::foreground::input_desktop_is_default()
    }
    fn release_held(&mut self) -> bool {
        quick::release_held()
    }
    fn claude_in_foreground(&mut self) -> bool {
        delegate::claude_in_foreground()
    }
    fn voix_suivi(&mut self, n: u64) -> crate::voix::Suivi {
        crate::voix::poignee().suivi(n)
    }
    fn delegate(&mut self, plan: &delegate::Plan) -> Result<(), String> {
        delegate::execute(plan)
    }
    fn chatgpt_reader(&mut self) -> Result<delegate::Lecteur, String> {
        delegate::chatgpt_reader()
    }
    fn session(&mut self, cmd: &claude::Cmd, dir: PathBuf, pc_md: PathBuf) -> Result<Option<String>, String> {
        claude::post(cmd.clone(), dir, pc_md)
    }
    fn arrange(&mut self, order: &arrange::ArrangeOrder, ctx: &arrange::Ctx) -> Result<arrange::Outcome, String> {
        arrange::execute(order, ctx, arrange::Run::Apply)
    }
}

/// Phrase transcrite en mode pilote.
#[derive(Debug, Clone)]
pub struct Utterance {
    pub segment_id: u64,
    pub text: String,
    /// Fin de la parole détectée (latence de l'historique).
    pub detected_at: Instant,
    pub backend: BackendKind,
    /// Segment coupé de force (parole trop longue) : un morceau d'ordre, jamais exécuté.
    pub forced_cut: bool,
    /// Dit touche maintenue : adressé au pilote dans tous les états, phrase entière.
    pub ptt: bool,
    pub origine: Origine,
    /// Mesures de la transcription (`Transcript`) ; valeurs neutres hors de l'application.
    pub speech_end_at: Instant,
    pub transcribed_at: Instant,
    pub audio_ms: u32,
    pub inference_ms: u32,
}

/// D'où vient une phrase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Origine {
    /// Dite par l'utilisateur au micro.
    #[default]
    Micro,
    /// Injectée sans micro dans le pilote de l'application (canal, `pilote-essai`) : ne donne
    /// jamais d'accord et ne répond jamais oui à une confirmation de Freefall.
    Essai,
    /// Phrase d'un pilote propre à une sous-commande (`pilote-ordre`, `pilote-essai --local`,
    /// `--faux`, `--sans-action`) : rien de l'application n'est en jeu. Ne donne jamais d'accord.
    Local,
}

impl Origine {
    pub fn nom(self) -> &'static str {
        match self {
            Origine::Micro => "micro",
            Origine::Essai => "essai",
            Origine::Local => "local",
        }
    }
}

impl Utterance {
    /// Phrase sans mesure (sous-commandes, essais, tests) : entière, tous ses instants à `at`.
    pub fn neutre(segment_id: u64, text: impl Into<String>, at: Instant, origine: Origine, ptt: bool) -> Self {
        Self {
            segment_id,
            text: text.into(),
            detected_at: at,
            backend: BackendKind::Gpu,
            forced_cut: false,
            ptt,
            origine,
            speech_end_at: at,
            transcribed_at: at,
            audio_ms: 0,
            inference_ms: 0,
        }
    }
}

/// Accord demandé de l'extérieur (hook de Claude Code, par le canal) : un oui ou un non à la voix.
#[derive(Debug, Clone)]
pub struct AccordDemande {
    /// « paiement », « suppression » ou « envoi » (journal).
    pub categorie: String,
    /// Ce qui sera dit et affiché, suivi de « Dites oui ou non. ».
    pub question: String,
    /// Court, sans donnée personnelle (journal).
    pub resume: String,
    /// Empreintes à mémoriser dans `fichier` si l'accord est donné.
    pub retenir: Vec<String>,
    pub fichier: Option<PathBuf>,
    pub delai: Duration,
}

/// Réponse à une demande d'accord. Motifs : « oui », « non », « delai », « muet » (la question ne
/// peut pas être dite), « autre_phrase », « occupe », « abandon » (demandeur parti).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    pub accorde: bool,
    pub motif: &'static str,
    /// Les empreintes demandées sont dans la liste persistante.
    pub retenu: bool,
}

/// Oui (vrai) ou non (faux) à un accord : phrase entière, mots normalisés. « Ajanony » et « stop »
/// valent non.
fn accord_mot(text: &str, d: &Decision) -> Option<bool> {
    match d {
        Decision::Control(PilotControl::Yes) => return Some(true),
        Decision::Control(_) | Decision::Session(claude::Cmd::Interrupt) => return Some(false),
        _ => {}
    }
    accord_mot_nu(text)
}

/// Oui ou non dit en toutes lettres (sans les mots de contrôle du pilote).
fn accord_mot_nu(text: &str) -> Option<bool> {
    match crate::voicecmd::normalize(text).as_str() {
        "oui" | "oui oui" | "d accord" | "ok" | "okay" | "vas y" | "je confirme" | "confirme" | "c est bon" => Some(true),
        "non" | "non non" | "annule" | "pas d accord" | "refuse" | "stop" | "arrete" => Some(false),
        _ => None,
    }
}

/// Accord : l'App doit avoir confié la question à la voix dans ce délai, sinon refus (« muet »).
const ACCORD_CONFIEE_MAX: Duration = if cfg!(test) { Duration::from_secs(2) } else { Duration::from_secs(5) };
/// Accord : la question doit commencer à être dite dans ce délai après avoir été confiée à la voix
/// (qui attend au plus 10 s que l'utilisateur se taise), sinon refus (« muet »).
const ACCORD_DEBUT_MAX: Duration = if cfg!(test) { Duration::from_secs(2) } else { Duration::from_secs(15) };
/// Accord : durée la plus longue d'une question dite ; au-delà, la sortie est bloquée : refus (« muet »).
const ACCORD_QUESTION_MAX: Duration = Duration::from_secs(30);
/// Accord : une question coupée ou abandonnée avant sa fin est redite au plus ce nombre de fois.
const ACCORD_REDITES: u8 = 2;
/// Accord : la consigne dite après la question (« Dites oui ou non. ») repousse le délai de réponse
/// au plus de ce temps.
const ACCORD_CONSIGNE_MAX: Duration = Duration::from_secs(10);
/// Temps le plus long entre une demande d'accord et la fin de sa question dite en entier ; au-delà,
/// refus (« muet »). Le délai de réponse finit au plus tard ce temps après la demande, plus lui-même.
pub const ACCORD_AVANT_DELAI: Duration = Duration::from_secs(5 + 15 + 30);

/// Nom court d'une décision (journal des durées).
fn decision_name(d: &Decision) -> &'static str {
    match d {
        Decision::Control(_) => "controle",
        Decision::Quick(_) => "quick",
        Decision::Learn(_) => "apprend",
        Decision::Delegate(_) => "delegue",
        Decision::Arrange(_) => "arrange",
        Decision::Session(_) => "session",
        Decision::Task(_) => "tache",
        Decision::TooShort(_) => "court",
        Decision::Empty => "vide",
    }
}

/// Inscription dans l'historique (fournie par l'App : le pilote ne dépend pas de `history`).
pub type Recorder = Box<dyn Fn(HistoryEntry) + Send>;

/// Environnement du thread du pilote.
pub struct PilotEnv {
    pub desktop: Box<dyn Desktop>,
    pub record: Option<Recorder>,
    /// Dossier de travail des tâches (%LOCALAPPDATA%\Sooavoice\pilote) ; `runs` dedans.
    pub work_dir: PathBuf,
    /// État écrit par le superviseur du modèle (status.json), s'il existe.
    pub status_file: Option<PathBuf>,
    /// Configuration de Freefall (~/.config/freefall/config.toml) : modèle attendu.
    pub freefall_config: Option<PathBuf>,
    /// Texte des phrases dans le journal (`[log] log_text`).
    pub log_text: bool,
    /// Base de connaissance du PC (`[pilot] connaissance`) : « ouvre X », alias, profils Chrome.
    pub kb: Option<kb::KbHandle>,
}

enum Msg {
    Utterance(Utterance),
    Stop(&'static str),
    /// Entrée (vrai) ou sortie (faux) du mode pilote, dans l'ordre des phrases ; à l'entrée, premier
    /// segment de cette session du mode pilote (les précédents viennent d'une session quittée).
    SetActive(bool, u64),
    /// Vérifier le modèle (entrée dans le mode pilote) : met à jour la phase.
    Check,
    /// Accord demandé de l'extérieur (identifiant, demande, canal de la réponse, instant de la demande).
    Accord(u64, AccordDemande, Sender<Verdict>, Instant),
    /// Le demandeur de cet accord est parti.
    AccordAnnule(u64),
    /// Accord : l'App a confié à la voix la question et la consigne (numéros des deux textes).
    QuestionConfiee(u64, u64, u64),
    /// Accord : l'App ne peut pas dire la question.
    QuestionMuette(u64),
    Shutdown,
}

/// Poignée du thread `sv-pilote` (clonable : thread de sortie et App).
#[derive(Clone)]
pub struct PilotHandle {
    tx: Sender<Msg>,
    task_active: Arc<AtomicBool>,
    words: Arc<PilotWords>,
    thread: Arc<Mutex<Option<JoinHandle<()>>>>,
    /// La voix peut dire une question maintenant (tenu à jour par l'App) ; faux par défaut.
    voix_possible: Arc<AtomicBool>,
    /// Un oui peut être dit sans la touche maintenant (tenu à jour par l'App) ; faux par défaut.
    sans_touche: Arc<AtomicBool>,
    /// Un accord est en attente (lu par la sortie : un oui ou un non n'est alors jamais tapé).
    accord_ouvert: Arc<AtomicBool>,
    /// Instant d'ouverture de l'accord en attente (None : aucun).
    accord_depuis: Arc<Mutex<Option<Instant>>>,
    next_accord: Arc<AtomicU64>,
    /// Observations pour les essais du canal.
    diffusion: Arc<canal::Diffusion>,
}

impl PilotHandle {
    pub fn spawn(settings: PilotSettings, env: PilotEnv, sink: EventSink) -> Result<Self> {
        let (tx, rx) = unbounded();
        let task_active = Arc::new(AtomicBool::new(false));
        let (run_tx, run_rx) = unbounded();
        let (read_tx, read_rx) = unbounded();
        let words = PilotWords::from_settings(&settings);
        let voix_possible = Arc::new(AtomicBool::new(false));
        let sans_touche = Arc::new(AtomicBool::new(false));
        let accord_ouvert = Arc::new(AtomicBool::new(false));
        let accord_depuis = Arc::new(Mutex::new(None));
        let diffusion = Arc::new(canal::Diffusion::default());
        let mut w = Worker {
            words: words.clone(),
            s: settings,
            env,
            sink,
            task_active: task_active.clone(),
            rx,
            run_tx,
            run_rx,
            next_id: 0,
            task: None,
            phase: PilotPhase::Ready,
            last_restart: None,
            last_warm_up: None,
            active: false,
            first_segment: 0,
            next_check: None,
            release_pending: false,
            prev_forced_cut: false,
            pending_delegation: None,
            accord: None,
            voix_possible: voix_possible.clone(),
            sans_touche: sans_touche.clone(),
            accord_ouvert: accord_ouvert.clone(),
            accord_depuis: accord_depuis.clone(),
            diffusion: diffusion.clone(),
            vers_claude: None,
            reading: None,
            reading_id: 0,
            read_tx,
            read_rx,
            reply_held: None,
            lecture_lancee: false,
            lecture_refusee: None,
            phrase: None,
        };
        let thread = std::thread::Builder::new()
            .name("sv-pilote".into())
            .spawn(move || w.run_guarded())
            .context("création du thread sv-pilote")?;
        Ok(Self {
            tx,
            task_active,
            words: Arc::new(words),
            thread: Arc::new(Mutex::new(Some(thread))),
            voix_possible,
            sans_touche,
            accord_ouvert,
            accord_depuis,
            next_accord: Arc::new(AtomicU64::new(1)),
            diffusion,
        })
    }

    /// L'App dit si la voix peut poser une question maintenant (voix active, hors réunion, session
    /// ouverte). Sans cela, un accord demandé est refusé (« muet ») : personne ne l'entendrait.
    pub fn set_voix_possible(&self, on: bool) {
        self.voix_possible.store(on, Ordering::SeqCst);
    }

    /// L'App dit si un oui peut être dit sans la touche maintenant (mode pilote en mains libres) :
    /// sinon la question d'un accord demande de maintenir la touche.
    pub fn set_sans_touche(&self, on: bool) {
        self.sans_touche.store(on, Ordering::SeqCst);
    }

    /// Essais : ouvre (instant donné) ou ferme l'accord vu par la sortie, sans poser de question.
    #[cfg(test)]
    pub fn marquer_accord_pour_essai(&self, depuis: Option<Instant>) {
        *self.accord_depuis.lock().unwrap_or_else(|e| e.into_inner()) = depuis;
        self.accord_ouvert.store(depuis.is_some(), Ordering::SeqCst);
    }

    /// Un accord vocal est en attente.
    pub fn accord_ouvert(&self) -> bool {
        self.accord_ouvert.load(Ordering::SeqCst)
    }

    /// Un accord vocal est en attente ET cette parole a commencé après son ouverture : elle peut y
    /// répondre. Une phrase commencée avant (transcrite pendant que l'accord s'ouvrait) n'y répond
    /// pas : hors du mode pilote, elle reste de la dictée.
    pub fn accord_ouvert_avant(&self, debut_parole: Instant) -> bool {
        self.accord_ouvert() && parole_apres(*self.accord_depuis.lock().unwrap_or_else(|e| e.into_inner()), debut_parole)
    }

    /// Vrai si la phrase entière est un oui ou un non (mots de contrôle compris) : pendant un accord
    /// en attente, elle va au pilote et n'est jamais tapée.
    pub fn mot_d_accord(&self, text: &str) -> bool {
        self.words.matches(text).is_some() || accord_mot_nu(text).is_some()
    }

    /// Réponse de l'App à `PilotEvent::QuestionAccord` : la voix est coupée, puis la question et la
    /// consigne lui sont confiées sous ces numéros (`Voix::dire`) ; rien d'autre ne sera dit jusqu'à
    /// la fin de l'accord. Le pilote suit ces textes pour savoir si la question a été dite en entier.
    pub fn question_confiee(&self, id: u64, question: u64, consigne: u64) {
        let _ = self.tx.send(Msg::QuestionConfiee(id, question, consigne));
    }

    /// Réponse de l'App à `PilotEvent::QuestionAccord` quand elle ne peut pas la dire : refus « muet ».
    pub fn question_muette(&self, id: u64) {
        let _ = self.tx.send(Msg::QuestionMuette(id));
    }

    /// Observations du pilote pour les essais du canal.
    pub fn diffusion(&self) -> &Arc<canal::Diffusion> {
        &self.diffusion
    }

    /// Demande un accord vocal (un seul à la fois). Rend son identifiant et le canal du verdict ;
    /// canal fermé sans verdict : pilote arrêté, à prendre pour un refus.
    pub fn accord(&self, d: AccordDemande) -> (u64, Receiver<Verdict>) {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let id = self.next_accord.fetch_add(1, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Accord(id, d, tx, Instant::now()));
        (id, rx)
    }

    /// Le demandeur de cet accord est parti : la question est retirée, rien n'est accordé.
    pub fn annuler_accord(&self, id: u64) {
        let _ = self.tx.send(Msg::AccordAnnule(id));
    }

    /// Phrase dite en mode pilote (non bloquant).
    pub fn utterance(&self, u: Utterance) {
        let _ = self.tx.send(Msg::Utterance(u));
    }

    /// Entrée dans le mode pilote (vrai) ou sortie (faux). Hors du mode pilote, aucune tâche ni
    /// aucun ordre simple n'est lancé (phrase arrivée après la sortie) ; les mots de contrôle
    /// restent acceptés. Message ordonné avec les phrases déjà envoyées.
    pub fn set_active(&self, on: bool) {
        self.set_active_since(on, 0);
    }

    /// Comme `set_active`, avec le premier identifiant de segment de cette entrée dans le mode
    /// pilote (`vad::next_segment_id`) : une phrase plus ancienne, commencée dans une session
    /// quittée puis rouverte (Pilote → Dictée → Pilote pendant sa transcription), ne lance rien.
    pub fn set_active_since(&self, on: bool, first_segment: u64) {
        let _ = self.tx.send(Msg::SetActive(on, first_segment));
    }

    /// Vrai si la phrase entière est un mot de contrôle (« Ajanony », « Eny », « Tsia »).
    pub fn is_control_word(&self, text: &str) -> bool {
        self.words.matches(text).is_some()
    }

    /// Vrai si la phrase entière est « Ajanony » (arrêt) : en dictée malgache, seul ce mot de
    /// contrôle va au pilote pendant une tâche (« Eny », « Tsia » y sont des mots ordinaires, mais
    /// un « Ajanony » dit seul pendant une tâche veut bien dire « arrête »).
    ///
    /// Forme exacte seulement (« Ajanony », casse et ponctuation libres) : les formes approchées
    /// de `PilotWords` sont réglées pour les erreurs de Whisper en français, et plusieurs sont de
    /// vrais mots malgaches (« Asanay » serait pris pour « asanoy »). Le modèle malgache, lui,
    /// écrit le mot correctement.
    pub fn is_stop_word(&self, text: &str) -> bool {
        crate::voicecmd::compact_form(text) == "ajanony"
    }

    /// Arrête la tâche en cours, s'il y en a une (sortie du mode pilote, verrouillage…).
    pub fn stop_task(&self, why: &'static str) {
        let _ = self.tx.send(Msg::Stop(why));
    }

    /// Vérifie le modèle en arrière-plan (phase « prêt » ou « modèle non prêt »).
    pub fn check_model(&self) {
        let _ = self.tx.send(Msg::Check);
    }

    /// Vrai pendant une tâche Freefall : rien ne doit être tapé.
    pub fn task_active(&self) -> bool {
        self.task_active.load(Ordering::SeqCst)
    }

    /// Arrête la tâche éventuelle et le thread (attend sa fin).
    pub fn shutdown(&self) {
        let _ = self.tx.send(Msg::Shutdown);
        let t = self.thread.lock().ok().and_then(|mut g| g.take());
        if let Some(t) = t {
            let _ = t.join();
        }
    }
}

/// Démarre tout ce qui fait le mode pilote : purge des traces, base de connaissance du PC, thread `sv-pilote`,
/// conversation Claude et canal local. `local` : `config::local_data_dir`. None : mode pilote indisponible (journal). `geste(fin, ordre)` :
/// une sous-commande va injecter un geste (`fin` faux), ou a fini les siens.
pub fn demarrer_pilote(
    cfg: &crate::config::Config,
    local: &std::path::Path,
    history: &Arc<crate::history::History>,
    sink: &EventSink,
    geste: impl Fn(bool, Option<&str>) -> Result<(), String> + Send + Sync + 'static,
) -> Option<PilotHandle> {
    let pilot_dir = local.join("pilote");
    // Traces des tâches de Freefall (texte des ordres, écran) : même rétention que l'historique.
    let purged = purge_runs(&pilot_dir.join("runs"), cfg.history.retention_days);
    if purged > 0 {
        info!(traces = purged, "pilote : traces de Freefall de plus de {} jours supprimées", cfg.history.retention_days);
    }
    let record: Option<Recorder> = Some({
        let h = history.clone();
        Box::new(move |e: HistoryEntry| {
            if let Err(err) = h.append(&e) {
                warn!("historique : {err:#}");
            }
        }) as Recorder
    });
    // Base de connaissance du PC : fil `sv-connaissance` (scan au démarrage puis périodique).
    let kb = if cfg.pilot.connaissance {
        let kb_dir = local.join("connaissance");
        match kb::KbHandle::spawn(kb::KbConfig::from_settings(&cfg.pilot, &kb_dir), kb_dir) {
            Ok(k) => {
                if let Some(md) = k.pc_md_path() {
                    info!("base de connaissance : {}", md.display());
                }
                Some(k)
            }
            Err(e) => {
                error!("base de connaissance indisponible : {e:#}");
                None
            }
        }
    } else {
        // Base désactivée : aucune copie d'historique (laissée par un arrêt brutal pendant un scan)
        // ne reste sur le disque.
        kb::scan::remove_copies(&local.join("connaissance").join("tmp"), Duration::ZERO);
        None
    };
    let pilot_env = PilotEnv {
        desktop: Box::new(RealDesktop),
        record,
        status_file: Some(pilot_dir.join("status.json")),
        freefall_config: crate::config::freefall_config_path(),
        work_dir: pilot_dir,
        log_text: cfg.log.log_text,
        kb,
    };
    // Identifiant de la conversation Claude du pilote : une réponse venue d'une autre conversation
    // n'est pas prise pour la sienne.
    let session_claude = claude_paths(&pilot_env).0.join("session.id");
    if cfg.pilot.cerveau == PilotBrain::Claude {
        let (dir, pc_md) = claude_paths(&pilot_env);
        claude::start(claude::Session::new(dir, pc_md), sink.clone());
    }
    let pilot = match PilotHandle::spawn(cfg.pilot.clone(), pilot_env, sink.clone()) {
        Ok(p) => p,
        Err(e) => {
            error!("mode pilote indisponible : {e:#}");
            return None;
        }
    };
    // Canal local du pilote (essais par la voie réelle, accords vocaux, hooks de Claude).
    canal::demarrer(pilot.clone(), Some(session_claude), sink.clone(), geste);
    Some(pilot)
}

/// Tâche Freefall en cours.
struct Task {
    id: u64,
    run: Running,
    /// Demande telle que dite ; `text` : ce que Freefall a reçu.
    request: String,
    text: String,
    started: Instant,
    /// Confirmation en attente : (question, échéance du refus automatique, instant de la question).
    confirm: Option<(String, Instant, Instant)>,
    /// Arrêt demandé : (instant, motif).
    stopping: Option<(Instant, &'static str)>,
    killed: bool,
    /// Sortie standard fermée.
    eof: Option<Instant>,
    /// Processus terminé : (instant, code).
    exited: Option<(Instant, Option<i32>)>,
    result: Option<FfResult>,
    /// Les lignes suivantes ne complètent plus le résultat (statistiques de Freefall).
    result_closed: bool,
    last_line: String,
    /// Derniers gestes et paroles de Freefall.
    steps: VecDeque<String>,
    /// Geste non accordé par l'utilisateur (« Tsia » ou pas de réponse).
    refused: bool,
    /// Témoin `freefall.temoin` du dossier de travail, enlevé quand la tâche est détruite :
    /// `pilote-souris` ne fait aucun geste tant qu'il est là (deux souris à la fois).
    _temoin: Option<freefall::Temoin>,
}

struct Worker {
    s: PilotSettings,
    words: PilotWords,
    env: PilotEnv,
    sink: EventSink,
    task_active: Arc<AtomicBool>,
    rx: Receiver<Msg>,
    run_tx: Sender<(u64, RunMsg)>,
    run_rx: Receiver<(u64, RunMsg)>,
    next_id: u64,
    task: Option<Task>,
    phase: PilotPhase,
    last_restart: Option<Instant>,
    /// Dernier préchauffage du modèle lancé.
    last_warm_up: Option<Instant>,
    /// Mode pilote actif (sinon : ni tâche ni ordre simple).
    active: bool,
    /// Premier segment de la session du mode pilote en cours (voir `set_active_since`).
    first_segment: u64,
    /// Prochaine vérification du modèle (en mode pilote, sans tâche).
    next_check: Option<Instant>,
    /// Touches ou boutons peut-être restés enfoncés (fin forcée de Freefall) : à relâcher dès que
    /// le bureau de l'utilisateur est de nouveau au premier plan.
    release_pending: bool,
    /// Le segment précédent a été coupé de force (le suivant est la fin d'un ordre tronqué).
    prev_forced_cut: bool,
    /// Demande déléguée pendant une tâche Freefall : envoyée à la fin de la tâche (arrêtée).
    /// Avec le segment de sa phrase : son résultat réel est rendu à ce moment-là seulement.
    pending_delegation: Option<(delegate::Delegation, u64)>,
    /// Accord demandé de l'extérieur, en attente d'un oui ou d'un non à la voix.
    accord: Option<Accord>,
    voix_possible: Arc<AtomicBool>,
    sans_touche: Arc<AtomicBool>,
    accord_ouvert: Arc<AtomicBool>,
    accord_depuis: Arc<Mutex<Option<Instant>>>,
    diffusion: Arc<canal::Diffusion>,
    /// Une demande est partie à la conversation Claude pendant la phrase (ou la fin de tâche) en
    /// cours : son numéro d'ordre (`claude::demandes_postees`), 0 s'il est inconnu.
    vers_claude: Option<u64>,
    /// Réponse de ChatGPT attendue par le fil `sv-lecture` (une seule à la fois).
    reading: Option<Reading>,
    reading_id: u64,
    read_tx: Sender<(u64, Result<String, String>)>,
    read_rx: Receiver<(u64, Result<String, String>)>,
    /// Réponse de ChatGPT arrivée pendant un accord : gardée, lue quand il est clos (pendant un
    /// accord, la voix ne dit que sa question).
    reply_held: Option<(u64, Result<String, String>)>,
    /// La phrase en cours a lancé l'attente d'une réponse de ChatGPT à lire.
    lecture_lancee: bool,
    /// La phrase en cours demandait la lecture de la réponse de ChatGPT, mais elle ne sera pas
    /// attendue (catégorie du motif) : la demande est partie, la lecture est en échec.
    lecture_refusee: Option<&'static str>,
    /// Phrase en cours de traitement : (segment, fin réelle de la parole, origine), pour la mesure
    /// des demandes à Claude.
    phrase: Option<(u64, Instant, Origine)>,
}

/// Accord en attente.
struct Accord {
    id: u64,
    categorie: String,
    /// Ce qui est dit et affiché, mot pour mot.
    question: String,
    /// Dit après la question : comment répondre.
    consigne: &'static str,
    retenir: Vec<String>,
    fichier: Option<PathBuf>,
    /// Instant de la demande.
    posee: Instant,
    /// Temps laissé pour répondre une fois la question dite.
    delai: Duration,
    etape: Etape,
    /// Fois où la question a été redite (coupée ou abandonnée avant sa fin).
    redites: u8,
    /// Phase à remettre à la réponse.
    before: PilotPhase,
    reply: Sender<Verdict>,
}

/// Où en est la question d'un accord. Un oui n'est accepté qu'à l'étape `Dite`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Etape {
    /// Question envoyée à l'App, qui ne l'a pas encore confiée à la voix.
    Demandee { depuis: Instant },
    /// Confiée à la voix : numéros de texte de la question et de la consigne.
    Confiee { depuis: Instant, question: u64, consigne: u64 },
    /// La voix a dit la question EN ENTIER, sans coupure (`debut` : son premier son). Le délai de
    /// réponse court de `depuis` : fin de la question, repoussée tant que la consigne (`consigne`)
    /// est dite.
    Dite { debut: Instant, fin: Instant, depuis: Instant, consigne: Option<u64> },
}

/// Vrai si une parole commencée à `debut` peut répondre à un accord ouvert à `ouverture`.
pub(crate) fn parole_apres(ouverture: Option<Instant>, debut: Instant) -> bool {
    ouverture.is_some_and(|o| debut >= o)
}

/// Début de la parole d'une phrase (fin réelle moins durée du son).
fn debut_parole(u: &Utterance) -> Instant {
    u.speech_end_at.checked_sub(Duration::from_millis(u64::from(u.audio_ms))).unwrap_or(u.speech_end_at)
}

/// Attente de la réponse de ChatGPT, pour la lire à voix haute.
struct Reading {
    id: u64,
    /// Mis à vrai : le fil de lecture abandonne (« Ajanony », nouvelle demande, arrêt).
    abandon: Arc<AtomicBool>,
    /// Demande envoyée, pour Claude si la lecture échoue.
    request: String,
    /// Début de l'attente (durée de la lecture au journal).
    depuis: Instant,
}

impl Worker {
    /// Boucle du thread, protégée : une panique (bogue) ne tue pas le thread en pleine tâche, ce
    /// qui laisserait Freefall agir sans surveillance et `task_active` vrai pour toujours (toute
    /// dictée refusée jusqu'au redémarrage). La tâche est arrêtée, l'état remis à zéro, puis la
    /// boucle reprend.
    fn run_guarded(&mut self) {
        let mut panics = 0;
        loop {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run())) {
                Ok(()) => break,
                Err(e) => {
                    panics += 1;
                    let what = e
                        .downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| e.downcast_ref::<String>().cloned())
                        .unwrap_or_default();
                    error!(paniques = panics, "sv-pilote : panique rattrapée ({what}) : tâche arrêtée");
                    self.recover_from_panic();
                    if panics >= MAX_PANICS {
                        error!("sv-pilote : trop de paniques, thread arrêté");
                        self.refuse("Mode pilote arrêté (erreur interne répétée, voir le journal). Redémarrez Sooavoice.", ToastKind::Error);
                        break;
                    }
                }
            }
        }
        debug!("sv-pilote terminé");
    }

    /// Après une panique : Freefall tué (job entier), touches relâchées, dictée débloquée.
    fn recover_from_panic(&mut self) {
        self.task_active.store(false, Ordering::SeqCst);
        self.abandonner_differee("erreur interne");
        if let Some(a) = self.accord.take() {
            self.accord_marque(false);
            // Jamais d'accord après une erreur interne.
            let _ = a.reply.send(Verdict { accorde: false, motif: "occupe", retenu: false });
            self.sink.send(AppEvent::Pilot(PilotEvent::Question(None)));
        }
        self.drop_reading();
        self.phrase = None;
        let had_task = if let Some(mut t) = self.task.take() {
            t.run.kill();
            let _ = t.run.child.wait();
            self.release_pending = true;
            true
        } else {
            false
        };
        self.release_input();
        if had_task {
            self.sink.send(AppEvent::Pilot(PilotEvent::Question(None)));
            self.sink.send(AppEvent::Pilot(PilotEvent::TaskEnded {
                ok: false,
                summary: "Tâche arrêtée : erreur interne du pilote.".into(),
                status: "plantage".into(),
                detail: "erreur interne du pilote".into(),
            }));
        }
        self.phase = PilotPhase::NotReady;
        self.set_phase(PilotPhase::Ready);
        self.refuse("Erreur interne du pilote : tâche arrêtée (voir le journal).", ToastKind::Error);
    }

    fn run(&mut self) {
        // ShellExecute (dossiers « shell: », réglages) demande COM sur ce thread.
        // SAFETY : initialisation COM du thread courant, sans pointeur.
        unsafe {
            use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx};
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        }
        loop {
            let wait = self.wait_time();
            crossbeam_channel::select! {
                recv(self.rx) -> m => match m {
                    Ok(Msg::Utterance(u)) => self.on_utterance(u),
                    Ok(Msg::Stop(why)) => self.stop(why),
                    Ok(Msg::SetActive(on, first)) => {
                        debug!(actif = on, premier_segment = first, "pilote : mode pilote");
                        self.active = on;
                        if on {
                            self.first_segment = first;
                        } else {
                            self.prev_forced_cut = false;
                            self.next_check = None;
                        }
                    }
                    Ok(Msg::Check) => self.check(),
                    Ok(Msg::Accord(id, d, reply, at)) => self.accord_demande(id, d, reply, at),
                    Ok(Msg::AccordAnnule(id)) => {
                        if self.accord.as_ref().is_some_and(|a| a.id == id) {
                            self.accord_fin(false, "abandon");
                            self.notify("Accord abandonné : la demande a été retirée.", ToastKind::Info);
                        }
                    }
                    Ok(Msg::QuestionConfiee(id, question, consigne)) => {
                        if let Some(a) = self.accord.as_mut().filter(|a| a.id == id && matches!(a.etape, Etape::Demandee { .. })) {
                            a.etape = Etape::Confiee { depuis: Instant::now(), question, consigne };
                        }
                    }
                    Ok(Msg::QuestionMuette(id)) => {
                        if self.accord.as_ref().is_some_and(|a| a.id == id) {
                            self.accord_muet();
                        }
                    }
                    Ok(Msg::Shutdown) | Err(_) => {
                        self.shutdown();
                        break;
                    }
                },
                recv(self.run_rx) -> r => if let Ok((id, m)) = r { self.on_run(id, m) },
                recv(self.read_rx) -> r => if let Ok((id, r)) = r { self.on_reply(id, r) },
                default(wait) => {}
            }
            self.tick();
            self.release_input();
            self.recheck();
        }
    }

    /// Attente du prochain tour de boucle : pas court pendant une tâche (ou des touches à
    /// relâcher), sinon jusqu'à la prochaine vérification du modèle, sinon un long sommeil.
    fn wait_time(&self) -> Duration {
        if self.task.is_some() || self.release_pending || self.accord.is_some() || self.reply_held.is_some() {
            return TICK;
        }
        match self.next_check {
            Some(at) if self.active => at.saturating_duration_since(Instant::now()).max(Duration::from_millis(10)),
            _ => IDLE_WAIT,
        }
    }

    /// En mode pilote, sans tâche : vérifie le modèle de nouveau à l'échéance (l'icône passe à
    /// « prêt » quand le modèle a fini de charger, à « modèle non prêt » s'il s'arrête).
    fn recheck(&mut self) {
        if self.active
            && self.task.is_none()
            && self.accord.is_none()
            && self.s.check_model
            && self.next_check.is_some_and(|at| Instant::now() >= at)
        {
            self.check();
        }
    }

    /// Relâche les touches restées enfoncées après une fin forcée, dès que c'est possible.
    fn release_input(&mut self) {
        if self.release_pending && self.env.desktop.release_held() {
            self.release_pending = false;
            info!("pilote : modificateurs et boutons de la souris relâchés après la fin forcée de Freefall");
        }
    }

    fn notify(&self, text: impl Into<String>, kind: ToastKind) {
        self.sink.send(AppEvent::Notify { text: text.into(), kind });
    }

    /// Échec ou refus : en bulle et à voix haute.
    fn refuse(&self, text: impl Into<String>, kind: ToastKind) {
        let text = text.into();
        self.dire(text.clone());
        self.notify(text, kind);
    }

    fn dire(&self, text: impl Into<String>) {
        self.sink.send(AppEvent::Pilot(PilotEvent::Dire(text.into())));
    }

    /// Résultat réel d'un ordre direct, pour `pilote-ordre` (code de sortie, « vérifié : oui|non »).
    fn resultat(&self, segment_id: u64, ok: bool, verifie: bool, note: impl Into<String>) {
        let note = note.into();
        // Aux essais directement, donc AVANT le compte rendu de la phrase (l'App le verrait après).
        self.diffusion.diffuser(canal::Obs::Resultat { segment: segment_id, ok, verifie, note: note.clone() });
        self.sink.send(AppEvent::Pilot(PilotEvent::Resultat { segment_id, ok, verifie, note }));
    }

    fn set_phase(&mut self, p: PilotPhase) {
        if p != self.phase {
            self.phase = p;
            self.sink.send(AppEvent::Pilot(PilotEvent::Phase(p)));
        }
    }

    fn record(&self, u: &Utterance, delivered: bool, dest: &str) {
        if let Some(r) = &self.env.record {
            r(HistoryEntry {
                at: chrono::Local::now(),
                app: "pilote".into(),
                text: u.text.clone(),
                delivered,
                in_clipboard: false,
                latency_ms: Instant::now().saturating_duration_since(u.detected_at).as_millis().min(u32::MAX as u128) as u32,
                backend: u.backend,
                dest: Some(dest.into()),
            });
        }
    }

    /// Accord demandé de l'extérieur (`posee` : instant de la demande). Refus immédiat si un autre
    /// accord ou une tâche est en cours (« occupe »), ou si la question ne peut pas être dite
    /// (« muet » : réunion, session verrouillée, voix coupée). Sinon la question est confiée à la
    /// voix, seule (`accord_poser`) : le oui ne compte qu'une fois la question dite EN ENTIER.
    fn accord_demande(&mut self, id: u64, d: AccordDemande, reply: Sender<Verdict>, posee: Instant) {
        // Le résumé vient de l'appelant : même filtré, il peut porter un nom. Au journal, sa
        // longueur seulement, sauf si le texte y est permis.
        if self.env.log_text {
            info!(categorie = %d.categorie, resume = %d.resume, "pilote : accord demandé");
        } else {
            info!(categorie = %d.categorie, resume_mots = d.resume.split_whitespace().count(), question_caracteres = d.question.chars().count(), "pilote : accord demandé");
        }
        let motif = if self.accord.is_some() || self.task.is_some() {
            Some("occupe")
        } else if !self.voix_possible.load(Ordering::SeqCst) || !self.env.desktop.input_ready() {
            Some("muet")
        } else {
            None
        };
        if let Some(motif) = motif {
            info!(categorie = %d.categorie, accorde = false, motif, attente_ms = posee.elapsed().as_millis() as u64, "pilote : accord");
            let _ = reply.send(Verdict { accorde: false, motif, retenu: false });
            if motif == "muet" {
                self.notify(
                    format!("Accord demandé ({}) : la question ne peut pas être dite maintenant. Refusé, rien n'a été fait.", d.categorie),
                    ToastKind::Warning,
                );
            }
            return;
        }
        // Hors du mode pilote en mains libres, seule une phrase dite touche maintenue atteint le pilote.
        let consigne = if self.sans_touche.load(Ordering::SeqCst) { "Dites oui ou non." } else { "Maintenez la touche du pilote, puis dites oui ou non." };
        self.accord = Some(Accord {
            id,
            categorie: d.categorie,
            question: d.question.trim().to_string(),
            consigne,
            retenir: d.retenir,
            fichier: d.fichier,
            posee,
            delai: d.delai,
            etape: Etape::Demandee { depuis: Instant::now() },
            redites: 0,
            before: self.phase,
            reply,
        });
        self.accord_marque(true);
        self.set_phase(PilotPhase::Confirm);
        self.accord_poser();
    }

    /// Publie l'ouverture (avec son instant) ou la fin de l'accord en attente.
    fn accord_marque(&self, ouvert: bool) {
        let mut depuis = self.accord_depuis.lock().unwrap_or_else(|e| e.into_inner());
        *depuis = ouvert.then(Instant::now);
        self.accord_ouvert.store(ouvert, Ordering::SeqCst);
    }

    /// Confie (ou confie de nouveau) la question de l'accord à l'App : elle coupe la voix, dit la
    /// question puis la consigne, et rend leurs numéros (`PilotHandle::question_confiee`).
    fn accord_poser(&mut self) {
        let Some(a) = self.accord.as_mut() else { return };
        a.etape = Etape::Demandee { depuis: Instant::now() };
        self.sink.send(AppEvent::Pilot(PilotEvent::QuestionAccord { id: a.id, texte: a.question.clone(), consigne: a.consigne.into() }));
    }

    /// Fin de l'accord en attente : empreintes retenues si accordé, question retirée, phase
    /// d'avant, verdict rendu au demandeur.
    fn accord_fin(&mut self, accorde: bool, motif: &'static str) {
        let Some(a) = self.accord.take() else { return };
        self.accord_marque(false);
        let mut retenu = false;
        if accorde
            && !a.retenir.is_empty()
            && let Some(f) = &a.fichier
        {
            match canal::retenir(f, &a.retenir) {
                Ok(()) => retenu = true,
                Err(e) => warn!("pilote : destinataires confirmés non enregistrés : {e}"),
            }
        }
        // Question ou consigne peut-être encore en route : elles ne doivent plus être dites, l'accord est clos.
        if !matches!(a.etape, Etape::Dite { consigne: None, .. }) {
            self.sink.send(AppEvent::Pilot(PilotEvent::Taire));
        }
        self.sink.send(AppEvent::Pilot(PilotEvent::Question(None)));
        self.set_phase(a.before);
        info!(
            categorie = %a.categorie,
            accorde,
            motif,
            question_dite = matches!(a.etape, Etape::Dite { .. }),
            redites = a.redites,
            attente_ms = a.posee.elapsed().as_millis() as u64,
            "pilote : accord"
        );
        let _ = a.reply.send(Verdict { accorde, motif, retenu });
        // L'icône a pu manquer une vérification du modèle pendant la question.
        if self.active && self.s.check_model && self.s.cerveau != PilotBrain::Claude {
            self.next_check = Some(Instant::now());
        }
    }

    /// La question de l'accord en attente n'a pas pu être dite : refus.
    fn accord_muet(&mut self) {
        self.accord_fin(false, "muet");
        self.notify("Accord refusé : la question n'a pas pu être dite. Rien n'a été fait.", ToastKind::Warning);
    }

    /// Avancement de l'accord en attente, d'après ce que la voix a RÉELLEMENT sorti du texte de la
    /// question (`Desktop::voix_suivi`), jamais d'après ce qui lui a été demandé : dite en entier,
    /// le délai de réponse court ; coupée ou abandonnée avant sa fin, elle est redite ; jamais dite
    /// dans les temps, refus (« muet ») ; sans réponse après elle, refus (« delai »).
    fn accord_tick(&mut self) {
        let Some((etape, posee, delai)) = self.accord.as_ref().map(|a| (a.etape, a.posee, a.delai)) else { return };
        if !self.voix_possible.load(Ordering::SeqCst) || !self.env.desktop.input_ready() {
            self.accord_fin(false, "muet");
            self.notify("Accord refusé : la question ne peut plus être entendue. Rien n'a été fait.", ToastKind::Warning);
            return;
        }
        use crate::voix::Suivi;
        let now = Instant::now();
        let (mut refus, mut redire) = (None, false);
        let suivante = match etape {
            // L'App n'a pas répondu (boucle de messages retenue par un menu, par exemple).
            Etape::Demandee { depuis } => {
                if now >= depuis + ACCORD_CONFIEE_MAX {
                    refus = Some("muet");
                }
                etape
            }
            Etape::Confiee { depuis, question, consigne } => match self.env.desktop.voix_suivi(question) {
                Suivi::Dit { debut, fin } => Etape::Dite { debut, fin, depuis: fin, consigne: Some(consigne) },
                // Coupée (touche du pilote enfoncée pendant la question), abandonnée (l'utilisateur
                // parlait) ou en échec : personne ne l'a entendue en entier.
                Suivi::Perdu => {
                    redire = true;
                    etape
                }
                Suivi::Attente => {
                    if now >= depuis + ACCORD_DEBUT_MAX {
                        refus = Some("muet");
                    }
                    etape
                }
                Suivi::EnCours { debut } => {
                    if now >= debut + ACCORD_QUESTION_MAX {
                        refus = Some("muet");
                    }
                    etape
                }
            },
            Etape::Dite { debut, fin, depuis, consigne } => {
                // Tant que la consigne est dite, le délai de réponse ne court pas.
                let (depuis, consigne) = match consigne.map(|c| (c, self.env.desktop.voix_suivi(c))) {
                    Some((c, Suivi::Attente | Suivi::EnCours { .. })) if now < fin + ACCORD_CONSIGNE_MAX => (now, Some(c)),
                    Some((_, Suivi::Dit { fin: f, .. })) => (f.max(fin), None),
                    Some(_) => (depuis, None),
                    None => (depuis, None),
                };
                if now >= (depuis + delai).min(posee + ACCORD_AVANT_DELAI + delai) {
                    refus = Some("delai");
                }
                Etape::Dite { debut, fin, depuis, consigne }
            }
        };
        if !matches!(suivante, Etape::Dite { .. }) && now >= posee + ACCORD_AVANT_DELAI {
            refus = Some("muet");
        }
        let Some(a) = self.accord.as_mut() else { return };
        if suivante != etape && matches!(suivante, Etape::Dite { .. }) && !matches!(etape, Etape::Dite { .. }) {
            info!(categorie = %a.categorie, redites = a.redites, depuis_demande_ms = now.saturating_duration_since(a.posee).as_millis() as u64, "pilote : question de l'accord dite en entier");
        }
        a.etape = suivante;
        if redire && refus.is_none() {
            if a.redites < ACCORD_REDITES {
                a.redites += 1;
                info!(categorie = %a.categorie, redites = a.redites, "pilote : question de l'accord coupée ou abandonnée avant sa fin, redite");
                self.notify("Question coupée avant la fin : je la redis. Écoutez-la jusqu'au bout, puis répondez.", ToastKind::Info);
                self.accord_poser();
                return;
            }
            refus = Some("muet");
        }
        match refus {
            Some("delai") => {
                self.accord_fin(false, "delai");
                self.refuse("Pas de réponse : je n'ai rien fait.", ToastKind::Info);
            }
            Some(_) => self.accord_muet(),
            None => {}
        }
    }

    /// Phrase reçue pendant un accord en attente. Some(compte rendu) : la phrase s'arrête là ;
    /// None : elle suit son chemin normal (l'accord est alors refusé, sauf phrase d'avant la question).
    ///
    /// Un oui n'accorde que s'il vient du micro, touche maintenue ou phrase entière du mode pilote,
    /// si la question a été dite en entier, et si sa parole a COMMENCÉ après le début réel de la
    /// question (+ 250 ms). Un non refuse d'où qu'il vienne (refuser est sans danger).
    fn accord_phrase(&mut self, u: &Utterance, d: &Decision, current: bool, fragment: bool) -> Option<String> {
        let a = self.accord.as_ref()?;
        let (dite, avant) = match a.etape {
            Etape::Dite { debut, .. } => (true, debut_parole(u) < debut + YES_AFTER_QUESTION),
            _ => (false, true),
        };
        match accord_mot(&u.text, d) {
            Some(true) => {
                let ignore = if u.origine != Origine::Micro {
                    Some(("Un essai ne peut pas donner d'accord.", "oui d'un essai ignoré"))
                } else if !dite {
                    Some((
                        "« Oui » ignoré : la question n'a pas encore été dite en entier. Écoutez-la jusqu'au bout, puis répondez.",
                        "oui ignoré, question pas encore dite en entier",
                    ))
                } else if avant {
                    Some(("« Oui » ignoré : dit avant la question. Écoutez-la, puis répondez.", "oui ignoré, dit avant la question"))
                } else if !(u.ptt || (current && !fragment)) {
                    Some((
                        "« Oui » ignoré : phrase coupée, ou dite hors du mode pilote sans la touche. Maintenez la touche du pilote et redites-le.",
                        "oui ignoré, phrase coupée ou hors du mode pilote",
                    ))
                } else {
                    None
                };
                match ignore {
                    Some((bulle, compte_rendu)) => {
                        info!(segment = u.segment_id, origine = u.origine.nom(), "pilote : oui ignoré pour l'accord en attente");
                        self.record(u, false, "→ pilote (accord, oui ignoré)");
                        self.notify(bulle, ToastKind::Warning);
                        Some(format!("accord : {compte_rendu}"))
                    }
                    None => {
                        self.record(u, true, "→ pilote (accord)");
                        self.accord_fin(true, "oui");
                        self.notify("Accord donné.", ToastKind::Info);
                        Some("accord : oui".into())
                    }
                }
            }
            Some(false) => {
                self.record(u, true, "→ pilote (accord)");
                self.accord_fin(false, "non");
                self.notify("Refusé : rien n'a été fait.", ToastKind::Info);
                Some("accord : non".into())
            }
            // Phrase d'avant la question (transcrite en retard) : elle n'y répond pas.
            None if avant => None,
            None => {
                self.accord_fin(false, "autre_phrase");
                self.notify("Accord refusé : une autre phrase a été dite. Rien n'a été fait.", ToastKind::Info);
                None
            }
        }
    }

    /// Fin du traitement d'une phrase : UNE ligne de mesure, compte rendu pour l'App et les essais.
    fn traitee(&mut self, u: &Utterance, decision: &'static str, entree: Instant, outcome: String, task_started: bool) {
        let fin = Instant::now();
        let ms = |a: Instant, b: Instant| b.saturating_duration_since(a).as_millis() as u64;
        info!(
            segment = u.segment_id,
            decision,
            origine = u.origine.nom(),
            ptt = u.ptt,
            audio_ms = u.audio_ms,
            inference_ms = u.inference_ms,
            // Fin réelle de la parole → fin détectée (silence attendu par la détection de voix).
            detection_ms = ms(u.speech_end_at, u.detected_at),
            transcription_ms = ms(u.detected_at, u.transcribed_at),
            attente_ms = ms(u.transcribed_at, entree),
            action_ms = ms(entree, fin),
            total_ms = ms(u.detected_at, fin),
            // Fin réelle de la parole → fin du traitement (ordre exécuté, ou demande confiée à Claude).
            depuis_fin_parole_ms = ms(u.speech_end_at, fin),
            vers_claude = self.vers_claude.is_some(),
            lecture = self.lecture_lancee,
            "pilote : phrase traitée"
        );
        self.phrase = None;
        self.diffusion.diffuser(canal::Obs::Traite {
            segment: u.segment_id,
            resultat: outcome.clone(),
            tache: task_started,
            claude: self.vers_claude,
            lecture: self.lecture_lancee || self.lecture_refusee.is_some(),
            differe: self.pending_delegation.as_ref().is_some_and(|d| d.1 == u.segment_id),
        });
        self.lecture_non_attendue();
        if decision != "vide" {
            self.sink.send(AppEvent::Pilot(PilotEvent::Handled { segment_id: u.segment_id, outcome, task_started }));
        }
    }

    /// Lecture demandée mais non attendue : les essais apprennent qu'elle est en échec (après le
    /// compte rendu de la phrase, ou de la demande différée).
    fn lecture_non_attendue(&mut self) {
        if let Some(motif) = self.lecture_refusee.take() {
            self.diffusion.diffuser(canal::Obs::Lecture { ok: false, caracteres: 0, motif, claude: None });
        }
    }

    /// Demande différée qui ne partira pas : dit aux essais, jamais laissée sans suite.
    fn abandonner_differee(&mut self, pourquoi: &str) {
        if let Some((_, segment)) = self.pending_delegation.take() {
            self.resultat(segment, false, false, format!("demande abandonnée : {pourquoi}"));
            self.diffusion.diffuser(canal::Obs::Differee { segment, ok: false, claude: None, lecture: false });
        }
    }

    fn on_utterance(&mut self, u: Utterance) {
        let entree = Instant::now();
        self.vers_claude = None;
        self.lecture_lancee = false;
        self.lecture_refusee = None;
        self.phrase = Some((u.segment_id, u.speech_end_at, u.origine));
        // Index en mémoire (copie partagée) : aucune attente sur SQLite ni sur un scan.
        let index = self.env.kb.as_ref().map(|k| k.index());
        let resolver = quick::Resolver::new(index.as_deref(), &self.s);
        let mut decision = classify_with(&u.text, &self.words, self.s.quick_commands, &resolver);
        drop(index);
        let claude = self.s.cerveau == PilotBrain::Claude;
        if claude {
            decision = to_claude(decision, &u.text, u.ptt);
            // « Arrête » pendant une tâche Freefall : c'est elle qui agit, donc elle qu'on arrête.
            if self.task.is_some() && decision == Decision::Session(claude::Cmd::Interrupt) {
                decision = Decision::Control(PilotControl::Stop);
            }
        }
        // Hors du mode pilote, seule la touche maintenue donne des ordres.
        let current = u.ptt || (self.active && u.segment_id >= self.first_segment);
        if self.env.log_text {
            info!(segment = u.segment_id, "pilote, phrase : {}", u.text);
        }
        // Morceau d'une parole coupée de force : le segment coupé, ou celui qui le suit.
        let after_cut = std::mem::replace(&mut self.prev_forced_cut, u.forced_cut);
        let fragment = !u.ptt && (u.forced_cut || after_cut);
        let mut task_started = false;
        let name = decision_name(&decision);
        if self.accord.is_some()
            && decision != Decision::Empty
            && let Some(outcome) = self.accord_phrase(&u, &decision, current, fragment)
        {
            // « Arrête » : l'accord est refusé, et rien ne doit être dit ensuite, donc pas non plus
            // la réponse de ChatGPT attendue ou gardée pendant l'accord.
            let arret = matches!(decision, Decision::Control(PilotControl::Stop) | Decision::Session(claude::Cmd::Interrupt))
                || matches!(crate::voicecmd::normalize(&u.text).as_str(), "stop" | "arrete");
            let outcome = if arret {
                self.sink.send(AppEvent::Pilot(PilotEvent::Taire));
                let outcome = if self.drop_reading() {
                    self.notify("ChatGPT : réponse non lue (arrêt demandé).", ToastKind::Info);
                    format!("{outcome} ; attente de la réponse de ChatGPT abandonnée")
                } else {
                    outcome
                };
                // Le refus est déjà rendu au demandeur ; « arrête » arrête aussi ce qui travaille :
                // la tâche Freefall, sinon la conversation Claude (elle ne finit pas son tour, et
                // sa réponse n'est pas dite). Un simple « non » ne passe pas ici.
                if self.task.is_some() {
                    self.stop("Ajanony");
                    format!("{outcome} ; arrêt de la tâche demandé")
                } else if claude {
                    let s = self.session(claude::Cmd::Interrupt);
                    format!("{outcome} ; {s}")
                } else {
                    outcome
                }
            } else {
                outcome
            };
            self.traitee(&u, "accord", entree, outcome, false);
            return;
        }
        // « Ajanony » abandonne aussi l'attente de la réponse de ChatGPT.
        let mut reading_dropped = false;
        if matches!(decision, Decision::Control(PilotControl::Stop) | Decision::Session(claude::Cmd::Interrupt)) {
            self.sink.send(AppEvent::Pilot(PilotEvent::Taire));
            reading_dropped = self.drop_reading();
        }
        let outcome: String = match decision {
            Decision::Empty => {
                self.traitee(&u, name, entree, "vide : rien à faire".into(), false);
                return;
            }
            Decision::Control(PilotControl::Stop) if reading_dropped && self.task.is_none() => {
                self.record(&u, true, "→ pilote");
                // Claude travaille peut-être en même temps : « Ajanony » l'arrête aussi.
                if claude {
                    self.session(claude::Cmd::Interrupt);
                }
                self.notify("ChatGPT : réponse non lue (arrêt demandé).", ToastKind::Info);
                "attente de la réponse de ChatGPT abandonnée (Ajanony)".into()
            }
            Decision::Control(PilotControl::Stop) => {
                self.record(&u, self.task.is_some(), "→ pilote");
                if self.task.is_some() {
                    self.stop("Ajanony");
                    "arrêt de la tâche demandé (Ajanony)".into()
                } else if claude {
                    self.session(claude::Cmd::Interrupt)
                } else {
                    self.notify("Aucune tâche en cours.", ToastKind::Info);
                    "Ajanony : aucune tâche".into()
                }
            }
            Decision::Control(c) if fragment => {
                // Oui / non dans un morceau de phrase : jamais pris pour une réponse.
                self.record(&u, false, "→ pilote (phrase coupée)");
                let w = if c == PilotControl::Yes { "Eny" } else { "Tsia" };
                info!(segment = u.segment_id, "pilote : « {w} » ignoré (phrase coupée)");
                format!("{w} ignoré : phrase coupée")
            }
            Decision::Control(PilotControl::Yes)
                if u.origine == Origine::Essai && self.task.as_ref().is_some_and(|t| t.confirm.is_some()) =>
            {
                // Phrase injectée par le canal dans le pilote de l'application : la confirmation
                // d'un geste est réservée à la voix de l'utilisateur.
                info!(segment = u.segment_id, "pilote : « Eny » d'un essai ignoré (confirmation réservée à la voix)");
                self.record(&u, false, "→ pilote (Eny d'un essai)");
                self.notify("Un essai ne peut pas confirmer : dites « Eny » vous-même.", ToastKind::Warning);
                "Eny ignoré : un essai ne peut pas confirmer".into()
            }
            Decision::Control(PilotControl::Yes)
                if self
                    .task
                    .as_ref()
                    .and_then(|t| t.confirm.as_ref())
                    .is_some_and(|(_, _, asked)| u.detected_at < *asked + YES_AFTER_QUESTION) =>
            {
                // Parole finie avant la question : un « Eny » pour la question précédente (dit deux
                // fois, transcrit en retard). Jamais pris pour un oui à celle-ci.
                info!(segment = u.segment_id, "pilote : « Eny » ignoré (dit avant la question en attente)");
                self.record(&u, false, "→ pilote (Eny d'avant la question)");
                self.refuse("« Eny » ignoré : dit avant cette question. Écoutez-la, puis redites « Eny ».", ToastKind::Warning);
                "Eny ignoré : dit avant la question".into()
            }
            Decision::Control(c) => {
                let yes = c == PilotControl::Yes;
                let pending = self.task.as_ref().is_some_and(|t| t.confirm.is_some());
                self.record(&u, pending, "→ pilote");
                if pending {
                    self.answer(yes, if yes { "Eny" } else { "Tsia" });
                    format!("confirmation : {}", if yes { "oui (Eny)" } else { "non (Tsia)" })
                } else if claude && u.ptt {
                    // Réponse à une question de Claude.
                    self.session(claude::Cmd::Say(if yes { "Oui." } else { "Non." }.into()))
                } else {
                    self.refuse("Rien à confirmer.", ToastKind::Info);
                    format!("{} : rien à confirmer", if yes { "Eny" } else { "Tsia" })
                }
            }
            Decision::Session(c) if current && !fragment => {
                // « Ouvre X et … » : X ouvert ici d'abord (vérifié), Claude en est prévenu.
                let (c, ouverture) = match c {
                    claude::Cmd::Say(t) if self.task.is_none() => {
                        let (t, ouverture) = self.open_before_claude(t);
                        (claude::Cmd::Say(t), ouverture)
                    }
                    c => (c, None),
                };
                let r = self.session(c);
                self.record(&u, !r.contains("refusée"), "→ Claude");
                // Le compte rendu dit ce que Sooavoice a fait lui-même avant Claude, et s'il l'a constaté.
                match ouverture {
                    Some(o) => format!("{r} (ouverture avant : {o})"),
                    None => r,
                }
            }
            Decision::Delegate(d) if self.task.is_some() && current && !fragment => {
                // Jamais de délégation pendant une tâche : elle est arrêtée d'abord, la demande
                // part à sa fin (Freefall ne tape plus rien).
                let agent = d.agent.name();
                self.record(&u, true, &format!("→ {agent} (après arrêt de la tâche)"));
                info!(segment = u.segment_id, agent, "pilote : délégation, tâche Freefall arrêtée d'abord");
                // Une demande différée plus ancienne est remplacée : elle ne partira pas.
                self.abandonner_differee("remplacée par une autre demande");
                self.pending_delegation = Some((d, u.segment_id));
                self.stop("délégation");
                format!("délégation à {agent} différée : elle partira après l'arrêt de la tâche")
            }
            _ if self.task.is_some() => {
                self.record(&u, false, "→ pilote (tâche en cours)");
                self.refuse("Tâche en cours : dites « Ajanony » pour l'arrêter.", ToastKind::Info);
                "ignorée : tâche en cours".into()
            }
            _ if !current => {
                // Phrase transcrite après la sortie du mode pilote : rien ne doit agir.
                info!(segment = u.segment_id, "pilote : ordre ignoré (mode pilote quitté)");
                self.record(&u, false, "→ pilote (mode quitté)");
                self.refuse("Mode pilote quitté : ordre ignoré.", ToastKind::Info);
                "ignorée : mode pilote quitté".into()
            }
            _ if fragment => {
                // Ordre tronqué (parole trop longue, coupée) : ni tâche ni ordre simple.
                info!(segment = u.segment_id, coupe = u.forced_cut, "pilote : ordre ignoré (phrase coupée)");
                self.record(&u, false, "→ pilote (phrase coupée)");
                if !after_cut {
                    self.refuse("Ordre trop long (coupé) : ignoré. Redites-le plus brièvement.", ToastKind::Warning);
                }
                "ignorée : phrase coupée".into()
            }
            // Traitée plus haut (phrase courante et entière).
            Decision::Session(_) => "ignorée".into(),
            Decision::TooShort(t) => {
                info!(segment = u.segment_id, "pilote : ordre ignoré (trop court)");
                self.record(&u, false, "→ pilote (trop court)");
                // Bulle seule : en mains libres, chaque bruit de la pièce ferait parler la voix.
                self.notify(
                    format!("Ordre non compris : « {t} ». Dites un ordre complet, ou « Ajanony », « Eny », « Tsia » seuls."),
                    ToastKind::Info,
                );
                "ignorée : trop courte pour une tâche".into()
            }
            Decision::Delegate(d) => {
                let agent = d.agent.name();
                let r = self.delegate(d);
                self.record(&u, r.is_ok(), &format!("→ {agent}"));
                match r {
                    Ok(msg) => {
                        // Seul l'envoi à ChatGPT est relu (`delegate::execute`).
                        self.resultat(u.segment_id, true, agent == delegate::Agent::ChatGpt.name(), delegate::reserve_chatgpt().unwrap_or(""));
                        self.notify(msg, ToastKind::Info);
                        format!("délégation : {agent}")
                    }
                    Err(e) => {
                        self.resultat(u.segment_id, false, false, e.clone());
                        self.failed(&u.text, &e, format!("{agent} : demande non envoyée ({e})"));
                        format!("délégation refusée : {agent} ({e})")
                    }
                }
            }
            Decision::Learn(order) => {
                let r = self.learn(order);
                self.record(&u, r.is_ok(), "→ pilote");
                match r {
                    Ok(msg) => {
                        self.notify(msg, ToastKind::Info);
                        "apprentissage : alias modifié".into()
                    }
                    Err(msg) => {
                        self.refuse(msg, ToastKind::Warning);
                        "apprentissage : rien retenu".into()
                    }
                }
            }
            Decision::Arrange(order) => {
                // Journal et résultat : le type de l'ordre, jamais les noms dits.
                let d = order.kind();
                let r = {
                    let index = self.env.kb.as_ref().map(|k| k.index());
                    let ctx = arrange::Ctx { kb: index.as_deref(), threshold: self.s.seuil_correspondance };
                    self.env.desktop.arrange(&order, &ctx)
                };
                self.record(&u, r.is_ok(), "→ pilote");
                match r {
                    Ok(o) => {
                        info!(segment = u.segment_id, ordre = d, verifie = o.verified, "pilote : rangement fait");
                        self.resultat(u.segment_id, true, o.verified, "");
                        self.notify(o.message, ToastKind::Info);
                        format!("rangement : {d}{}", if o.verified { " (constaté)" } else { " (non vérifié)" })
                    }
                    Err(e) => {
                        // Le motif nomme les fenêtres dites : au journal seulement si le texte y est permis.
                        if self.env.log_text {
                            warn!(segment = u.segment_id, ordre = d, "pilote : rangement refusé : {e}");
                        } else {
                            warn!(segment = u.segment_id, ordre = d, motif_caracteres = e.chars().count(), "pilote : rangement refusé");
                        }
                        self.resultat(u.segment_id, false, false, e.clone());
                        // Rien à annuler : Claude n'y pourrait rien.
                        if order == arrange::ArrangeOrder::Undo {
                            self.refuse(arrange::capitalize(&e), ToastKind::Warning);
                        } else {
                            self.failed(&u.text, &e, arrange::capitalize(&e));
                        }
                        format!("rangement refusé : {d}")
                    }
                }
            }
            Decision::Quick(q) => {
                let d = q.describe();
                // Journal : type de l'ordre et source de la résolution, jamais l'adresse ni le nom.
                let kind = q.kind();
                let source = {
                    let index = self.env.kb.as_ref().map(|k| k.index());
                    quick::resolution(&u.text, &quick::Resolver::new(index.as_deref(), &self.s))
                };
                // « ferme X » : seulement si X est au premier plan (vérifié encore à l'exécution).
                let r = match &q {
                    QuickCommand::CloseWindow { name: Some(n) }
                        if !self.env.desktop.foreground().is_some_and(|f| quick::close_matches(n, &f.exe, &f.title)) =>
                    {
                        Err(quick::not_in_front(n))
                    }
                    QuickCommand::Refused { message } => Err(message.clone()),
                    QuickCommand::Unknown { name } => Err(format!("« {name} » : nom inconnu, rien n'est ouvert")),
                    _ => self.env.desktop.quick(&q),
                };
                self.record(&u, r.is_ok(), "→ pilote");
                match r {
                    Ok(effet) => {
                        // Le score de la cible ne monte que si l'ouverture a été constatée.
                        if effet.verifie {
                            self.success(&q);
                        }
                        info!(
                            segment = u.segment_id,
                            ordre = kind,
                            resolution = source,
                            execution_ms = effet.execution_ms,
                            fenetre_ms = effet.fenetre_ms,
                            verifie = effet.verifie,
                            "pilote : ordre simple exécuté"
                        );
                        self.resultat(u.segment_id, true, effet.verifie, effet.note.clone().unwrap_or_default());
                        // Ouverture lancée mais non constatée : dit, jamais passé sous silence.
                        if let Some(n) = effet.note.as_deref().filter(|_| !effet.verifie) {
                            self.notify(format!("Ouverture non vérifiée : {n}"), ToastKind::Warning);
                        }
                        format!("ordre simple : {kind} ({})", effet.compte_rendu())
                    }
                    Err(e) => {
                        if self.env.log_text {
                            warn!(segment = u.segment_id, ordre = kind, resolution = source, "pilote : ordre simple refusé : {e}");
                        } else {
                            warn!(segment = u.segment_id, ordre = kind, resolution = source, motif_caracteres = e.chars().count(), "pilote : ordre simple refusé");
                        }
                        self.resultat(u.segment_id, false, false, e.clone());
                        let msg = if matches!(q, QuickCommand::CloseWindow { .. } | QuickCommand::Refused { .. } | QuickCommand::Unknown { .. }) {
                            e.clone()
                        } else {
                            format!("Ordre non exécuté ({d}) : {e}")
                        };
                        self.failed(&u.text, &e, msg);
                        format!("ordre simple refusé : {kind}")
                    }
                }
            }
            Decision::Task(text) => {
                // Jamais de tâche pendant un accord en attente (phrase dite avant la question) : la
                // confirmation de Freefall et l'accord se disputeraient le même oui.
                if self.accord.is_some() {
                    self.accord_fin(false, "occupe");
                    self.notify("Accord refusé : une tâche démarre. Rien n'a été fait pour la demande en attente.", ToastKind::Warning);
                }
                let r = self.launch(&text);
                self.record(&u, r.is_ok() || claude, "→ Freefall");
                match r {
                    Ok(()) => {
                        task_started = true;
                        "tâche Freefall lancée".into()
                    }
                    Err(e) => {
                        self.resultat(u.segment_id, false, false, e.clone());
                        if claude {
                            self.relay(&claude::Reprise { demande: &text, statut: "non lancée", detail: &e, etapes: &[], refus: false });
                        }
                        format!("tâche non lancée : {e}")
                    }
                }
            }
        };
        self.traitee(&u, name, entree, outcome, task_started);
    }

    /// Ouverture réussie par un ordre simple : score de la cible augmenté (jamais une recherche,
    /// jamais un site de la liste noire : pas de trace de banque ou de santé dans la base).
    fn success(&self, q: &QuickCommand) {
        if let (Some(kb), Some(key)) = (&self.env.kb, q.learn_key())
            && !kb::privacy::blacklisted(&key, &self.s.sites_liste_noire)
        {
            kb.success(&key);
        }
    }

    /// « Ouvre X et <suite> » dit à Claude, avec X connu : X est ouvert ICI d'abord (effet constaté),
    /// puis Claude reçoit la phrase précédée d'une note factuelle entre crochets (ce qui est ouvert,
    /// ce qui est constaté, ce qui ne l'est pas ; règle de connexion si la suite en est une).
    /// Ouverture en échec : la note dit « tenté, sans le constater » et le motif (Claude regarde
    /// avant de rouvrir). Nom inconnu, pas de suite : la phrase part telle quelle. Rend aussi ce qui
    /// a été constaté de l'ouverture, pour le compte rendu de la phrase (None : rien d'ouvert ici).
    fn open_before_claude(&mut self, text: String) -> (String, Option<&'static str>) {
        if !self.s.quick_commands {
            return (text, None);
        }
        let index = self.env.kb.as_ref().map(|k| k.index());
        let prefix = quick::open_prefix_with(&text, &quick::Resolver::new(index.as_deref(), &self.s));
        drop(index);
        let Some(quick::Prefix { cmd: q, login }) = prefix else { return (text, None) };
        if !matches!(q, QuickCommand::Open { .. } | QuickCommand::Url { .. } | QuickCommand::Chrome { .. }) {
            return (text, None);
        }
        match self.env.desktop.quick(&q) {
            Ok(effet) => {
                if effet.verifie {
                    self.success(&q);
                }
                let login = login || quick::wants_login(&text);
                info!(
                    ordre = q.kind(),
                    execution_ms = effet.execution_ms,
                    fenetre_ms = effet.fenetre_ms,
                    verifie = effet.verifie,
                    connexion = login,
                    "pilote : ouvert avant la demande à Claude"
                );
                let constat = if effet.verifie { "constatée" } else { "lancée, non vérifiée" };
                self.ouverture_observee(true, effet.verifie);
                (format!("{} {text}", quick::note_prefixe(&q, &effet, login)), Some(constat))
            }
            Err(e) => {
                // L'ouverture a pu être lancée sans être constatée (fenêtre apparue trop tard ou
                // restée derrière) : Claude en est prévenu, pour regarder avant de rouvrir.
                warn!(ordre = q.kind(), motif_caracteres = e.chars().count(), "pilote : ouverture avant la demande à Claude en échec, Claude prévenu");
                let login = login || quick::wants_login(&text);
                self.ouverture_observee(false, false);
                (format!("{} {text}", quick::note_prefixe_echec(&q, &e, login)), Some("en échec"))
            }
        }
    }

    /// Ouverture faite par Sooavoice avant la demande à Claude : son résultat réel va aux essais
    /// en cours, à part du résultat de la demande (elle continue vers Claude quel qu'il soit, et
    /// une ouverture constatée ne dit pas que la demande est faite).
    fn ouverture_observee(&self, ok: bool, verifie: bool) {
        if let Some((segment, ..)) = self.phrase {
            self.diffusion.diffuser(canal::Obs::Ouverture { segment, ok, verifie });
        }
    }

    /// Conversation Claude permanente. Rend le résultat (journal) ; la bulle vient du fil
    /// `sv-claude`, ou d'ici sans lui.
    fn session(&mut self, cmd: claude::Cmd) -> String {
        let (dir, pc_md) = claude_paths(&self.env);
        let notee = self.noter_demande(&cmd);
        match self.env.desktop.session(&cmd, dir, pc_md) {
            Ok(msg) => {
                if matches!(cmd, claude::Cmd::Say(_)) {
                    self.vers_claude = Some(claude::demandes_postees());
                }
                // Confiée au fil de la conversation sans que son effet soit connu ici (une demande
                // `Say` est suivie par son relevé) : « … : demandé », jamais le nom d'un fait.
                let en_file = msg.is_none() && !matches!(cmd, claude::Cmd::Say(_));
                if let Some(m) = msg {
                    self.notify(m, ToastKind::Info);
                }
                if en_file { format!("{} : demandé", cmd.describe()) } else { cmd.describe().into() }
            }
            Err(e) => {
                self.oublier_demande(notee);
                warn!("pilote : {} refusée : {e}", cmd.describe());
                self.refuse(format!("Claude : {e}"), ToastKind::Warning);
                format!("{} refusée : {e}", cmd.describe())
            }
        }
    }

    /// Avant de confier une demande à la conversation Claude : la fin de parole de la phrase en
    /// cours est notée sous le numéro que la demande va prendre (ce fil est le seul à en confier),
    /// pour que son écriture et sa réponse soient mesurées depuis la fin de la parole.
    fn noter_demande(&self, cmd: &claude::Cmd) -> Option<u64> {
        let (claude::Cmd::Say(_), Some((segment, fin_parole, origine))) = (cmd, self.phrase) else { return None };
        let seq = claude::demandes_postees() + 1;
        self.diffusion.noter_demande(seq, segment, fin_parole, origine.nom());
        Some(seq)
    }

    /// Demande notée mais non partie : sa note ne doit pas prêter sa phrase à la demande suivante
    /// (qui prendra le même numéro).
    fn oublier_demande(&self, notee: Option<u64>) {
        if let Some(seq) = notee.filter(|s| claude::demandes_postees() < *s) {
            self.diffusion.oublier_demande(seq);
        }
    }

    /// Ordre direct en échec : Claude regarde l'écran et l'adapte ; sans lui, l'échec est dit.
    /// Écran verrouillé : il n'y verrait rien non plus.
    fn failed(&mut self, demande: &str, motif: &str, bulle: String) {
        if self.s.cerveau != PilotBrain::Claude || motif.contains("verrouillé") {
            self.refuse(bulle, ToastKind::Warning);
            return;
        }
        info!("pilote : ordre en échec transmis à Claude");
        self.notify(format!("{bulle}{TAKEN_OVER}"), ToastKind::Warning);
        self.dire(ORDER_TAKEN_OVER_SAID);
        self.session(claude::Cmd::Say(claude::echec_message(demande, motif)));
    }

    /// Tâche que Freefall n'a pas finie : la conversation Claude la reprend.
    fn relay(&mut self, r: &claude::Reprise) {
        info!(statut = r.statut, etapes = r.etapes.len(), "pilote : tâche Freefall transmise à Claude");
        self.dire(TAKEN_OVER_SAID);
        self.session(claude::Cmd::Say(r.message()));
    }

    /// Demande déléguée à Claude Code ou ChatGPT : conversation en cours si la fenêtre au premier
    /// plan est la leur (et aucun dossier n'est nommé), sinon nouvelle. Rend la bulle de succès.
    /// Journal sans le texte de la demande.
    fn delegate(&mut self, mut d: delegate::Delegation) -> Result<String, String> {
        use delegate::{Agent, Mode};
        // « … et lis-moi la réponse » : la suite n'est pas écrite dans ChatGPT, la réponse est lue.
        let read = d.agent == Agent::ChatGpt && delegate::read_aloud(&d.text).map(|t| d.text = t).is_some();
        let request = if read { format!("ChatGPT, {} (puis lire sa réponse à voix haute)", d.text) } else { String::new() };
        // Toute nouvelle demande à ChatGPT remplace la conversation attendue : le lecteur en cours
        // prendrait la réponse à celle-ci pour la sienne.
        if d.agent == Agent::ChatGpt && self.drop_reading() {
            self.notify(REPLY_DROPPED, ToastKind::Info);
        }
        let fg = if d.folder.is_none() { self.env.desktop.foreground() } else { None };
        let here = d.agent == Agent::Claude
            && fg.as_ref().is_some_and(|f| crate::win::foreground::is_terminal(&f.exe, &f.class))
            && self.env.desktop.claude_in_foreground();
        let cont = fg.as_ref().is_some_and(|f| delegate::continues(d.agent, &f.exe, &f.title, &f.class, here));
        let (dir, pc_md) = claude_paths(&self.env);
        // Ni dossier nommé ni terminal Claude devant l'utilisateur : la conversation permanente.
        if self.s.cerveau == PilotBrain::Claude && d.agent == Agent::Claude && !cont && d.folder.is_none() && d.folder_missing.is_none() {
            let cmd = claude::Cmd::Say(d.text);
            let notee = self.noter_demande(&cmd);
            let r = self.env.desktop.session(&cmd, dir, pc_md);
            if r.is_ok() {
                self.vers_claude = Some(claude::demandes_postees());
            } else {
                self.oublier_demande(notee);
            }
            return r.map(|m| m.unwrap_or_else(|| "Claude : demande transmise".into()));
        }
        let index = self.env.kb.as_ref().map(|k| k.index());
        let chatgpt_app = delegate::chatgpt_target(index.as_deref());
        drop(index);
        let default_dir = delegate::default_dir();
        let dir_missing = d.folder_missing.is_some() || d.folder.as_ref().is_some_and(|f| !std::path::Path::new(&f.path).is_dir());
        let mut dir_label = match &d.folder {
            Some(f) => f.name.clone(),
            None => "ClaudePilote".to_string(),
        };
        if let Some(f) = &d.folder
            && !std::path::Path::new(&f.path).is_dir()
        {
            dir_label = format!("ClaudePilote, « {} » introuvable", f.name);
        }
        if let Some(m) = &d.folder_missing {
            dir_label = format!("ClaudePilote, « {m} » introuvable");
        }
        let plan = delegate::Plan {
            agent: d.agent,
            mode: if cont { Mode::Continue } else { Mode::New },
            text: d.text,
            dir: d.folder.map(|f| PathBuf::from(f.path)),
            dir_label,
            default_dir,
            pc_md,
            chatgpt_app,
            dir_missing,
        };
        info!(
            agent = d.agent.name(),
            suite = cont,
            dossier_nomme = plan.dir.is_some(),
            caracteres = plan.text.chars().count(),
            "pilote : délégation"
        );
        match self.env.desktop.delegate(&plan) {
            Ok(()) if read => Ok(match self.await_reply(request) {
                Ok(()) => format!("{}, {REPLY_AWAITED}", plan.sent_message()),
                // La demande est partie : jamais un échec qui la ferait renvoyer.
                Err(e) => {
                    // Catégorie seule : le motif peut citer l'écran.
                    let categorie = chatgpt::categorie(&e);
                    warn!(motif = categorie, "pilote : réponse de ChatGPT non attendue");
                    self.lecture_refusee = Some(categorie);
                    self.dire("La demande est partie dans ChatGPT, mais je ne peux pas lire sa réponse.");
                    format!("{}, mais sa réponse ne sera pas lue ({e})", plan.sent_message())
                }
            }),
            Ok(()) => {
                // Réponse non demandée : son repère n'est pas gardé.
                if plan.agent == Agent::ChatGpt {
                    delegate::forget_reply();
                }
                Ok(plan.sent_message())
            }
            Err(e) => {
                // Jamais le nom d'un dossier dit à la voix dans le journal ; le motif peut citer
                // l'écran (titre de fenêtre, début de réponse) : seulement si le texte y est permis.
                if self.env.log_text {
                    warn!(agent = d.agent.name(), action = %plan.describe_redacted(), "pilote : délégation refusée : {e}");
                } else {
                    warn!(agent = d.agent.name(), action = %plan.describe_redacted(), motif_caracteres = e.chars().count(), "pilote : délégation refusée");
                }
                Err(e)
            }
        }
    }

    /// Lance le fil `sv-lecture`, qui attend la réponse de ChatGPT sans bloquer ce fil ; son
    /// résultat revient par `read_rx` (`on_reply`). Une attente plus ancienne est abandonnée.
    fn await_reply(&mut self, request: String) -> Result<(), String> {
        let reader = self.env.desktop.chatgpt_reader()?;
        self.drop_reading();
        self.reading_id += 1;
        let id = self.reading_id;
        let abandon = Arc::new(AtomicBool::new(false));
        let (stop, tx, sink) = (abandon.clone(), self.read_tx.clone(), self.sink.clone());
        std::thread::Builder::new()
            .name("sv-lecture".into())
            .spawn(move || {
                let patience = || {
                    if !stop.load(Ordering::SeqCst) {
                        sink.send(AppEvent::Notify { text: CHATGPT_THINKING.into(), kind: ToastKind::Info });
                    }
                };
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| reader(&stop, &patience)))
                    .unwrap_or_else(|_| Err("erreur interne pendant la lecture".into()));
                let _ = tx.send((id, r));
            })
            .map_err(|e| format!("fil de lecture non créé : {e}"))?;
        info!("pilote : réponse de ChatGPT attendue");
        self.reading = Some(Reading { id, abandon, request, depuis: Instant::now() });
        self.lecture_lancee = true;
        Ok(())
    }

    /// Abandonne l'attente de la réponse de ChatGPT, s'il y en a une. Vrai si c'était le cas.
    fn drop_reading(&mut self) -> bool {
        self.reply_held = None;
        let Some(r) = self.reading.take() else { return false };
        r.abandon.store(true, Ordering::SeqCst);
        info!(attente_ms = r.depuis.elapsed().as_millis() as u64, "pilote : attente de la réponse de ChatGPT abandonnée");
        self.diffusion.diffuser(canal::Obs::Lecture { ok: false, caracteres: 0, motif: "abandon", claude: None });
        true
    }

    /// Fin du fil `sv-lecture` : réponse dite en entier, ou échec repris par Claude (avec le motif).
    /// Pendant un accord, la voix ne dit que sa question : la réponse attend qu'il soit clos.
    /// Journal : des longueurs et une catégorie, jamais la réponse.
    fn on_reply(&mut self, id: u64, r: Result<String, String>) {
        if self.accord.is_some() {
            if self.reading.as_ref().is_some_and(|x| x.id == id) {
                info!("pilote : réponse de ChatGPT gardée jusqu'à la fin de l'accord");
                self.reply_held = Some((id, r));
            }
            return;
        }
        let Some(reading) = self.reading.take_if(|x| x.id == id) else {
            debug!("pilote : réponse de ChatGPT ignorée (attente abandonnée)");
            return;
        };
        let attente_ms = reading.depuis.elapsed().as_millis() as u64;
        match r {
            Ok(t) => match parole::lecture(&t) {
                Some(lu) => {
                    let lus = lu.chars().count();
                    info!(caracteres = t.chars().count(), lus, attente_ms, "pilote : réponse de ChatGPT à lire");
                    self.notify(chatgpt_bubble(&lu), ToastKind::Info);
                    self.dire(CHATGPT_REPLIES_SAID);
                    // Aux essais AVANT de la confier à l'App : « confiée » n'est pas « dite », la
                    // voix seule le dira (`Obs::Voix { lecture }`, puis son suivi).
                    self.diffusion.diffuser(canal::Obs::Lecture { ok: true, caracteres: lus, motif: "confiee", claude: None });
                    self.sink.send(AppEvent::Pilot(PilotEvent::Lire(lu)));
                }
                None => {
                    info!(caracteres = t.chars().count(), attente_ms, "pilote : réponse de ChatGPT sans rien à dire");
                    self.refuse("ChatGPT a répondu, mais rien ne se lit à voix haute : la réponse est à l'écran.", ToastKind::Warning);
                    self.diffusion.diffuser(canal::Obs::Lecture { ok: false, caracteres: 0, motif: "rien_a_dire", claude: None });
                }
            },
            Err(e) => {
                let categorie = chatgpt::categorie(&e);
                warn!(motif = categorie, attente_ms, "pilote : réponse de ChatGPT non lue");
                let motif = format!("la demande est bien partie dans ChatGPT (ne la renvoie pas), mais sa réponse n'a pas pu être lue : {e}");
                self.vers_claude = None;
                self.failed(&reading.request, &motif, format!("ChatGPT : réponse non lue ({e})"));
                self.diffusion.diffuser(canal::Obs::Lecture { ok: false, caracteres: 0, motif: categorie, claude: self.vers_claude });
            }
        }
    }

    /// « Retiens : X, c'est Y » / « Oublie X » : bulle de confirmation (Ok) ou d'échec (Err).
    fn learn(&mut self, order: kb::learn::LearnOrder) -> Result<String, String> {
        use kb::learn::LearnOrder;
        let Some(handle) = self.env.kb.clone() else {
            return Err("Base de connaissance désactivée ([pilot] connaissance) : rien retenu.".into());
        };
        match order {
            LearnOrder::Remember { name, key, value } => {
                let index = handle.index();
                let r = quick::Resolver::new(Some(&*index), &self.s);
                let Some((target, label)) = quick::learn_target(&value, &r) else {
                    info!("pilote : apprentissage refusé (cible introuvable)");
                    return Err(format!("« {value} » introuvable : rien retenu."));
                };
                drop(index);
                // Site de la liste noire (banque, santé…) : jamais dans la base ni dans PC.md.
                if let kb::AliasTarget::Site(u) = &target
                    && kb::privacy::host_of(u).is_some_and(|h| kb::privacy::blacklisted(&h, &self.s.sites_liste_noire))
                {
                    info!("pilote : apprentissage refusé (site de la liste noire)");
                    return Err("Site de la liste noire : rien retenu.".into());
                }
                let msg = kb::learn::remembered_message(&name, &label);
                info!(nature = target.kind_str(), "pilote : alias appris");
                handle.learn(kb::Alias { key, name, target, label });
                Ok(msg)
            }
            LearnOrder::Forget { name, key } => match handle.forget(&key) {
                Some(_) => {
                    info!("pilote : alias oublié");
                    Ok(format!("Oublié : {name}"))
                }
                None => Err(format!("Aucun alias « {name} » à oublier.")),
            },
        }
    }

    /// Modèle attendu dans Magnitude : celui que Freefall demandera (voir `magnitude::model_id`).
    fn model(&self) -> Option<String> {
        let modele_txt = self.env.work_dir.join("modele.txt");
        magnitude::model_id(&self.s.model, self.env.freefall_config.as_deref(), Some(&modele_txt))
    }

    /// Entrée dans le mode pilote : l'icône dit tout de suite si le modèle répond, puis le
    /// modèle est préchauffé.
    fn check(&mut self) {
        // Question d'accord affichée : la phase « confirmation » reste (vérifié à la réponse).
        if self.accord.is_some() {
            return;
        }
        // Claude est le cerveau : le modèle local ne sert qu'à « Freefall, … », vérifié au lancement.
        if self.task.is_some() || self.s.cerveau == PilotBrain::Claude {
            self.next_check = None;
            return;
        }
        let model = self.model();
        if self.s.check_model {
            self.next_check = Some(Instant::now() + RECHECK_EVERY);
            match magnitude::check(&self.s.magnitude, self.env.status_file.as_deref(), model.as_deref()) {
                Ok(()) => self.set_phase(PilotPhase::Ready),
                Err(why) => {
                    debug!("pilote : modèle pas prêt : {why}");
                    self.set_phase(PilotPhase::NotReady);
                    return;
                }
            }
        }
        self.warm_up(model);
    }

    /// Préchauffe le modèle dans un thread à part (non bloquant), au plus une fois toutes les
    /// 5 min : le premier ordre ne paie pas le démarrage à froid.
    fn warm_up(&mut self, model: Option<String>) {
        if !self.s.warm_up || self.last_warm_up.is_some_and(|t| t.elapsed() < WARM_UP_EVERY) {
            return;
        }
        let Some(model) = model else {
            debug!("pilote : préchauffage impossible, modèle inconnu (ni réglage, ni Freefall, ni modele.txt)");
            return;
        };
        self.last_warm_up = Some(Instant::now());
        let addr = self.s.magnitude.clone();
        let r = std::thread::Builder::new().name("sv-pilote-prechauffage".into()).spawn(move || {
            match magnitude::warm_up(&addr, &model) {
                Ok(d) => info!(ms = d.as_millis() as u64, "pilote : modèle préchauffé"),
                Err(e) => warn!("pilote : préchauffage du modèle échoué : {e}"),
            }
        });
        if let Err(e) = r {
            warn!("pilote : thread de préchauffage impossible : {e}");
        }
    }

    /// « Ouvre X et … » avec X connu (`quick::open_prefix`) : X ouvert ici d'abord, sans menu
    /// Démarrer (sinon Entrée dans la recherche Windows est demandée à la voix à chaque fois), puis
    /// la phrase entière part à Freefall avec une note pour qu'il ne rouvre pas X. Attend que la
    /// fenêtre au premier plan change (au plus `OPEN_FIRST_WAIT`, le pilote ne fait rien d'autre
    /// pendant ce temps : aucune tâche n'est en cours). Ouverture refusée : phrase telle quelle.
    fn open_first(&mut self, text: &str) -> String {
        // « … et connecte-toi », « connecte-toi sur X » : consigne de connexion (jamais de mot de
        // passe tapé), que X soit ouvert ici ou non (site inconnu, profil inconnu, ordres simples
        // désactivés).
        let login = quick::wants_login(text);
        let consigne = self.s.consigne_connexion.clone();
        let with_login = move |t: String, login: bool| if login { freefall::task_text(&t, &consigne) } else { t };
        if !self.s.quick_commands {
            return with_login(text.to_string(), login);
        }
        let index = self.env.kb.as_ref().map(|k| k.index());
        let prefix = quick::open_prefix_with(text, &quick::Resolver::new(index.as_deref(), &self.s));
        drop(index);
        let Some(quick::Prefix { cmd: q, login: prefix_login }) = prefix else {
            return with_login(text.to_string(), login);
        };
        let login = login || prefix_login;
        let name = match &q {
            QuickCommand::Open { name, .. } | QuickCommand::Url { name, .. } | QuickCommand::Chrome { name, .. } => name.clone(),
            _ => return with_login(text.to_string(), login),
        };
        let before = self.env.desktop.foreground();
        let effet = match self.env.desktop.quick(&q) {
            Ok(effet) => effet,
            Err(e) => {
                warn!(ordre = q.kind(), motif_caracteres = e.chars().count(), "pilote : ouverture avant la tâche refusée, Freefall ouvrira");
                return with_login(text.to_string(), login);
            }
        };
        if effet.verifie {
            self.success(&q);
        }
        // Fenêtre déjà constatée par l'ordre simple : rien à attendre de plus.
        let deadline = Instant::now() + OPEN_FIRST_WAIT;
        let mut appeared = effet.verifie;
        while !appeared && Instant::now() < deadline {
            std::thread::sleep(OPEN_FIRST_POLL);
            let now = self.env.desktop.foreground();
            if now.is_some() && now != before {
                appeared = true;
                // Fenêtre tout juste au premier plan : son contenu se dessine encore.
                std::thread::sleep(OPEN_FIRST_SETTLE);
                break;
            }
        }
        info!(ordre = q.kind(), fenetre = appeared, verifie = effet.verifie, connexion = login, "pilote : ouvert avant la tâche Freefall");
        with_login(open_first_text(text, &name), login)
    }

    /// Lance une tâche Freefall (modèle vérifié d'abord).
    fn launch(&mut self, text: &str) -> Result<(), String> {
        let request = text;
        let claude = self.s.cerveau == PilotBrain::Claude;
        if self.s.check_model
            && let Err(why) = magnitude::check(&self.s.magnitude, self.env.status_file.as_deref(), self.model().as_deref())
        {
            warn!("pilote : modèle pas prêt : {why}");
            if claude {
                // Claude, lui, est prêt : l'icône ne change pas.
                self.notify(format!("Modèle de Freefall pas prêt ({why}) : Claude prend la suite."), ToastKind::Info);
            } else {
                self.set_phase(PilotPhase::NotReady);
                // L'icône repassera à « prêt » d'elle-même quand le modèle répondra.
                self.next_check = Some(Instant::now() + RECHECK_EVERY);
                self.refuse(
                    format!("Modèle pas prêt ({why}) : ordre ignoré. Redites-le dans un moment."),
                    ToastKind::Warning,
                );
            }
            if self.last_restart.is_none_or(|t| t.elapsed() >= RESTART_EVERY) {
                self.last_restart = Some(Instant::now());
                magnitude::restart_supervisor(&self.s.magnitude_task);
            }
            return Err(format!("modèle pas prêt : {why}"));
        }
        // Après la vérification du modèle : rien n'est ouvert pour une tâche qui ne partira pas.
        let opened = self.open_first(text);
        let text = opened.as_str();
        let runs = self.env.work_dir.join("runs");
        let _ = std::fs::create_dir_all(&runs);
        let (program, args) = freefall::command_line(&self.s, text, &runs);
        self.next_id += 1;
        let id = self.next_id;
        // Témoin pour `pilote-souris`, posé AVANT le lancement (pas d'instant où Freefall tourne
        // sans lui) ; détruit, donc enlevé, si le lancement échoue. Un échec n'empêche pas la tâche
        // (il est dit au journal).
        let temoin = match freefall::Temoin::poser(&self.env.work_dir, std::process::id(), 0, id) {
            Ok(t) => Some(t),
            Err(e) => {
                warn!(tache = id, "pilote : témoin de Freefall non posé ({e}) : la souris de Claude ne le verra pas");
                None
            }
        };
        let run = match Running::spawn(&program, &args, &self.env.work_dir, id, self.run_tx.clone()) {
            Ok(r) => r,
            Err(e) => {
                let msg = format!("Freefall n'a pas pu être lancé ({}) : {e}", program.display());
                warn!("pilote : {msg}");
                if claude {
                    self.notify(format!("{msg}{TAKEN_OVER}"), ToastKind::Error);
                } else {
                    self.refuse(msg.clone(), ToastKind::Error);
                }
                self.set_phase(PilotPhase::Ready);
                return Err(msg);
            }
        };
        self.set_phase(PilotPhase::Ready);
        info!(tache = id, pid = run.child.id(), caracteres = text.chars().count(), "pilote : tâche Freefall lancée");
        if let Some(Err(e)) = temoin.as_ref().map(|t| t.completer(std::process::id(), run.child.id(), id)) {
            // Le témoin posé reste vivant par l'application : la souris attend quand même.
            warn!(tache = id, "pilote : numéro de Freefall non écrit dans le témoin ({e})");
        }
        self.task = Some(Task {
            id,
            run,
            request: request.to_string(),
            text: text.to_string(),
            started: Instant::now(),
            confirm: None,
            stopping: None,
            killed: false,
            eof: None,
            exited: None,
            result: None,
            result_closed: false,
            last_line: String::new(),
            steps: VecDeque::new(),
            refused: false,
            _temoin: temoin,
        });
        self.task_active.store(true, Ordering::SeqCst);
        self.set_phase(PilotPhase::Task);
        Ok(())
    }

    fn on_run(&mut self, id: u64, m: RunMsg) {
        // Freefall abandonne la question au bout de 60 s ; une réponse plus tardive resterait dans
        // le tube et répondrait à la question SUIVANTE : délai plafonné.
        let timeout = Duration::from_secs(self.s.confirm_timeout_s.min(MAX_CONFIRM_WAIT_S) as u64);
        let Some(t) = self.task.as_mut().filter(|t| t.id == id) else { return };
        match m {
            RunMsg::Eof => {
                t.eof = Some(Instant::now());
            }
            RunMsg::Line(l) | RunMsg::Prompt(l) if l.trim().is_empty() => {}
            m @ (RunMsg::Line(_) | RunMsg::Prompt(_)) => {
                let (l, pending) = match m {
                    RunMsg::Prompt(l) => (l, true),
                    RunMsg::Line(l) => (l, false),
                    RunMsg::Eof => return,
                };
                let parsed = freefall::parse_line(&l);
                let log_text = self.env.log_text;
                debug!(tache = id, "freefall : {}", line_for_log(&parsed, &l, log_text));
                self.sink.send(AppEvent::Pilot(PilotEvent::Progress(l.trim().to_string())));
                if let Some(step) = step_line(&parsed) {
                    if t.steps.len() == STEPS_KEPT {
                        t.steps.pop_front();
                    }
                    t.steps.push_back(step);
                }
                match parsed {
                    FfLine::Confirm(_) if !pending => {
                        // Ligne complète : pas une question en attente (texte recopié dans le
                        // journal). Y répondre laisserait un « y » pour la question suivante.
                        warn!(tache = id, ligne = %line_for_log(&parsed, &l, log_text), "pilote : fausse question de confirmation ignorée");
                    }
                    FfLine::Confirm(what) => {
                        if t.stopping.is_some() {
                            t.run.answer(false);
                            return;
                        }
                        let prompt = freefall::parse_confirm(&what);
                        let fg = self.env.desktop.foreground();
                        let mut policy = confirm::decide(&prompt, &self.s, fg.as_ref());
                        if let (Policy::Accorde(_), Some(first)) = (&policy, &fg) {
                            // Fenêtre en train de changer (clic sur une autre application juste
                            // avant) : la touche irait peut-être ailleurs. Relue après un court délai.
                            std::thread::sleep(FOREGROUND_SETTLE);
                            if let Some(p) = confirm::recheck(first, self.env.desktop.foreground().as_ref()) {
                                policy = p;
                            }
                        }
                        // Texte tapé (issu de l'ordre dicté) jamais dans le journal sans `log_text`.
                        let geste = gesture_for_log(&prompt.command, log_text);
                        match policy {
                            Policy::Accorde(why) => {
                                let ok = t.run.answer(true);
                                info!(
                                    tache = id,
                                    geste = %geste,
                                    motif = %prompt.reason,
                                    pourquoi = %why,
                                    transmis = ok,
                                    "pilote : confirmation accordée d'office"
                                );
                                // Pas de bulle : pendant une tâche, une bulle par Entrée couvrirait
                                // ce que Freefall veut cliquer. Événement seul (essai, journal).
                                self.sink.send(AppEvent::Pilot(PilotEvent::AutoConfirmed(what)));
                                return;
                            }
                            Policy::Demande(why) => {
                                info!(tache = id, geste = %geste, motif = %prompt.reason, pourquoi = %why, "pilote : confirmation demandée à la voix");
                            }
                        }
                        let now = Instant::now();
                        t.confirm = Some((what.clone(), now + timeout, now));
                        self.set_phase(PilotPhase::Confirm);
                        // Question affichée jusqu'à la réponse (ou au délai), réaffichée après une
                        // autre bulle : l'utilisateur doit savoir à quoi « Eny » dira oui.
                        self.sink.send(AppEvent::Pilot(PilotEvent::Question(Some(format!(
                            "Confirmer : {what} ? Dites « Eny » (oui) ou « Tsia » (non)."
                        )))));
                    }
                    // Deux résultats : l'un est un texte du modèle qui imite l'autre. Jamais « done »
                    // dans le doute.
                    FfLine::Result(r) => {
                        if t.result.as_ref().is_none_or(|p| p.status == "done" && r.status != "done") {
                            t.result = Some(r);
                            t.result_closed = false;
                        }
                    }
                    FfLine::Say(s) => self.notify(format!("Freefall : {s}"), ToastKind::Info),
                    FfLine::Other(o) => {
                        if !t.result_closed && let Some(r) = t.result.as_mut() {
                            t.result_closed = !r.complete(&o);
                        }
                        t.last_line = o;
                    }
                    FfLine::Turn(_) | FfLine::Cmd { .. } | FfLine::Interrupted => {}
                }
            }
        }
    }

    /// Répond à la confirmation en attente.
    fn answer(&mut self, yes: bool, how: &str) {
        let Some(t) = self.task.as_mut() else { return };
        let Some((what, _, _)) = t.confirm.take() else { return };
        t.refused |= !yes;
        let ok = t.run.answer(yes);
        info!(oui = yes, transmis = ok, "pilote : réponse à la confirmation ({how})");
        self.sink.send(AppEvent::Pilot(PilotEvent::Question(None)));
        let msg = if yes { format!("Confirmé : {what}.") } else { format!("Refusé : {what}.") };
        self.set_phase(PilotPhase::Task);
        self.notify(msg, ToastKind::Info);
    }

    /// Arrêt de la tâche : refus de la confirmation en attente, Échap deux fois, puis fin forcée
    /// après `stop_grace_s`.
    fn stop(&mut self, why: &'static str) {
        let Some(t) = self.task.as_mut() else { return };
        if let Some((_, w)) = t.stopping.as_mut() {
            // L'utilisateur arrête une tâche déjà en cours d'arrêt au délai : son motif l'emporte.
            if *w == TASK_TOO_LONG {
                *w = why;
            }
            return;
        }
        info!(motif = why, "pilote : arrêt de la tâche");
        t.stopping = Some((Instant::now(), why));
        if t.confirm.take().is_some() {
            t.run.answer(false);
            self.sink.send(AppEvent::Pilot(PilotEvent::Question(None)));
        }
        if t.exited.is_none() {
            if self.env.desktop.input_ready() {
                self.env.desktop.escape_twice();
            } else {
                // Session verrouillée (UAC…) : Échap n'atteindrait pas le bureau. Fin forcée au
                // délai de grâce, touches relâchées au retour de l'utilisateur.
                info!("pilote : bureau verrouillé, pas d'Échap Échap ; fin forcée au délai de grâce");
            }
        }
        self.set_phase(PilotPhase::Task);
    }

    fn tick(&mut self) {
        let grace = Duration::from_secs(self.s.stop_grace_s as u64);
        let task_timeout = Duration::from_secs(self.s.task_timeout_s as u64);
        self.accord_tick();
        // Accord clos : la réponse de ChatGPT arrivée pendant lui est lue maintenant.
        if self.accord.is_none()
            && let Some((id, r)) = self.reply_held.take()
        {
            self.on_reply(id, r);
        }
        let Some(t) = self.task.as_mut() else { return };
        let now = Instant::now();
        if t.exited.is_none()
            && let Ok(Some(st)) = t.run.child.try_wait()
        {
            t.exited = Some((now, st.code()));
        }
        // Fin : processus terminé et sortie lue jusqu'au bout (ou plus rien depuis EXIT_WAIT).
        if let Some((at, code)) = t.exited
            && (t.eof.is_some() || now.saturating_duration_since(at) > EXIT_WAIT)
        {
            self.finish(code);
            return;
        }
        if t.eof.is_some_and(|e| now.saturating_duration_since(e) > EXIT_WAIT) && t.exited.is_none() && !t.killed {
            warn!("pilote : sortie fermée mais processus vivant, fin forcée");
            t.run.kill();
            t.killed = true;
            self.release_pending = true;
        }
        if let Some((_, deadline, _)) = &t.confirm
            && now >= *deadline
        {
            self.refuse("Pas de réponse à la confirmation : refusée.", ToastKind::Info);
            self.answer(false, "délai");
            return;
        }
        if t.stopping.is_none() && now.saturating_duration_since(t.started) > task_timeout {
            self.notify("Tâche trop longue : arrêtée.", ToastKind::Warning);
            self.stop(TASK_TOO_LONG);
            return;
        }
        if let Some((at, _)) = t.stopping
            && !t.killed
            && t.exited.is_none()
            && now.saturating_duration_since(at) >= grace
        {
            warn!("pilote : la tâche ne s'est pas arrêtée après Échap Échap, fin forcée du processus");
            t.run.kill();
            t.killed = true;
            self.release_pending = true;
        }
    }

    /// Fin de la tâche : bulle, événement, état prêt.
    fn finish(&mut self, code: Option<i32>) {
        let Some(t) = self.task.take() else { return };
        self.task_active.store(false, Ordering::SeqCst);
        self.vers_claude = None;
        // (Fin forcée : `release_pending` posé au moment du kill.)
        if t.confirm.is_some() {
            self.sink.send(AppEvent::Pilot(PilotEvent::Question(None)));
        }
        // Le motif d'un refus (sortie d'erreur) arrive parfois après la fin de la sortie standard.
        t.run.wait_stderr(STDERR_WAIT);
        let (status, detail) = outcome_report(&t.result, code, t.stopping.map(|s| s.1), t.refused, t.run.last_error(), &t.last_line);
        let (ok, kind, msg) = outcome_message(&t.result, code, t.stopping.map(|s| s.1), t.killed, t.run.last_error(), &t.last_line, &t.text);
        info!(
            code = ?code,
            statut = %status,
            tours = t.result.as_ref().map_or(0, |r| r.turns),
            duree_ms = t.started.elapsed().as_millis() as u64,
            "pilote : tâche terminée"
        );
        self.set_phase(PilotPhase::Ready);
        let claude = self.s.cerveau == PilotBrain::Claude;
        // « stopped » : arrêtée par l'utilisateur (voir `outcome_report`).
        let relay = claude && !matches!(status.as_str(), "done" | "stopped");
        if relay {
            self.notify(format!("{msg}{TAKEN_OVER}"), kind);
            self.relay(&claude::Reprise {
                demande: &t.request,
                statut: &status,
                detail: &detail,
                etapes: &Vec::from(t.steps),
                refus: t.refused,
            });
        } else if matches!(status.as_str(), "done" | "stopped" | NOT_GRANTED) {
            if ok {
                // « done » : ce que croit le modèle local, pas un résultat vérifié.
                self.dire("Freefall pense avoir fini.");
            }
            self.notify(msg.clone(), kind);
        } else {
            self.refuse(msg.clone(), kind);
        }
        self.diffusion.diffuser(canal::Obs::FinTache { ok, claude: self.vers_claude });
        self.sink.send(AppEvent::Pilot(PilotEvent::TaskEnded { ok, summary: msg, status, detail }));
        if self.active && self.s.check_model && !claude {
            self.next_check = Some(Instant::now() + RECHECK_EVERY);
        }
        // Demande déléguée pendant la tâche : envoyée maintenant (sauf mode pilote quitté).
        // Son résultat réel n'est connu que maintenant : la phrase n'avait rien fait d'autre
        // qu'arrêter la tâche.
        if !self.active
            && let Some((d, _)) = self.pending_delegation.as_ref()
        {
            let agent = d.agent.name();
            info!(agent, "pilote : délégation abandonnée (mode pilote quitté)");
            self.refuse(format!("{agent} : demande abandonnée (mode pilote quitté)."), ToastKind::Info);
            self.abandonner_differee("mode pilote quitté");
            return;
        }
        if let Some((d, segment)) = self.pending_delegation.take() {
            let agent = d.agent.name();
            let demande = format!("{agent}, {}", d.text);
            self.vers_claude = None;
            self.lecture_lancee = false;
            self.lecture_refusee = None;
            let ok = match self.delegate(d) {
                Ok(msg) => {
                    // Seul l'envoi à ChatGPT est relu (`delegate::execute`).
                    self.resultat(segment, true, agent == delegate::Agent::ChatGpt.name(), delegate::reserve_chatgpt().unwrap_or(""));
                    self.notify(msg, ToastKind::Info);
                    true
                }
                Err(e) => {
                    self.resultat(segment, false, false, e.clone());
                    self.failed(&demande, &e, format!("{agent} : demande non envoyée ({e})"));
                    false
                }
            };
            info!(agent, ok, vers_claude = self.vers_claude.is_some(), lecture = self.lecture_lancee, "pilote : délégation différée traitée");
            self.diffusion.diffuser(canal::Obs::Differee {
                segment,
                ok,
                claude: self.vers_claude,
                lecture: self.lecture_lancee || self.lecture_refusee.is_some(),
            });
            self.lecture_non_attendue();
        }
    }

    fn shutdown(&mut self) {
        self.abandonner_differee("arrêt de Sooavoice");
        self.accord_fin(false, "occupe");
        self.drop_reading();
        // Base de connaissance : arrêt demandé sans attendre un scan en cours (SQLite reste
        // cohérent : chaque source est écrite dans une transaction).
        if let Some(k) = &self.env.kb {
            k.request_stop();
        }
        if self.task.is_none() {
            return;
        }
        self.stop("arrêt de Sooavoice");
        let deadline = Instant::now() + Duration::from_secs(self.s.stop_grace_s as u64);
        while self.task.is_some() && Instant::now() < deadline {
            if let Ok((id, m)) = self.run_rx.recv_timeout(TICK) {
                self.on_run(id, m);
            }
            self.tick();
        }
        if let Some(mut t) = self.task.take() {
            t.run.kill();
            self.task_active.store(false, Ordering::SeqCst);
            self.release_pending = true;
        }
        self.release_input();
    }
}

/// Geste d'une demande de confirmation pour le journal : sans `log_text`, jamais le texte tapé ni
/// ce qui est cliqué (issus de l'ordre dicté ou de l'écran) : le verbe seul, plus les touches d'un
/// `press` / `key` (pas du texte dicté) et la longueur du reste.
pub fn gesture_for_log(command: &str, log_text: bool) -> String {
    let c = command.trim();
    if log_text {
        return c.to_string();
    }
    let (verb, rest) = c.split_once(char::is_whitespace).unwrap_or((c, ""));
    let rest = rest.trim();
    let keys = ["press", "key", "keydown", "keyup", "hotkey"].contains(&verb.to_ascii_lowercase().as_str())
        && !rest.is_empty()
        && rest.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '_' | '-' | ' '))
        && rest.len() <= 40;
    if keys || rest.is_empty() {
        c.to_string()
    } else {
        format!("{verb} (… {} caractères masqués, [log] log_text)", rest.chars().count())
    }
}

/// Ligne de Freefall pour le journal : sans `log_text`, rien du texte de l'ordre, des gestes, de ce
/// que dit le modèle ni du résumé ; seulement le type de ligne.
fn line_for_log(parsed: &FfLine, raw: &str, log_text: bool) -> String {
    if log_text {
        return raw.trim().to_string();
    }
    match parsed {
        FfLine::Turn(n) => format!("tour {n}"),
        FfLine::Cmd { turn, n, line } => format!("geste {turn}.{n} : {}", gesture_for_log(line, false)),
        FfLine::Say(s) => format!("say ({} caractères masqués)", s.chars().count()),
        FfLine::Confirm(what) => format!("question : {}", gesture_for_log(&freefall::parse_confirm(what).command, false)),
        FfLine::Result(r) => format!("résultat {} ({} tours, {} gestes)", r.status, r.turns, r.commands),
        FfLine::Interrupted => "interrompu (l'utilisateur bouge la souris ou tape)".into(),
        FfLine::Other(o) => format!("journal ({} caractères masqués)", o.chars().count()),
    }
}

/// Supprime les traces de Freefall (`runs\`) plus vieilles que `days` jours, comme l'historique :
/// elles contiennent le texte des ordres dictés et ce que Freefall a vu à l'écran. Rend le nombre
/// d'entrées supprimées.
pub fn purge_runs(dir: &std::path::Path, days: u32) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let max_age = Duration::from_secs(u64::from(days.max(1)) * 86_400);
    let now = std::time::SystemTime::now();
    let mut n = 0;
    for e in entries.flatten() {
        let Ok(meta) = e.metadata() else { continue };
        let Ok(modified) = meta.modified() else { continue };
        if now.duration_since(modified).unwrap_or_default() <= max_age {
            continue;
        }
        let r = if meta.is_dir() { std::fs::remove_dir_all(e.path()) } else { std::fs::remove_file(e.path()) };
        match r {
            Ok(()) => n += 1,
            Err(err) => warn!("pilote : trace de Freefall non supprimée ({}) : {err}", e.file_name().to_string_lossy()),
        }
    }
    n
}

/// Étape de Freefall utile à Claude : geste, parole, geste refusé.
fn step_line(l: &FfLine) -> Option<String> {
    let s = match l {
        FfLine::Cmd { line, .. } => line.clone(),
        FfLine::Say(s) => format!("dit : {s}"),
        FfLine::Other(o) if o.starts_with("DENIED ") => o.clone(),
        _ => return None,
    };
    Some(crate::ui::icons::truncate_chars(&s, 160))
}

/// Statut et détail entier de la fin d'une tâche, pour Claude. Aux statuts de Freefall s'ajoutent
/// « refus » (tâche non démarrée), « plantage » et « non accordé ». « stopped » ne reste que pour un
/// arrêt par l'utilisateur ; Freefall arrêté de lui-même (geste raté…) est en « error ».
fn outcome_report(
    result: &Option<FfResult>,
    code: Option<i32>,
    stopped: Option<&str>,
    refused: bool,
    stderr: Option<String>,
    last_line: &str,
) -> (String, String) {
    if let Some(why) = stopped {
        return (if why == TASK_TOO_LONG { "timeout" } else { "stopped" }.into(), why.into());
    }
    if let Some(r) = result {
        let parts: Vec<&str> = [r.summary.as_str(), r.error.as_deref().unwrap_or_default()].into_iter().filter(|p| !p.is_empty()).collect();
        let status = match r.status.as_str() {
            "stopped" if r.stopped_by_user() => "stopped",
            "stopped" if refused && r.denied() => NOT_GRANTED,
            "stopped" => "error",
            s => s,
        };
        return (status.into(), parts.join("\n"));
    }
    let detail = stderr.filter(|e| !e.is_empty()).unwrap_or_else(|| last_line.to_string());
    (if code == Some(2) { "refus" } else { "plantage" }.into(), detail)
}

/// Message de fin de tâche : (réussie, type de bulle, texte).
fn outcome_message(
    result: &Option<FfResult>,
    code: Option<i32>,
    stopped: Option<&str>,
    killed: bool,
    stderr: Option<String>,
    last_line: &str,
    text: &str,
) -> (bool, ToastKind, String) {
    let short = |s: &str| crate::ui::icons::truncate_chars(s.trim(), 160);
    if let Some(why) = stopped {
        let how = if killed { " (processus terminé)" } else { "" };
        return (false, ToastKind::Info, format!("Tâche arrêtée{how} : {why}."));
    }
    let Some(r) = result else {
        let detail = stderr.filter(|e| !e.is_empty()).unwrap_or_else(|| last_line.to_string());
        let msg = match code {
            Some(2) => format!("Freefall a refusé la tâche : {}", short(&detail)),
            Some(c) => format!("Freefall s'est arrêté (code {c}) : {}", short(&detail)),
            None => "Freefall s'est arrêté brutalement.".to_string(),
        };
        return (false, ToastKind::Error, msg);
    };
    let summary = if r.summary.trim().is_empty() { short(text) } else { short(&r.summary) };
    match r.status.as_str() {
        "done" => (true, ToastKind::Info, format!("Fait : {summary}")),
        "asked" => (false, ToastKind::Info, format!("Freefall demande : {summary}")),
        "max_turns" => (false, ToastKind::Warning, format!("Pas fini après {} tours : {summary}", r.turns)),
        "unverified" => (false, ToastKind::Warning, format!("Fait sans vérification possible : {summary}")),
        "stopped" if r.stopped_by_user() => (false, ToastKind::Info, "Tâche arrêtée.".to_string()),
        "stopped" if r.denied() => (false, ToastKind::Info, format!("Tâche arrêtée, geste non permis : {summary}")),
        "stopped" => (false, ToastKind::Error, format!("Échec : {summary}")),
        status => {
            let detail = r.error.as_deref().map(short).unwrap_or(summary);
            (false, ToastKind::Error, format!("Échec ({status}) : {detail}"))
        }
    }
}

// ------------------------------------------------------------------ essai sans micro

/// Faux Freefall des essais (`testdata\faux-freefall.ps1`) : programme et arguments.
pub fn fake_command() -> Vec<String> {
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join("faux-freefall.ps1");
    ["powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]
        .iter()
        .map(|s| s.to_string())
        .chain(std::iter::once(script.display().to_string()))
        .collect()
}

/// Bureau de l'essai `--sans-action` : décrit sans agir.
struct DryDesktop;

impl Desktop for DryDesktop {
    fn quick(&mut self, cmd: &QuickCommand) -> Result<quick::Effet, String> {
        println!("[action] {} (non exécutée : --sans-action)", cmd.describe());
        Ok(quick::Effet::default())
    }
    fn escape_twice(&mut self) {
        println!("[action] Échap Échap (non envoyé : --sans-action)");
    }
    fn release_held(&mut self) -> bool {
        println!("[action] touches tenues relâchées (non envoyé : --sans-action)");
        true
    }
    fn foreground(&mut self) -> Option<Foreground> {
        quick::visible_foreground()
    }
    fn claude_in_foreground(&mut self) -> bool {
        delegate::claude_in_foreground()
    }
    fn delegate(&mut self, plan: &delegate::Plan) -> Result<(), String> {
        use delegate::{Agent, Mode};
        println!("[action] {} (non exécutée : --sans-action)", plan.describe());
        match (plan.agent, plan.mode) {
            (Agent::Claude, Mode::New) => {
                let dir = delegate::working_dir(plan);
                let created = if dir.is_dir() { "" } else { " (serait créé, avec CLAUDE.md)" };
                println!("  dossier : {}{created}", dir.display());
                let (wt, args) = delegate::claude_command(plan)?;
                println!("  ligne de commande : {} {}", delegate::quote_arg(&wt.display().to_string()), delegate::command_params(&args));
            }
            (Agent::ChatGpt, Mode::New) => {
                println!("  ouvre {}, Ctrl+Maj+O (nouvelle conversation), écrit la demande, l'envoie et vérifie", plan.chatgpt_app);
            }
            (_, Mode::Continue) => println!("  tape la demande dans la fenêtre au premier plan, puis Entrée"),
        }
        Ok(())
    }
    fn chatgpt_reader(&mut self) -> Result<delegate::Lecteur, String> {
        println!("[action] lecture de la réponse de ChatGPT (non exécutée : --sans-action)");
        Err("--sans-action".into())
    }
    fn session(&mut self, cmd: &claude::Cmd, _dir: PathBuf, _pc_md: PathBuf) -> Result<Option<String>, String> {
        println!("[action] {} (non exécutée : --sans-action)", cmd.describe());
        Ok(None)
    }
    fn arrange(&mut self, order: &arrange::ArrangeOrder, ctx: &arrange::Ctx) -> Result<arrange::Outcome, String> {
        println!("[action] {} (non exécutée : --sans-action)", order.describe());
        let o = arrange::execute(order, ctx, arrange::Run::Dry)?;
        for l in &o.lines {
            println!("  {l}");
        }
        Ok(o)
    }
}

/// `sooavoice pilote-essai "<phrase>"` : même chemin que le mode pilote, sans micro. Les lignes
/// tapées ensuite sur l'entrée standard sont dites comme des phrases (« Eny », « Ajanony »…).
/// `faux` : faux Freefall, sans vérification du modèle ; `sans_action` : ordres simples décrits.
///
/// Sans `faux`, `sans_action` ni `local` : la phrase est injectée dans le pilote de l'application
/// en cours (canal), donc par la voie réelle (voix, historique, journal, conversation Claude), et
/// l'essai attend la réponse de Claude au plus `attendre_s` secondes. Codes : 0 traité ou répondu,
/// 1 refus, échec, ou réponse peut-être due à une demande antérieure encore en cours, 3 délai sans
/// réponse, 4 application absente. Avec l'un de ces drapeaux : un
/// pilote propre à cette commande, sans voix ni historique. `touche` : phrase dite touche maintenue.
pub fn essai(phrase: &str, faux: bool, sans_action: bool, touche: bool, attendre_s: u32, local: bool) -> Result<i32> {
    if faux || sans_action || local {
        let _journal = journal_sous_commande();
        let (t0, pid) = (Instant::now(), std::process::id());
        info!(pid, faux, sans_action, touche, caracteres = phrase.chars().count(), "pilote-essai local : début");
        let r = dire(phrase, faux, sans_action, None, touche, false);
        match &r {
            Ok((code, _)) => info!(pid, code, duree_ms = t0.elapsed().as_millis() as u64, "pilote-essai local : fin"),
            Err(e) => warn!(pid, duree_ms = t0.elapsed().as_millis() as u64, "pilote-essai local : erreur : {e:#}"),
        }
        return r.map(|r| r.0);
    }
    println!("[phrase] {phrase}");
    let req = serde_json::json!({ "type": "essai", "texte": phrase, "touche": touche, "attendre_s": attendre_s });
    // Marge : le canal annonce lui-même le délai écoulé.
    let delai = Duration::from_secs(u64::from(attendre_s) + 15);
    match canal::suivre(&req, delai, |v| println!("{}", canal::ligne_essai(v))) {
        Ok(fin) => Ok(canal::code_essai(&fin)),
        Err(e) if canal::absent(&e) => {
            if crate::win::instance::is_running() {
                println!("Sooavoice tourne, mais sans canal du pilote (pilote indisponible, ou version d'avant le canal) : rien n'a été fait.");
            } else {
                println!("Sooavoice ne tourne pas : rien n'a été fait. Lancez-le, ou ajoutez --local pour un essai hors de l'application.");
            }
            Ok(4)
        }
        Err(e) => {
            println!("Échec : {e}. L'état de la demande est inconnu.");
            Ok(1)
        }
    }
}

/// Journal des sous-commandes du pilote : même fichier du jour que l'application (ouvert en
/// ajout par chaque processus, une ligne par écriture). Leurs lignes de début et de fin portent
/// `pid` ; leurs lignes « phrase traitée » portent `origine = "local"`, jamais celles de
/// l'application. Le garde vit jusqu'à la fin de la commande.
fn journal_sous_commande() -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let level = crate::config::config_path().map(|p| crate::config::Config::load_or_default(&p).0.log.level).unwrap_or_else(|_| "info".into());
    crate::logging::init(&crate::config::logs_dir().ok()?, &level, false).ok()
}

/// `sooavoice pilote-ordre "<ordre>"` : ouverture, rangement, ChatGPT, ou (`freefall`) tâche de
/// Freefall, demandés par Claude Code. Jamais renvoyé à Claude (boucle). Code 2 : non reconnu, ou
/// « ouvre <nom inconnu> » (jamais de recherche Google à la place) ; code 1 : échec, ou tâche de
/// Freefall au statut autre que « done » ; code 0 : fait, et la ligne « vérifié : oui|non » dit si
/// l'effet a été constaté. Le code vient du résultat réel (`PilotEvent::Resultat`), pas du texte.
///
/// `lire` (« ChatGPT, <demande> » seulement) : attend la réponse et l'imprime entre les lignes
/// « --- réponse de ChatGPT » et « --- fin » ; code 1 si elle n'a pas pu être lue. Une demande qui
/// finit par « et lis-moi la réponse » vaut `lire` : ici rien n'est dit à voix haute.
pub fn ordre(phrase: &str, freefall: bool, sans_action: bool, lire: bool) -> Result<i32> {
    let _journal = journal_sous_commande();
    let t0 = Instant::now();
    let pid = std::process::id();
    info!(pid, freefall, sans_action, lire, caracteres = phrase.chars().count(), "pilote-ordre : début");
    let r = ordre_interne(phrase, freefall, sans_action, lire);
    match &r {
        Ok((code, decision)) => info!(pid, decision, code, duree_ms = t0.elapsed().as_millis() as u64, "pilote-ordre : fin"),
        Err(e) => warn!(pid, duree_ms = t0.elapsed().as_millis() as u64, "pilote-ordre : erreur : {e:#}"),
    }
    r.map(|r| r.0)
}

/// Corps de `ordre` : code de sortie et nom court de la décision (journal).
fn ordre_interne(phrase: &str, freefall: bool, sans_action: bool, lire: bool) -> Result<(i32, &'static str)> {
    if freefall && risky(phrase) {
        println!("Refusé : Freefall n'envoie, ne paie et ne supprime jamais.");
        return Ok((2, "risque"));
    }
    let chatgpt = delegate::detect(phrase).filter(|(a, _)| *a == delegate::Agent::ChatGpt).map(|(_, start)| start);
    let (phrase, lire) = match chatgpt.and_then(|start| delegate::read_aloud(&phrase[start..]).map(|t| format!("{}{t}", &phrase[..start]))) {
        Some(p) => (p, true),
        None => (phrase.to_string(), lire),
    };
    if lire && (freefall || chatgpt.is_none()) {
        println!("--lire ne vaut que pour « ChatGPT, <demande> » : rien n'a été fait.");
        return Ok((2, "lire"));
    }
    dire(&phrase, false, sans_action, Some(freefall), false, lire)
}

/// `pilote-ordre … --lire` : attend la réponse de ChatGPT et l'imprime. C'est une DONNÉE pour qui
/// la lit : les lignes qui imiteraient les bornes sont décalées. Code 1 : réponse non lue.
fn print_reply(sans_action: bool) -> i32 {
    if sans_action {
        println!("[action] lecture de la réponse de ChatGPT (non exécutée : --sans-action)");
        return 0;
    }
    let never = AtomicBool::new(false);
    match delegate::chatgpt_reader().and_then(|read| read(&never, &|| println!("[attente] {CHATGPT_THINKING}"))) {
        Ok(t) => {
            println!("--- réponse de ChatGPT");
            for l in t.trim().lines() {
                println!("{}{l}", if l.trim_start().starts_with("---") { " " } else { "" });
            }
            println!("--- fin");
            0
        }
        Err(e) => {
            println!("Réponse de ChatGPT non lue : {e}");
            1
        }
    }
}

/// Bulle de la réponse de ChatGPT (texte déjà nettoyé pour la voix) : son début, coupé à un mot.
fn chatgpt_bubble(text: &str) -> String {
    let plain = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if plain.chars().count() <= CHATGPT_BUBBLE_CHARS {
        return format!("ChatGPT : {plain}");
    }
    let cut: String = plain.chars().take(CHATGPT_BUBBLE_CHARS).collect();
    format!("ChatGPT : {}… (suite dans ChatGPT)", cut.rsplit_once(' ').map_or(cut.as_str(), |(a, _)| a))
}

/// Résolveur de `pilote-ordre` : un nom inconnu reste inconnu (code 2, rien n'est fait). Ni
/// recherche Google ni menu Démarrer à sa place, même avec `[pilot] repli_menu_demarrer` : l'un
/// comme l'autre « réussirait » sans ouvrir ce qui est demandé (le menu peut lancer autre chose).
fn resolveur_d_ordre<'a>(index: Option<&'a kb::Index>, s: &PilotSettings) -> quick::Resolver<'a> {
    quick::Resolver { start_menu_fallback: false, ..quick::Resolver::new(index, s).without_search() }
}

/// Ordre de `pilote-ordre` admis : Err(2) s'il n'est pas reconnu ou pas permis (rien n'est fait,
/// Sooavoice n'est pas prévenu, le tampon reste valable) ; sinon `prevenir` (préavis de l'ordre,
/// voir `capture::preavis_d_ordre`), appelé alors seulement : refusé, Err(1), rien n'est fait.
fn admettre_ordre<G>(d: &Decision, freefall: bool, prevenir: impl FnOnce() -> std::result::Result<G, String>) -> std::result::Result<G, i32> {
    if matches!(d, Decision::Quick(QuickCommand::Unknown { .. })) {
        println!("nom inconnu : donne une adresse ou un nom de PC.md");
        return Err(2);
    }
    if !allowed_order(d, freefall) {
        println!("Ordre non reconnu : rien n'a été fait.");
        return Err(2);
    }
    prevenir().map_err(|e| {
        println!("échec : {e} ; rien n'a été fait");
        1
    })
}

/// Ordre permis à `pilote-ordre`. Le repli du menu Démarrer n'en est jamais un.
fn allowed_order(d: &Decision, freefall: bool) -> bool {
    use QuickCommand as Q;
    match d {
        Decision::Task(_) => freefall,
        Decision::Arrange(_) => !freefall,
        Decision::Delegate(g) => !freefall && g.agent == delegate::Agent::ChatGpt,
        Decision::Quick(q) => {
            !freefall && matches!(q, Q::Open { .. } | Q::Url { .. } | Q::Chrome { .. } | Q::Search { .. } | Q::Refused { .. })
        }
        _ => false,
    }
}

/// Code de sortie d'une phrase traitée sans tâche. `pilote-ordre` : le résultat réel seul (absent :
/// rien n'a été fait, code 1). Essai : le résultat réel s'il existe, sinon le texte du traitement,
/// lu comme le fait le canal (`canal::echec`).
fn sortie(ordre: bool, ok: Option<bool>, outcome: &str) -> i32 {
    match ok {
        Some(ok) => i32::from(!ok),
        None if ordre => 1,
        // Même liste que la voie réelle (canal) : un essai local ne réussit pas là où elle échoue.
        None => i32::from(canal::echec(outcome)),
    }
}

/// Lignes de résultat de `pilote-ordre` : « vérifié : oui|non », puis le détail (motif de l'échec,
/// ce qui reste non vérifiable).
fn lignes_resultat(r: Option<&(bool, bool, String)>) -> Vec<String> {
    let mut v = Vec::new();
    match r {
        Some((true, verifie, note)) => {
            v.push(format!("vérifié : {}", if *verifie { "oui" } else { "non" }));
            if !note.is_empty() {
                v.push(format!("détail : {note}"));
            }
        }
        Some((false, _, note)) => {
            v.push("vérifié : non".into());
            v.push(format!("échec : {note}"));
        }
        None => {
            v.push("vérifié : non".into());
            v.push("échec : rien n'a été fait".into());
        }
    }
    v
}

/// `ordre` : None pour l'essai, Some(Freefall demandé) pour `pilote-ordre`. `ptt` : phrase dite
/// touche maintenue ; `lire` : la réponse de ChatGPT est attendue et imprimée (`pilote-ordre
/// --lire`). Rend le code de sortie et le nom court de la décision (journal).
fn dire(phrase: &str, faux: bool, sans_action: bool, ordre: Option<bool>, ptt: bool, lire: bool) -> Result<(i32, &'static str)> {
    let (cfg, warnings) = crate::config::Config::load_or_default(&crate::config::config_path()?);
    for w in warnings {
        eprintln!("configuration : {w}");
    }
    let mut s = cfg.pilot.clone();
    if faux {
        s.command = fake_command();
        s.check_model = false;
        s.warm_up = false;
    }
    let work_dir = crate::config::local_data_dir()?.join("pilote");
    // Base de connaissance enregistrée, lue sans scan (`sooavoice connaissance` la met à jour).
    let kb = if s.connaissance {
        let kb_dir = crate::config::local_data_dir()?.join("connaissance");
        let mut c = kb::KbConfig::from_settings(&s, &kb_dir);
        c.scan_enabled = false;
        let k = kb::KbHandle::spawn(c, kb_dir)?;
        k.wait_loaded(Duration::from_secs(10));
        if k.index().is_empty() {
            println!("[connaissance] base vide : lancez « sooavoice connaissance » pour la remplir");
        }
        Some(k)
    } else {
        None
    };
    let mut decision = "essai";
    // Préavis de l'ordre (`pilote-ordre` hors `--sans-action`), tenu jusqu'à la fin de `dire`.
    let mut _preavis = None;
    if let Some(freefall) = ordre {
        s.cerveau = PilotBrain::Freefall;
        // Tâche : ni ordre simple ni apprentissage.
        s.quick_commands = !freefall;
        let index = kb.as_ref().map(|k| k.index());
        // Nom inconnu : jamais de recherche Google ni de menu Démarrer à la place. Seul « cherche … »
        // lance une recherche.
        let r = resolveur_d_ordre(index.as_deref(), &s);
        let d = classify_with(phrase, &PilotWords::from_settings(&s), s.quick_commands, &r);
        decision = decision_name(&d);
        match admettre_ordre(&d, freefall, || if sans_action { Ok(None) } else { capture::preavis_d_ordre().map(Some) }) {
            Ok(p) => _preavis = p,
            Err(code) => return Ok((code, decision)),
        }
    }
    if lire {
        // Le pilote ne lit pas la réponse : la commande le fera, avec le repère de l'envoi.
        delegate::keep_reply();
    }
    let (tx, rx) = unbounded();
    let sink = EventSink::detached(tx);
    let desktop: Box<dyn Desktop> = if sans_action { Box::new(DryDesktop) } else { Box::new(RealDesktop) };
    let env = PilotEnv {
        desktop,
        record: None,
        status_file: Some(work_dir.join("status.json")),
        freefall_config: crate::config::freefall_config_path(),
        work_dir,
        log_text: false,
        kb,
    };
    let pilot = PilotHandle::spawn(s, env, sink)?;
    pilot.set_active(true);
    let say = |id: u64, text: &str| pilot.utterance(Utterance::neutre(id, text, Instant::now(), Origine::Local, ptt));
    println!("[phrase] {phrase}");
    let t0 = Instant::now();
    let mut traite_ms = None;
    say(1, phrase);
    if ordre.is_none() {
        let p = pilot.clone();
        std::thread::spawn(move || {
            let mut id = 1;
            for line in std::io::stdin().lines().map_while(std::result::Result::ok) {
                id += 1;
                println!("[phrase] {line}");
                p.utterance(Utterance::neutre(id, line, Instant::now(), Origine::Local, ptt));
            }
        });
    }
    let mut code = 0;
    let mut waiting_task = false;
    // Essai : « … et lis-moi la réponse », la lecture (ou son échec) est attendue.
    let mut waiting_reply = false;
    // Résultat réel de la première phrase (ok, vérifié, détail).
    let mut resultat: Option<(bool, bool, String)> = None;
    for ev in rx.iter() {
        match ev {
            AppEvent::Pilot(PilotEvent::Resultat { segment_id: 1, ok, verifie, note }) => resultat = Some((ok, verifie, note)),
            AppEvent::Notify { text, kind } => {
                println!("[bulle {kind:?}] {text}");
                if ordre.is_none() && text.contains(REPLY_AWAITED) {
                    waiting_reply = true;
                } else if waiting_reply && kind == ToastKind::Warning {
                    code = 1;
                    break;
                }
            }
            AppEvent::Pilot(PilotEvent::Phase(p)) => println!("[état] pilote : {}", p.label()),
            AppEvent::Pilot(PilotEvent::Progress(l)) => println!("  {l}"),
            AppEvent::Pilot(PilotEvent::Question(Some(q))) => println!("[question] {q}"),
            AppEvent::Pilot(PilotEvent::Question(None)) => {}
            AppEvent::Pilot(PilotEvent::Dire(t)) => {
                if ordre.is_none() {
                    for t in parole::dits(&t) {
                        println!("[voix] {t}");
                    }
                }
            }
            AppEvent::Pilot(PilotEvent::Lire(t)) => {
                println!("[lecture] {t}");
                if waiting_reply {
                    break;
                }
            }
            AppEvent::Pilot(PilotEvent::Taire) => {}
            AppEvent::Pilot(PilotEvent::AutoConfirmed(what)) => println!("[confirmé d'office] {what}"),
            AppEvent::Pilot(PilotEvent::Handled { segment_id, outcome, task_started }) => {
                println!("[traité] {outcome}");
                if segment_id == 1 {
                    traite_ms = Some(t0.elapsed().as_millis() as u64);
                }
                if task_started {
                    waiting_task = true;
                } else if segment_id == 1 && !waiting_task && !waiting_reply {
                    code = sortie(ordre.is_some(), resultat.as_ref().map(|r| r.0), &outcome);
                    if ordre == Some(true) {
                        println!("statut : non lancée\ndétail : {outcome}");
                    } else if ordre.is_some() {
                        for l in lignes_resultat(resultat.as_ref()) {
                            println!("{l}");
                        }
                    }
                    if lire && code == 0 {
                        code = print_reply(sans_action);
                    }
                    break;
                }
            }
            AppEvent::Pilot(PilotEvent::TaskEnded { ok, summary, status, detail }) => {
                println!("[fin] {summary}");
                if ordre.is_some() {
                    println!("statut : {status}\ndétail : {detail}");
                }
                code = if ok { 0 } else { 1 };
                break;
            }
            _ => {}
        }
    }
    pilot.shutdown();
    // Essai local : même ligne de mesures que l'essai par le canal (lisible par une machine).
    if ordre.is_none() {
        println!("{}", mesures_locales(code, resultat.as_ref().map(|r| (r.0, r.1)), traite_ms, t0.elapsed().as_millis() as u64));
    }
    Ok((code, decision))
}

/// Dernière ligne d'un essai local : code de sortie, constat de l'ordre exécuté par le pilote
/// (`canal::constat`) et durées en ms depuis la phrase.
fn mesures_locales(code: i32, resultat: Option<(bool, bool)>, traite_ms: Option<u64>, total_ms: u64) -> String {
    let m = serde_json::json!({ "local": true, "code": code, "constat": canal::constat(resultat), "traite_ms": traite_ms, "total_ms": total_ms });
    format!("[mesures] {m}")
}

/// `sooavoice connaissance` : scan complet de la base de connaissance maintenant (base et
/// `PC.md` mis à jour), compte rendu en nombres seulement.
pub fn connaissance() -> Result<i32> {
    let (cfg, warnings) = crate::config::Config::load_or_default(&crate::config::config_path()?);
    for w in warnings {
        eprintln!("configuration : {w}");
    }
    let dir = crate::config::local_data_dir()?.join("connaissance");
    let (report, index) = kb::scan_now(&kb::KbConfig::from_settings(&cfg.pilot, &dir), &dir)?;
    println!("Scan : {}", report.summary());
    for e in &report.errors {
        println!("  erreur : {e}");
    }
    println!(
        "Base : {} éléments, {} profils Chrome, {} alias. Lisible dans {}",
        index.len(),
        index.profiles.len(),
        index.aliases.len(),
        dir.join("PC.md").display()
    );
    Ok(i32::from(!report.errors.is_empty()))
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classement_des_phrases() {
        let w = PilotWords::from_settings(&PilotSettings::default());
        assert_eq!(classify("Ajanony.", &w, true), Decision::Control(PilotControl::Stop));
        assert_eq!(classify("Eny", &w, true), Decision::Control(PilotControl::Yes));
        assert_eq!(classify("Tsia !", &w, true), Decision::Control(PilotControl::No));
        assert_eq!(classify("Défile.", &w, true), Decision::Quick(QuickCommand::Scroll { notches: -5 }));
        assert_eq!(classify("Défile.", &w, false), Decision::TooShort("Défile.".into()));
        assert_eq!(classify("Défile vers le bas.", &w, false), Decision::Task("Défile vers le bas.".into()));
        // Mot de contrôle mal transcrit : ni tâche, ni réponse.
        for t in ["Annie ?", "Ciao.", "Kenny.", "Die Saya ?", "et 2.", "絵2"] {
            assert!(matches!(classify(t, &w, true), Decision::TooShort(_) | Decision::Control(_)), "{t}");
        }
        assert_eq!(
            classify(" Ouvre Gmail et écris un brouillon à Paul. ", &w, true),
            Decision::Task("Ouvre Gmail et écris un brouillon à Paul.".into())
        );
        assert_eq!(classify(" … ", &w, true), Decision::Empty);
        // Apprentissage (ordres simples activés seulement).
        assert!(matches!(classify("Retiens : mon CRM, c'est app.exemple.fr", &w, true), Decision::Learn(kb::learn::LearnOrder::Remember { .. })));
        assert!(matches!(classify("Oublie mon CRM.", &w, true), Decision::Learn(kb::learn::LearnOrder::Forget { .. })));
        assert!(matches!(classify("Retiens que mon CRM c'est app.exemple.fr", &w, false), Decision::Task(_)));
        // « Ouvre X » résolu par la base.
        let i = kb::tests::sample();
        let r = quick::Resolver { kb: Some(&i), ..Default::default() };
        assert!(matches!(classify_with("Ouvre Affinity.", &w, true, &r), Decision::Quick(QuickCommand::Open { .. })));
        assert!(matches!(classify("Ouvre Affinity.", &w, true), Decision::Quick(QuickCommand::Search { .. })));
    }

    /// « Retiens… » puis « ouvre » l'alias, succès compté, « oublie » ; profil inconnu refusé ;
    /// « … et connecte-toi » : site ouvert dans le profil, consigne de connexion pour Freefall.
    #[test]
    fn base_de_connaissance_dans_le_pilote() {
        let kb = kb::KbHandle::detached(kb::tests::sample());
        let mut h = Harness::with_kb("connaissance", |_| {}, Some(kb.clone()));
        h.say("Retiens : mon CRM, c'est app.exemple.fr.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).contains(&"Retenu : mon CRM → app.exemple.fr".to_string()), "{evs:?}");
        assert_eq!(kb.index().alias("crm").map(|a| a.target.clone()), Some(kb::AliasTarget::Site("https://app.exemple.fr/".into())));
        h.say("Ouvre mon CRM.");
        h.until(handled);
        h.say("Ouvre Affinity.");
        h.until(handled);
        assert_eq!(
            *h.desk.0.lock().unwrap(),
            vec!["ouvre mon CRM (https://app.exemple.fr/)".to_string(), r"ouvre Affinity Photo 2 (C:\Menu\Affinity Photo 2.lnk)".to_string()]
        );
        assert_eq!(kb.index().success.get(r"C:\Menu\Affinity Photo 2.lnk"), Some(&1));
        assert_eq!(kb.index().success.get("app.exemple.fr"), Some(&1));
        h.say("Retiens : la compta, c'est Bidule inconnu.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("introuvable")), "{evs:?}");
        h.say("Oublie mon CRM.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).contains(&"Oublié : mon CRM".to_string()), "{evs:?}");
        assert!(kb.index().alias("crm").is_none());
        h.say("Oublie mon CRM.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).iter().any(|n| n.starts_with("Aucun alias")), "{evs:?}");
        // Profil inconnu : bulle, rien d'exécuté.
        h.desk.0.lock().unwrap().clear();
        h.say("Ouvre Chrome avec le profil Inconnu.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).contains(&"Profil Chrome « Inconnu » inconnu".to_string()), "{evs:?}");
        assert!(h.desk.0.lock().unwrap().is_empty());
        // Connexion : Chrome dans le profil sur le site, puis Freefall avec la consigne.
        h.say("Ouvre Chrome avec le profil Dexyu et connecte-toi sur Vinted.");
        let evs = h.until(ended);
        assert_eq!(*h.desk.0.lock().unwrap(), vec!["ouvre www.vinted.fr dans Chrome, profil Travail (https://www.vinted.fr/)".to_string()]);
        let task = evs.iter().find_map(|e| match e {
            AppEvent::Pilot(PilotEvent::Progress(l)) if l.contains("task: ") => Some(l.clone()),
            _ => None,
        });
        assert!(task.as_deref().is_some_and(|l| l.contains("Déjà fait") && l.contains("ne tape jamais de mot de passe")), "{evs:?}");
    }

    /// Liste noire : ni succès ni alias pour un site de banque ou de santé.
    #[test]
    fn liste_noire_dans_le_pilote() {
        let kb = kb::KbHandle::detached(kb::tests::sample());
        let mut h = Harness::with_kb("listenoire", |_| {}, Some(kb.clone()));
        h.say("Ouvre mabanque.fr.");
        h.until(handled);
        assert_eq!(*h.desk.0.lock().unwrap(), vec!["ouvre mabanque.fr (https://mabanque.fr/)".to_string()]);
        assert!(kb.index().success.is_empty(), "{:?}", kb.index().success);
        h.say("Retiens : ma banque, c'est mabanque.fr.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("liste noire")), "{evs:?}");
        assert!(kb.index().alias("ma banque").is_none());
    }

    /// « … et connecte-toi » : consigne de connexion même si rien n'est ouvert par Sooavoice.
    #[test]
    fn connexion_sans_ouverture() {
        let mut h = Harness::new("connexion", |_| {});
        h.say("Ouvre Bidulesite et connecte-toi.");
        let evs = h.until(ended);
        assert!(h.desk.0.lock().unwrap().is_empty());
        let task = evs.iter().find_map(|e| match e {
            AppEvent::Pilot(PilotEvent::Progress(l)) if l.contains("task: ") => Some(l.clone()),
            _ => None,
        });
        assert!(task.as_deref().is_some_and(|l| l.contains("ne tape jamais de mot de passe") && !l.contains("Déjà fait")), "{evs:?}");
        // Ordres simples désactivés : la consigne aussi.
        let mut h = Harness::new("connexion2", |s| s.quick_commands = false);
        h.say("Connecte-toi sur Supabase avec Google.");
        let evs = h.until(ended);
        assert!(evs.iter().any(|e| matches!(e, AppEvent::Pilot(PilotEvent::Progress(l)) if l.contains("task: ") && l.contains("ne tape jamais de mot de passe"))), "{evs:?}");
    }

    /// Mot-clé en tête : délégation avant les ordres simples et Freefall ; « ouvre Claude » reste
    /// un ordre simple, « Claude » au milieu d'une phrase part à Freefall.
    #[test]
    fn classement_delegation() {
        let w = PilotWords::from_settings(&PilotSettings::default());
        let d = |t: &str| match classify(t, &w, true) {
            Decision::Delegate(d) => Some((d.agent, d.text)),
            _ => None,
        };
        assert_eq!(d("Claude, ouvre Affinity."), Some((delegate::Agent::Claude, "ouvre Affinity.".into())));
        assert_eq!(d("ChatGPT, défile."), Some((delegate::Agent::ChatGpt, "défile.".into())));
        assert_eq!(d("Claude, continue."), Some((delegate::Agent::Claude, "continue.".into())));
        assert!(matches!(classify("Ouvre Claude.", &w, true), Decision::Quick(_)));
        assert!(matches!(classify("Écris à Claude que j'arrive.", &w, true), Decision::Task(_)));
        // Mots de contrôle d'abord.
        assert_eq!(classify("Ajanony", &w, true), Decision::Control(PilotControl::Stop));
    }

    /// Nouvel onglet Claude (dossier par défaut, ou dossier de la base), conversation en cours dans
    /// un terminal Claude Code ou dans ChatGPT, nouvelle conversation ChatGPT ; bulles et historique.
    #[test]
    fn delegation_dans_le_pilote() {
        let kb = kb::KbHandle::detached(kb::tests::sample());
        let mut h = Harness::with_kb("delegation", |_| {}, Some(kb));
        *h.desk.1.lock().unwrap() = Some("Notepad.exe|Sans titre - Bloc-notes".into());
        h.say("Claude, corrige le bug du bouton.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).contains(&"Claude : demande envoyée (dossier ClaudePilote)".to_string()), "{evs:?}");
        h.say("Claude, dans le dossier Factures, renomme les PDF.");
        let evs = h.until(handled);
        // Dossier de l'exemple absent de ce PC : dossier par défaut, signalé.
        assert!(Harness::notes(&evs).iter().any(|n| n.starts_with("Claude : demande envoyée (dossier ClaudePilote, « Factures » introuvable")), "{evs:?}");
        // Titre de Claude Code mais aucun claude.exe (titre resté après sa fin) : nouvel onglet.
        *h.desk.1.lock().unwrap() = Some("WindowsTerminal.exe|✳ Claude Code".into());
        h.say("Claude, continue.");
        h.until(handled);
        // Terminal Claude Code au premier plan, claude.exe vivant : conversation en cours.
        h.desk.2.store(true, Ordering::SeqCst);
        h.say("Claude, lance les tests.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).contains(&"Claude : demande envoyée (conversation en cours)".to_string()), "{evs:?}");
        h.say("ChatGPT, une idée de titre.");
        h.until(handled);
        *h.desk.1.lock().unwrap() = Some("ChatGPT.exe|ChatGPT".into());
        h.say("Demande à ChatGPT de raccourcir.");
        h.until(handled);
        assert_eq!(
            *h.desk.0.lock().unwrap(),
            vec![
                "Claude : nouvel onglet (dossier ClaudePilote) : corrige le bug du bouton.".to_string(),
                "Claude : nouvel onglet (dossier ClaudePilote, « Factures » introuvable) : renomme les PDF.".to_string(),
                "Claude : nouvel onglet (dossier ClaudePilote) : continue.".to_string(),
                "Claude : conversation en cours : lance les tests.".to_string(),
                "ChatGPT : nouvelle conversation : une idée de titre.".to_string(),
                "ChatGPT : conversation en cours : raccourcir.".to_string(),
            ]
        );
        let hist = h.history.lock().unwrap().clone();
        assert_eq!(hist[0].dest.as_deref(), Some("→ Claude"));
        assert_eq!(hist[5].dest.as_deref(), Some("→ ChatGPT"));
        assert!(hist.iter().all(|e| e.delivered));
    }

    /// Cerveau Claude : ordres simples faits par Sooavoice, tout le reste à la conversation
    /// permanente, sans mot-clé ; Freefall seulement nommé, et jamais pour envoyer.
    #[test]
    fn cerveau_claude() {
        let w = PilotWords::from_settings(&PilotSettings::default());
        let r = |t: &str, ptt: bool| to_claude(classify(t, &w, true), t, ptt);
        let say = |t: &str| Decision::Session(claude::Cmd::Say(t.into()));
        assert_eq!(r("Regarde où en sont mes colis.", false), say("Regarde où en sont mes colis."));
        assert!(matches!(r("Ouvre Gmail.", true), Decision::Quick(_)));
        assert!(matches!(r("Réorganise les fenêtres.", true), Decision::Arrange(_)));
        // Phrase courte : réponse à Claude si la touche est tenue, bruit sinon.
        assert_eq!(r("Le premier.", true), say("Le premier."));
        assert!(matches!(r("Le premier.", false), Decision::TooShort(_)));
        assert_eq!(r("Nouvelle conversation.", false), Decision::Session(claude::Cmd::Clear));
        // ChatGPT seul, ou avec une suite qui demande de lire sa réponse.
        assert!(matches!(r("Demande à ChatGPT une idée de titre.", true), Decision::Delegate(_)));
        let long = "Demande à ChatGPT une idée de titre et copie la réponse dans Word.";
        assert_eq!(r(long, true), say(long));
        // « et lis-moi la réponse » seul : Sooavoice envoie puis lit ; avec une autre suite : Claude.
        assert!(matches!(r("Demande à ChatGPT une idée de titre et lis-moi la réponse.", true), Decision::Delegate(_)));
        assert!(matches!(r("ChatGPT, une idée de titre, puis dis-moi ce qu'il répond", true), Decision::Delegate(_)));
        for t in [
            "Demande à ChatGPT un texte et traduis-le en anglais.",
            "ChatGPT, une idée de titre et copie-la dans Word, puis lis-moi la réponse.",
            "ChatGPT, les deux offres et compare les prix",
        ] {
            assert_eq!(r(t, true), say(t), "{t}");
        }
        // Freefall.
        assert_eq!(r("Freefall, clique sur le bouton bleu.", true), Decision::Task("clique sur le bouton bleu.".into()));
        assert_eq!(r("Freefall, envoie le mail à Paul.", true), say("Freefall, envoie le mail à Paul."));
        // Arrêt : toujours un mot de contrôle.
        assert_eq!(r("Ajanony", true), Decision::Control(PilotControl::Stop));
    }

    #[test]
    fn conversation_claude_dans_le_pilote() {
        let mut h = Harness::new("cerveau", |s| s.cerveau = PilotBrain::Claude);
        h.say("Regarde où en sont mes colis.");
        h.until(handled);
        h.say("Claude, relance le transporteur.");
        h.until(handled);
        h.say("Ajanony");
        h.until(handled);
        // Hors du mode pilote : la touche maintenue agit, la voix seule non.
        h.pilot.set_active(false);
        h.say("Regarde aussi les factures.");
        h.until(handled);
        h.id += 1;
        h.pilot.utterance(Utterance::neutre(h.id, "Eny", Instant::now(), Origine::Micro, true));
        h.until(handled);
        assert_eq!(
            *h.desk.0.lock().unwrap(),
            vec![
                "session Say(\"Regarde où en sont mes colis.\")",
                "session Say(\"relance le transporteur.\")",
                "session Interrupt",
                "session Say(\"Oui.\")",
            ]
        );
    }

    /// `pilote-ordre` : jamais de renvoi à Claude, Freefall seulement demandé.
    #[test]
    fn ordres_permis_a_claude() {
        let w = PilotWords::from_settings(&PilotSettings::default());
        let ok = |t: &str, ff: bool| allowed_order(&classify(t, &w, !ff), ff);
        assert!(ok("ouvre Gmail", false) && ok("range l'écran", false) && ok("ChatGPT, une idée", false));
        assert!(!ok("Claude, une idée", false) && !ok("fais une chose précise", false) && !ok("ferme la fenêtre", false));
        assert!(ok("clique sur le bouton bleu", true) && !ok("Claude, une idée", true));
        assert!(risky("Envoie le mail") && risky("puis supprime-le") && !risky("clique sur le bouton bleu"));
    }

    /// Relecture M4 : le préavis de `pilote-ordre` n'est demandé qu'une fois l'ordre reconnu ; un
    /// ordre non reconnu rend 2 sans prévenir Sooavoice ; un préavis refusé rend 1, rien n'est fait.
    #[test]
    fn ordre_admis_avant_le_preavis() {
        let w = PilotWords::from_settings(&PilotSettings::default());
        let appels = std::cell::Cell::new(0);
        let prevenir = |r: std::result::Result<u8, String>| {
            appels.set(appels.get() + 1);
            r
        };
        let non_reconnu = classify("fais une chose précise", &w, true);
        assert_eq!(admettre_ordre(&non_reconnu, false, || prevenir(Ok(1))), Err(2));
        assert_eq!(admettre_ordre(&Decision::Quick(QuickCommand::Unknown { name: "Spotify".into() }), false, || prevenir(Ok(1))), Err(2));
        assert_eq!(appels.get(), 0, "préavis demandé pour un ordre non reconnu");
        let reconnu = classify("ouvre Gmail", &w, true);
        assert_eq!(admettre_ordre(&reconnu, false, || prevenir(Err("occupé".into()))), Err(1));
        assert_eq!(admettre_ordre(&reconnu, false, || prevenir(Ok(7))), Ok(7));
        assert_eq!(appels.get(), 2);
    }

    /// Délégation pendant une tâche Freefall : la tâche est arrêtée d'abord, la demande part à sa fin.
    #[test]
    fn delegation_arrete_la_tache() {
        let mut h = Harness::new("delegtache", |_| {});
        h.say("Fais une tâche lente");
        h.until(|e| matches!(e, AppEvent::Pilot(PilotEvent::Progress(l)) if l.contains("turn 2")));
        h.say("Claude, corrige le bug.");
        let evs = h.until(|e| matches!(e, AppEvent::Notify { text, .. } if text.starts_with("Claude : demande envoyée")));
        assert!(evs.iter().any(ended), "{evs:?}");
        let desk = h.desk.0.lock().unwrap().clone();
        assert_eq!(desk.first().map(String::as_str), Some("esc esc"), "{desk:?}");
        assert_eq!(desk.last().map(String::as_str), Some("Claude : nouvel onglet (dossier ClaudePilote) : corrige le bug."), "{desk:?}");
        assert!(!h.pilot.task_active());
    }

    #[test]
    fn messages_de_fin() {
        let r = |status: &str, summary: &str, error: Option<&str>| {
            Some(FfResult { status: status.into(), turns: 3, commands: 4, summary: summary.into(), error: error.map(String::from) })
        };
        let m = |res: Option<FfResult>, code: Option<i32>| outcome_message(&res, code, None, false, None, "", "ouvre x");
        assert_eq!(m(r("done", "Ouvert ✓", None), Some(0)), (true, ToastKind::Info, "Fait : Ouvert ✓".into()));
        assert_eq!(m(r("done", "", None), Some(0)).2, "Fait : ouvre x");
        assert_eq!(m(r("max_turns", "presque", None), Some(0)).2, "Pas fini après 3 tours : presque");
        assert_eq!(m(r("error", "", Some("provider error")), Some(1)), (false, ToastKind::Error, "Échec (error) : provider error".into()));
        assert!(!m(r("asked", "Lequel ?", None), Some(0)).0, "une question n'est pas une tâche faite");
        let refus = outcome_message(&None, Some(2), None, false, Some("refusing --live: another agent is acting".into()), "", "x");
        assert_eq!(refus.2, "Freefall a refusé la tâche : refusing --live: another agent is acting");
        let arret = outcome_message(&None, None, Some("Ajanony"), true, None, "", "x");
        assert_eq!(arret, (false, ToastKind::Info, "Tâche arrêtée (processus terminé) : Ajanony.".into()));
    }

    /// Statut et détail entier rendus à Claude.
    #[test]
    fn compte_rendu_de_fin() {
        let long = "mot ".repeat(200);
        let r = FfResult { status: "stuck".into(), turns: 3, commands: 4, summary: long.clone(), error: Some("why".into()) };
        assert_eq!(outcome_report(&Some(r.clone()), Some(1), None, false, None, ""), ("stuck".into(), format!("{long}\nwhy")));
        assert_eq!(outcome_report(&Some(r), None, Some(TASK_TOO_LONG), false, None, "").0, "timeout");
        assert_eq!(outcome_report(&None, None, Some("Ajanony"), false, None, "").0, "stopped");
        assert_eq!(outcome_report(&None, Some(2), None, false, Some("occupé".into()), "x"), ("refus".into(), "occupé".into()));
        assert_eq!(outcome_report(&None, Some(1), None, false, None, "Traceback"), ("plantage".into(), "Traceback".into()));
        // « stopped » de Freefall : l'utilisateur au clavier, un geste non permis, ou un échec.
        let arret = |motif: &str, refused| {
            let r = FfResult { status: "stopped".into(), turns: 1, commands: 1, summary: motif.into(), error: None };
            outcome_report(&Some(r), Some(1), None, refused, None, "").0
        };
        assert_eq!(arret("Esc pressed twice", false), "stopped");
        assert_eq!(arret("click denied", true), NOT_GRANTED);
        assert_eq!(arret("click denied", false), "error", "refusé par Freefall lui-même");
        assert_eq!(arret("open failed: not found", false), "error");
    }

    /// Cerveau Claude : une tâche Freefall non finie part à la conversation ; faite ou arrêtée par
    /// l'utilisateur, non.
    #[test]
    fn freefall_appelle_claude() {
        let mut h = Harness::new("relais", |s| s.cerveau = PilotBrain::Claude);
        let sessions = |h: &Harness| h.desk.0.lock().unwrap().iter().filter(|l| l.starts_with("session")).cloned().collect::<Vec<_>>();
        h.say("Freefall, trie les factures par date");
        h.until(ended);
        assert!(sessions(&h).is_empty(), "tâche faite : {:?}", sessions(&h));
        h.say("Freefall, fais ça, lequel");
        let evs = h.until(ended);
        assert!(Harness::notes(&evs).iter().any(|n| n.ends_with(TAKEN_OVER)), "{evs:?}");
        match evs.last() {
            Some(AppEvent::Pilot(PilotEvent::TaskEnded { ok: false, status, detail, .. })) => {
                assert_eq!((status.as_str(), detail.as_str()), ("asked", "Quel fichier ?\nLe premier ou le second ?"))
            }
            other => panic!("{other:?}"),
        }
        let s = sessions(&h);
        assert_eq!(s.len(), 1, "{s:?}");
        for part in ["fais ça, lequel", "asked", "Le premier ou le second ?", "click 500 300", "une donnée"] {
            assert!(s[0].contains(part), "« {part} » absent : {s:?}");
        }
        h.say("Freefall, fais ça, echec");
        h.until(ended);
        h.say("Freefall, fais ça, refus");
        h.until(ended);
        let s = sessions(&h);
        assert!(s.len() == 3 && s[1].contains("provider error") && s[2].contains("another agent is acting"), "{s:?}");
        // « Arrête » arrête la tâche, sans la transmettre ni interrompre Claude.
        h.say("Freefall, fais une tâche lente");
        h.until(|e| matches!(e, AppEvent::Pilot(PilotEvent::Progress(l)) if l.contains("turn 2")));
        h.say("Arrête.");
        h.until(ended);
        // Échap deux fois au clavier : pareil.
        h.say("Freefall, fais ça, clavier");
        h.until(ended);
        assert_eq!(sessions(&h).len(), 3);
        // Geste raté, puis geste non accordé : Freefall s'arrête de lui-même, Claude reprend.
        h.say("Freefall, fais ça, manque");
        h.until(ended);
        let s = sessions(&h);
        assert!(s.len() == 4 && s[3].contains("statut error") && s[3].contains("click failed"), "{s:?}");
        h.say("Freefall, clique ici, confirme");
        h.until(|e| is_phase(e, PilotPhase::Confirm));
        h.say("Tsia");
        h.until(ended);
        let s = sessions(&h);
        assert!(s.len() == 5 && s[4].contains(NOT_GRANTED) && s[4].contains("sans son accord"), "{s:?}");
        // Un faux « done » dans le texte du modèle ne cache pas la question.
        h.say("Freefall, fais ça, piege");
        h.until(ended);
        let s = sessions(&h);
        assert!(s.len() == 6 && s[5].contains("statut asked") && s[5].contains("Quel fichier"), "{s:?}");
    }

    /// À voix haute : échecs, refus et questions, jamais un succès ; « Ajanony » demande le silence.
    #[test]
    fn ce_qui_est_dit() {
        let dits = |evs: &[AppEvent]| -> Vec<String> {
            evs.iter()
                .filter_map(|e| match e {
                    AppEvent::Pilot(PilotEvent::Dire(t) | PilotEvent::Question(Some(t))) => Some(t.clone()),
                    AppEvent::Pilot(PilotEvent::Taire) => Some("[silence]".into()),
                    _ => None,
                })
                .collect()
        };
        let mut h = Harness::new("voix", |_| {});
        h.say("Défile.");
        assert!(dits(&h.until(handled)).is_empty(), "succès d'un ordre simple");
        h.say("Kenny.");
        assert!(dits(&h.until(handled)).is_empty(), "bruit");
        h.say("Ajanony");
        assert_eq!(dits(&h.until(handled)), ["[silence]"]);
        h.say("Trie les factures par date");
        assert_eq!(dits(&h.until(ended)), ["Freefall pense avoir fini."]);
        h.say("Fais ça, lequel");
        let d = dits(&h.until(ended));
        assert!(d.len() == 1 && d[0].starts_with("Freefall demande : Quel fichier ?"), "{d:?}");
        h.say("Fais ça, echec");
        let d = dits(&h.until(ended));
        assert!(d.len() == 1 && d[0].contains("provider error"), "{d:?}");
        h.say("Clique ici, confirme");
        let d = dits(&h.until(|e| matches!(e, AppEvent::Pilot(PilotEvent::Question(Some(_))))));
        assert!(d.len() == 1 && d[0].starts_with("Confirmer : "), "{d:?}");
        // Arrêtée par l'utilisateur : rien à lui apprendre.
        h.say("Ajanony");
        assert_eq!(dits(&h.until(ended)), ["[silence]"]);
        // Claude reprend : une phrase courte, il répondra lui-même.
        let mut h = Harness::new("voixclaude", |s| s.cerveau = PilotBrain::Claude);
        h.say("Freefall, fais ça, echec");
        assert_eq!(dits(&h.until(ended)), [TAKEN_OVER_SAID]);
    }

    /// Ordre direct en échec : Claude le reprend ; avec `cerveau = "freefall"`, l'échec est dit.
    #[test]
    fn ordre_en_echec_transmis_a_claude() {
        let run = |name: &str, brain: PilotBrain, phrase: &str| {
            let mut h = Harness::new(name, |s| s.cerveau = brain);
            h.say(phrase);
            let evs = h.until(handled);
            let said: Vec<String> =
                evs.iter().filter_map(|e| if let AppEvent::Pilot(PilotEvent::Dire(t)) = e { Some(t.clone()) } else { None }).collect();
            let desk = h.desk.0.lock().unwrap().clone();
            (desk.into_iter().filter(|l| l.starts_with("session")).collect::<Vec<_>>(), said)
        };
        let (s, said) = run("echecordre", PilotBrain::Claude, "ChatGPT, une idée ECHEC.");
        assert!(s.len() == 1 && s[0].contains("ChatGPT, une idée ECHEC.") && s[0].contains("zone ‹cachée›"), "{s:?}");
        assert_eq!(said, [ORDER_TAKEN_OVER_SAID]);
        let (s, _) = run("succesordre", PilotBrain::Claude, "ChatGPT, une idée.");
        assert!(s.is_empty(), "{s:?}");
        let (s, _) = run("annulordre", PilotBrain::Claude, "Annule le rangement.");
        assert!(s.is_empty(), "{s:?}");
        let (s, said) = run("echecseul", PilotBrain::Freefall, "ChatGPT, une idée ECHEC.");
        assert!(s.is_empty() && said.len() == 1 && said[0].contains("non envoyée"), "{s:?} {said:?}");
    }

    /// « … et lis-moi la réponse » : la suite n'est pas écrite dans ChatGPT ; la réponse est dite en
    /// entier sans bloquer le pilote ; « Ajanony » abandonne l'attente ; un échec va à Claude.
    #[test]
    fn reponse_de_chatgpt_lue() {
        let dits = |evs: &[AppEvent]| -> Vec<String> {
            evs.iter()
                .filter_map(|e| match e {
                    AppEvent::Pilot(PilotEvent::Dire(t)) => Some(format!("dire {t}")),
                    AppEvent::Pilot(PilotEvent::Lire(t)) => Some(format!("lire {t}")),
                    AppEvent::Pilot(PilotEvent::Taire) => Some("[silence]".into()),
                    _ => None,
                })
                .collect()
        };
        let lire = |e: &AppEvent| matches!(e, AppEvent::Pilot(PilotEvent::Lire(_)));
        let mut h = Harness::new("lecture", |s| s.cerveau = PilotBrain::Claude);
        h.say("Demande à ChatGPT la capitale du Pérou, et lis-moi la réponse.");
        let evs = h.until(lire);
        assert_eq!(dits(&evs), ["dire ChatGPT répond :", "lire Résumé.\nC'est Lima.\nun.\ndeux."]);
        let notes = Harness::notes(&evs);
        assert!(notes.iter().any(|n| n == "ChatGPT : demande envoyée, réponse attendue") && notes.iter().any(|n| n == "ChatGPT : Résumé. C'est Lima. un. deux."), "{notes:?}");
        assert_eq!(*h.desk.0.lock().unwrap(), ["ChatGPT : nouvelle conversation : la capitale du Pérou", "lecteur"]);
        // Sans la suite : rien n'est lu.
        h.desk.0.lock().unwrap().clear();
        h.say("ChatGPT, la capitale du Chili.");
        h.until(handled);
        assert_eq!(*h.desk.0.lock().unwrap(), ["ChatGPT : nouvelle conversation : la capitale du Chili."]);
        // Attente longue : bulle « réfléchit », le pilote reste libre, « Ajanony » abandonne.
        h.desk.0.lock().unwrap().clear();
        h.say("ChatGPT, une histoire LENT et lis-la-moi");
        let evs = h.until(|e| matches!(e, AppEvent::Notify { text, .. } if text == CHATGPT_THINKING));
        assert!(dits(&evs).is_empty(), "{evs:?}");
        h.say("Défile.");
        h.until(handled);
        h.say("Ajanony");
        let evs = h.until(handled);
        assert_eq!(dits(&evs), ["[silence]"]);
        assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::Handled { outcome, .. })) if outcome.contains("abandonnée")), "{evs:?}");
        let fin = Instant::now() + Duration::from_secs(5);
        while !h.desk.0.lock().unwrap().iter().any(|l| l == "lecture abandonnée") {
            assert!(Instant::now() < fin, "le fil de lecture n'a pas vu l'abandon");
            std::thread::sleep(Duration::from_millis(20));
        }
        // Rien n'est transmis à Claude ; il est seulement interrompu, comme par tout « Ajanony ».
        let sessions: Vec<String> = h.desk.0.lock().unwrap().iter().filter(|l| l.starts_with("session")).cloned().collect();
        assert_eq!(sessions, ["session Interrupt"]);
        // Nouvelle demande à ChatGPT pendant l'attente, même sans lecture : l'attente est abandonnée
        // (son lecteur prendrait la réponse à la nouvelle demande pour la sienne).
        h.desk.0.lock().unwrap().clear();
        h.say("ChatGPT, une autre histoire LENT et lis la réponse");
        h.until(|e| matches!(e, AppEvent::Notify { text, .. } if text == CHATGPT_THINKING));
        h.say("ChatGPT, la capitale de la Bolivie.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).iter().any(|n| n == REPLY_DROPPED) && !evs.iter().any(lire), "{evs:?}");
        let fin = Instant::now() + Duration::from_secs(5);
        while !h.desk.0.lock().unwrap().iter().any(|l| l == "lecture abandonnée") {
            assert!(Instant::now() < fin, "le fil de lecture n'a pas vu l'abandon");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!h.desk.0.lock().unwrap().iter().any(|l| l.starts_with("session")), "rien à Claude");
        // Aucune réponse : Claude reprend, avec le motif, sans renvoyer la demande.
        h.desk.0.lock().unwrap().clear();
        h.say("ChatGPT, une idée MUET, puis lis la réponse.");
        let evs = h.until(|e| matches!(e, AppEvent::Pilot(PilotEvent::Dire(t)) if t == ORDER_TAKEN_OVER_SAID));
        assert!(!evs.iter().any(lire), "{evs:?}");
        let fin = Instant::now() + Duration::from_secs(5);
        let session = loop {
            if let Some(s) = h.desk.0.lock().unwrap().iter().find(|l| l.starts_with("session")).cloned() {
                break s;
            }
            assert!(Instant::now() < fin, "rien transmis à Claude");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(session.contains("ChatGPT, une idée MUET") && session.contains("ne la renvoie pas") && session.contains("aucune réponse en 120 s"), "{session}");
        assert!(!session.contains("lis la réponse"), "{session}");
        // Réponse sans rien à dire : annoncée, pas de lecture.
        let mut h = Harness::new("lecturecode", |_| {});
        h.say("ChatGPT, un script CODE et lis-moi la réponse");
        let evs = h.until(|e| matches!(e, AppEvent::Pilot(PilotEvent::Dire(_))));
        assert!(dits(&evs)[0].contains("rien ne se lit à voix haute"), "{evs:?}");
        // Bulle : début de la réponse, coupé à un mot.
        let b = chatgpt_bubble(&"mot ".repeat(300));
        assert!(b.starts_with("ChatGPT : mot mot") && b.ends_with("mot… (suite dans ChatGPT)") && b.chars().count() < CHATGPT_BUBBLE_CHARS + 40, "{b}");
    }

    /// Délai dépassé : transmise, sauf si l'utilisateur l'arrête entre-temps.
    #[test]
    fn delai_transmis_a_claude() {
        let mut h = Harness::new("relaisdelai", |s| {
            s.cerveau = PilotBrain::Claude;
            s.task_timeout_s = 1;
        });
        h.say("Freefall, fais une tâche lente");
        h.until(ended);
        assert!(h.desk.0.lock().unwrap().iter().any(|l| l.contains("statut timeout")), "{:?}", h.desk.0.lock().unwrap());
        h.desk.0.lock().unwrap().clear();
        h.say("Freefall, fais une tâche lente");
        h.until(|e| matches!(e, AppEvent::Notify { text, .. } if text.starts_with("Tâche trop longue")));
        h.say("Ajanony");
        h.until(ended);
        assert!(!h.desk.0.lock().unwrap().iter().any(|l| l.starts_with("session")), "{:?}", h.desk.0.lock().unwrap());
    }

    /// Modèle pas prêt ou Freefall introuvable : Claude reçoit la demande ; l'icône reste prête.
    #[test]
    fn lancement_impossible_transmis_a_claude() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
        let mut h = Harness::new("relaismodele", |s| {
            s.cerveau = PilotBrain::Claude;
            s.check_model = true;
            s.magnitude = free;
            s.magnitude_task = String::new();
        });
        h.say("Freefall, trie les factures par date");
        let evs = h.until(handled);
        assert!(!evs.iter().any(|e| is_phase(e, PilotPhase::NotReady)), "{evs:?}");
        let desk = h.desk.0.lock().unwrap().clone();
        assert!(desk.len() == 1 && desk[0].contains("modèle pas prêt"), "{desk:?}");
        let mut h = Harness::new("relaisabsent", |s| {
            s.cerveau = PilotBrain::Claude;
            s.command = vec![r"C:\absent\freefall.exe".into()];
        });
        h.say("Freefall, trie les factures par date");
        h.until(handled);
        let desk = h.desk.0.lock().unwrap().clone();
        assert!(desk.len() == 1 && desk[0].contains("trie les factures par date"), "{desk:?}");
    }

    /// Bureau des tests : enregistre sans agir.
    #[derive(Clone, Default)]
    /// Champ 3 : voix simulée, où en est chaque texte confié (absent : pas encore de son). Champ 4 :
    /// sort des ordres simples. None : fait et constaté ; « NON VERIFIE » : fait, effet non
    /// constaté ; « LENT » : constaté après 1,5 s (fenêtre attendue) ; autre texte : échec avec ce
    /// motif. Une demande à Claude qui contient « REFUS » est refusée par la conversation.
    struct Rec(
        Arc<Mutex<Vec<String>>>,
        Arc<Mutex<Option<String>>>,
        Arc<AtomicBool>,
        Arc<Mutex<std::collections::HashMap<u64, crate::voix::Suivi>>>,
        Arc<Mutex<Option<String>>>,
    );

    impl Desktop for Rec {
        fn quick(&mut self, cmd: &QuickCommand) -> Result<quick::Effet, String> {
            self.0.lock().unwrap().push(cmd.describe());
            match self.4.lock().unwrap().clone() {
                None => Ok(quick::Effet { verifie: true, ..Default::default() }),
                Some(m) if m == "NON VERIFIE" => Ok(quick::Effet::default()),
                Some(m) if m == "LENT" => {
                    std::thread::sleep(Duration::from_millis(1500));
                    Ok(quick::Effet { verifie: true, ..Default::default() })
                }
                Some(m) => Err(m),
            }
        }
        fn escape_twice(&mut self) {
            self.0.lock().unwrap().push("esc esc".into());
        }
        fn foreground(&mut self) -> Option<Foreground> {
            // Verrou relâché avant la panique de test (sinon empoisonné pour la suite du test).
            let f = self.1.lock().unwrap().clone();
            f.map(|f| {
                assert!(f != "PANIQUE", "panique de test");
                let (exe, title) = f.split_once('|').unwrap_or((f.as_str(), ""));
                Foreground { exe: exe.into(), title: title.into(), ..Default::default() }
            })
        }
        fn release_held(&mut self) -> bool {
            self.0.lock().unwrap().push("relâche".into());
            true
        }
        fn claude_in_foreground(&mut self) -> bool {
            self.2.load(Ordering::SeqCst)
        }
        /// Voix simulée (question d'un accord).
        fn voix_suivi(&mut self, n: u64) -> crate::voix::Suivi {
            self.3.lock().unwrap().get(&n).copied().unwrap_or(crate::voix::Suivi::Attente)
        }
        fn delegate(&mut self, plan: &delegate::Plan) -> Result<(), String> {
            self.0.lock().unwrap().push(format!("{} : {}", plan.describe(), plan.text));
            if plan.text.contains("ECHEC") { Err("zone <cachée>".into()) } else { Ok(()) }
        }
        fn session(&mut self, cmd: &claude::Cmd, _dir: PathBuf, _pc_md: PathBuf) -> Result<Option<String>, String> {
            self.0.lock().unwrap().push(format!("session {cmd:?}"));
            if matches!(cmd, claude::Cmd::Say(t) if t.contains("REFUS")) { Err("conversation indisponible".into()) } else { Ok(None) }
        }
        /// Réponse fictive d'après la dernière demande : « MUET » : aucune réponse ; « LENT » :
        /// attend d'être abandonnée ; « TARD » : répond après 600 ms ; « CODE » : rien qui se dise. Texte tel que la fenêtre le
        /// rend : sans Markdown, le code entre barrières posées par `chatgpt::lignes`.
        fn chatgpt_reader(&mut self) -> Result<delegate::Lecteur, String> {
            let log = self.0.clone();
            let last = log.lock().unwrap().last().cloned().unwrap_or_default();
            log.lock().unwrap().push("lecteur".into());
            Ok(Box::new(move |abandon, patience| {
                if last.contains("LENT") {
                    patience();
                    while !abandon.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    log.lock().unwrap().push("lecture abandonnée".into());
                    return Err(chatgpt::ABANDON.into());
                }
                if last.contains("MUET") {
                    return Err("aucune réponse en 120 s".into());
                }
                if last.contains("TARD") {
                    std::thread::sleep(Duration::from_millis(600));
                }
                Ok(if last.contains("CODE") { "```\nx = 1\n```".into() } else { "Résumé\nC'est Lima.\nun\ndeux".into() })
            }))
        }
        fn arrange(&mut self, order: &arrange::ArrangeOrder, ctx: &arrange::Ctx) -> Result<arrange::Outcome, String> {
            self.0.lock().unwrap().push(format!("{} (base : {})", order.describe(), ctx.kb.is_some()));
            match order {
                arrange::ArrangeOrder::Undo => Err("aucun rangement à annuler".into()),
                _ => Ok(arrange::Outcome { message: "Écran rangé : 3 fenêtres".into(), lines: Vec::new(), verified: true }),
            }
        }
    }

    fn auto_confirmed(evs: &[AppEvent]) -> bool {
        evs.iter().any(|e| matches!(e, AppEvent::Pilot(PilotEvent::AutoConfirmed(_))))
    }

    fn question(evs: &[AppEvent]) -> Option<String> {
        evs.iter().find_map(|e| match e {
            AppEvent::Pilot(PilotEvent::Question(Some(q))) => Some(q.clone()),
            _ => None,
        })
    }

    /// Entrée sur un élément inconnu (motif bénin) : réponse « y » sans question, sauf dans une
    /// messagerie (programme ou titre de fenêtre) : la question est posée à la voix.
    #[test]
    fn confirmation_d_office_avec_freefall() {
        let mut h = Harness::new("office", |_| {});
        *h.desk.1.lock().unwrap() = Some("Notepad.exe|Sans titre - Bloc-notes".into());
        h.say("Valide avec entree");
        let evs = h.until(ended);
        assert!(!evs.iter().any(|e| is_phase(e, PilotPhase::Confirm)), "{evs:?}");
        assert!(auto_confirmed(&evs), "{evs:?}");
        // Pas de bulle pendant la tâche (elle couvrirait ce que Freefall veut cliquer).
        assert!(!Harness::notes(&evs).iter().any(|n| n.starts_with("Confirmé d'office")), "{evs:?}");
        assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::TaskEnded { ok: true, .. }))), "{evs:?}");

        *h.desk.1.lock().unwrap() = Some("chrome.exe|Boîte de réception - Gmail".into());
        h.say("Valide avec entree");
        h.until(|e| is_phase(e, PilotPhase::Confirm));
        std::thread::sleep(YES_AFTER_QUESTION);
        h.say("Eny");
        let evs = h.until(ended);
        assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::TaskEnded { ok: true, .. }))), "{evs:?}");

        *h.desk.1.lock().unwrap() = Some("Slack.exe".into());
        h.say("Valide avec entree");
        h.until(|e| is_phase(e, PilotPhase::Confirm));
        h.say("Tsia");
        let evs = h.until(ended);
        assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::TaskEnded { ok: false, .. }))), "{evs:?}");
    }

    struct Harness {
        pilot: PilotHandle,
        rx: Receiver<AppEvent>,
        desk: Rec,
        history: Arc<Mutex<Vec<HistoryEntry>>>,
        dir: PathBuf,
        id: u64,
        /// Dernier numéro de texte donné par la voix simulée.
        voix_n: AtomicU64,
    }

    impl Harness {
        fn new(tag: &str, adjust: impl FnOnce(&mut PilotSettings)) -> Self {
            Self::with_kb(tag, adjust, None)
        }

        fn with_kb(tag: &str, adjust: impl FnOnce(&mut PilotSettings), kb: Option<kb::KbHandle>) -> Self {
            let dir = std::env::temp_dir().join(format!("sooavoice-pilote-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let mut s = PilotSettings { command: fake_command(), check_model: false, warm_up: false, stop_grace_s: 1, cerveau: PilotBrain::Freefall, ..Default::default() };
            adjust(&mut s);
            let (tx, rx) = unbounded();
            let desk = Rec::default();
            let history: Arc<Mutex<Vec<HistoryEntry>>> = Arc::default();
            let h2 = history.clone();
            let env = PilotEnv {
                desktop: Box::new(desk.clone()),
                record: Some(Box::new(move |e| h2.lock().unwrap().push(e))),
                work_dir: dir.clone(),
                status_file: None,
                freefall_config: None,
                log_text: false,
                kb,
            };
            let pilot = PilotHandle::spawn(s, env, EventSink::detached(tx)).unwrap();
            pilot.set_active(true);
            Self { pilot, rx, desk, history, dir, id: 0, voix_n: AtomicU64::new(0) }
        }

        fn say(&mut self, text: &str) {
            self.say_cut(text, false);
        }

        fn say_cut(&mut self, text: &str, forced_cut: bool) {
            self.say_ex(text, forced_cut, Instant::now());
        }

        fn say_ex(&mut self, text: &str, forced_cut: bool, detected_at: Instant) {
            self.id += 1;
            self.pilot.utterance(Utterance { forced_cut, ..Utterance::neutre(self.id, text, detected_at, Origine::Micro, false) });
        }

        /// Phrase dite touche maintenue (`ptt`), ou injectée par un essai.
        fn say_de(&mut self, text: &str, origine: Origine, ptt: bool) {
            self.id += 1;
            self.pilot.utterance(Utterance::neutre(self.id, text, Instant::now(), origine, ptt));
        }

        /// Demande d'accord (envoi, délai en secondes), voix possible, oui permis sans la touche ;
        /// empreintes dans le dossier du test. La question n'est pas encore dite.
        fn accord(&self, delai_s: u64, retenir: &[String]) -> Receiver<Verdict> {
            self.pilot.set_voix_possible(true);
            self.pilot.set_sans_touche(true);
            let d = AccordDemande {
                categorie: "envoi".into(),
                question: "Envoyer le devis au client ?".into(),
                resume: "envoi".into(),
                retenir: retenir.to_vec(),
                fichier: Some(self.dir.join("destinataires.txt")),
                delai: Duration::from_secs(delai_s),
            };
            self.pilot.accord(d).1
        }

        /// Ce que fait l'App pour un accord demandé : la question et la consigne sont confiées à
        /// la voix (simulée), qui n'a encore rien dit. Rend les événements vus et les deux numéros.
        fn confier_question(&self) -> (Vec<AppEvent>, u64, u64) {
            let evs = self.until(asked);
            let Some(AppEvent::Pilot(PilotEvent::QuestionAccord { id, .. })) = evs.last() else { unreachable!() };
            let q = self.voix_n.fetch_add(2, Ordering::SeqCst) + 1;
            self.pilot.question_confiee(*id, q, q + 1);
            (evs, q, q + 1)
        }

        /// La voix simulée en est là pour le texte `n`.
        fn voix(&self, n: u64, suivi: crate::voix::Suivi) {
            self.desk.3.lock().unwrap().insert(n, suivi);
        }

        /// Question confiée puis dite en entier (300 ms de parole), consigne comprise ; le pilote
        /// l'a relevé et la garde du oui est passée. Rend les événements vus.
        fn dire_question(&self) -> Vec<AppEvent> {
            use crate::voix::Suivi;
            let (evs, q, c) = self.confier_question();
            let debut = Instant::now();
            self.voix(q, Suivi::EnCours { debut });
            std::thread::sleep(Duration::from_millis(300));
            let fin = Instant::now();
            self.voix(q, Suivi::Dit { debut, fin });
            self.voix(c, Suivi::Dit { debut: fin, fin });
            std::thread::sleep(Duration::from_millis(250));
            evs
        }

        /// Demande d'accord dont la question a été dite.
        fn accord_dit(&self, delai_s: u64, retenir: &[String]) -> Receiver<Verdict> {
            let rx = self.accord(delai_s, retenir);
            self.dire_question();
            rx
        }

        /// Verdict de l'accord (10 s au plus).
        fn verdict(rx: &Receiver<Verdict>) -> (bool, &'static str) {
            let v = rx.recv_timeout(Duration::from_secs(10)).expect("verdict attendu");
            (v.accorde, v.motif)
        }

        /// Événements jusqu'à celui qui satisfait `f` (20 s au plus).
        fn until(&self, f: impl Fn(&AppEvent) -> bool) -> Vec<AppEvent> {
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut seen = Vec::new();
            while Instant::now() < deadline {
                if let Ok(ev) = self.rx.recv_timeout(Duration::from_millis(100)) {
                    let stop = f(&ev);
                    seen.push(ev);
                    if stop {
                        return seen;
                    }
                }
            }
            panic!("événement attendu absent ; reçus : {seen:#?}");
        }

        fn notes(evs: &[AppEvent]) -> Vec<String> {
            evs.iter()
                .filter_map(|e| match e {
                    AppEvent::Notify { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            self.pilot.shutdown();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn is_phase(e: &AppEvent, p: PilotPhase) -> bool {
        matches!(e, AppEvent::Pilot(PilotEvent::Phase(x)) if *x == p)
    }

    fn ended(e: &AppEvent) -> bool {
        matches!(e, AppEvent::Pilot(PilotEvent::TaskEnded { .. }))
    }

    fn handled(e: &AppEvent) -> bool {
        matches!(e, AppEvent::Pilot(PilotEvent::Handled { .. }))
    }

    /// Rangement : après la délégation, avant les ordres simples (« Annule le rangement » n'est pas
    /// Ctrl+Z) ; bulle du bureau, historique « → pilote », refus signalé.
    #[test]
    fn rangement_dans_le_pilote() {
        let w = PilotWords::from_settings(&PilotSettings::default());
        assert_eq!(classify("Range l'écran.", &w, true), Decision::Arrange(arrange::ArrangeOrder::Tile));
        assert_eq!(classify("Annule le rangement", &w, true), Decision::Arrange(arrange::ArrangeOrder::Undo));
        assert!(matches!(classify("Annule.", &w, true), Decision::Quick(QuickCommand::Keys { label: "Ctrl+Z", .. })));
        assert!(matches!(classify("Mets Word et Excel côte à côte", &w, true), Decision::Arrange(arrange::ArrangeOrder::Named { .. })));
        assert!(matches!(classify("Claude, range l'écran.", &w, true), Decision::Delegate(_)));
        // Ordres simples désactivés : pas de rangement (la phrase part à Freefall).
        assert_eq!(classify("Range les fenêtres", &w, false), Decision::Task("Range les fenêtres".into()));
        let mut h = Harness::with_kb("range", |_| {}, Some(kb::KbHandle::detached(kb::tests::sample())));
        h.say("Range l'écran.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).contains(&"Écran rangé : 3 fenêtres".to_string()), "{evs:?}");
        h.say("Remets comme avant.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).contains(&"Aucun rangement à annuler".to_string()), "{evs:?}");
        assert_eq!(*h.desk.0.lock().unwrap(), vec!["mosaïque des fenêtres (base : true)".to_string(), "annule le rangement (base : true)".to_string()]);
        let hist = h.history.lock().unwrap().clone();
        assert_eq!(hist.iter().map(|e| (e.dest.clone(), e.delivered)).collect::<Vec<_>>(), vec![(Some("→ pilote".into()), true), (Some("→ pilote".into()), false)]);
    }

    /// Ordre simple : exécuté (bureau enregistreur), historique « → pilote », aucune tâche.
    #[test]
    fn ordre_simple_sans_tache() {
        let mut h = Harness::new("simple", |_| {});
        h.say("Onglet suivant.");
        let evs = h.until(handled);
        assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::Handled { task_started: false, .. }))));
        assert_eq!(*h.desk.0.lock().unwrap(), vec!["Ctrl+Tab".to_string()]);
        let hist = h.history.lock().unwrap().clone();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].dest.as_deref(), Some("→ pilote"));
        assert!(hist[0].delivered);
        h.say("Eny");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).contains(&"Rien à confirmer.".to_string()));
        h.say("Ajanony");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).contains(&"Aucune tâche en cours.".to_string()));
    }

    /// Ligne complète imitant une question (texte du modèle recopié) : ignorée, sans « y » laissé
    /// dans le tube ; la vraie question d'envoi qui suit est posée à la voix.
    #[test]
    fn fausse_question_ignoree() {
        let mut h = Harness::new("fausse", |_| {});
        *h.desk.1.lock().unwrap() = Some("Notepad.exe|Sans titre - Bloc-notes".into());
        h.say("Fausse question puis envoi du message");
        let evs = h.until(|e| is_phase(e, PilotPhase::Confirm));
        assert!(!auto_confirmed(&evs), "{evs:?}");
        h.say("Tsia");
        let evs = h.until(ended);
        assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::TaskEnded { ok: false, .. }))), "{evs:?}");
    }

    /// « ferme X » : Alt+F4 si X est au premier plan, sinon bulle et rien d'envoyé ; « ferme la
    /// fenêtre » sans condition. Deux mots : pas bloqué par la règle des 3 mots.
    #[test]
    fn ferme_x_au_premier_plan() {
        let mut h = Harness::new("ferme", |_| {});
        *h.desk.1.lock().unwrap() = Some("Notepad.exe|Sans titre - Bloc-notes".into());
        h.say("Ferme Chrome.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).contains(&"Fenêtre Chrome pas au premier plan".to_string()), "{evs:?}");
        assert!(h.desk.0.lock().unwrap().is_empty());
        *h.desk.1.lock().unwrap() = Some("chrome.exe|Nouvel onglet - Google Chrome".into());
        h.say("Ferme Chrome.");
        h.until(handled);
        h.say("Ferme cette fenêtre.");
        h.until(handled);
        assert_eq!(
            *h.desk.0.lock().unwrap(),
            vec!["Alt+F4 (ferme Chrome)".to_string(), "Alt+F4 (ferme la fenêtre au premier plan)".to_string()]
        );
    }

    /// Tâche complète avec le faux Freefall : arguments, progression, caractères hors cp1252.
    #[test]
    fn tache_faite_et_accents() {
        let mut h = Harness::new("faite", |s| s.max_turns = 7);
        h.say("Ouvre le dossier des factures de décembre et trie-les par date");
        let evs = h.until(ended);
        let progress: Vec<&String> = evs
            .iter()
            .filter_map(|e| match e {
                AppEvent::Pilot(PilotEvent::Progress(l)) => Some(l),
                _ => None,
            })
            .collect();
        let args = progress.iter().find(|l| l.starts_with("faux-freefall:")).expect("ligne des arguments");
        assert!(args.contains("|--live|") && args.contains("|--max-turns|7|"), "{args}");
        assert!(args.contains("--text=Ouvre le dossier des factures de décembre et trie-les par date"), "{args}");
        assert!(!args.contains("--no-confirm"), "{args}");
        assert!(evs.iter().any(|e| is_phase(e, PilotPhase::Task)));
        match evs.last() {
            Some(AppEvent::Pilot(PilotEvent::TaskEnded { ok, summary, .. })) => {
                assert!(ok);
                assert_eq!(summary, "Fait : Factures triées → décembre ✓ « 12 fichiers »");
            }
            other => panic!("{other:?}"),
        }
        assert!(!h.pilot.task_active());
        assert_eq!(h.history.lock().unwrap()[0].dest.as_deref(), Some("→ Freefall"));
    }

    /// Confirmation demandée (question sans fin de ligne), réponse « Eny » transmise sur l'entrée ;
    /// une autre phrase pendant la tâche est ignorée.
    #[test]
    fn confirmation_eny() {
        let mut h = Harness::new("eny", |_| {});
        h.say("Envoie le message à Paul, confirme");
        h.until(|e| is_phase(e, PilotPhase::Confirm));
        h.say("Défile.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("Ajanony")), "{evs:?}");
        assert!(h.desk.0.lock().unwrap().is_empty(), "aucune injection pendant une tâche");
        std::thread::sleep(YES_AFTER_QUESTION);
        h.say("Éni.");
        let evs = h.until(ended);
        assert!(Harness::notes(&evs).iter().any(|n| n.starts_with("Confirmé")), "{evs:?}");
        match evs.last() {
            Some(AppEvent::Pilot(PilotEvent::TaskEnded { ok: true, summary, .. })) => assert_eq!(summary, "Fait : Message envoyé (confirmé)"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn confirmation_tsia() {
        let mut h = Harness::new("tsia", |_| {});
        h.say("Supprime le fichier, confirme");
        h.until(|e| is_phase(e, PilotPhase::Confirm));
        h.say("Tsia");
        let evs = h.until(ended);
        match evs.last() {
            Some(AppEvent::Pilot(PilotEvent::TaskEnded { ok: false, summary, .. })) => assert_eq!(summary, "Tâche arrêtée, geste non permis : click denied"),
            other => panic!("{other:?}"),
        }
    }

    /// Sans réponse : refus automatique au délai.
    #[test]
    fn confirmation_sans_reponse() {
        let mut h = Harness::new("delai", |s| s.confirm_timeout_s = 1);
        h.say("Paie la facture, confirme");
        let evs = h.until(ended);
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("refusée")), "{evs:?}");
    }

    /// « Ajanony » : Échap Échap, puis fin forcée après le délai de grâce (le faux ne s'arrête pas).
    #[test]
    fn arret_ajanony() {
        let mut h = Harness::new("arret", |_| {});
        h.say("Fais une tâche lente");
        h.until(|e| matches!(e, AppEvent::Pilot(PilotEvent::Progress(l)) if l.contains("turn 2")));
        let t0 = Instant::now();
        h.say("Ajanony !");
        let evs = h.until(ended);
        // Fin forcée : Freefall n'a pas relâché ses touches, Sooavoice le fait.
        assert_eq!(*h.desk.0.lock().unwrap(), vec!["esc esc".to_string(), "relâche".to_string()]);
        match evs.last() {
            Some(AppEvent::Pilot(PilotEvent::TaskEnded { ok: false, summary, .. })) => {
                assert_eq!(summary, "Tâche arrêtée (processus terminé) : Ajanony.")
            }
            other => panic!("{other:?}"),
        }
        assert!(t0.elapsed() < Duration::from_secs(5));
        assert!(!h.pilot.task_active());
    }

    /// Refus de Freefall (code 2, motif sur la sortie d'erreur) et échec du modèle.
    #[test]
    fn refus_et_echec() {
        let mut h = Harness::new("refus", |_| {});
        h.say("Fais ça, refus");
        let evs = h.until(ended);
        match evs.last() {
            Some(AppEvent::Pilot(PilotEvent::TaskEnded { ok: false, summary, .. })) => {
                assert_eq!(summary, "Freefall a refusé la tâche : refusing --live: another agent is acting (pid 123)")
            }
            other => panic!("{other:?}"),
        }
        h.say("Fais ça, echec");
        let evs = h.until(ended);
        match evs.last() {
            Some(AppEvent::Pilot(PilotEvent::TaskEnded { ok: false, summary, .. })) => {
                assert_eq!(summary, "Échec (error) : provider error: connection refused")
            }
            other => panic!("{other:?}"),
        }
    }

    fn started(evs: &[AppEvent]) -> bool {
        evs.iter().any(|e| matches!(e, AppEvent::Pilot(PilotEvent::Handled { task_started: true, .. })))
    }

    /// Phrase arrivée après la sortie du mode pilote : ni ordre simple ni tâche ; « Ajanony »
    /// reste compris. De retour dans le mode pilote, tout refonctionne.
    #[test]
    fn hors_du_mode_pilote() {
        let mut h = Harness::new("hors", |_| {});
        h.pilot.set_active(false);
        h.say("Défile.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("Mode pilote quitté")), "{evs:?}");
        h.say("Ouvre Gmail et écris un brouillon à Paul");
        let evs = h.until(handled);
        assert!(!started(&evs), "{evs:?}");
        assert!(!h.pilot.task_active());
        h.say("Ajanony");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).contains(&"Aucune tâche en cours.".to_string()), "{evs:?}");
        assert!(h.desk.0.lock().unwrap().is_empty(), "rien d'exécuté hors du mode pilote");
        let hist = h.history.lock().unwrap().clone();
        assert_eq!(hist[0].dest.as_deref(), Some("→ pilote (mode quitté)"));
        assert!(!hist[0].delivered);
        h.pilot.set_active(true);
        h.say("Onglet suivant.");
        h.until(handled);
        assert_eq!(*h.desk.0.lock().unwrap(), vec!["Ctrl+Tab".to_string()]);
    }

    /// Parole coupée de force : ni le morceau coupé ni le suivant ne lancent quoi que ce soit
    /// (une seule bulle) ; la phrase d'après refonctionne.
    #[test]
    fn phrase_coupee_ignoree() {
        let mut h = Harness::new("coupee", |_| {});
        h.say_cut("Ouvre Gmail et écris un long brouillon à Paul pour lui dire que", true);
        let evs = h.until(handled);
        assert!(!started(&evs), "{evs:?}");
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("trop long")), "{evs:?}");
        h.say("Défile.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).is_empty(), "{evs:?}");
        h.say_cut("Onglet suivant.", true);
        h.until(handled);
        h.say("Eny");
        let evs = h.until(handled);
        assert!(!Harness::notes(&evs).contains(&"Rien à confirmer.".to_string()), "{evs:?}");
        assert!(h.desk.0.lock().unwrap().is_empty(), "rien d'exécuté depuis un morceau de phrase");
        h.say("Défile.");
        h.until(handled);
        assert_eq!(*h.desk.0.lock().unwrap(), vec!["molette vers le bas (5 crans)".to_string()]);
    }

    /// Modèle pas prêt : rien n'est lancé, état « modèle non prêt ».
    #[test]
    fn modele_pas_pret() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
        let mut h = Harness::new("pasprêt", |s| {
            s.check_model = true;
            s.magnitude = free;
            s.magnitude_task = String::new();
        });
        h.say("Ouvre Gmail et écris un brouillon");
        let evs = h.until(handled);
        assert!(evs.iter().any(|e| is_phase(e, PilotPhase::NotReady)));
        assert!(Harness::notes(&evs).iter().any(|n| n.starts_with("Modèle pas prêt")), "{evs:?}");
        assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::Handled { task_started: false, .. }))));
        assert!(!h.history.lock().unwrap()[0].delivered);
        // Gmail n'est pas ouvert d'avance pour une tâche qui ne part pas.
        assert!(h.desk.0.lock().unwrap().is_empty(), "{:?}", h.desk.0.lock().unwrap());
    }

    /// « Ouvre la calculatrice et calcule… » : la calculatrice est ouverte par Sooavoice (pas de
    /// menu Démarrer, donc pas d'Entrée à confirmer à la voix), puis la phrase part à Freefall
    /// avec la note « déjà ouvert ». X inconnu : rien d'ouvert d'avance.
    #[test]
    fn ouvre_x_avant_freefall() {
        let mut h = Harness::new("ouvreavant", |_| {});
        h.say("Ouvre la calculatrice et calcule 12 fois 7.");
        let evs = h.until(ended);
        assert_eq!(*h.desk.0.lock().unwrap(), vec!["ouvre calculatrice (calc.exe)".to_string()]);
        let task = evs.iter().find_map(|e| match e {
            AppEvent::Pilot(PilotEvent::Progress(l)) if l.contains("task: ") => Some(l.clone()),
            _ => None,
        });
        assert!(task.as_deref().is_some_and(|l| l.contains("calcule 12 fois 7. Déjà fait : calculatrice vient d'être ouvert")), "{evs:?}");
        h.desk.0.lock().unwrap().clear();
        h.say("Ouvre Spotify et mets de la musique.");
        h.until(ended);
        assert!(h.desk.0.lock().unwrap().is_empty());
        assert_eq!(
            open_first_text("Ouvre Gmail et écris à Paul", "gmail"),
            "Ouvre Gmail et écris à Paul. Déjà fait : gmail vient d'être ouvert et est au premier plan, ne l'ouvre pas une deuxième fois."
        );
    }

    /// Entrée dans le mode pilote : modèle de Freefall vérifié puis préchauffé une seule fois
    /// (au plus une fois toutes les 5 min), dans un thread à part.
    #[test]
    fn prechauffage_a_l_entree() {
        const H: &str = r#"{"state":{"_tag":"Ready"}}"#;
        const M: &str = r#"{"object":"list","data":[{"id":"hf:qwen4"}]}"#;
        let (addr, req) = magnitude::tests::serve_rec(vec![(200, H, false), (200, M, false), (200, "{}", false), (200, H, false), (200, M, false)]);
        let h = Harness::new("prechauffage", |s| {
            s.check_model = true;
            s.warm_up = true;
            s.magnitude = addr;
            s.model = "hf:qwen4".into();
        });
        h.pilot.check_model();
        let wait = || req.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(wait().starts_with("GET /health"));
        assert!(wait().starts_with("GET /inference/v1/models"));
        let post = wait();
        assert!(post.starts_with("POST /inference/v1/chat/completions"), "{post}");
        assert!(post.contains(r#""model":"hf:qwen4""#) && post.contains(r#""max_tokens":1"#), "{post}");
        // Seconde entrée : vérifiée, pas préchauffée de nouveau.
        h.pilot.check_model();
        assert!(wait().starts_with("GET /health"));
        assert!(wait().starts_with("GET /inference/v1/models"));
        assert!(req.recv_timeout(Duration::from_millis(600)).is_err());
    }

    /// Un « Eny » dont la parole s'est terminée avant la question (second « Eny » transcrit en
    /// retard) n'y répond pas ; la question reste affichée et un vrai « Eny » y répond.
    #[test]
    fn eny_dit_avant_la_question_ignore() {
        let mut h = Harness::new("enytot", |_| {});
        h.say("Envoie le message à Paul, confirme");
        let evs = h.until(|e| matches!(e, AppEvent::Pilot(PilotEvent::Question(Some(_)))));
        assert!(question(&evs).is_some_and(|q| q.starts_with("Confirmer : ")), "{evs:?}");
        h.say_ex("Eny", false, Instant::now() - Duration::from_secs(2));
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("dit avant cette question")), "{evs:?}");
        assert!(h.pilot.task_active());
        std::thread::sleep(YES_AFTER_QUESTION);
        h.say("Eny");
        let evs = h.until(ended);
        assert!(evs.iter().any(|e| matches!(e, AppEvent::Pilot(PilotEvent::Question(None)))), "{evs:?}");
        assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::TaskEnded { ok: true, .. }))), "{evs:?}");
    }

    /// Phrase commencée dans une session du mode pilote quittée puis rouverte pendant sa
    /// transcription : ne lance rien ; une phrase de la nouvelle session, si.
    #[test]
    fn phrase_d_une_session_quittee() {
        let mut h = Harness::new("session", |_| {});
        h.pilot.set_active(false);
        h.pilot.set_active_since(true, 10);
        h.say("Ferme la fenêtre."); // segment 1 < 10 : session précédente
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("Mode pilote quitté")), "{evs:?}");
        assert!(h.desk.0.lock().unwrap().is_empty());
        h.id = 10;
        h.say("Onglet suivant.");
        h.until(handled);
        assert_eq!(*h.desk.0.lock().unwrap(), vec!["Ctrl+Tab".to_string()]);
    }

    /// Panique dans le thread du pilote en pleine tâche : Freefall tué, dictée débloquée, et le
    /// pilote répond encore aux ordres suivants.
    #[test]
    fn panique_rattrapee_en_pleine_tache() {
        let mut h = Harness::new("panique", |_| {});
        *h.desk.1.lock().unwrap() = Some("PANIQUE".into());
        h.say("Valide avec entree");
        let evs = h.until(ended);
        assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::TaskEnded { ok: false, .. }))), "{evs:?}");
        assert!(!h.pilot.task_active());
        assert!(h.desk.0.lock().unwrap().contains(&"relâche".to_string()));
        *h.desk.1.lock().unwrap() = None;
        h.say("Onglet suivant.");
        h.until(handled);
        assert!(h.desk.0.lock().unwrap().contains(&"Ctrl+Tab".to_string()));
    }

    /// Modèle encore en chargement à l'entrée : l'icône passe d'elle-même à « prêt » (nouvelle
    /// vérification périodique) et le préchauffage est alors lancé.
    #[test]
    fn modele_pret_plus_tard() {
        const H0: &str = r#"{"state":{"_tag":"Starting"}}"#;
        const H: &str = r#"{"state":{"_tag":"Ready"}}"#;
        const M: &str = r#"{"object":"list","data":[{"id":"hf:qwen4"}]}"#;
        let (addr, req) = magnitude::tests::serve_rec(vec![(200, H0, false), (200, H, false), (200, M, false), (200, "{}", false)]);
        let h = Harness::new("plustard", |s| {
            s.check_model = true;
            s.warm_up = true;
            s.magnitude = addr;
            s.model = "hf:qwen4".into();
        });
        h.pilot.check_model();
        h.until(|e| is_phase(e, PilotPhase::NotReady));
        let evs = h.until(|e| is_phase(e, PilotPhase::Ready));
        assert!(!evs.is_empty());
        let wait = || req.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(wait().starts_with("GET /health"));
        assert!(wait().starts_with("GET /health"));
        assert!(wait().starts_with("GET /inference/v1/models"));
        assert!(wait().starts_with("POST /inference/v1/chat/completions"));
    }

    #[test]
    fn journal_sans_texte_dicte() {
        assert_eq!(gesture_for_log("type \"mon code d'accès est 4512\"", false), "type (… 27 caractères masqués, [log] log_text)");
        assert_eq!(gesture_for_log("type \"x\"", true), "type \"x\"");
        assert_eq!(gesture_for_log("press return", false), "press return");
        assert_eq!(gesture_for_log("press ctrl+shift+t", false), "press ctrl+shift+t");
        assert!(!gesture_for_log("click 812 640 « Envoyer » → Paul", false).contains("Paul"));
        assert!(!gesture_for_log("press \"Paul 4512\"", false).contains("4512"));
        let l = "[confirm] type \"code 4512\"  (the focused element is unknown). Run it? [y/N]";
        let logged = line_for_log(&freefall::parse_line(l), l, false);
        assert!(!logged.contains("4512"), "{logged}");
        let l = "say: \"Paul habite 12 rue X\"";
        assert!(!line_for_log(&freefall::parse_line(l), l, false).contains("Paul"));
        let l = "cmd 1.2  type \"secret\"";
        assert!(!line_for_log(&freefall::parse_line(l), l, false).contains("secret"));
        let l = "task: écris à Paul";
        assert!(!line_for_log(&freefall::parse_line(l), l, false).contains("Paul"));
        assert!(line_for_log(&freefall::parse_line(l), l, true).contains("Paul"));
    }

    /// Question d'un accord confiée à la voix.
    fn asked(e: &AppEvent) -> bool {
        matches!(e, AppEvent::Pilot(PilotEvent::QuestionAccord { .. }))
    }

    fn question_accord(evs: &[AppEvent]) -> Option<String> {
        evs.iter().find_map(|e| match e {
            AppEvent::Pilot(PilotEvent::QuestionAccord { texte, consigne, .. }) => Some(format!("{texte} {consigne}")),
            _ => None,
        })
    }

    /// Accord vocal : un oui du micro, dit après la question, accorde ; les empreintes sont
    /// retenues, la question retirée, la phase d'avant remise.
    #[test]
    fn accord_oui_du_micro() {
        let mut h = Harness::new("accordoui", |_| {});
        let e = verrou::empreinte("destinataire d'essai");
        let rx = h.accord(20, std::slice::from_ref(&e));
        let evs = h.dire_question();
        assert_eq!(question_accord(&evs).as_deref(), Some("Envoyer le devis au client ? Dites oui ou non."));
        assert!(evs.iter().any(|e| is_phase(e, PilotPhase::Confirm)), "{evs:?}");
        assert!(h.pilot.accord_ouvert());
        h.say("Oui.");
        let evs = h.until(handled);
        let v = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(v, Verdict { accorde: true, motif: "oui", retenu: true });
        assert!(!h.pilot.accord_ouvert());
        assert!(evs.iter().any(|e| matches!(e, AppEvent::Pilot(PilotEvent::Question(None)))), "{evs:?}");
        assert!(evs.iter().any(|e| is_phase(e, PilotPhase::Ready)), "{evs:?}");
        assert_eq!(canal::destinataires(&h.dir.join("destinataires.txt")), std::collections::HashSet::from([e]));
        assert!(h.desk.0.lock().unwrap().is_empty(), "un oui n'est ni tapé ni transmis");
        // Les autres façons de dire oui, touche maintenue hors du mode pilote comprise.
        h.pilot.set_active(false);
        for oui in ["D'accord.", "Vas-y !", "Je confirme.", "C'est bon.", "OK", "Eny"] {
            let rx = h.accord_dit(20, &[]);
            h.say_de(oui, Origine::Micro, true);
            assert_eq!(Harness::verdict(&rx), (true, "oui"), "{oui}");
            h.until(handled);
        }
        // Hors du mode pilote sans la touche (phrase de dictée transmise par la sortie) : ignorée.
        let rx = h.accord_dit(20, &[]);
        h.say("Oui.");
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("hors du mode pilote") && n.contains("Maintenez la touche")), "{evs:?}");
        assert!(rx.try_recv().is_err(), "accord toujours en attente");
        h.say_de("Non.", Origine::Micro, true);
        assert_eq!(Harness::verdict(&rx), (false, "non"));
        // Un oui est impossible sans la touche : la question le dit.
        h.until(handled);
        h.pilot.set_voix_possible(true);
        h.pilot.set_sans_touche(false);
        let d = AccordDemande { categorie: "envoi".into(), question: " Envoyer ? ".into(), resume: "envoi".into(), retenir: vec![], fichier: None, delai: Duration::from_secs(20) };
        let (id, _rx) = h.pilot.accord(d);
        assert_eq!(question_accord(&h.dire_question()).as_deref(), Some("Envoyer ? Maintenez la touche du pilote, puis dites oui ou non."));
        h.pilot.annuler_accord(id);
        // Mots reconnus par la sortie (dictée) pendant un accord.
        assert!(h.pilot.mot_d_accord("Oui.") && h.pilot.mot_d_accord("Tsia") && h.pilot.mot_d_accord("D'accord"));
        assert!(!h.pilot.mot_d_accord("Oui, envoie-le.") && !h.pilot.mot_d_accord("Bonjour"));
    }

    /// Un oui injecté par un essai n'accorde jamais ; un non d'essai refuse.
    #[test]
    fn accord_oui_d_un_essai_refuse() {
        let mut h = Harness::new("accordessai", |_| {});
        let e = verrou::empreinte("destinataire d'essai");
        let rx = h.accord_dit(20, std::slice::from_ref(&e));
        for (oui, origine) in [("Oui.", Origine::Essai), ("Eny", Origine::Essai), ("Je confirme.", Origine::Essai), ("Oui.", Origine::Local)] {
            h.say_de(oui, origine, true);
            let evs = h.until(handled);
            assert!(Harness::notes(&evs).contains(&"Un essai ne peut pas donner d'accord.".to_string()), "{oui} : {evs:?}");
            assert!(rx.try_recv().is_err(), "{oui} : accord toujours en attente");
        }
        h.say_de("Non.", Origine::Essai, false);
        assert_eq!(Harness::verdict(&rx), (false, "non"));
        assert!(canal::destinataires(&h.dir.join("destinataires.txt")).is_empty());
        assert!(h.desk.0.lock().unwrap().is_empty());
    }

    /// Un oui dit avant que la question ait réellement commencé à être dite n'y répond pas, même
    /// s'il est détecté après ; coupé de force non plus.
    #[test]
    fn accord_oui_dit_avant_la_question_ignore() {
        let mut h = Harness::new("accordavant", |_| {});
        let rx = h.accord(20, &[]);
        h.until(asked);
        // Question pas encore dite (pas même confiée à la voix) : aucun oui ne compte.
        std::thread::sleep(YES_AFTER_QUESTION + Duration::from_millis(50));
        h.say_de("Oui.", Origine::Micro, true);
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("pas encore été dite en entier")), "{evs:?}");
        assert!(rx.try_recv().is_err(), "accord toujours en attente");
        // Une autre phrase d'avant la question suit son chemin sans toucher à l'accord.
        h.say("Onglet suivant.");
        h.until(handled);
        assert_eq!(*h.desk.0.lock().unwrap(), vec!["Ctrl+Tab".to_string()]);
        assert!(rx.try_recv().is_err(), "accord toujours en attente");
        h.say_de("Non.", Origine::Micro, true);
        assert_eq!(Harness::verdict(&rx), (false, "non"));
        h.until(handled);
        let rx = h.accord(20, &[]);
        let t_avant = Instant::now();
        h.dire_question();
        // Parole commencée avant la question, finie et détectée après elle (silence d'une
        // détection lente) : ce n'est pas une réponse.
        h.id += 1;
        let now = Instant::now();
        let audio_ms = now.duration_since(t_avant).as_millis() as u32 + 500;
        h.pilot.utterance(Utterance { audio_ms, ..Utterance::neutre(h.id, "OK.", now, Origine::Micro, true) });
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("dit avant la question")), "{evs:?}");
        assert!(rx.try_recv().is_err(), "accord toujours en attente");
        h.say_cut("Oui.", true);
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("phrase coupée")), "{evs:?}");
        assert!(rx.try_recv().is_err(), "accord toujours en attente");
        h.say_de("Oui.", Origine::Micro, true);
        assert_eq!(Harness::verdict(&rx), (true, "oui"));
    }

    /// Question jamais dite (voix en échec, texte abandonné, App muette) : refus « muet », jamais
    /// d'accord sur une question que personne n'a entendue en entier.
    #[test]
    fn accord_question_jamais_dite() {
        use crate::voix::Suivi;
        let oui_ignore = |h: &mut Harness, rx: &Receiver<Verdict>| {
            h.say_de("Oui.", Origine::Micro, true);
            let evs = h.until(handled);
            assert!(Harness::notes(&evs).iter().any(|n| n.contains("pas encore été dite en entier")), "{evs:?}");
            assert!(rx.try_recv().is_err(), "accord toujours en attente");
        };
        let mut h = Harness::new("accordmuette", |_| {});
        // L'App ne confie pas la question à la voix (elle ne répond pas) : refus.
        let rx = h.accord(20, &[]);
        h.until(asked);
        assert_eq!(Harness::verdict(&rx), (false, "muet"));
        // Question confiée à la voix, qui ne la dit jamais : un oui ne compte pas, puis refus.
        let rx = h.accord(20, &[verrou::empreinte("destinataire d'essai")]);
        h.confier_question();
        std::thread::sleep(YES_AFTER_QUESTION + Duration::from_millis(50));
        oui_ignore(&mut h, &rx);
        let evs = h.until(|e| matches!(e, AppEvent::Notify { text, .. } if text.contains("n'a pas pu être dite")));
        assert!(evs.iter().any(|e| matches!(e, AppEvent::Pilot(PilotEvent::Taire))), "question retirée de la voix : {evs:?}");
        assert_eq!(Harness::verdict(&rx), (false, "muet"));
        assert!(canal::destinataires(&h.dir.join("destinataires.txt")).is_empty());
        // Question en train d'être dite : un oui ne compte pas encore.
        let rx = h.accord(20, &[]);
        let (_, q, _) = h.confier_question();
        let debut = Instant::now();
        h.voix(q, Suivi::EnCours { debut });
        std::thread::sleep(YES_AFTER_QUESTION + Duration::from_millis(150));
        oui_ignore(&mut h, &rx);
        // Coupée avant sa fin (la touche du pilote, enfoncée trop tôt) : elle est redite, et le oui
        // ne compte qu'après la question dite EN ENTIER.
        h.voix(q, Suivi::Perdu);
        let (evs, q, _) = h.confier_question();
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("je la redis")), "{evs:?}");
        oui_ignore(&mut h, &rx);
        let debut = Instant::now();
        h.voix(q, Suivi::Dit { debut, fin: debut + Duration::from_millis(10) });
        std::thread::sleep(YES_AFTER_QUESTION + Duration::from_millis(150));
        // La consigne, elle, peut être coupée (c'est le geste pour répondre).
        h.voix(q + 1, Suivi::Perdu);
        h.say_de("Oui.", Origine::Micro, true);
        assert_eq!(Harness::verdict(&rx), (true, "oui"));
        h.until(handled);
        // Coupée à chaque fois : redite deux fois au plus, puis refus.
        let rx = h.accord(20, &[]);
        for redite in 0..=ACCORD_REDITES {
            let (evs, q, _) = h.confier_question();
            assert_eq!(Harness::notes(&evs).iter().any(|n| n.contains("je la redis")), redite > 0, "{evs:?}");
            h.voix(q, Suivi::Perdu);
        }
        assert_eq!(Harness::verdict(&rx), (false, "muet"));
        // L'App annonce qu'elle ne peut pas dire la question : refus tout de suite.
        let rx = h.accord(20, &[]);
        let evs = h.until(asked);
        let Some(AppEvent::Pilot(PilotEvent::QuestionAccord { id, .. })) = evs.last() else { unreachable!() };
        h.pilot.question_muette(*id + 7);
        h.pilot.question_muette(*id);
        assert_eq!(Harness::verdict(&rx), (false, "muet"));
    }

    /// « Ajanony », « arrête » ou « stop » pendant une question d'accord : l'accord est refusé ET
    /// la conversation Claude est interrompue (elle ne finit pas son tour). Un simple « non » ne
    /// fait que refuser.
    #[test]
    fn arret_pendant_un_accord_interrompt_claude() {
        let mut h = Harness::new("accordarret", |s| s.cerveau = PilotBrain::Claude);
        let sessions = |h: &Harness| h.desk.0.lock().unwrap().iter().filter(|l| l.starts_with("session")).cloned().collect::<Vec<_>>();
        for (i, arret) in ["Ajanony", "Arrête.", "Stop."].into_iter().enumerate() {
            let rx = h.accord_dit(20, &[]);
            h.say(arret);
            assert_eq!(Harness::verdict(&rx), (false, "non"), "{arret}");
            let evs = h.until(handled);
            assert!(
                matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::Handled { outcome, .. })) if outcome.starts_with("accord : non") && outcome.contains("interruption de Claude : demandé")),
                "{arret} : {evs:?}"
            );
            assert!(evs.iter().any(|e| matches!(e, AppEvent::Pilot(PilotEvent::Taire))), "{arret} : {evs:?}");
            assert_eq!(sessions(&h), vec!["session Interrupt"; i + 1], "{arret}");
            assert!(!h.pilot.accord_ouvert());
        }
        // « Non » ou « Tsia » : refus seul, Claude poursuit (il apprend le refus par son hook).
        for non in ["Non.", "Tsia"] {
            let rx = h.accord_dit(20, &[]);
            h.say(non);
            assert_eq!(Harness::verdict(&rx), (false, "non"), "{non}");
            let evs = h.until(handled);
            assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::Handled { outcome, .. })) if outcome == "accord : non"), "{non} : {evs:?}");
            assert_eq!(sessions(&h).len(), 3, "{non} : aucune interruption");
        }
    }

    /// Un accord ne détourne que les paroles commencées après son ouverture : un mot dicté juste
    /// avant reste de la dictée ; sans accord, rien n'est jamais détourné.
    #[test]
    fn accord_et_parole_d_avant() {
        let t = Instant::now();
        let avant = t.checked_sub(Duration::from_secs(2)).unwrap();
        assert!(!parole_apres(None, t), "aucun accord : dictée ordinaire");
        assert!(!parole_apres(Some(t), avant), "parole commencée avant l'ouverture");
        assert!(parole_apres(Some(t), t) && parole_apres(Some(avant), t));
        let h = Harness::new("accordavant", |_| {});
        assert!(!h.pilot.accord_ouvert_avant(Instant::now()), "aucun accord en attente");
        let debut_avant = Instant::now();
        std::thread::sleep(Duration::from_millis(30));
        let rx = h.accord(20, &[]);
        h.until(asked);
        assert!(h.pilot.accord_ouvert());
        assert!(!h.pilot.accord_ouvert_avant(debut_avant), "mot dicté avant la demande : tapé, pas détourné");
        assert!(h.pilot.accord_ouvert_avant(Instant::now()), "parole d'après l'ouverture : va au pilote");
        h.pilot.annuler_accord(h.pilot.next_accord.load(Ordering::SeqCst) - 1);
        let _ = rx.recv_timeout(Duration::from_secs(10));
        let limite = Instant::now() + Duration::from_secs(10);
        while h.pilot.accord_ouvert() {
            assert!(Instant::now() < limite, "accord jamais clos");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!h.pilot.accord_ouvert_avant(Instant::now()), "accord clos : plus rien n'est détourné");
    }

    /// Réponse de ChatGPT à lire arrivée pendant un accord : rien n'est dit avant la fin de
    /// l'accord (la voix ne dit que sa question), puis la réponse est lue.
    #[test]
    fn accord_et_lecture_de_chatgpt() {
        let parle = |e: &AppEvent| matches!(e, AppEvent::Pilot(PilotEvent::Lire(_) | PilotEvent::Dire(_)));
        let mut h = Harness::new("accordlecture", |_| {});
        h.say("ChatGPT, une histoire TARD et lis-la-moi");
        h.until(handled);
        let rx = h.accord_dit(20, &[]);
        // La réponse arrive (600 ms après la demande) : gardée.
        std::thread::sleep(Duration::from_millis(500));
        assert!(h.pilot.accord_ouvert());
        h.say("Non.");
        let evs = h.until(|e| matches!(e, AppEvent::Pilot(PilotEvent::Lire(_))));
        assert_eq!(Harness::verdict(&rx), (false, "non"));
        let clos = evs.iter().position(|e| matches!(e, AppEvent::Pilot(PilotEvent::Question(None)))).expect("accord clos");
        let premier = evs.iter().position(parle).unwrap();
        assert!(premier > clos, "rien n'est dit pendant l'accord : {evs:?}");
        assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::Lire(t))) if t.contains("Lima")), "{evs:?}");
        // « Ajanony » pendant l'accord le refuse ET abandonne l'attente de la réponse : « arrête »
        // ne déclenche jamais une lecture.
        h.say("ChatGPT, une histoire LENT et lis-la-moi");
        h.until(handled);
        let rx = h.accord_dit(20, &[]);
        h.say("Ajanony");
        assert_eq!(Harness::verdict(&rx), (false, "non"));
        let evs = h.until(handled);
        assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::Handled { outcome, .. })) if outcome.contains("abandonnée")), "{evs:?}");
        std::thread::sleep(Duration::from_millis(300));
        assert!(h.desk.0.lock().unwrap().iter().any(|l| l == "lecture abandonnée"), "le fil de lecture est arrêté");
        // Réponse déjà arrivée et gardée pendant l'accord, puis « Ajanony » (ou « Arrête ») : elle
        // n'est pas lue une fois l'accord clos.
        for arret in ["Ajanony", "Arrête."] {
            h.say("ChatGPT, une histoire TARD et lis-la-moi");
            h.until(handled);
            let rx = h.accord_dit(20, &[]);
            std::thread::sleep(Duration::from_millis(500));
            h.say(arret);
            assert_eq!(Harness::verdict(&rx), (false, "non"), "{arret}");
            let mut evs = h.until(handled);
            assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::Handled { outcome, .. })) if outcome.contains("abandonnée")), "{arret} : {evs:?}");
            evs.extend(std::iter::from_fn(|| h.rx.recv_timeout(Duration::from_millis(700)).ok()));
            assert!(!evs.iter().any(|e| matches!(e, AppEvent::Pilot(PilotEvent::Lire(_)))), "{arret} : rien n'est lu après un arrêt : {evs:?}");
            assert!(evs.iter().any(|e| matches!(e, AppEvent::Pilot(PilotEvent::Taire))), "{arret} : {evs:?}");
        }
    }

    /// Accord demandé pendant que le pilote est retenu par une ouverture (fenêtre attendue) : la
    /// demande attend son tour, un oui dit entre-temps ne compte pas, la question est posée après
    /// l'ouverture, et seul un oui dit après elle accorde.
    #[test]
    fn accord_pendant_une_ouverture() {
        use crate::voix::Suivi;
        let mut h = Harness::new("accordouverture", |_| {});
        *h.desk.4.lock().unwrap() = Some("LENT".into());
        let t = Instant::now();
        h.say("Ouvre la calculatrice.");
        let rx = h.accord(20, &[]);
        // Dit pendant l'ouverture, avant toute question.
        h.say_de("Oui.", Origine::Micro, true);
        let evs = h.until(asked);
        assert!(t.elapsed() >= Duration::from_millis(1400), "la question attend la fin de l'ouverture : {:?}", t.elapsed());
        let fait = evs.iter().position(handled).expect("ouverture traitée");
        assert!(fait < evs.len() - 1, "ouverture traitée avant la question : {evs:?}");
        assert!(matches!(&evs[fait], AppEvent::Pilot(PilotEvent::Handled { outcome, .. }) if outcome.contains("fenêtre constatée")), "{evs:?}");
        let Some(AppEvent::Pilot(PilotEvent::QuestionAccord { id, .. })) = evs.last() else { unreachable!() };
        let evs = h.until(handled);
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("pas encore été dite en entier")), "{evs:?}");
        assert!(rx.try_recv().is_err(), "aucun accord sur une question non dite");
        // La question est dite : un oui dit après elle accorde.
        let q = h.voix_n.fetch_add(2, Ordering::SeqCst) + 1;
        h.pilot.question_confiee(*id, q, q + 1);
        let debut = Instant::now();
        h.voix(q, Suivi::Dit { debut, fin: debut });
        h.voix(q + 1, Suivi::Dit { debut, fin: debut });
        std::thread::sleep(YES_AFTER_QUESTION + Duration::from_millis(150));
        h.say_de("Oui.", Origine::Micro, true);
        assert_eq!(Harness::verdict(&rx), (true, "oui"));
        // Ouverture en cours quand l'accord tombe à son délai côté demandeur : abandon, jamais d'accord.
        h.until(handled);
        h.say("Ouvre la calculatrice.");
        let d = AccordDemande { categorie: "envoi".into(), question: "Envoyer ?".into(), resume: "envoi".into(), retenir: vec![], fichier: None, delai: Duration::from_secs(20) };
        let (id, rx) = h.pilot.accord(d);
        h.pilot.annuler_accord(id);
        h.until(handled);
        let v = rx.recv_timeout(Duration::from_secs(10)).expect("verdict attendu");
        assert!(!v.accorde, "{v:?}");
        assert!(!h.pilot.accord_ouvert());
    }

    /// Demande déléguée pendant une tâche Freefall : le compte rendu de la phrase dit qu'elle est
    /// différée ; son résultat réel n'est rendu (essais, `pilote-ordre`) qu'à l'envoi, ou à son abandon.
    #[test]
    fn delegation_differee_resultat_reel() {
        use canal::Obs;
        let suivre = |abo: &canal::Abonnement| -> Vec<Obs> {
            let fin = Instant::now() + Duration::from_secs(20);
            let mut vus = Vec::new();
            while Instant::now() < fin {
                if let Ok(o) = abo.rx.recv_timeout(Duration::from_millis(100)) {
                    let dernier = matches!(o, Obs::Differee { .. });
                    // (Le lancement de la tâche lente n'est pas la demande suivie.)
                    if matches!(o, Obs::Traite { tache: false, .. } | Obs::Resultat { .. } | Obs::FinTache { .. } | Obs::Differee { .. }) {
                        vus.push(o);
                    }
                    if dernier {
                        return vus;
                    }
                }
            }
            panic!("demande différée jamais conclue : {vus:?}");
        };
        let lente = |h: &mut Harness| {
            h.say("Fais une tâche lente");
            h.until(|e| matches!(e, AppEvent::Pilot(PilotEvent::Progress(l)) if l.contains("turn 2")));
        };
        let mut h = Harness::new("differee", |_| {});
        lente(&mut h);
        let abo = h.pilot.diffusion().abonner();
        h.say("ChatGPT, résume ce texte.");
        let obs = suivre(&abo);
        assert!(
            matches!(
                &obs[..],
                [
                    Obs::Traite { segment: 2, differe: true, tache: false, claude: None, lecture: false, .. },
                    Obs::FinTache { .. },
                    Obs::Resultat { segment: 2, ok: true, verifie: true, .. },
                    Obs::Differee { segment: 2, ok: true, claude: None, lecture: false },
                ]
            ),
            "{obs:?}"
        );
        let Obs::Traite { resultat, .. } = &obs[0] else { unreachable!() };
        assert!(resultat.contains("différée"), "{resultat}");
        // Envoi différé en échec : dit comme tel, pas avant.
        lente(&mut h);
        h.say("ChatGPT, résume ECHEC.");
        let obs = suivre(&abo);
        assert!(
            matches!(&obs[..], [Obs::Traite { segment: 4, differe: true, .. }, Obs::FinTache { .. }, Obs::Resultat { segment: 4, ok: false, .. }, Obs::Differee { segment: 4, ok: false, .. }]),
            "{obs:?}"
        );
        // Mode pilote quitté avant la fin de la tâche : abandonnée, et dite abandonnée.
        lente(&mut h);
        h.say("ChatGPT, résume ce texte.");
        h.pilot.set_active(false);
        let obs = suivre(&abo);
        assert!(matches!(obs.last(), Some(Obs::Differee { segment: 6, ok: false, claude: None, lecture: false })), "{obs:?}");
        assert!(obs.iter().any(|o| matches!(o, Obs::Resultat { segment: 6, ok: false, note, .. } if note.contains("abandonnée"))), "{obs:?}");
        assert_eq!(h.desk.0.lock().unwrap().iter().filter(|x| x.contains("résume ce texte")).count(), 1, "la demande abandonnée n'est jamais partie");
    }

    /// Sans réponse : refus au délai (compté de la fin de la question), dit à voix haute ; question retirée.
    #[test]
    fn accord_delai() {
        let h = Harness::new("accorddelai", |_| {});
        let rx = h.accord_dit(1, &[verrou::empreinte("destinataire d'essai")]);
        let evs = h.until(|e| matches!(e, AppEvent::Pilot(PilotEvent::Dire(_))));
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), Verdict { accorde: false, motif: "delai", retenu: false });
        assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::Dire(t))) if t == "Pas de réponse : je n'ai rien fait."), "{evs:?}");
        assert!(evs.iter().any(|e| matches!(e, AppEvent::Pilot(PilotEvent::Question(None)))), "{evs:?}");
        assert!(canal::destinataires(&h.dir.join("destinataires.txt")).is_empty());
    }

    /// Toute autre phrase pendant l'attente refuse l'accord, puis suit son chemin normal.
    #[test]
    fn accord_autre_phrase() {
        let mut h = Harness::new("accordautre", |_| {});
        let rx = h.accord_dit(20, &[]);
        h.say("Onglet suivant.");
        let evs = h.until(handled);
        assert_eq!(Harness::verdict(&rx), (false, "autre_phrase"));
        assert!(Harness::notes(&evs).iter().any(|n| n.starts_with("Accord refusé")), "{evs:?}");
        assert_eq!(*h.desk.0.lock().unwrap(), vec!["Ctrl+Tab".to_string()], "la phrase est exécutée ensuite");
        // « Oui, mais… » n'est pas un oui.
        let rx = h.accord_dit(20, &[]);
        h.say_de("Oui mais attends un peu.", Origine::Micro, true);
        assert_eq!(Harness::verdict(&rx), (false, "autre_phrase"));
    }

    /// Non, « Tsia », « Ajanony », « stop », « annule » : refus, même avant que la question soit
    /// dite, et rien d'autre n'est fait.
    #[test]
    fn accord_non() {
        let mut h = Harness::new("accordnon", |_| {});
        for non in ["Non.", "Non, non.", "Tsia", "Ajanony", "Stop.", "Annule.", "Pas d'accord.", "Refuse."] {
            let rx = h.accord(20, &[verrou::empreinte("destinataire d'essai")]);
            h.until(asked);
            h.say(non);
            let evs = h.until(handled);
            assert_eq!(Harness::verdict(&rx), (false, "non"), "{non}");
            assert!(Harness::notes(&evs).contains(&"Refusé : rien n'a été fait.".to_string()), "{non} : {evs:?}");
        }
        assert!(h.desk.0.lock().unwrap().is_empty(), "« annule » n'est pas Ctrl+Z pendant un accord : {:?}", h.desk.0.lock().unwrap());
        assert!(canal::destinataires(&h.dir.join("destinataires.txt")).is_empty());
    }

    /// Une seule demande à la fois ; question impossible à dire : refus « muet » ; demandeur parti :
    /// question retirée.
    #[test]
    fn accord_occupe_muet_abandon() {
        let mut h = Harness::new("accordoccupe", |_| {});
        let rx1 = h.accord_dit(20, &[]);
        let rx2 = h.accord(20, &[]);
        assert_eq!(Harness::verdict(&rx2), (false, "occupe"));
        assert!(rx1.try_recv().is_err(), "le premier accord reste en attente");
        h.say("Non.");
        assert_eq!(Harness::verdict(&rx1), (false, "non"));
        h.until(handled);
        // Pendant une tâche Freefall : occupé.
        h.say("Fais une tâche lente");
        h.until(|e| is_phase(e, PilotPhase::Task));
        let rx = h.accord(20, &[]);
        assert_eq!(Harness::verdict(&rx), (false, "occupe"));
        h.say("Ajanony");
        h.until(ended);
        // Voix devenue impossible pendant l'attente (réunion, session verrouillée) : refus.
        let rx = h.accord_dit(20, &[]);
        h.pilot.set_voix_possible(false);
        assert_eq!(Harness::verdict(&rx), (false, "muet"), "question devenue inaudible");
        // Voix impossible à la demande : refus tout de suite, aucune question.
        let d = AccordDemande { categorie: "paiement".into(), question: "Payer ?".into(), resume: "paiement".into(), retenir: vec![], fichier: None, delai: Duration::from_secs(20) };
        let (_, rx) = h.pilot.accord(d.clone());
        assert_eq!(Harness::verdict(&rx), (false, "muet"));
        let evs = h.until(|e| matches!(e, AppEvent::Notify { text, .. } if text.starts_with("Accord demandé (paiement)")));
        assert!(!evs.iter().any(asked), "{evs:?}");
        // Demandeur parti : abandon ; un autre identifiant ne retire rien.
        h.pilot.set_voix_possible(true);
        let (id, rx) = h.pilot.accord(d);
        h.dire_question();
        h.pilot.annuler_accord(id + 100);
        h.pilot.annuler_accord(id);
        assert_eq!(Harness::verdict(&rx), (false, "abandon"));
    }

    /// Une tâche Freefall ne démarre jamais avec un accord ouvert : sa confirmation et l'accord se
    /// disputeraient le même « Eny ». L'accord est refusé d'abord.
    #[test]
    fn accord_ferme_quand_une_tache_demarre() {
        let mut h = Harness::new("accordtache", |_| {});
        let rx = h.accord(20, &[verrou::empreinte("destinataire d'essai")]);
        h.until(asked);
        // Phrase d'avant la question (elle n'est pas encore dite) : elle suit son chemin.
        h.say("Envoie le message à Paul, confirme");
        assert_eq!(Harness::verdict(&rx), (false, "occupe"));
        h.until(|e| is_phase(e, PilotPhase::Confirm));
        std::thread::sleep(YES_AFTER_QUESTION);
        // Le « Eny » répond à Freefall, et à lui seul.
        h.say("Eny");
        let evs = h.until(ended);
        assert!(Harness::notes(&evs).iter().any(|n| n.starts_with("Confirmé")), "{evs:?}");
        assert!(canal::destinataires(&h.dir.join("destinataires.txt")).is_empty());
    }

    /// Une phrase injectée par le canal dans le pilote de l'application ne répond jamais oui à une
    /// confirmation de Freefall ; le pilote propre à une sous-commande, lui, le peut.
    #[test]
    fn eny_d_un_essai_ne_confirme_pas() {
        let mut h = Harness::new("enyessai", |_| {});
        h.say("Envoie le message à Paul, confirme");
        h.until(|e| is_phase(e, PilotPhase::Confirm));
        std::thread::sleep(YES_AFTER_QUESTION);
        for ptt in [false, true] {
            h.say_de("Eny", Origine::Essai, ptt);
            let evs = h.until(handled);
            assert!(Harness::notes(&evs).iter().any(|n| n.starts_with("Un essai ne peut pas confirmer")), "{evs:?}");
            assert!(matches!(evs.last(), Some(AppEvent::Pilot(PilotEvent::Handled { outcome, .. })) if canal::echec(outcome)), "{evs:?}");
        }
        // Un essai peut refuser (sans danger).
        h.say_de("Tsia", Origine::Essai, false);
        let evs = h.until(ended);
        assert!(Harness::notes(&evs).iter().any(|n| n.starts_with("Refusé")), "{evs:?}");
        // Pilote d'une sous-commande (`pilote-essai --faux`) : « Eny » tapé au clavier confirme.
        h.say("Envoie le message à Paul, confirme");
        h.until(|e| is_phase(e, PilotPhase::Confirm));
        std::thread::sleep(YES_AFTER_QUESTION);
        h.say_de("Eny", Origine::Local, false);
        let evs = h.until(ended);
        assert!(Harness::notes(&evs).iter().any(|n| n.starts_with("Confirmé")), "{evs:?}");
    }

    #[test]
    fn mots_d_accord() {
        let w = PilotWords::from_settings(&PilotSettings::default());
        let m = |t: &str| accord_mot(t, &classify(t, &w, true));
        for t in ["Oui.", "oui oui", "D'accord", "OK.", "Okay", "Vas-y", "Je confirme", "Confirme.", "C'est bon !", "Eny"] {
            assert_eq!(m(t), Some(true), "{t}");
        }
        for t in ["Non.", "non non", "Annule", "Pas d'accord", "Refuse", "Tsia", "Ajanony", "Stop", "Arrête."] {
            assert_eq!(m(t), Some(false), "{t}");
        }
        for t in ["Oui mais non", "Oui envoie-le", "Bon d'accord vas-y", "Ouille", "", "Peut-être"] {
            assert_eq!(m(t), None, "{t}");
        }
        assert_eq!(decision_name(&classify("Défile.", &w, true)), "quick");
        assert_eq!(decision_name(&classify("Kenny.", &w, true)), "court");
        assert_eq!(decision_name(&classify(" … ", &w, true)), "vide");
    }

    /// Traces de Freefall plus vieilles que la rétention de l'historique : supprimées.
    #[test]
    fn purge_des_traces() {
        let dir = std::env::temp_dir().join(format!("sooavoice-pilote-runs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("ancien.jsonl");
        let new = dir.join("recent.jsonl");
        std::fs::write(&old, "x").unwrap();
        std::fs::write(&new, "y").unwrap();
        let f = std::fs::File::options().write(true).open(&old).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(40 * 86_400)).unwrap();
        drop(f);
        assert_eq!(purge_runs(&dir, 30), 1);
        assert!(!old.exists() && new.exists());
        assert_eq!(purge_runs(&dir.join("absent"), 30), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn resultat(evs: &[AppEvent]) -> Option<(bool, bool, String)> {
        evs.iter().find_map(|e| match e {
            AppEvent::Pilot(PilotEvent::Resultat { ok, verifie, note, .. }) => Some((*ok, *verifie, note.clone())),
            _ => None,
        })
    }

    fn traite(evs: &[AppEvent]) -> String {
        evs.iter()
            .find_map(|e| match e {
                AppEvent::Pilot(PilotEvent::Handled { outcome, .. }) => Some(outcome.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// Ordre simple : le résultat réel (fait, constaté ou non, motif) part avec la phrase traitée ;
    /// ni l'adresse ni le nom dit dans le texte du traitement (il va au journal).
    #[test]
    fn ordre_simple_resultat_reel() {
        let mut h = Harness::new("resultat", |_| {});
        h.say("Ouvre Gmail.");
        let evs = h.until(handled);
        assert_eq!(resultat(&evs), Some((true, true, String::new())), "{evs:?}");
        assert_eq!(traite(&evs), "ordre simple : site (fenêtre constatée)");
        // Exécuté, effet non constaté : dit.
        *h.desk.4.lock().unwrap() = Some("NON VERIFIE".into());
        h.say("Ouvre la calculatrice");
        let evs = h.until(handled);
        assert_eq!(resultat(&evs), Some((true, false, String::new())), "{evs:?}");
        assert_eq!(traite(&evs), "ordre simple : ouverture (non vérifié)");
        // Rien ne s'est ouvert : échec, avec son motif ; bulle d'échec.
        *h.desk.4.lock().unwrap() = Some("rien ne s'est ouvert pour gmail (aucune fenêtre en 5 s)".into());
        h.say("Ouvre Gmail.");
        let evs = h.until(handled);
        assert_eq!(resultat(&evs), Some((false, false, "rien ne s'est ouvert pour gmail (aucune fenêtre en 5 s)".into())), "{evs:?}");
        assert_eq!(traite(&evs), "ordre simple refusé : site");
        assert!(Harness::notes(&evs).iter().any(|n| n.contains("rien ne s'est ouvert")), "{evs:?}");
        let hist = h.history.lock().unwrap().clone();
        assert_eq!(hist.iter().map(|e| e.delivered).collect::<Vec<_>>(), vec![true, true, false]);
        // Rangement : même résultat réel.
        h.say("Range l'écran");
        let evs = h.until(handled);
        assert_eq!(resultat(&evs), Some((true, true, String::new())), "{evs:?}");
        assert_eq!(traite(&evs), "rangement : mosaïque (constaté)");
        h.say("Annule le rangement");
        let evs = h.until(handled);
        assert_eq!(resultat(&evs), Some((false, false, "aucun rangement à annuler".into())), "{evs:?}");
        assert_eq!(traite(&evs), "rangement refusé : annulation");
    }

    /// Une ouverture non constatée ne fait pas monter le score de la cible.
    #[test]
    fn succes_compte_seulement_si_constate() {
        let kb = kb::KbHandle::detached(kb::tests::sample());
        let mut h = Harness::with_kb("constat", |_| {}, Some(kb.clone()));
        *h.desk.4.lock().unwrap() = Some("NON VERIFIE".into());
        h.say("Ouvre la calculatrice");
        h.until(handled);
        assert!(kb.index().success.is_empty(), "{:?}", kb.index().success);
        *h.desk.4.lock().unwrap() = None;
        h.say("Ouvre la calculatrice");
        h.until(handled);
        assert!(!kb.index().success.is_empty());
    }

    /// Cerveau Claude : « ouvre <inconnu> » n'est plus une recherche Google, la phrase part à
    /// Claude ; « cherche … sur Google » reste une recherche.
    #[test]
    fn nom_inconnu_part_a_claude() {
        let w = PilotWords::from_settings(&PilotSettings::default());
        let r = quick::Resolver::default().without_search();
        let d = classify_with("Ouvre Spotify.", &w, true, &r);
        assert!(matches!(d, Decision::Quick(QuickCommand::Unknown { .. })), "{d:?}");
        assert_eq!(to_claude(d, "Ouvre Spotify.", false), Decision::Session(claude::Cmd::Say("Ouvre Spotify.".into())));
        let d = classify_with("Cherche Spotify sur Google", &w, true, &r);
        assert!(matches!(to_claude(d, "Cherche Spotify sur Google", false), Decision::Quick(QuickCommand::Search { .. })));
        // `pilote-ordre` : jamais permis (code 2, « nom inconnu »).
        assert!(!allowed_order(&Decision::Quick(QuickCommand::Unknown { name: "Spotify".into() }), false));
        let mut h = Harness::new("inconnuclaude", |s| s.cerveau = PilotBrain::Claude);
        h.say("Ouvre Spotify.");
        h.until(handled);
        let desk = h.desk.0.lock().unwrap().clone();
        assert_eq!(desk, vec![r#"session Say("Ouvre Spotify.")"#.to_string()]);
    }

    /// Cerveau Claude, « ouvre X et <suite> » : X ouvert ici d'abord, Claude reçoit la phrase
    /// précédée de la note factuelle ; ouverture en échec : la note dit « tenté, sans le constater ».
    #[test]
    fn ouverture_avant_claude() {
        let mut h = Harness::new("avantclaude", |s| s.cerveau = PilotBrain::Claude);
        // Le compte rendu de la phrase dit ce que Sooavoice a fait lui-même, et s'il l'a constaté.
        let compte_rendu = |evs: Vec<AppEvent>| match evs.last() {
            Some(AppEvent::Pilot(PilotEvent::Handled { outcome, .. })) => outcome.clone(),
            _ => unreachable!(),
        };
        let abo = h.pilot.diffusion().abonner();
        h.say("Ouvre la calculatrice et calcule 12 fois 7");
        let r = compte_rendu(h.until(handled));
        assert!(r.ends_with(" (ouverture avant : constatée)"), "{r}");
        // Essais : résultat réel de l'ouverture, puis la demande partie à Claude (une seule).
        let obs: Vec<canal::Obs> =
            abo.rx.try_iter().filter(|o| matches!(o, canal::Obs::Resultat { .. } | canal::Obs::Ouverture { .. } | canal::Obs::Traite { .. })).collect();
        assert!(
            matches!(&obs[..], [canal::Obs::Ouverture { ok: true, verifie: true, .. }, canal::Obs::Traite { claude: Some(_), lecture: false, differe: false, .. }]),
            "l'ouverture n'est jamais le résultat de la demande : {obs:?}"
        );
        drop(abo);
        let desk = std::mem::take(&mut *h.desk.0.lock().unwrap());
        assert_eq!(desk.len(), 2, "{desk:?}");
        assert_eq!(desk[0], "ouvre calculatrice (calc.exe)");
        assert_eq!(
            desk[1],
            r#"session Say("[Sooavoice a déjà ouvert calculatrice : fenêtre constatée. Ne rouvre pas ; finis la demande.] Ouvre la calculatrice et calcule 12 fois 7")"#
        );
        // Suite de connexion : la règle du mot de passe est dans la note.
        h.say("Ouvre Gmail et connecte-toi");
        h.until(handled);
        let desk = std::mem::take(&mut *h.desk.0.lock().unwrap());
        assert_eq!(desk.len(), 2, "{desk:?}");
        assert!(desk[1].contains("ne tape jamais de mot de passe") && desk[1].ends_with(r#"] Ouvre Gmail et connecte-toi")"#), "{desk:?}");
        assert!(!desk[1].contains("http"), "{desk:?}");
        // Effet non constaté : la note le dit.
        *h.desk.4.lock().unwrap() = Some("NON VERIFIE".into());
        h.say("Ouvre la calculatrice et calcule 12 fois 7");
        let r = compte_rendu(h.until(handled));
        assert!(r.ends_with(" (ouverture avant : lancée, non vérifiée)"), "{r}");
        let desk = std::mem::take(&mut *h.desk.0.lock().unwrap());
        assert!(desk[1].contains("[Sooavoice a lancé l'ouverture de calculatrice : non vérifié. Regarde l'écran avant de rouvrir"), "{desk:?}");
        assert!(!desk[1].contains("déjà ouvert"), "{desk:?}");
        // Ouverture en échec : elle a pu être lancée sans être constatée ; Claude en est prévenu
        // (il regarde avant de rouvrir), jamais « déjà ouvert ».
        *h.desk.4.lock().unwrap() = Some("rien ne s'est ouvert".into());
        h.say("Ouvre la calculatrice et calcule 12 fois 7");
        let r = compte_rendu(h.until(handled));
        assert!(r.ends_with(" (ouverture avant : en échec)"), "{r}");
        let desk = std::mem::take(&mut *h.desk.0.lock().unwrap());
        assert_eq!(
            desk[1],
            r#"session Say("[Sooavoice a tenté d'ouvrir calculatrice, sans le constater : rien ne s'est ouvert. Regarde l'écran avant de rouvrir ; finis la demande.] Ouvre la calculatrice et calcule 12 fois 7")"#,
            "{desk:?}"
        );
        // Ouverture constatée, puis demande refusée par la conversation : le compte rendu dit le
        // refus, et l'ouverture n'est jamais rendue comme le résultat de la demande.
        *h.desk.4.lock().unwrap() = None;
        let abo = h.pilot.diffusion().abonner();
        h.say("Ouvre la calculatrice et calcule REFUS");
        let r = compte_rendu(h.until(handled));
        assert!(r.contains("refusée") && r.ends_with(" (ouverture avant : constatée)") && canal::echec(&r), "{r}");
        let obs: Vec<canal::Obs> =
            abo.rx.try_iter().filter(|o| matches!(o, canal::Obs::Resultat { .. } | canal::Obs::Ouverture { .. } | canal::Obs::Traite { .. })).collect();
        assert!(matches!(&obs[..], [canal::Obs::Ouverture { ok: true, verifie: true, .. }, canal::Obs::Traite { claude: None, tache: false, lecture: false, differe: false, .. }]), "{obs:?}");
        drop(abo);
        h.desk.0.lock().unwrap().clear();
        // X inconnu, pas de suite, ordres simples désactivés : rien n'est ouvert ici.
        h.say("Ouvre Spotify et mets de la musique");
        let r = compte_rendu(h.until(handled));
        assert!(!r.contains("ouverture avant"), "{r}");
        let desk = std::mem::take(&mut *h.desk.0.lock().unwrap());
        assert_eq!(desk, vec![r#"session Say("Ouvre Spotify et mets de la musique")"#.to_string()]);
        let mut h = Harness::new("avantclaudesans", |s| {
            s.cerveau = PilotBrain::Claude;
            s.quick_commands = false;
        });
        h.say("Ouvre la calculatrice et calcule 12 fois 7");
        h.until(handled);
        let desk = h.desk.0.lock().unwrap().clone();
        assert_eq!(desk, vec![r#"session Say("Ouvre la calculatrice et calcule 12 fois 7")"#.to_string()]);
    }

    /// `pilote-ordre` : un nom inconnu reste inconnu (code 2), même avec le repli du menu
    /// Démarrer, qui n'est jamais un ordre permis.
    #[test]
    fn pilote_ordre_sans_menu_demarrer() {
        let s = PilotSettings { repli_menu_demarrer: true, cerveau: PilotBrain::Freefall, ..Default::default() };
        let w = PilotWords::from_settings(&s);
        // Le réglage seul mène au menu Démarrer : c'est ce que `pilote-ordre` doit écarter.
        let d = classify_with("Ouvre Zorglub", &w, true, &quick::Resolver::new(None, &s).without_search());
        assert!(matches!(d, Decision::Quick(QuickCommand::StartSearch { .. })), "{d:?}");
        assert!(!allowed_order(&d, false), "le menu Démarrer n'est pas un ordre de pilote-ordre");
        let d = classify_with("Ouvre Zorglub", &w, true, &resolveur_d_ordre(None, &s));
        assert!(matches!(d, Decision::Quick(QuickCommand::Unknown { .. })), "{d:?}");
        let r = resolveur_d_ordre(None, &s);
        assert!(!r.start_menu_fallback && !r.search_unknown);
    }

    /// `pilote-ordre` : code de sortie et lignes d'après le résultat réel, jamais d'après un mot
    /// du texte.
    #[test]
    fn sortie_de_pilote_ordre() {
        // Résultat réel : il décide, même si le texte contient « refusé ».
        assert_eq!(sortie(true, Some(true), "ordre simple : site (profil refusé par le passé)"), 0);
        assert_eq!(sortie(true, Some(false), "ordre simple : site"), 1);
        // Aucun résultat : rien n'a été fait.
        assert_eq!(sortie(true, None, "ignorée : phrase coupée"), 1);
        // Essai : le texte, à défaut de résultat.
        assert_eq!(sortie(false, None, "tâche Freefall lancée"), 0);
        assert_eq!(sortie(false, None, "apprentissage refusé"), 1);
        // Phrase sans effet : en échec comme par le canal, jamais « réussie ».
        for rien in ["ignorée : trop courte pour une tâche", "apprentissage : rien retenu", "Eny : rien à confirmer", "Ajanony : aucune tâche", "Eny ignoré : phrase coupée", "vide : rien à faire", "tâche non lancée : x"] {
            assert_eq!(sortie(false, None, rien), 1, "{rien}");
            assert_eq!(sortie(false, None, rien), i32::from(canal::echec(rien)), "{rien}");
        }
        assert_eq!(sortie(false, Some(false), "x"), 1);
        assert_eq!(lignes_resultat(Some(&(true, true, String::new()))), vec!["vérifié : oui"]);
        assert_eq!(lignes_resultat(Some(&(true, true, "profil non vérifiable".into()))), vec!["vérifié : oui", "détail : profil non vérifiable"]);
        assert_eq!(lignes_resultat(Some(&(true, false, String::new()))), vec!["vérifié : non"]);
        assert_eq!(lignes_resultat(Some(&(false, false, "rien ne s'est ouvert".into()))), vec!["vérifié : non", "échec : rien ne s'est ouvert"]);
        assert_eq!(lignes_resultat(None), vec!["vérifié : non", "échec : rien n'a été fait"]);
        // Essai local : une ligne de mesures lisible par une machine.
        assert_eq!(
            mesures_locales(0, Some((true, false)), Some(12), 40),
            r#"[mesures] {"code":0,"constat":"fait_non_verifie","local":true,"total_ms":40,"traite_ms":12}"#
        );
        assert_eq!(mesures_locales(1, None, None, 3), r#"[mesures] {"code":1,"constat":"aucun","local":true,"total_ms":3,"traite_ms":null}"#);
    }
}

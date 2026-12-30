//! Types partagés entre tous les modules. Toute modification passe par l'intégrateur.
//! Copie conforme de docs/ARCHITECTURE.md §4.1 (créée par l'agent audio-vad car le lot 0 manquait).
#![allow(dead_code)] // contrat partagé : certains types ne servent qu'à des modules pas encore branchés

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::sys::textes;
use serde::{Deserialize, Serialize};

/// Fréquence d'échantillonnage attendue par Whisper et Silero.
pub const SAMPLE_RATE: u32 = 16_000;

// ---------------------------------------------------------------- audio

/// Identifiant stable d'un périphérique d'entrée (chaîne de `cpal::DeviceId`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceId(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputDeviceInfo {
    pub id: DeviceId,
    pub name: String,
    pub is_default: bool,
}

/// Source de capture. `Loopback` est réservé à la v2 (réunion) et non implémenté au MVP.
#[derive(Debug, Clone, PartialEq)]
pub enum CaptureSource {
    /// `None` = périphérique par défaut de Windows, suivi s'il change.
    Microphone(Option<DeviceId>),
    /// Rejoue un WAV (banc `--replay`) ; `realtime` = au rythme réel pour mesurer la latence.
    WavFile { path: PathBuf, realtime: bool },
    /// v2 : capture de la sortie audio (WASAPI loopback). Non implémenté au MVP.
    Loopback(Option<DeviceId>),
}

/// Origine d'un segment (la v2 distinguera « moi » et « les autres »).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioOrigin {
    Microphone,
    Loopback,
}

/// Segment de parole découpé par le VAD, mono 16 kHz f32 dans [-1, 1].
#[derive(Debug, Clone)]
pub struct SpeechSegment {
    /// Croissant, unique pour la durée du processus.
    pub id: u64,
    pub samples: Vec<f32>,
    pub origin: AudioOrigin,
    /// Début de la parole (trame qui a déclenché le segment, hors marge avant).
    pub speech_start_at: Instant,
    /// Silence avant ce segment selon la détection de voix : depuis la fin de la parole
    /// précédente, ou depuis le début de l'écoute ; 0 après une coupe forcée.
    pub pause_before_ms: u32,
    /// Instant du dernier échantillon voisé.
    pub speech_end_at: Instant,
    /// Instant où la pause a été confirmée (min_silence atteint) ou la coupe forcée faite.
    /// Point de départ du critère de latence < 1 s.
    pub detected_at: Instant,
    /// Vrai si coupé par `max_segment_ms` et non par une pause.
    pub forced_cut: bool,
    /// Segment capté par le mode réunion (affiché dans la fenêtre réunion, jamais tapé).
    pub meeting: bool,
    /// Segment commencé en mode pilote (marqué au début de la parole) : c'est un ordre pour le
    /// pilote, jamais tapé, même si le mode a changé avant la fin de la transcription.
    pub pilot: bool,
    /// Dit en maintenant la touche du pilote (`[pilot] touche`) : phrase entière, pauses comprises.
    pub ptt: bool,
}

#[derive(Debug, Clone)]
pub enum AudioEvent {
    /// Flux ouvert sur ce périphérique.
    Started(InputDeviceInfo),
    /// Écoute arrêtée normalement.
    Stopped,
    /// Micro débranché / plus de données ; le thread audio retente seul.
    DeviceLost { reason: String },
    /// Échec FATAL (accès refusé, format, flux fermé) : la source est déjà arrêtée,
    /// pas de nouvelle tentative automatique.
    Error(String),
    /// Erreur passagère (VAD, rééchantillonnage, blocs perdus) : la capture CONTINUE.
    /// Émis au plus une fois toutes les quelques secondes par le thread audio.
    Warning(String),
    /// Début / fin de parole détectés (pour l'animation du bouton, facultatif).
    Speech(bool),
    /// Capture du son de l'ordinateur : le périphérique de sortie par défaut a changé (nouveau nom).
    OutputChanged(String),
}

// ---------------------------------------------------------------- moteur

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackendKind {
    Gpu,
    Cpu,
    /// Transcrit par un autre PC de l'utilisateur (`distant`).
    Distant,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BackendState {
    Loading,
    Gpu { device_name: String },
    CpuFallback { reason: String },
    /// Les phrases sont transcrites par cet autre PC ; le modèle local reste prêt.
    Distant { nom: String },
    Unavailable { reason: String },
}

impl BackendState {
    /// Pourquoi la carte graphique ne transcrit pas, ou pourquoi rien ne transcrit, en mots simples :
    /// pour les bulles, l'infobulle et la page. Le motif technique reste au journal.
    pub fn motif(&self) -> String {
        const MOTIFS: [(&str, &str); 10] = [
            ("VRAM insuffisante", "la carte graphique n'a pas assez de mémoire libre"),
            ("GPU trop occupé", "la carte graphique est trop occupée"),
            ("trop lent", "la carte graphique est trop lente"),
            ("aucun GPU utilisable", "aucune carte graphique utilisable"),
            ("compilé sans GPU", "cette version n'utilise pas la carte graphique"),
            ("CPU demandé", "vous l'avez choisi dans les réglages"),
            ("GPU désactivé", "vous l'avez choisi dans les réglages"),
            ("arrêté pendant une transcription", "Sooavoice s'est arrêté pendant un calcul de la carte graphique"),
            ("introuvable à côté de l'exécutable", "un fichier nécessaire à la carte graphique manque"),
            ("modèle GPU illisible", "le modèle prévu pour la carte graphique est introuvable"),
        ];
        match self {
            // Le nom de l'autre ordinateur aide à savoir lequel rallumer.
            BackendState::CpuFallback { reason } if reason.contains("ne répond pas") => reason.clone(),
            BackendState::CpuFallback { reason } => {
                let connu = MOTIFS.iter().find(|(m, _)| reason.contains(m)).map(|(_, t)| *t);
                connu.unwrap_or("la carte graphique a rencontré une erreur").into()
            }
            BackendState::Unavailable { .. } => "aucun modèle de transcription n'a pu être chargé".into(),
            _ => String::new(),
        }
    }

    /// Libellé français pour les erreurs et le journal (jamais le format de débogage).
    pub fn label(&self) -> String {
        match self {
            BackendState::Loading => "chargement du modèle en cours".into(),
            BackendState::Gpu { device_name } => format!("GPU ({})", device_name.trim()),
            BackendState::CpuFallback { reason } => format!("CPU de secours ({})", reason.trim()),
            BackendState::Distant { nom } => format!("transcription par {nom}"),
            BackendState::Unavailable { reason } => format!("moteur indisponible ({})", reason.trim()),
        }
    }
}

/// Résultat final d'un segment, après nettoyage et remplacements, SANS espace de jonction.
#[derive(Debug, Clone)]
pub struct Transcript {
    pub segment_id: u64,
    pub origin: AudioOrigin,
    /// Texte final à taper.
    pub text: String,
    /// Sortie brute de Whisper (banc, débogage).
    pub raw_text: String,
    /// Début de la parole (voir `SpeechSegment::speech_start_at`).
    pub speech_start_at: Instant,
    /// Silence avant le segment selon la détection de voix (voir `SpeechSegment::pause_before_ms`).
    pub pause_before_ms: u32,
    pub speech_end_at: Instant,
    pub detected_at: Instant,
    pub transcribed_at: Instant,
    pub audio_ms: u32,
    pub inference_ms: u32,
    pub backend: BackendKind,
    /// Vrai si le segment a été coupé de force (parole continue > max_segment_ms) : la phrase
    /// continue dans le segment suivant.
    pub forced_cut: bool,
    /// Phrase du mode réunion : envoyée à la fenêtre réunion, jamais tapée ni mise dans l'historique.
    pub meeting: bool,
    /// Ordre du mode pilote (voir `SpeechSegment::pilot`) : envoyé au pilote, jamais tapé.
    pub pilot: bool,
    /// Voir `SpeechSegment::ptt`.
    pub ptt: bool,
    /// Segment de dictée transcrit par le modèle malgache : commandes vocales françaises du mode
    /// malgache (`malgache::is_colle`…), jamais de mot de contrôle du pilote (Eny, Tsia, Ajanony).
    pub malagasy: bool,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    Backend(BackendState),
    /// Un segment est en cours de transcription.
    Busy { segment_id: u64 },
    /// File vide.
    Idle,
    /// Segment jeté (vide, hallucination, trop court) — pour le banc et les logs.
    Discarded { segment_id: u64, reason: String },
    Error(String),
    /// Langue effective de la dictée après `EngineHandle::set_dictation_mode` (ou au démarrage) ;
    /// `error` : le modèle malgache n'a pas pu être chargé, la dictée reste en français.
    DictationMode { malagasy: bool, error: Option<String> },
}

/// Vocabulaire compilé, partagé en lecture par le moteur.
#[derive(Debug, Clone, Default)]
pub struct VocabSnapshot {
    /// Texte passé à `set_initial_prompt` (vide = pas de prompt).
    pub prompt: String,
    pub words: Vec<String>,
    /// Les `personnels` premiers termes de `words` viennent des listes de l'utilisateur
    /// (vocabulaire.txt, vocabulaire-prompt.txt) ; les suivants des listes de base livrées.
    pub personnels: usize,
    pub replacements: Vec<Replacement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replacement {
    /// Forme mal transcrite, comparée sans tenir compte de la casse, sur mots entiers.
    #[serde(rename = "de")]
    pub from: String,
    /// Bonne forme, insérée telle quelle.
    #[serde(rename = "vers")]
    pub to: String,
}

// ---------------------------------------------------------------- sortie / Windows

/// Fenêtre au premier plan au moment de l'injection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    /// HWND en entier (HWND n'est pas Send).
    pub hwnd: isize,
    pub pid: u32,
    /// Nom de l'exécutable, ex. "WINWORD.EXE" ; "" si inconnu.
    pub process_name: String,
    /// `Some(true)` si le processus cible est élevé (admin), `None` si indéterminable.
    pub elevated: Option<bool>,
}

/// Écran qui reçoit le clavier et la souris quand Synergy partage le clavier entre plusieurs
/// machines (ce PC est le serveur Synergy). Réutilisable pour envoyer le texte dicté vers une
/// autre machine (v1.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveScreen {
    /// Le curseur est sur ce PC Windows (ou Synergy n'est pas utilisé).
    Local,
    /// Le curseur est sur une autre machine ; nom d'écran Synergy (ex. « ubuntu-2823a28e »),
    /// ou « autre machine » s'il n'a pas pu être déterminé.
    Remote(String),
}

impl ActiveScreen {
    pub fn is_remote(&self) -> bool {
        matches!(self, ActiveScreen::Remote(_))
    }
    /// Libellé court pour l'historique et les bulles.
    pub fn label(&self) -> String {
        match self {
            ActiveScreen::Local => "ce PC".into(),
            ActiveScreen::Remote(name) => format!("écran {name}"),
        }
    }
}

/// Dernière injection réussie, pour décider de l'espace / de la majuscule de la suivante.
#[derive(Debug, Clone)]
pub struct LastInjection {
    pub hwnd: isize,
    pub at: Instant,
    pub last_char: Option<char>,
    /// Contrôle qui avait le focus clavier dans la fenêtre cible (GetGUIThreadInfo) ; 0 = inconnu.
    pub focus: isize,
    /// Compteur de saisies de l'utilisateur (touches, clics) relevé juste après l'injection.
    pub input_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InjectOutcome {
    /// Tapé par SendInput Unicode.
    Typed { utf16_units: usize },
    /// Collé via le presse-papiers (lecture par la cible confirmée).
    Pasted,
    /// Pas tapé, ou seulement en partie : voir le détail.
    NotTyped(NotTyped),
}

impl InjectOutcome {
    pub fn delivered(&self) -> bool {
        matches!(self, InjectOutcome::Typed { .. } | InjectOutcome::Pasted)
    }
    /// Vrai si le texte (ou ce qui n'a pas été tapé) est dans le presse-papiers.
    pub fn in_clipboard(&self) -> bool {
        matches!(self, InjectOutcome::NotTyped(n) if n.in_clipboard)
    }
    /// Raccourci de construction.
    pub fn not_typed(reason: NotTypedReason, in_clipboard: bool) -> Self {
        InjectOutcome::NotTyped(NotTyped { reason, typed_chars: 0, total_chars: 0, in_clipboard })
    }
}

/// Phrase non tapée (ou tapée en partie).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotTyped {
    pub reason: NotTypedReason,
    /// Caractères déjà tapés avant l'interruption (0 = rien n'a été tapé).
    pub typed_chars: usize,
    /// Nombre total de caractères de la phrase (0 = non renseigné).
    pub total_chars: usize,
    /// Vrai si le texte (ou la partie non tapée) a été mis dans le presse-papiers,
    /// ce qui REMPLACE le contenu précédent du presse-papiers de l'utilisateur.
    pub in_clipboard: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotTypedReason {
    /// Fenêtre administrateur : Windows (UIPI) jetterait les frappes.
    Elevated,
    /// Élévation de la cible illisible (processus protégé) : frappe probablement jetée.
    ElevationUnknown,
    /// Ctrl / Alt / Maj / Win enfoncé.
    ModifiersHeld,
    /// Aucune fenêtre au premier plan.
    NoWindow,
    /// Le premier plan est une fenêtre de Sooavoice (menu, icône, bouton).
    OwnWindow,
    /// Le premier plan est la barre des tâches ou le bureau.
    Shell,
    /// Un menu est ouvert : les lettres choisiraient des entrées du menu.
    MenuOpen,
    /// Écran verrouillé, bureau sécurisé (UAC) : pas de bureau de saisie.
    SecureDesktop,
    /// SendInput a refusé des frappes.
    SendInputRefused(String),
    /// Collage non confirmé : la cible n'a pas lu le presse-papiers dans le délai.
    PasteUnconfirmed,
    /// Presse-papiers inaccessible (collage impossible).
    Clipboard(String),
    /// Banc d'essai : la fenêtre de test n'est plus au premier plan.
    TestWindowLost,
    /// Commande « Sooa colle » : curseur Synergy sur une autre machine, collage à distance
    /// désactivé (`commands.paste_remote = false`).
    RemoteDisabled,
    /// Fenêtre de terminal (Windows Terminal, cmd, PowerShell, WSL…) : une ligne dictée pourrait
    /// y être exécutée. Refusé sauf `injection.allow_terminals = true`. Nom de l'exécutable.
    Terminal(String),
    /// Curseur Synergy sur une autre machine sans relais appairé pour cet écran : rien n'est tapé
    /// ni collé sur ce PC. Nom de l'écran.
    RemoteNoRelay(String),
    /// Curseur Synergy sur une autre machine, relais injoignable ou en échec. Détail.
    RelayFailed(String),
    /// « Sooaclean » : rien d'effaçable (Sooavoice n'a rien tapé dans ce contexte : autre fenêtre,
    /// frappe ou clic de l'utilisateur depuis, écoute relancée, ou déjà tout effacé).
    NothingToErase,
    /// « Sooaclean » : le suivi des frappes de l'utilisateur ne fonctionne pas (crochets refusés) ;
    /// impossible de savoir si le curseur a bougé.
    InputTrackingOff,
}

impl NotTypedReason {
    /// Explication courte, en français, pour la bulle.
    pub fn describe(&self) -> String {
        match self {
            NotTypedReason::Elevated => "fenêtre administrateur".into(),
            NotTypedReason::ElevationUnknown => "fenêtre protégée (droits illisibles)".into(),
            NotTypedReason::ModifiersHeld => textes::TOUCHE_ENFONCEE.into(),
            NotTypedReason::NoWindow => "aucune fenêtre active".into(),
            NotTypedReason::OwnWindow => "la fenêtre active est celle de Sooavoice (menu ou icône)".into(),
            NotTypedReason::Shell if cfg!(target_os = "macos") => "la fenêtre active est le Dock ou le bureau".into(),
            NotTypedReason::Shell => "la fenêtre active est la barre des tâches ou le bureau".into(),
            NotTypedReason::MenuOpen => "un menu est ouvert".into(),
            NotTypedReason::SecureDesktop => textes::ECRAN_VERROUILLE.into(),
            NotTypedReason::SendInputRefused(why) => format!("{} ({why})", textes::FRAPPE_REFUSEE),
            NotTypedReason::PasteUnconfirmed => "collage non confirmé par l'application".into(),
            NotTypedReason::Clipboard(why) => format!("presse-papiers inaccessible ({why})"),
            NotTypedReason::TestWindowLost => "fenêtre de test plus au premier plan".into(),
            NotTypedReason::RemoteDisabled => {
                "curseur sur une autre machine (collage à distance désactivé dans config.toml)".into()
            }
            NotTypedReason::Terminal(exe) => format!(
                "la fenêtre active est un terminal ({}) : rien n'y est tapé par sécurité (pour l'autoriser : Dictée, Réglages rares)",
                if exe.is_empty() { "console" } else { exe }
            ),
            NotTypedReason::RemoteNoRelay(screen) => {
                format!("curseur Synergy sur l'écran {screen}, sans relais appairé : rien n'est envoyé sur ce PC")
            }
            NotTypedReason::RelayFailed(why) => format!("relais de l'autre machine : {why}"),
            NotTypedReason::NothingToErase => "rien à effacer : Sooavoice n'a rien tapé ici depuis votre dernière \
                 frappe, votre dernier clic ou le dernier changement de fenêtre"
                .into(),
            NotTypedReason::InputTrackingOff => {
                "suivi de vos frappes indisponible, impossible de savoir où est le curseur".into()
            }
        }
    }
}

impl NotTyped {
    /// Message complet pour la bulle, selon ce qui s'est réellement passé.
    pub fn message(&self) -> String {
        let why = self.reason.describe();
        let partial = self.typed_chars > 0;
        let head = if partial {
            format!(
                "Phrase tapée en partie ({} caractères sur {}) : {why}.",
                self.typed_chars,
                self.total_chars.max(self.typed_chars)
            )
        } else {
            format!("Texte non tapé : {why}.")
        };
        let what = if partial { "La suite" } else { "Le texte" };
        let tail = if self.in_clipboard {
            format!(
                " {what} est dans le presse-papiers ({} pour coller) ; son contenu précédent est remplacé. \
                 Les phrases précédentes restent dans l'historique.",
                textes::COLLER
            )
        } else {
            format!(" {what} n'a pas pu être mis dans le presse-papiers : retrouvez-le dans l'historique.")
        };
        head + &tail
    }
}

#[derive(Debug, Clone)]
pub enum OutputEvent {
    Injected {
        segment_id: u64,
        app: String,
        outcome: InjectOutcome,
        /// detected_at → fin de l'injection : le critère « < 1 s ».
        latency_ms: u32,
    },
}

// ---------------------------------------------------------------- historique

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Horodatage local ISO 8601 avec fuseau.
    pub at: chrono::DateTime<chrono::Local>,
    /// Exécutable cible, ex. "chrome.exe".
    pub app: String,
    pub text: String,
    /// Vrai si le texte a bien été tapé/collé (faux : bloqué ou tapé en partie).
    pub delivered: bool,
    /// Non tapé : vrai si le texte a été laissé dans le presse-papiers.
    #[serde(default)]
    pub in_clipboard: bool,
    pub latency_ms: u32,
    pub backend: BackendKind,
    /// Destination quand la phrase ne va pas à ce PC : « → écran ubuntu-2823a28e : envoyé au
    /// relais » ou « … : copié ». Absent (anciennes lignes, ou phrase tapée ici).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest: Option<String>,
}

// ---------------------------------------------------------------- UI / événements

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenState {
    Off,
    Listening,
    Transcribing,
}

/// Les trois états exclusifs choisis par l'utilisateur : micro coupé, dictée (le texte est tapé),
/// pilote (chaque phrase est un ordre exécuté sur l'écran). L'écoute du micro est active en
/// Dictée et en Pilote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Coupe,
    Dictee,
    Pilote,
}

impl Mode {
    /// Vrai si le micro écoute dans cet état.
    pub fn listening(self) -> bool {
        self != Mode::Coupe
    }

    /// Libellé du journal et des bulles.
    pub fn label(self) -> &'static str {
        match self {
            Mode::Coupe => "micro coupé",
            Mode::Dictee => "dictée",
            Mode::Pilote => "mode pilote",
        }
    }

    /// Raccourci de la bascule de l'écoute : Coupé ↔ Dictée ; depuis Pilote → Coupé.
    pub fn after_toggle(self) -> Mode {
        match self {
            Mode::Coupe => Mode::Dictee,
            Mode::Dictee | Mode::Pilote => Mode::Coupe,
        }
    }

    /// Raccourci du pilote : entre en Pilote depuis Coupé ou Dictée ; depuis Pilote, revient à
    /// l'état d'avant (`before`, Coupé ou Dictée).
    pub fn after_pilot_toggle(self, before: Mode) -> Mode {
        match self {
            Mode::Pilote if before == Mode::Pilote => Mode::Coupe,
            Mode::Pilote => before,
            Mode::Coupe | Mode::Dictee => Mode::Pilote,
        }
    }
}

/// Phase du mode pilote (icône et infobulle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PilotPhase {
    /// Prêt : attend un ordre.
    Ready,
    /// Tâche Freefall en cours (Sooavoice n'injecte rien).
    Task,
    /// Freefall demande une confirmation : « Eny » (oui) ou « Tsia » (non).
    Confirm,
    /// Le modèle local (Magnitude) ne répond pas : les ordres complexes sont refusés.
    NotReady,
}

impl PilotPhase {
    pub fn label(self) -> &'static str {
        match self {
            PilotPhase::Ready => "prêt",
            PilotPhase::Task => "tâche en cours",
            PilotPhase::Confirm => "confirmation demandée, Eny / Tsia",
            PilotPhase::NotReady => "modèle non prêt",
        }
    }
}

/// Événements du pilote (thread `sv-pilote`) vers l'App.
#[derive(Debug, Clone, PartialEq)]
pub enum PilotEvent {
    /// Nouvelle phase (icône).
    Phase(PilotPhase),
    /// Ligne de progression de la tâche Freefall (essai : affichée ; appli : journal).
    Progress(String),
    /// Phrase traitée : compte rendu court ; `task_started` si une tâche Freefall a été lancée.
    Handled { segment_id: u64, outcome: String, task_started: bool },
    /// Tâche Freefall terminée (`ok` : faite) ; `summary` : bulle ; `status` et `detail` : compte
    /// rendu entier pour Claude.
    TaskEnded { ok: bool, summary: String, status: String, detail: String },
    /// Question de confirmation en attente (texte à garder affiché jusqu'à la réponse), ou None
    /// quand elle est répondue, refusée au délai ou abandonnée.
    Question(Option<String>),
    /// Confirmation accordée d'office (journal ; pas de bulle pendant une tâche).
    AutoConfirmed(String),
    /// Résultat réel d'un ordre direct (ouverture, rangement, délégation) : fait ou non, effet
    /// constaté ou non, détail (motif de l'échec, ce qui reste non vérifiable). Lu par
    /// `pilote-ordre` ; les essais du canal le reçoivent du pilote lui-même (`canal::Obs::Resultat`).
    Resultat { segment_id: u64, ok: bool, verifie: bool, note: String },
    /// À dire à voix haute : réponse de Claude, échec ou refus (texte entier, l'App en garde ce
    /// qui se dit).
    Dire(String),
    /// À lire à voix haute en entier : texte déjà préparé pour la voix (`parole::lecture`), par
    /// exemple la réponse de ChatGPT.
    Lire(String),
    /// Faire taire la voix (« Ajanony »).
    Taire,
    /// Question d'un accord vocal : affichée jusqu'à la réponse et dite MOT POUR MOT (jamais
    /// abrégée : le oui porte sur ce texte entier), suivie de `consigne` (comment répondre). La voix
    /// est d'abord coupée et plus rien d'autre n'est dit jusqu'à `Question(None)`. L'App répond par
    /// `PilotHandle::question_confiee` (numéros des deux textes confiés à la voix) ou, si elle ne
    /// peut pas la dire, par `PilotHandle::question_muette`.
    QuestionAccord { id: u64, texte: String, consigne: String },
}

/// État affiché par l'icône et le bouton flottant.
/// Priorité d'affichage : erreur > transcription > écoute > coupé ; CPU de secours = anneau orange en plus.
/// Mode pilote (`pilot` = Some) : famille violette, avec point ou anneau selon la phase.
#[derive(Debug, Clone, PartialEq)]
pub struct UiStatus {
    pub listen: ListenState,
    pub backend: BackendState,
    pub error: Option<String>,
    /// Phase du pilote, seulement en mode pilote.
    pub pilot: Option<PilotPhase>,
    /// Mode « correction auto » allumé : petit carré dans le coin du bouton flottant.
    pub correction_auto: bool,
    /// Réunion enregistrée en ce moment ; vrai : en pause.
    pub reunion: Option<bool>,
}

/// Contenu dynamique du menu (reconstruit par `Tray::set_menu_state`).
#[derive(Debug, Clone, PartialEq)]
pub struct MenuState {
    /// Coupé, dictée ou pilote (trois choix exclusifs du menu).
    pub mode: Mode,
    /// Raccourci actif du mode pilote (affichage, vide = aucun).
    pub hotkey_pilot: String,
    /// Mode pilote mains libres (`[pilot] ecoute`).
    pub pilot_hands_free: bool,
    /// Touche à maintenir pour parler au pilote (affichage, vide = aucune).
    pub pilot_key: String,
    /// Réponses du pilote à voix haute (`[pilot] voix`), et voix choisie (`voix_nom`).
    pub voix: bool,
    pub voix_nom: String,
    pub float_visible: bool,
    pub autostart: bool,
    /// Transcription sur le processeur demandée (`[engine] prefer_gpu = false`).
    pub cpu_only: bool,
    /// Priorité à la qualité : la carte graphique est gardée même lente (`gpu_slow_ms = 0`).
    pub quality_first: bool,
    pub devices: Vec<InputDeviceInfo>,
    /// `None` = « Par défaut ».
    pub selected_device: Option<DeviceId>,
    pub hotkey_toggle: String,
    pub backend: BackendState,
    /// La grande fenêtre ne peut pas s'ouvrir : le menu garde un sous-menu « Réglages ».
    pub sans_fenetre: bool,
    /// Commande vocale « Apetaho » (coller) active.
    pub paste_command: bool,
    /// Commande vocale « Fafao » (effacer N mots) active.
    pub clean_command: bool,
    /// Commande vocale « Fafao daholo » (tout effacer) active.
    pub clean_all_command: bool,
    /// Commande vocale « Alefa » (Entrée) active.
    pub enter_command: bool,
    /// Commande vocale « Amboary » (corriger) active.
    pub correct_command: bool,
    /// Mode « correction auto » (`[correcteur] correction_auto`).
    pub correction_auto: bool,
    /// Frappe en direct de la phrase en cours (`[ui] apercu_direct`).
    pub apercu_direct: bool,
    /// Silence (s) avant la correction auto (`[correcteur] delai_silence_s`).
    pub delai_silence_s: u32,
    /// « Soit valide » accepté (anciennes commandes « Sooa »).
    pub enter_accept_soit: bool,
    /// Anciennes commandes « Sooa… » actives (`legacy_sooa`).
    pub legacy_sooa: bool,
    /// Mots effacés par « Fafao ».
    pub clean_words: u32,
    /// Mode réunion.
    pub meeting: MeetingMenu,
    /// Dictée en malgache demandée (`[engine] dictation_language = "mg"`) : case du menu, et mots
    /// des commandes vocales affichés (Colle, Efface… au lieu d'Apetaho, Fafao…).
    pub dictation_malagasy: bool,
}

/// Partie « réunion » du menu.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MeetingMenu {
    /// Réunion en cours (enregistrement ou pause).
    pub active: bool,
    pub paused: bool,
    /// Passe finale ou nommage en cours : pas de nouvelle réunion.
    pub finishing: bool,
    /// Dont : compte rendu prêt, intervenants à nommer.
    pub naming: bool,
    pub hotkey_toggle: String,
    pub hotkey_pause: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    ToggleListening,
    AddSelectionToVocab,
    /// Démarrer / arrêter une réunion.
    MeetingToggle,
    /// Pause / reprise de la réunion.
    MeetingPause,
    /// Entrer dans le mode pilote / revenir à l'état d'avant.
    TogglePilot,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MenuAction {
    /// Ouvre la grande fenêtre, ou l'amène devant.
    OuvrirFenetre,
    /// Un des trois choix exclusifs : micro coupé, dictée, mode pilote.
    SetMode(Mode),
    /// Pilote : touche maintenue ↔ mains libres.
    TogglePilotHandsFree,
    /// Réponses du pilote à voix haute : oui / non.
    ToggleVoix,
    /// Voix du pilote (nom de `voix::VOIX`), avec une phrase d'exemple.
    SetVoix(String),
    AddWord,
    Replacements,
    History,
    Hotkeys,
    ToggleFloat,
    /// « Frappe en direct ».
    ToggleApercu,
    ToggleAutostart,
    /// « Utiliser le processeur (sans carte graphique) ».
    ToggleCpuOnly,
    /// « Priorité à la qualité (garder la carte graphique, même lente) ».
    ToggleQualityFirst,
    SelectDevice(Option<DeviceId>),
    RetryGpu,
    OpenDataDir,
    /// Active / désactive la commande vocale « Apetaho » (coller).
    TogglePasteCommand,
    /// Appairer une machine Linux (relais) : affiche un code à saisir sur l'autre machine.
    PairRelay,
    /// Active / désactive « Fafao ».
    ToggleCleanCommand,
    /// Active / désactive « Fafao daholo ».
    ToggleCleanAllCommand,
    /// Nombre de mots effacés par « Fafao ».
    SetCleanWords(u32),
    /// Active / désactive « Alefa » (Entrée).
    ToggleEnterCommand,
    /// Accepte / refuse « Soit valide » (anciennes commandes « Sooa »).
    ToggleEnterSoit,
    /// Active / désactive « Amboary » (corriger).
    ToggleCorrectCommand,
    /// Allume / éteint le mode « correction auto ».
    ToggleCorrectionAuto,
    /// Silence (s) avant la correction auto.
    SetDelaiSilence(u32),
    /// Apprentissage des commandes vocales (console `apprendre-commandes`).
    LearnCommands,
    Quit,
    /// Démarrer / arrêter une réunion.
    MeetingToggle,
    MeetingPause,
    /// Rouvre l'écran des noms de la réunion terminée.
    Nommer,
    /// Empreintes vocales mémorisées.
    Voiceprints,
    /// Ouvrir le dossier des transcriptions de réunion.
    OpenMeetingsDir,
    /// « Dictée en malgache » : bascule de la langue de la dictée (`malgache::MenuSwitch`).
    ToggleDictationMalagasy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatEvent {
    Clicked,
    /// Clic dans le coin bas-droit (zone du carré « correction auto ») : bascule du mode.
    ToggleCorrectionAuto,
    /// Fin d'un glisser : nouvelle position (coin haut-gauche, pixels écran).
    Moved { x: i32, y: i32 },
    ContextMenu { x: i32, y: i32 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum DialogResult {
    AddWord(String),
    /// Retrait d'un mot du vocabulaire personnel (dialogue « Ajouter un mot… »).
    RemoveWord(String),
    AddReplacement(Replacement),
    RemoveReplacement { from: String },
    SetHotkeys(HotkeySettings),
    /// Dialogue d'appairage : (re)lancer la recherche du relais, avec une adresse et un nom
    /// d'écran Synergy facultatifs.
    PairSearch { host: String, screen: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Warning,
    Error,
}

/// Tous les événements reçus par l'App sur le thread principal.
#[derive(Debug, Clone)]
pub enum AppEvent {
    Hotkey(HotkeyAction),
    Menu(MenuAction),
    /// Clic gauche sur l'icône de notification.
    TrayClick,
    Float(FloatEvent),
    Audio(AudioEvent),
    Engine(EngineEvent),
    Output(OutputEvent),
    Dialog(DialogResult),
    /// Une 2e instance a été lancée.
    SecondInstance,
    /// Tick d'entretien (purge historique, retour GPU), toutes les 60 s.
    Housekeeping,
    /// Message à afficher en bulle, envoyé par un thread de travail (ex. capture de la sélection).
    /// Ajout de l'intégrateur au §4.1.
    Notify { text: String, kind: ToastKind },
    /// Bulle avec un bouton (« Annuler » d'une correction), envoyée par un thread de travail.
    NotifyAction { text: String, kind: ToastKind, action: ToastAction },
    /// Texte sélectionné capturé par le raccourci : à confirmer dans le dialogue du vocabulaire.
    SelectionCaptured(String),
    /// Session verrouillée / déconnectée (true) ou rouverte (false).
    SessionLocked(bool),
    /// SIGTERM, SIGINT ou SIGHUP (surveillant, fin de session, terminal) : arrêt propre, sans question.
    #[cfg(unix)]
    FinDeSession,
    /// Mode réunion : phrase transcrite en direct.
    MeetingLive(Transcript),
    /// Mode réunion : événement d'une des deux captures.
    MeetingAudio(AudioOrigin, AudioEvent),
    /// Mode réunion : bouton de la fenêtre réunion.
    MeetingUi(crate::ui::meeting_window::MeetingUiAction),
    /// Mode réunion : avancement de la passe finale.
    MeetingProgress(String),
    /// Mode réunion : passe finale terminée (résultat opaque pour les modules d'interface).
    MeetingFinal(Result<Opaque, String>),
    /// « Mots à vérifier » : recherche terminée (`meeting::mots::Trouves`, opaque).
    MotsTrouves(Opaque),
    /// « Mots à vérifier » : bouton de la bulle.
    VoirMots,
    /// Résumé d'une réunion : avancement ou fin (dossier de la réunion).
    Resume { dossier: std::path::PathBuf, quoi: crate::meeting::redacteur::Nouvelle },
    /// Ouvrir un compte rendu dans la grande fenêtre (nom de son dossier).
    LireReunion(String),
    /// Réunion interrompue : bouton de la bulle (nom de son dossier).
    ReprendreReunion(String),
    /// « Signaler un problème » : bouton de la bulle qui suit un plantage.
    SignalerProbleme,
    /// Formulaires du mode réunion (nommage, titre, empreintes).
    Form(crate::ui::forms::FormResult),
    /// Relais vers une autre machine (appairage, changement d'adresse).
    Relay(RelayEvent),
    /// Mode pilote : phase, progression, fin de tâche.
    Pilot(PilotEvent),
    /// Touche du pilote enfoncée (vrai) ou relâchée (faux, un peu après, voir `win::ptt`).
    PilotKey(bool),
    /// Une phrase, une commande ou un ordre vient d'entrer dans l'historique.
    HistoriqueAjout,
    /// Grande fenêtre : demande de la page, fermeture, panne.
    Principale(crate::ui::principale::Evenement),
    /// Fenêtre de fin de réunion : de même.
    Fin(crate::ui::principale::Evenement),
    /// Mise à jour de Sooavoice (fils de travail, bouton de la bulle).
    Maj(crate::maj::Evenement),
}

/// Bouton d'une bulle : libellé et action. L'action est appelée sur le thread principal, au plus
/// une fois : elle doit rendre la main tout de suite (un travail long part sur son propre thread).
#[derive(Clone)]
pub struct ToastAction {
    pub label: String,
    pub run: Arc<dyn Fn() + Send + Sync>,
}

impl std::fmt::Debug for ToastAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ToastAction({:?})", self.label)
    }
}

/// Valeur transportée telle quelle entre threads (les modules d'interface n'en dépendent pas).
#[derive(Clone)]
pub struct Opaque(pub Arc<dyn std::any::Any + Send + Sync>);

impl std::fmt::Debug for Opaque {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Opaque(..)")
    }
}

#[derive(Debug, Clone)]
pub enum RelayEvent {
    /// Recherche d'appairage : où on en est (ligne d'état du dialogue). `generation` : recherche
    /// concernée (une nouvelle recherche rend les messages des précédentes caducs).
    PairProgress { generation: u64, text: String },
    /// Relais trouvé et authentifié : à enregistrer.
    Paired { generation: u64, relay: RelaySettings, summary: String },
    PairFailed { generation: u64, text: String },
    /// Le relais d'un écran répond à une nouvelle adresse (DHCP) : à enregistrer.
    AddressChanged { screen: String, host: String },
}

/// Envoi d'événements vers le thread principal + réveil de sa boucle de messages.
#[derive(Clone)]
pub struct EventSink {
    tx: crossbeam_channel::Sender<AppEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl EventSink {
    pub fn new(tx: crossbeam_channel::Sender<AppEvent>, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self { tx, wake }
    }
    /// Non bloquant ; ignore silencieusement si l'App est arrêtée.
    pub fn send(&self, ev: AppEvent) {
        if self.tx.send(ev).is_ok() {
            (self.wake)();
        }
    }
    /// Pour les tests et le banc : sink sans réveil.
    pub fn detached(tx: crossbeam_channel::Sender<AppEvent>) -> Self {
        Self::new(tx, Arc::new(|| {}))
    }
}

// ---------------------------------------------------------------- réglages (config.toml)

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeySettings {
    pub toggle: String,        // "Ctrl+Alt+Space"
    pub add_selection: String, // "Ctrl+Alt+M"
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    /// `None` = périphérique par défaut.
    pub device: Option<DeviceId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VadSettings {
    pub threshold: f32,       // 0.50
    pub neg_threshold: f32,   // 0.35
    pub min_speech_ms: u32,   // 250
    pub min_silence_ms: u32,  // 500
    pub max_segment_ms: u32,  // 18_000
    pub pre_pad_ms: u32,      // 200
    pub post_pad_ms: u32,     // 150
    pub context_frames: u32,  // 16 (fenêtre glissante Silero, trames de 32 ms)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineSettings {
    /// Chemins relatifs = relatifs au dossier des modèles.
    pub gpu_model: PathBuf,       // "ggml-large-v3-turbo.bin"
    pub cpu_model: PathBuf,       // "ggml-small-q5_1.bin"
    pub vad_model: PathBuf,       // "ggml-silero-v6.2.0.bin"
    pub prefer_gpu: bool,         // true
    pub min_free_vram_mb: u32,    // 3000
    pub gpu_slow_ms: u32,         // 2000
    /// Toujours "fr" au MVP (toute autre valeur est ramenée à "fr" par `Config::sanitize`).
    pub language: String,         // "fr"
    pub gpu_beam_size: u32,       // 5 (1 = greedy)
    pub cpu_threads: u32,         // 0 = nombre de cœurs physiques - 1
    pub flash_attn: bool,         // true
    pub use_prompt: bool,         // true
    pub max_prompt_chars: u32,    // 600
    /// Langue de la DICTÉE seule : "fr" (Whisper) ou "mg" (modèle malgache, voir malgache.rs).
    /// Réunions et pilote restent en français ; `language` (Whisper) reste "fr".
    pub dictation_language: String, // "fr"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InjectMode {
    Unicode,
    Clipboard,
    Auto,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InjectionSettings {
    pub mode: InjectMode,             // Unicode
    pub paste_threshold_chars: u32,   // 400 (mode Auto)
    pub chunk_chars: u32,             // 64
    pub chunk_delay_ms: u32,          // 2
    pub modifier_wait_ms: u32,        // 1500
    pub paste_restore_delay_ms: u32,  // 300
    /// Fenêtre de temps pendant laquelle une phrase suivante dans la même fenêtre est jointe par une espace.
    pub join_window_s: u32,           // 120
    /// "keep" = casse de Whisper ; "smart" = minuscule initiale si la phrase précédente ne finit pas par . ! ? …
    pub continuation_case: String,    // "smart"
    /// Taper aussi dans les terminaux (Windows Terminal, cmd, PowerShell, WSL, mintty…). Faux par
    /// défaut : une phrase dictée pourrait y être exécutée ; elle va au presse-papiers.
    pub allow_terminals: bool,        // false
}

/// Réglage texte à valeurs fixes : sans casse ; valeur inconnue = défaut (jamais tout le fichier
/// rejeté pour une faute de frappe).
macro_rules! text_setting {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $v:ident => $text:literal $(| $alias:literal)*),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub enum $name { $($(#[$vm])* $v),+ }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self { $($name::$v => $text),+ }
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                Ok(match String::deserialize(d)?.trim().to_lowercase().as_str() {
                    $($text $(| $alias)* => $name::$v,)+
                    _ => $name::default(),
                })
            }
        }
    };
}

text_setting! {
    /// Couleurs des fenêtres (`[ui] apparence`). Clair par défaut, quel que soit le réglage de Windows.
    Apparence {
        #[default]
        Clair => "clair",
        Sombre => "sombre",
        /// Comme Windows (mode des applications).
        Windows => "windows",
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    pub apparence: Apparence,             // clair
    pub float_visible: bool,              // true
    pub float_pos: Option<(i32, i32)>,    // None = bas droite
    pub float_size: u32,                  // 48 (px à 100 %)
    /// Phrase en cours tapée au curseur pendant qu'elle est dite.
    pub apercu_direct: bool,              // false
    /// Dernière place de la grande fenêtre (x, y, largeur, hauteur en pixels écran) ; None = centrée.
    pub fenetre: Option<(i32, i32, i32, i32)>,
}

/// Mises à jour (`[maj]` de config.toml).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MajSettings {
    /// Chercher une version plus récente, une fois par jour. Faux : aucune requête.
    pub chercher: bool,   // true
    /// Dernière version annoncée par une bulle (une seule fois par version).
    pub annoncee: String, // ""
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistorySettings {
    pub enabled: bool,        // true
    /// Bornée à [1, 30] (décision du MVP : 30 jours au plus).
    pub retention_days: u32,  // 30
}

/// Commandes vocales (`[commands]` de config.toml).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommandSettings {
    /// « Apetaho » (« Sooa colle » si `legacy_sooa`) prononcé seul → Ctrl+V (colle le
    /// presse-papiers actuel, sans le modifier).
    pub paste_enabled: bool,          // true
    /// Envoyer aussi le Ctrl+V quand le curseur Synergy est sur une autre machine.
    pub paste_remote: bool,           // true
    /// Anciennes commandes « Sooa colle », « Sooaclean », « Sooaclean full », « Sooa valide » et
    /// « Soit » pour « Sooa » (confondues avec des mots français courants) : désactivées par défaut.
    pub legacy_sooa: bool,            // false
    /// Transcriptions supplémentaires de « Apetaho » (ex. ["Apetahou"]), 3 mots au plus.
    pub apetaho_variants: Vec<String>, // []
    /// Transcriptions supplémentaires de « Fafao », 3 mots au plus.
    pub fafao_variants: Vec<String>,  // []
    /// Transcriptions supplémentaires de « Fafao daholo », 4 mots au plus.
    pub fafao_daholo_variants: Vec<String>, // []
    /// Transcriptions supplémentaires de « Alefa » (mêmes garde-fous de pauses), 3 mots au plus.
    pub alefa_variants: Vec<String>,  // []
    /// Transcriptions supplémentaires de « Sooa colle » (actives si `legacy_sooa`).
    pub paste_variants: Vec<String>,  // []
    /// « Fafao » (« Sooaclean ») prononcé seul → efface les `clean_words` derniers mots tapés par
    /// Sooavoice.
    pub clean_enabled: bool,          // true
    /// « Fafao daholo » (« Sooaclean full ») prononcé seul → efface tout ce que Sooavoice a tapé
    /// dans le contexte courant.
    pub clean_all_enabled: bool,      // true
    /// Mots effacés par « Fafao » (1 à 10).
    pub clean_words: u32,             // 5
    /// Contexte perdu (autre fenêtre, frappe ou clic) : Ctrl+Retour arrière × `clean_words` au lieu
    /// de ne rien faire. Efface alors du texte que Sooavoice n'a pas forcément tapé : désactivé.
    pub clean_fallback_ctrl_backspace: bool, // false
    /// Transcriptions supplémentaires de « Sooaclean » (actives si `legacy_sooa`).
    pub clean_variants: Vec<String>,  // []
    /// Transcriptions supplémentaires de « Sooaclean full » (actives si `legacy_sooa`).
    pub clean_all_variants: Vec<String>, // []
    /// « Alefa » (« Sooa valide » si `legacy_sooa`) prononcé seul → touche Entrée là où est le
    /// curseur (dans un terminal seulement si `allow_terminals`), ou sur l'autre machine par son relais.
    pub enter_enabled: bool,          // true
    /// Transcriptions supplémentaires de « Sooa valide » (actives si `legacy_sooa`).
    pub enter_variants: Vec<String>,  // []
    /// Silence minimal (ms) avant la commande Entrée : depuis la phrase précédente (toutes formes),
    /// et aussi depuis le début de l'écoute pour « Alefa » et « Soit valide ».
    pub enter_min_pause_ms: u32,      // 1200
    /// Accepter « Soit valide » (si `legacy_sooa`), entre deux vraies pauses seulement.
    pub enter_accept_soit: bool,      // true
    /// « Amboary » prononcé seul → corrige ce que Sooavoice vient de taper dans le champ
    /// (correcteur local ; le sens ne change jamais).
    pub correct_enabled: bool,        // true
    /// Transcriptions supplémentaires de « Amboary », 3 mots au plus.
    pub amboary_variants: Vec<String>, // []
    /// Mode malgache : transcriptions supplémentaires (par le modèle malgache) des commandes
    /// françaises « Colle », « Efface », « Efface tout » et « Envoie », qui y remplacent Apetaho,
    /// Fafao, Fafao daholo et Alefa. Remplies par le mode apprentissage en mode malgache.
    pub colle_variants: Vec<String>,  // []
    pub efface_variants: Vec<String>, // []
    pub efface_tout_variants: Vec<String>, // []
    pub envoie_variants: Vec<String>, // []
}

/// Relais appairé (`[[relays]]` de config.toml) : machine qui tape le texte dicté quand le curseur
/// Synergy est sur son écran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RelaySettings {
    /// Nom d'écran Synergy (ex. « ubuntu-2823a28e »).
    pub screen: String,
    /// Adresse IP (ou nom) de la machine ; mise à jour automatiquement si elle change.
    pub host: String,
    pub port: u16,
    /// Secret d'appairage chiffré par DPAPI (lié à la session Windows de l'utilisateur) :
    /// « dpapi:<hexadécimal> ». Jamais en clair dans le fichier.
    pub key: String,
    /// Nom d'hôte annoncé par le relais (information).
    pub hostname: String,
    pub paired_at: String,
}

/// Programmes où Entrée et la frappe sont confirmées d'office (`[pilot] auto_confirm_apps`) :
/// Entrée y calcule, rien n'est envoyé ni supprimé. Plus le menu Démarrer ni la recherche
/// Windows : Entrée y exécute une ligne de commande tapée, sans que son texte soit lisible
/// (toujours demandée, voir `confirm::decide`).
pub const DEFAULT_AUTO_CONFIRM_APPS: &[&str] = &["CalculatorApp.exe"];

/// Motifs de confirmation de Freefall bénins (`[pilot] motifs_benins`) : sous Windows, Freefall
/// ne voit pas l'élément qui a le focus (« the focused element is unknown », presque chaque
/// Entrée ou frappe) et Win+R ouvre la boîte Exécuter (« opens Run or locks the PC: cmd+r » ;
/// Win+L, qui verrouille le PC, est toujours demandé).
pub const DEFAULT_MOTIFS_BENINS: &[&str] = &["the focused element is unknown", "opens Run or locks the PC"];

/// Programmes où Entrée peut envoyer ou exécuter (`[pilot] toujours_demander_apps`) : toute
/// confirmation y est demandée à la voix, même pour un motif bénin. Messageries, courrier et SMS
/// (Lien avec Windows : PhoneExperienceHost), éditeurs à terminal intégré (VS Code, Cursor,
/// Windsurf), bureau à distance (les touches partent vers une autre machine).
pub const DEFAULT_TOUJOURS_DEMANDER_APPS: &[&str] = &[
    "WhatsApp.Root.exe", "WhatsApp.exe", "Signal.exe", "Telegram.exe", "ms-teams.exe", "Teams.exe", "Slack.exe",
    "Discord.exe", "olk.exe", "OUTLOOK.EXE", "thunderbird.exe", "Messenger.exe", "HxOutlook.exe",
    "PhoneExperienceHost.exe", "Skype.exe", "Viber.exe", "Zoom.exe", "Element.exe", "WeChat.exe", "LINE.exe",
    "Code.exe", "Cursor.exe", "Windsurf.exe", "mstsc.exe", "msrdc.exe", "vmconnect.exe",
];

/// Éditeurs de documents (`[pilot] editeurs_documents`) : une frappe ou une Entrée y modifie le
/// document au premier plan. Au banc d'essai, Freefall a tapé « bonjour Florent » dans un
/// document déjà ouvert (onglet restauré du Bloc-notes) avant d'ouvrir un nouvel onglet : dans
/// ces programmes, un motif bénin n'est accordé d'office que sur un **nouveau** document
/// (titre commençant par un mot de `titres_nouveau_document`), sinon il est demandé à la voix.
pub const DEFAULT_EDITEURS_DOCUMENTS: &[&str] = &[
    "Notepad.exe", "wordpad.exe", "WINWORD.EXE", "EXCEL.EXE", "POWERPNT.EXE", "soffice.bin", "soffice.exe",
    "notepad++.exe", "sublime_text.exe", "Obsidian.exe", "Notion.exe", "ONENOTE.EXE",
];

/// Début de titre d'un nouveau document jamais enregistré (`[pilot] titres_nouveau_document`),
/// comparé sans casse, sans accents ni astérisque de modification : « Sans titre - Bloc-notes »,
/// « *Sans titre », « Document1 - Word », « Untitled - Notepad », « Classeur1 - Excel ».
pub const DEFAULT_TITRES_NOUVEAU_DOCUMENT: &[&str] =
    &["Sans titre", "Untitled", "Document", "Classeur", "Book", "Présentation", "Presentation", "new"];

/// Mots du titre d'une fenêtre où Entrée peut envoyer, payer ou se connecter
/// (`[pilot] titres_messagerie`) : messagerie, courrier, réseau social, paiement, connexion,
/// surtout en application web dans un navigateur (« Boîte de réception - Gmail »,
/// « Paiement sécurisé »…). Une fenêtre dont le titre contient l'un d'eux (mots entiers, sans
/// casse ni accents) est traitée comme `toujours_demander_apps`.
pub const DEFAULT_TITRES_MESSAGERIE: &[&str] = &[
    "Gmail", "Outlook", "WhatsApp", "Messenger", "Slack", "Teams", "Discord", "Telegram", "Signal", "Thunderbird",
    "Mail", "Courrier", "Messagerie", "Messages", "Boîte de réception", "Inbox", "Chat", "LinkedIn", "Instagram",
    "Facebook", "Skype", "Viber", "Paiement", "Payment", "Checkout", "PayPal", "Panier", "Banque", "Bank",
    "Connexion", "Se connecter", "Login", "Log in", "Sign in", "Mot de passe", "Password",
];

text_setting! {
    /// Écoute du pilote (`[pilot] ecoute`).
    PilotListen {
        #[default]
        Touche => "touche",
        MainsLibres => "mains_libres" | "mains libres" | "mains-libres",
    }
}

text_setting! {
    /// Destinataire des demandes du pilote (`[pilot] cerveau`).
    PilotBrain {
        #[default]
        Claude => "claude",
        Freefall => "freefall",
    }
}

/// Politique des confirmations de Freefall (`[pilot] confirmations`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConfirmMode {
    /// Motifs bénins accordés d'office (hors messageries), les autres demandés à la voix.
    #[default]
    Voix,
    /// `--no-confirm` : Freefall ne demande plus rien (sauf quitter / fermer une application).
    Jamais,
    /// Tout est demandé à la voix, même les motifs bénins.
    Toujours,
}

impl ConfirmMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ConfirmMode::Voix => "voix",
            ConfirmMode::Jamais => "jamais",
            ConfirmMode::Toujours => "toujours",
        }
    }
}

impl Serialize for ConfirmMode {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// Accepte aussi l'ancien booléen (`confirmations = true` → « voix », `false` → « jamais ») ;
/// sans casse.
impl<'de> Deserialize<'de> for ConfirmMode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Bool(bool),
            Text(String),
        }
        match Raw::deserialize(d)? {
            Raw::Bool(true) => Ok(ConfirmMode::Voix),
            Raw::Bool(false) => Ok(ConfirmMode::Jamais),
            Raw::Text(t) => match t.trim().to_lowercase().as_str() {
                "voix" | "oui" | "true" => Ok(ConfirmMode::Voix),
                "jamais" | "non" | "false" | "aucune" => Ok(ConfirmMode::Jamais),
                "toujours" | "tout" => Ok(ConfirmMode::Toujours),
                // Valeur inconnue : « voix », le réglage sûr (jamais tout le fichier rejeté pour
                // une faute de frappe ; réécrit « voix » au prochain enregistrement).
                _ => Ok(ConfirmMode::Voix),
            },
        }
    }
}

/// Consignes par défaut du mode pilote (leçons du banc d'essai Qwen4 : nouvel onglet dans un
/// éditeur, Win+R shell: pour les dossiers spéciaux, barre d'adresse du navigateur, vérification
/// avant « done »). Courtes : chaque mot coûte des jetons à chaque tour.
pub const DEFAULT_CONSIGNES: &str = "Consignes : pour écrire dans un éditeur déjà ouvert (Bloc-notes…), ouvre d'abord un nouvel onglet avec Ctrl+N ; pour ouvrir un dossier spécial (Téléchargements, Documents, Bureau…), utilise Win+R puis shell:Downloads / shell:Personal / shell:Desktop ; dans un navigateur, Ctrl+L puis tape l'adresse ou la recherche et Entrée ; ne réponds done qu'après avoir vérifié à l'écran que c'est fait.";

/// Consigne de connexion (« ouvre Chrome avec le profil X et connecte-toi sur Y ») : Freefall
/// clique, la saisie automatique de Chrome remplit, aucun mot de passe n'est jamais tapé.
pub const DEFAULT_CONSIGNE_CONNEXION: &str = "Connexion : clique « Se connecter » ou « Continuer avec Google », choisis le compte proposé et laisse la saisie automatique de Chrome remplir les champs ; ne tape jamais de mot de passe ; si un mot de passe ou un code de validation (2FA) est demandé, arrête-toi (ask ou done) et laisse l'utilisateur le saisir.";

text_setting! {
    /// Matériel du correcteur (`[correcteur] materiel`).
    CorrectorHardware {
        /// Carte NVIDIA dédiée : Qwen3.5-4B sur la carte ; sinon Qwen3.5-2B sur le processeur.
        #[default]
        Auto => "auto",
        /// Modèle sur la carte graphique, même un circuit intégré (Radeon 880M : non mesuré).
        Gpu => "gpu" | "carte",
        /// Modèle sur le processeur seul.
        Cpu => "cpu" | "processeur",
        /// Passe sans modèle seule (remplacements, vocabulaire, hésitations, doublons).
        SansModele => "sans-modele" | "sans-modèle" | "sans_modele" | "aucun",
    }
}

/// Correcteur local (`[correcteur]` de config.toml) : « Amboary » et mode correction auto.
/// Contrat : docs/superpowers/specs/2026-12-21-correcteur-design.md.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CorrectorSettings {
    /// « auto », « gpu », « cpu » ou « sans-modele ».
    pub materiel: CorrectorHardware, // "auto"
    /// Fichier .gguf dans le dossier des modèles (ou chemin complet) ; vide = selon le matériel
    /// (Qwen3.5-4B-Q4_K_M.gguf sur NVIDIA, Qwen3.5-2B-Q4_K_M.gguf sinon).
    pub modele: String,              // ""
    /// Périphérique de llama-server (« Vulkan1 »…) ; vide = la carte choisie par Sooavoice.
    pub carte: String,               // ""
    /// Arrêt du serveur du modèle après ce nombre de minutes sans correction (0 = jamais).
    pub arret_minutes: u32,          // 10
    /// Abandon d'une correction au-delà de ce délai (ms) ; 0 = 2 s sur NVIDIA, 4 s sinon.
    pub delai_ms: u32,               // 0
    /// Dossier contenant vulkan\ et cpu\ (llama-server) ; vide = llama\ à côté de sooavoice.exe.
    pub dossier_llama: String,       // ""
    /// Mode « correction auto » : après `delai_silence_s` de silence qui suivent une phrase tapée,
    /// corrige ce qui n'a pas encore été corrigé (carré du bouton flottant, case du menu).
    pub correction_auto: bool,       // false
    /// Silence (secondes, 1 à 10) avant la correction auto.
    pub delai_silence_s: u32,        // 2
}

impl Default for CorrectorSettings {
    fn default() -> Self {
        Self {
            materiel: CorrectorHardware::Auto,
            modele: String::new(),
            carte: String::new(),
            arret_minutes: 10,
            delai_ms: 0,
            dossier_llama: String::new(),
            correction_auto: false,
            delai_silence_s: 2,
        }
    }
}

/// Mode pilote (`[pilot]` de config.toml) : ordres vocaux exécutés sur l'écran, simples par
/// Sooavoice, complexes par Freefall avec le modèle local (Magnitude).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PilotSettings {
    /// Écoute du pilote : « touche » (il n'entend que ce qui est dit en maintenant `touche`) ou
    /// « mains_libres » (en mode pilote, tout ce qui est dit est un ordre).
    pub ecoute: PilotListen,           // "touche"
    /// Touche à maintenir pour parler au pilote, dans tous les états (micro coupé compris).
    /// Vide = aucune. Noms : voir `win::ptt::parse_key`.
    pub touche: String,                // "Ctrl droit"
    /// Qui reçoit ce qui n'est pas un ordre simple : « claude » (session Claude Code permanente et
    /// visible) ou « freefall » (modèle local).
    pub cerveau: PilotBrain,           // "claude"
    /// Dire à voix haute les réponses de Claude, les confirmations demandées et les échecs.
    pub voix: bool,                    // true
    /// Voix : F1 à F5, M1 à M5 (locales) ou « Windows ».
    pub voix_nom: String,              // "F1"
    /// Vitesse de la voix (0,7 à 1,5).
    pub voix_vitesse: f64,             // 1.0
    /// Raccourci du mode pilote (repli automatique s'il est déjà pris).
    pub hotkey: String,                // "Ctrl+Alt+Shift+O"
    /// Ordres simples (défile, copie, ouvre X…) exécutés directement, sans modèle.
    pub quick_commands: bool,          // true
    /// Confirmations de sécurité de Freefall : « voix » (motifs bénins accordés d'office hors
    /// messageries, les autres demandés à la voix), « jamais » (`--no-confirm`), « toujours »
    /// (tout à la voix). L'ancien `true` vaut « voix », `false` « jamais ».
    pub confirmations: ConfirmMode,    // "voix"
    /// Motifs de Freefall accordés d'office (texte entre parenthèses de la demande, sans casse ;
    /// « motif » couvre aussi « motif: détail »). Tout autre motif est demandé à la voix.
    pub motifs_benins: Vec<String>,    // DEFAULT_MOTIFS_BENINS
    /// Programmes (nom de l'exe) au premier plan où toute confirmation est demandée à la voix :
    /// messageries et courrier, où Entrée envoie.
    pub toujours_demander_apps: Vec<String>, // DEFAULT_TOUJOURS_DEMANDER_APPS
    /// Mots du titre de la fenêtre au premier plan qui la désignent comme messagerie ou courrier
    /// (application web dans un navigateur) : confirmation demandée à la voix.
    pub titres_messagerie: Vec<String>, // DEFAULT_TITRES_MESSAGERIE
    /// Éditeurs de documents (nom de l'exe) : un motif bénin n'y est accordé d'office que sur
    /// un nouveau document (`titres_nouveau_document`), pour ne jamais modifier un document
    /// existant sans « Eny ».
    pub editeurs_documents: Vec<String>, // DEFAULT_EDITEURS_DOCUMENTS
    /// Débuts de titre d'un nouveau document jamais enregistré (« Sans titre », « Document1 »…).
    pub titres_nouveau_document: Vec<String>, // DEFAULT_TITRES_NOUVEAU_DOCUMENT
    /// Programmes sûrs (Calculatrice) : un motif bénin y est accordé d'office sans regarder le
    /// titre de la fenêtre (sauf Entrée dans la recherche Windows, toujours demandée).
    pub auto_confirm_apps: Vec<String>, // Calculatrice
    /// Tours de planification au plus par tâche (`--max-turns`).
    pub max_turns: u32,                // 8
    /// Consignes ajoutées après l'ordre dit (texte passé à Freefall) : astuces validées au banc
    /// d'essai, car `freefall run` ignore les notes par application. Vide = aucune.
    pub consignes: String,             // DEFAULT_CONSIGNES
    /// Python embarqué de Freefall.
    pub python: PathBuf,               // C:\Program Files\Freefall\brain\python\python.exe
    /// Commande remplaçant `python -I -B -X utf8 -m freefall.cli` (programme puis arguments ; les
    /// arguments de `run` sont ajoutés après). Vide = Freefall réel. Pour les essais (faux Freefall).
    pub command: Vec<String>,          // []
    /// Adresse de Magnitude (vérifiée avant chaque tâche).
    pub magnitude: String,             // "127.0.0.1:10100"
    /// Vérifier que Magnitude et le modèle répondent avant de lancer une tâche.
    pub check_model: bool,             // true
    /// Identifiant du modèle attendu dans Magnitude (vérification et préchauffage). Vide =
    /// celui de Freefall (`provider` de ~/.config/freefall/config.toml), sinon modele.txt.
    pub model: String,                 // ""
    /// Préchauffer le modèle à l'entrée dans le mode pilote (une requête minuscule, au plus
    /// une fois toutes les 5 min) : le premier ordre ne paie pas le démarrage à froid.
    pub warm_up: bool,                 // true
    /// Tâche planifiée relancée si le modèle ne répond pas (vide = aucune).
    pub magnitude_task: String,        // "\\Sooavoice\\Magnitude"
    /// Arrêt d'une tâche : Échap deux fois, puis fin forcée du processus après ce délai (s).
    pub stop_grace_s: u32,             // 5
    /// Sans réponse à une confirmation après ce délai (s), elle est refusée (Freefall : 60 s).
    pub confirm_timeout_s: u32,        // 55
    /// Durée maximale d'une tâche (s) avant arrêt (Freefall s'arrête seul à 120 s).
    pub task_timeout_s: u32,           // 300
    /// Transcriptions supplémentaires de « Ajanony » (arrête la tâche), 4 mots au plus.
    pub ajanony_variants: Vec<String>, // []
    /// Transcriptions supplémentaires de « Eny » (oui), 3 mots au plus.
    pub eny_variants: Vec<String>,     // []
    /// Transcriptions supplémentaires de « Tsia » (non), 3 mots au plus.
    pub tsia_variants: Vec<String>,    // []
    /// Base de connaissance du PC (applications, sites fréquents, profils Chrome, dossiers) :
    /// fil `sv-connaissance`, `%LOCALAPPDATA%\Sooavoice\connaissance` (pc.sqlite, PC.md).
    pub connaissance: bool,            // true
    /// Seuil de la correspondance floue de « ouvre X » avec la base (0,6 à 1 ; plus haut = plus
    /// strict). Dans le doute, rien n'est lancé : recherche Google.
    pub seuil_correspondance: f64,     // 0.8
    /// « ouvre X » inconnu : recherche du menu Démarrer (Win, X, Entrée) au lieu de Google.
    pub repli_menu_demarrer: bool,     // false
    /// Motifs d'hôtes jamais gardés dans la base (banques, santé, sites pour adultes…), sans casse.
    pub sites_liste_noire: Vec<String>, // DEFAULT_SITES_LISTE_NOIRE
    /// Visites au moins d'un domaine sur la période pour entrer dans la base.
    pub sites_visites_min: u32,        // 5
    /// Période d'historique lue (jours).
    pub sites_jours: u32,              // 90
    /// Scan complet de la base toutes les N minutes (et au démarrage).
    pub rescan_minutes: u32,           // 30
    /// Consigne ajoutée à Freefall pour « … et connecte-toi sur X » : jamais de mot de passe tapé.
    pub consigne_connexion: String,    // DEFAULT_CONSIGNE_CONNEXION
}

/// Seuil par défaut de la correspondance floue (`[pilot] seuil_correspondance`).
pub const DEFAULT_THRESHOLD: f64 = 0.8;

/// Motifs par défaut de la liste noire (`[pilot] sites_liste_noire`) : un hôte qui CONTIENT l'un
/// d'eux n'est jamais gardé.
pub const DEFAULT_SITES_LISTE_NOIRE: &[&str] = &[
    // Banques, paiement, impôts.
    "banque",
    "bank",
    "credit",
    "caisse-epargne",
    "boursorama",
    "societegenerale",
    "bnpparibas",
    "lcl.fr",
    "creditmutuel",
    "cic.fr",
    "fortuneo",
    "monabanq",
    "revolut",
    "paypal",
    "qonto",
    "n26.com",
    "wise.com",
    "bred.fr",
    "axa",
    "impots.gouv",
    // Santé.
    "ameli",
    "doctolib",
    "sante",
    "health",
    "mutuelle",
    "hopital",
    "clinique",
    "medecin",
    "pharma",
    "mgen",
    // Sites pour adultes.
    "porn",
    "xxx",
    "xvideos",
    "xhamster",
    "redtube",
    "youporn",
    "onlyfans",
    "chaturbate",
    "hentai",
    "nsfw",
    "sex",
];

impl Default for PilotSettings {
    fn default() -> Self {
        Self {
            ecoute: PilotListen::Touche,
            touche: crate::win::ptt::DEFAULT_KEY.into(),
            cerveau: PilotBrain::Claude,
            voix: true,
            voix_nom: crate::voix::VOIX[0].into(),
            voix_vitesse: 1.0,
            hotkey: "Ctrl+Alt+Shift+O".into(),
            quick_commands: true,
            confirmations: ConfirmMode::Voix,
            motifs_benins: DEFAULT_MOTIFS_BENINS.iter().map(|a| a.to_string()).collect(),
            toujours_demander_apps: DEFAULT_TOUJOURS_DEMANDER_APPS.iter().map(|a| a.to_string()).collect(),
            titres_messagerie: DEFAULT_TITRES_MESSAGERIE.iter().map(|a| a.to_string()).collect(),
            editeurs_documents: DEFAULT_EDITEURS_DOCUMENTS.iter().map(|a| a.to_string()).collect(),
            titres_nouveau_document: DEFAULT_TITRES_NOUVEAU_DOCUMENT.iter().map(|a| a.to_string()).collect(),
            auto_confirm_apps: DEFAULT_AUTO_CONFIRM_APPS.iter().map(|a| a.to_string()).collect(),
            max_turns: 8,
            consignes: DEFAULT_CONSIGNES.into(),
            python: r"C:\Program Files\Freefall\brain\python\python.exe".into(),
            command: Vec::new(),
            magnitude: "127.0.0.1:10100".into(),
            check_model: true,
            model: String::new(),
            warm_up: true,
            magnitude_task: r"\Sooavoice\Magnitude".into(),
            stop_grace_s: 5,
            confirm_timeout_s: 55,
            task_timeout_s: 300,
            ajanony_variants: Vec::new(),
            eny_variants: Vec::new(),
            tsia_variants: Vec::new(),
            connaissance: true,
            seuil_correspondance: DEFAULT_THRESHOLD,
            repli_menu_demarrer: false,
            sites_liste_noire: DEFAULT_SITES_LISTE_NOIRE.iter().map(|a| a.to_string()).collect(),
            sites_visites_min: 5,
            sites_jours: 90,
            rescan_minutes: 30,
            consigne_connexion: DEFAULT_CONSIGNE_CONNEXION.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogSettings {
    pub level: String,   // "info"
    pub log_text: bool,  // false
}


// ---------------------------------------------------------------- mode réunion

/// Réglages du mode réunion (`[meeting]` dans config.toml).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MeetingSettings {
    /// Nom affiché pour la piste micro.
    pub self_name: String,
    /// Démarrer / arrêter une réunion.
    pub hotkey_toggle: String,
    /// Pause / reprise.
    pub hotkey_pause: String,
    /// Fenêtre réunion toujours au-dessus des autres.
    pub always_on_top: bool,
    /// Position et taille de la fenêtre réunion (x, y, largeur, hauteur), None = bord droit.
    pub window: Option<(i32, i32, i32, i32)>,
    /// Dossier des transcriptions (None = Documents\Sooavoice\Réunions).
    pub output_dir: Option<PathBuf>,
    /// Modèle de segmentation (dossier des modèles).
    pub segmentation_model: PathBuf,
    /// Modèle d'empreinte de locuteur (dossier des modèles).
    pub embedding_model: PathBuf,
    /// Seuil de regroupement de la diarisation finale (sherpa-onnx : distance cosinus maximale
    /// entre deux fenêtres d'un même groupe, lien complet ; plus petit = plus d'intervenants).
    pub cluster_threshold: f32,
    /// Après la diarisation : deux groupes dont les centroïdes ont une similarité cosinus ≥ ce
    /// seuil sont fusionnés (plus grand = plus d'intervenants).
    pub merge_similarity: f32,
    /// Après la diarisation : un groupe de moins de N secondes de parole est rattaché au grand
    /// groupe le plus proche (0 = jamais).
    pub min_group_seconds: f32,
    /// Interlocuteurs distants au démarrage d'une réunion (0 = automatique) ; modifiable dans la
    /// fenêtre réunion pendant la réunion.
    pub remote_speakers: u32,
    /// Pas de la segmentation (fraction de la fenêtre de 10 s) : plus grand = plus rapide.
    pub segmentation_step: f32,
    /// Similarité cosinus minimale pour reconnaître une voix mémorisée.
    pub voiceprint_threshold: f32,
    /// Similarité minimale pour regrouper deux phrases en direct (affichage provisoire).
    pub live_threshold: f32,
    /// Threads CPU de la diarisation.
    pub diarization_threads: u32,
    /// Faisceau de Whisper pour la passe finale sur GPU (1 = glouton, mesuré aussi juste et ~15 %
    /// plus rapide sur 1 h ; None ou 0 = celui de la dictée).
    pub final_beam_size: Option<u32>,
    /// Après une réunion : proposer la liste facultative des noms et mots à vérifier.
    pub verifier_mots: bool,
    /// Après une réunion : rédiger son résumé avec le modèle du correcteur, s'il est installé.
    pub resumer: bool,
}

impl Default for MeetingSettings {
    fn default() -> Self {
        Self {
            self_name: "Moi".into(),
            hotkey_toggle: "Ctrl+Alt+Shift+R".into(),
            hotkey_pause: "Ctrl+Alt+Shift+P".into(),
            always_on_top: true,
            window: None,
            output_dir: None,
            segmentation_model: "pyannote-segmentation-3-0.onnx".into(),
            embedding_model: "3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx".into(),
            cluster_threshold: 0.6,
            merge_similarity: 0.65,
            min_group_seconds: 20.0,
            remote_speakers: 0,
            segmentation_step: 0.25,
            voiceprint_threshold: 0.6,
            live_threshold: 0.5,
            diarization_threads: 4,
            final_beam_size: Some(1),
            verifier_mots: true,
            resumer: true,
        }
    }
}

impl MeetingSettings {
    /// Ramène les valeurs absurdes à des valeurs sûres ; renvoie les avertissements.
    pub fn sanitize(&mut self) -> Vec<String> {
        let d = Self::default();
        let mut w = Vec::new();
        let mut clamp = |v: &mut f32, lo: f32, hi: f32, def: f32, name: &str| {
            if !(lo..=hi).contains(v) || v.is_nan() {
                w.push(format!("[meeting] {name} = {v} hors de [{lo}, {hi}] : ramené à {def}"));
                *v = def;
            }
        };
        clamp(&mut self.cluster_threshold, 0.05, 1.5, d.cluster_threshold, "cluster_threshold");
        clamp(&mut self.voiceprint_threshold, 0.3, 0.99, d.voiceprint_threshold, "voiceprint_threshold");
        clamp(&mut self.segmentation_step, 0.05, 1.0, d.segmentation_step, "segmentation_step");
        clamp(&mut self.live_threshold, 0.1, 0.99, d.live_threshold, "live_threshold");
        clamp(&mut self.merge_similarity, 0.0, 1.0, d.merge_similarity, "merge_similarity");
        clamp(&mut self.min_group_seconds, 0.0, 600.0, d.min_group_seconds, "min_group_seconds");
        if self.remote_speakers > 20 {
            w.push(format!("[meeting] remote_speakers = {} : ramené à 0 (automatique)", self.remote_speakers));
            self.remote_speakers = 0;
        }
        if self.diarization_threads == 0 || self.diarization_threads > 32 {
            self.diarization_threads = d.diarization_threads;
        }
        if self.self_name.trim().is_empty() {
            self.self_name = d.self_name;
        }
        w
    }
}

/// Délai utilitaire.
pub fn ms(v: u32) -> Duration {
    Duration::from_millis(v as u64)
}

// ---------------------------------------------------------------- valeurs par défaut (§4.1)

impl Default for HotkeySettings {
    fn default() -> Self {
        Self { toggle: "Ctrl+Alt+Space".into(), add_selection: "Ctrl+Alt+M".into() }
    }
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { device: None }
    }
}

impl Default for VadSettings {
    fn default() -> Self {
        Self {
            threshold: 0.50,
            neg_threshold: 0.35,
            min_speech_ms: 250,
            min_silence_ms: 500,
            max_segment_ms: 18_000,
            pre_pad_ms: 200,
            post_pad_ms: 150,
            context_frames: 16,
        }
    }
}

impl Default for EngineSettings {
    fn default() -> Self {
        Self {
            gpu_model: "ggml-large-v3-turbo.bin".into(),
            cpu_model: "ggml-small-q5_1.bin".into(),
            vad_model: "ggml-silero-v6.2.0.bin".into(),
            prefer_gpu: true,
            min_free_vram_mb: 3000,
            gpu_slow_ms: 2000,
            language: "fr".into(),
            gpu_beam_size: 5,
            cpu_threads: 0,
            flash_attn: true,
            use_prompt: true,
            max_prompt_chars: 600,
            dictation_language: "fr".into(),
        }
    }
}

impl Default for InjectionSettings {
    fn default() -> Self {
        Self {
            mode: InjectMode::Unicode,
            paste_threshold_chars: 400,
            chunk_chars: 64,
            chunk_delay_ms: 2,
            modifier_wait_ms: 1500,
            paste_restore_delay_ms: 300,
            join_window_s: 120,
            continuation_case: "smart".into(),
            allow_terminals: false,
        }
    }
}

impl Default for UiSettings {
    fn default() -> Self {
        Self { apparence: Apparence::Clair, float_visible: true, float_pos: None, float_size: 48, apercu_direct: false, fenetre: None }
    }
}

impl Default for MajSettings {
    fn default() -> Self {
        Self { chercher: true, annoncee: String::new() }
    }
}

impl Default for HistorySettings {
    fn default() -> Self {
        Self { enabled: true, retention_days: 30 }
    }
}

impl Default for CommandSettings {
    fn default() -> Self {
        Self {
            paste_enabled: true,
            paste_remote: true,
            legacy_sooa: false,
            apetaho_variants: Vec::new(),
            fafao_variants: Vec::new(),
            fafao_daholo_variants: Vec::new(),
            alefa_variants: Vec::new(),
            paste_variants: Vec::new(),
            clean_enabled: true,
            clean_all_enabled: true,
            clean_words: 5,
            clean_fallback_ctrl_backspace: false,
            clean_variants: Vec::new(),
            clean_all_variants: Vec::new(),
            enter_enabled: true,
            enter_variants: Vec::new(),
            enter_min_pause_ms: 1_200,
            enter_accept_soit: true,
            correct_enabled: true,
            amboary_variants: Vec::new(),
            colle_variants: Vec::new(),
            efface_variants: Vec::new(),
            efface_tout_variants: Vec::new(),
            envoie_variants: Vec::new(),
        }
    }
}

impl Default for LogSettings {
    fn default() -> Self {
        Self { level: "info".into(), log_text: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trois états exclusifs : la bascule de l'écoute fait Coupé ↔ Dictée (Pilote → Coupé) ; le
    /// raccourci du pilote entre en Pilote et revient à l'état d'avant.
    #[test]
    fn transitions_des_etats() {
        assert_eq!(Mode::Coupe.after_toggle(), Mode::Dictee);
        assert_eq!(Mode::Dictee.after_toggle(), Mode::Coupe);
        assert_eq!(Mode::Pilote.after_toggle(), Mode::Coupe);
        assert_eq!(Mode::Coupe.after_pilot_toggle(Mode::Coupe), Mode::Pilote);
        assert_eq!(Mode::Dictee.after_pilot_toggle(Mode::Coupe), Mode::Pilote);
        assert_eq!(Mode::Pilote.after_pilot_toggle(Mode::Dictee), Mode::Dictee);
        assert_eq!(Mode::Pilote.after_pilot_toggle(Mode::Coupe), Mode::Coupe);
        assert_eq!(Mode::Pilote.after_pilot_toggle(Mode::Pilote), Mode::Coupe);
        assert!(!Mode::Coupe.listening() && Mode::Dictee.listening() && Mode::Pilote.listening());
        assert_eq!(Mode::default(), Mode::Coupe);
    }
}

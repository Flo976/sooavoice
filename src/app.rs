//! Application de dictée : assemble les modules (docs/ARCHITECTURE.md §4.6).
//!
//! Threads :
//! - principal : boucle de messages Win32 (icône, menus, raccourcis, bouton flottant, bulles,
//!   dialogues) ; `App` y vit seule et possède la config et le vocabulaire ;
//! - `sv-audio` (audio.rs) → `sv-engine` (engine.rs) → `sv-output` (ici) : chemin critique de
//!   latence, relié par canaux, sans passer par le thread principal.

use crate::audio::{self, AudioHandle};
use crate::config::{self, Config};
use crate::engine::EngineHandle;
use crate::history::History;
use crate::pilot::{Origine, PilotHandle, Utterance};
use crate::relay::{self, RelayHub, SendResult};
use crate::sys::textes;
use crate::types::*;
use crate::ui::{dialogs, float::FloatButton, msgloop, toast, tray::Tray};
use crate::vocab::{self, AddOutcome, VocabStore};
use crate::correct::{Annulation, CorrectHandle, CorrectService, Moteur, Reponse};
use crate::apercu::{Apercu, Provisoire};
use crate::en_direct::{self, EnDirect, Suite};
use crate::correction_auto::{self, Action as AutoAction, Minuterie, Observation};
use crate::reecriture::{self, Demande};
use crate::erase::{self, EraseScope, TypedBuffer, TypingContext};
use crate::voicecmd::{
    CleanCommand, CleanKind, Command, CorrectCommand, ENTER_MIN_PAUSE_AFTER_MS, EnterCommand, EnterContext,
    EnterRefusal, PasteCommand, check_enter,
};
use crate::voix::{Reglage, Voix};
use crate::win::{self, autostart, foreground, hotkeys, inject, instance, selection, session, synergy, userinput};
use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{debug, error, info, warn};

/// Vocabulaire courant partagé avec le thread de sortie (mots pour la casse « smart »).
pub type SharedVocab = Arc<Mutex<Arc<VocabSnapshot>>>;

use crate::win::inject::INPUT_LOCK;

/// Purge de l'historique : au démarrage puis toutes les 60 ticks (une heure).
const PURGE_EVERY_TICKS: u32 = 60;

// ======================================================================= sortie (sv-output)

/// Contexte du thread de sortie.
pub struct OutputCtx {
    pub injection: InjectionSettings,
    pub history: Option<Arc<History>>,
    pub vocab: SharedVocab,
    pub log_text: bool,
    pub events: EventSink,
    /// Banc d'essai de la saisie : ne taper que si cette fenêtre est au premier plan.
    pub only_into: Option<isize>,
    /// Commande vocale « Sooa colle » (None = jamais reconnue, ex. banc d'essai).
    pub paste: Option<Arc<PasteCtx>>,
    /// Relais vers les autres machines de Synergy (None = aucun : presse-papiers).
    pub relays: Option<Arc<RelayHub>>,
    /// Phrases mises dans le presse-papiers faute de relais (cumulées pour un même écran).
    pub remote_copy: Mutex<Option<RemoteCopy>>,
    /// Commandes « Sooaclean » / « Sooaclean full » (None = jamais reconnues).
    pub clean: Option<Arc<CleanCtx>>,
    /// Commande « Amboary » (corriger ; None = jamais reconnue, ex. banc d'essai).
    pub correct: Option<Arc<CorrectCtx>>,
    /// Mode pilote : reçoit les phrases marquées pilote ; rien n'est tapé pendant une tâche.
    pub pilot: Option<PilotHandle>,
}

/// Phrases dictées pour un écran distant sans relais, cumulées dans le presse-papiers.
pub struct RemoteCopy {
    screen: String,
    at: Instant,
    text: String,
    count: usize,
}

/// Commandes vocales « touche » : « Sooa colle » (Ctrl+V) et « Sooa valide » (Entrée), réglages
/// vus par le thread de sortie.
pub struct PasteCtx {
    pub matcher: PasteCommand,
    /// Partagé avec l'App (case du menu).
    pub enabled: Arc<AtomicBool>,
    pub enter_matcher: EnterCommand,
    /// « Sooa valide » active (partagé avec l'App, case du menu).
    pub enter_enabled: Arc<AtomicBool>,
    /// « Soit valide » accepté (partagé avec l'App, case du menu).
    pub enter_accept_soit: Arc<AtomicBool>,
    /// `[commands] enter_min_pause_ms`.
    pub enter_min_pause_ms: u32,
    /// Envoyer aussi le Ctrl+V quand le curseur Synergy est sur une autre machine.
    pub remote: bool,
    /// Le segment précédent a été coupé de force : le suivant continue une phrase, ce n'est pas
    /// une commande prononcée seule.
    prev_forced_cut: AtomicBool,
    /// Phrase précédente : texte et fin de sa parole (garde-fous de « Sooa valide »).
    previous: Mutex<Option<(String, Instant)>>,
    /// Début de la dernière parole détectée (silence après « Soit valide ») ; remplaçable en test.
    onset: fn() -> Option<Instant>,
}

impl PasteCtx {
    pub fn new(settings: &CommandSettings, enabled: Arc<AtomicBool>) -> Self {
        Self {
            matcher: PasteCommand::from_settings(settings),
            enabled,
            enter_matcher: EnterCommand::from_settings(settings),
            enter_enabled: Arc::new(AtomicBool::new(settings.enter_enabled)),
            enter_accept_soit: Arc::new(AtomicBool::new(settings.enter_accept_soit)),
            enter_min_pause_ms: settings.enter_min_pause_ms,
            remote: settings.paste_remote,
            prev_forced_cut: AtomicBool::new(false),
            previous: Mutex::new(None),
            onset: crate::vad::last_dictation_onset,
        }
    }

    /// « Soit valide » accepté : partagé avec l'App (case du menu).
    pub fn with_enter_soit(mut self, accept: Arc<AtomicBool>) -> Self {
        self.enter_accept_soit = accept;
        self
    }

    /// « Sooa valide » partagé avec l'App (case du menu).
    pub fn with_enter(mut self, enabled: Arc<AtomicBool>) -> Self {
        self.enter_enabled = enabled;
        self
    }

    /// `Paste` ou `Enter` si ce segment est l'une de ces commandes, prononcée seule entre deux
    /// pauses (à appeler une fois par segment : suivi des coupes forcées et de la phrase
    /// précédente). `Err` : « Sooa valide » reconnu mais refusé par ses garde-fous (pauses) ; le
    /// segment n'est alors ni exécuté ni tapé.
    fn key_command(&self, t: &Transcript) -> Option<Result<Command, EnterRefusal>> {
        let previous = {
            let mut p = self.previous.lock().unwrap_or_else(|e| e.into_inner());
            p.replace((t.text.clone(), t.speech_end_at))
        };
        let after_cut = self.prev_forced_cut.swap(t.forced_cut, Ordering::Relaxed);
        if t.forced_cut || after_cut {
            return None;
        }
        if self.enabled.load(Ordering::Relaxed) && self.matcher.matches_in(&t.text, t.malagasy) {
            return Some(Ok(Command::Paste));
        }
        if !self.enter_enabled.load(Ordering::Relaxed) {
            return None;
        }
        let form = self.enter_matcher.form_in(&t.text, t.malagasy)?;
        let mut c = EnterContext {
            form,
            min_pause_ms: self.enter_min_pause_ms,
            accept_soit: self.enter_accept_soit.load(Ordering::Relaxed),
            vad_pause_before_ms: t.pause_before_ms,
            previous: previous.as_ref().map(|(text, end)| (text.as_str(), ms_between(*end, t.speech_start_at))),
            forced_cut: t.forced_cut,
            silence_after_ms: None,
        };
        let mut r = check_enter(&c);
        if r.is_ok() && form.strict() {
            c.silence_after_ms = Some(self.silence_after(t));
            r = check_enter(&c);
        }
        match r {
            Ok(()) => Some(Ok(Command::Enter)),
            // « Soit valide » non accepté : ce n'est pas une commande, le texte est tapé.
            Err(EnterRefusal::SoitDisabled) => None,
            Err(e) => Some(Err(e)),
        }
    }

    /// Silence (ms) observé après le segment : attend si besoin la fin des 0,6 s exigées, puis
    /// regarde si une parole a repris entre-temps (détection de voix).
    fn silence_after(&self, t: &Transcript) -> u32 {
        let deadline = t.speech_end_at + Duration::from_millis(ENTER_MIN_PAUSE_AFTER_MS as u64);
        let now = Instant::now();
        if now < deadline {
            std::thread::sleep(deadline - now);
        }
        match (self.onset)() {
            Some(o) if o > t.speech_end_at => ms_between(t.speech_end_at, o),
            _ => ms_between(t.speech_end_at, Instant::now()),
        }
    }

    /// Commande exécutable (tests) : refus et non-commandes → None.
    #[cfg(test)]
    fn command(&self, t: &Transcript) -> Option<Command> {
        self.key_command(t).and_then(Result::ok)
    }
}

/// Commandes « Sooaclean » / « Sooaclean full » : réglages et tampon de ce que Sooavoice a tapé,
/// vus par le thread de sortie.
pub struct CleanCtx {
    pub matcher: CleanCommand,
    /// Partagés avec l'App (menu).
    pub enabled: Arc<AtomicBool>,
    pub all_enabled: Arc<AtomicBool>,
    pub words: Arc<AtomicU32>,
    /// Contexte perdu : Ctrl+Retour arrière × N (désactivé par défaut).
    pub fallback_ctrl_backspace: bool,
    /// Ce que le système permet, relu à chaque geste : une autorisation peut venir ou partir en route.
    capacites: Box<dyn Fn() -> win::Capacites + Send + Sync>,
    /// Numéro d'activation de l'écoute (l'App l'incrémente à chaque mise en route).
    pub epoch: Arc<AtomicU64>,
    /// Gestes injectés des sous-commandes du pilote (voir [`Gestes`]), sur le même epoch.
    gestes: Arc<Gestes>,
    typed: Mutex<TypedBuffer>,
    /// Phrase en cours de frappe en direct (thread de sortie seul, sous `INPUT_LOCK`).
    direct: Mutex<Option<EnDirect>>,
    prev_forced_cut: AtomicBool,
    /// Jonction après une réécriture de « Amboary » (autre thread) : reprise par `deliver`, sous
    /// `INPUT_LOCK`, dans le `*last` de `sv-output`.
    last_pending: Mutex<Option<Option<LastInjection>>>,
}

impl CleanCtx {
    pub fn new(
        settings: &CommandSettings,
        enabled: Arc<AtomicBool>,
        all_enabled: Arc<AtomicBool>,
        words: Arc<AtomicU32>,
        epoch: Arc<AtomicU64>,
    ) -> Self {
        Self {
            matcher: CleanCommand::from_settings(settings),
            enabled,
            all_enabled,
            words,
            fallback_ctrl_backspace: settings.clean_fallback_ctrl_backspace,
            capacites: Box::new(win::capacites),
            gestes: Arc::new(Gestes::new(epoch.clone())),
            epoch,
            typed: Mutex::new(TypedBuffer::default()),
            direct: Mutex::new(None),
            prev_forced_cut: AtomicBool::new(false),
            last_pending: Mutex::new(None),
        }
    }

    /// Nouvelle jonction après une réécriture (à appeler sous `INPUT_LOCK`).
    fn set_last(&self, last: Option<LastInjection>) {
        *self.last_pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(last);
    }

    /// Jonction laissée par une réécriture depuis la dernière phrase, s'il y en a une.
    fn take_last(&self) -> Option<Option<LastInjection>> {
        self.last_pending.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Avec les réglages de la configuration, tout activé (tests, essais).
    #[cfg(test)]
    pub fn for_tests(settings: &CommandSettings) -> Self {
        Self::new(
            settings,
            Arc::new(AtomicBool::new(true)),
            Arc::new(AtomicBool::new(true)),
            Arc::new(AtomicU32::new(settings.clean_words)),
            Arc::new(AtomicU64::new(0)),
        )
    }

    /// La commande, si ce segment est « Sooaclean » ou « Sooaclean full » prononcé seul entre deux
    /// pauses, et si elle est activée. À appeler pour CHAQUE segment (suivi des coupes forcées).
    fn command(&self, t: &Transcript) -> Option<Command> {
        let after_cut = self.prev_forced_cut.swap(t.forced_cut, Ordering::Relaxed);
        if t.forced_cut || after_cut {
            return None;
        }
        match self.matcher.matches_in(&t.text, t.malagasy)? {
            CleanKind::Words if self.enabled.load(Ordering::Relaxed) => {
                Some(Command::Clean { words: self.words.load(Ordering::Relaxed).clamp(1, 10) })
            }
            CleanKind::All if self.all_enabled.load(Ordering::Relaxed) => Some(Command::CleanAll),
            _ => None,
        }
    }

    /// À demander juste avant d'effacer (`win::effacement_permis`).
    fn effacement_permis(&self) -> Result<(), NotTypedReason> {
        win::effacement_permis((self.capacites)())
    }

    /// Contexte de frappe actuel pour cette fenêtre et ce contrôle.
    fn context(&self, hwnd: isize, focus: isize) -> TypingContext {
        TypingContext { hwnd, focus, input_seq: userinput::strict_seq(), epoch: self.gestes.epoch_de_contexte() }
    }

    /// Les gestes des sous-commandes du pilote, pour le canal.
    pub fn gestes(&self) -> Arc<Gestes> {
        self.gestes.clone()
    }

    fn buffer(&self) -> std::sync::MutexGuard<'_, TypedBuffer> {
        self.typed.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn direct(&self) -> std::sync::MutexGuard<'_, Option<EnDirect>> {
        self.direct.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Plus rien d'effaçable (le curseur a bougé : collage, frappe interrompue…).
    fn reset(&self) {
        self.buffer().clear();
    }

    /// Après une phrase : le texte envoyé entre dans le tampon s'il a été entièrement tapé ou collé
    /// et si l'utilisateur n'a rien tapé ni cliqué pendant ; sinon le tampon est vidé. `malgache` :
    /// phrase dictée en malgache, que le correcteur (français) ne reprendra jamais.
    fn after_delivery(&self, sent: &str, delivered: bool, before: TypingContext, prev: Option<&LastInjection>, malgache: bool) {
        let mut b = self.buffer();
        if !delivered || userinput::strict_seq() != before.input_seq {
            b.clear();
            return;
        }
        b.record_langue(before, sent, prev.filter(|p| p.hwnd == before.hwnd), malgache);
    }

    /// Le champ va changer par des frappes ou des clics injectés (ordre du pilote, tâche de
    /// Freefall), que `userinput` ne compte pas : plus rien de ce qui a été tapé n'est effaçable
    /// ni corrigeable (comme après un collage ou une Entrée).
    pub fn invalider(&self) {
        self.reset();
        self.epoch.fetch_add(1, Ordering::Relaxed);
    }
}

/// Attente au plus du verrou des saisies pour un geste annoncé (le client du canal attend 4 s,
/// ouverture du tube comprise : il n'abandonne jamais un préavis que l'application accepte).
const ATTENTE_GESTE: Duration = Duration::from_millis(2500);
/// Un geste annoncé et jamais dit fini (sous-commande tuée) cesse d'être attendu au bout de ce
/// délai. Chaque préavis le relance (`pilote-ordre` renouvelle le sien toutes les 5 s).
const DUREE_MAX_GESTE: Duration = Duration::from_secs(15);

/// Gestes injectés par `pilote-souris`, `pilote-ui` ou `pilote-ordre` (processus à part, requête `geste` du canal),
/// que `userinput` ne compte pas (clic injecté, `SetValue`). Du préavis à la fin du geste (requête
/// `geste` avec `fin`, envoyée à la sortie de la sous-commande, ou `DUREE_MAX_GESTE` passée),
/// chaque lecture du contexte de frappe change l'epoch : une phrase tapée pendant ce temps n'est
/// jamais effaçable ni corrigeable, et « Fafao » ou « Amboary » lancés pendant ce temps ne trouvent
/// aucun tampon valable. La fin change encore l'epoch : rien de ce qui précède ne reste valable.
pub struct Gestes {
    epoch: Arc<AtomicU64>,
    /// Gestes annoncés et pas encore finis, l'instant où on cesse de les attendre, et les
    /// identifiants des ordres de `pilote-ordre` en cours (leurs renouvellements).
    en_cours: Mutex<EnCours>,
}

/// Voir [`Gestes::en_cours`].
type EnCours = (usize, Option<Instant>, Vec<String>);

/// Ordres de `pilote-ordre` suivis à la fois, et longueur d'un identifiant d'ordre, au plus.
const ORDRES_MAX: usize = 16;
const ORDRE_ID_MAX: usize = 64;

impl Gestes {
    pub fn new(epoch: Arc<AtomicU64>) -> Self {
        Self { epoch, en_cours: Mutex::new((0, None, Vec::new())) }
    }

    fn etat(&self) -> std::sync::MutexGuard<'_, EnCours> {
        self.en_cours.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Requête `geste` (préavis) : SOUS le verrou des saisies, donc après une phrase, un « Fafao »
    /// ou un « Amboary » en train d'écrire, et avant que le geste parte (le client attend la
    /// réponse) : la fin d'un effacement ne peut pas tomber dans le champ où Claude va cliquer.
    /// Verrou tenu au-delà de `attente` : le geste est refusé (l'agent le refait un instant plus
    /// tard) et RIEN ne change : la réécriture en cours, qui relit l'epoch à chaque étape, n'est
    /// pas interrompue pour un geste qui n'a pas lieu.
    /// Renouvellement d'un ordre de `pilote-ordre` déjà en cours (`ordre` : son identifiant, déjà
    /// annoncé sous le verrou) : compté tout de suite, sans le verrou ; il ne peut pas être refusé
    /// pendant qu'une longue phrase s'écrit, ce qui laisserait l'échéance tomber au milieu de
    /// l'ordre. Tout autre préavis (une autre sous-commande, même pendant un geste en cours)
    /// attend le verrou : son geste ne part pas pendant que `deliver` tape.
    pub fn annoncer(&self, verrou: &Mutex<()>, attente: Duration, ordre: Option<&str>) -> std::result::Result<(), String> {
        if ordre.is_some_and(|o| self.prolonger(o)) {
            return Ok(());
        }
        let limite = Instant::now() + attente;
        loop {
            match verrou.try_lock() {
                Ok(_g) => {
                    self.debut(ordre);
                    return Ok(());
                }
                Err(std::sync::TryLockError::Poisoned(p)) => {
                    let _g = p.into_inner();
                    self.debut(ordre);
                    return Ok(());
                }
                Err(std::sync::TryLockError::WouldBlock) if Instant::now() >= limite => {
                    return Err("Sooavoice est en train d'écrire dans le champ ; refais le geste dans un instant".into());
                }
                Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    /// L'ordre `ordre` est-il en cours, échéance pas encore passée ? Alors un préavis de plus est
    /// compté et l'échéance relancée.
    fn prolonger(&self, ordre: &str) -> bool {
        let mut e = self.etat();
        match e.1 {
            Some(t) if Instant::now() < t && e.2.iter().any(|o| o == ordre) => {
                e.0 += 1;
                e.1 = Some(Instant::now() + DUREE_MAX_GESTE);
                self.epoch.fetch_add(1, Ordering::Relaxed);
                true
            }
            _ => false,
        }
    }

    fn debut(&self, ordre: Option<&str>) {
        let mut e = self.etat();
        if let Some(o) = ordre.filter(|o| o.len() <= ORDRE_ID_MAX)
            && e.2.len() < ORDRES_MAX
            && !e.2.iter().any(|x| x == o)
        {
            e.2.push(o.to_string());
        }
        e.0 += 1;
        e.1 = Some(Instant::now() + DUREE_MAX_GESTE);
        self.epoch.fetch_add(1, Ordering::Relaxed);
    }

    /// Requête `geste` avec `fin` : la sous-commande a fini ses gestes.
    pub fn finir(&self) {
        let mut e = self.etat();
        e.0 = e.0.saturating_sub(1);
        if e.0 == 0 {
            e.1 = None;
            e.2.clear();
        }
        self.epoch.fetch_add(1, Ordering::Relaxed);
    }

    /// L'epoch d'un contexte de frappe lu maintenant : pendant un geste, un nouveau à chaque
    /// lecture (deux lectures ne se ressemblent jamais).
    fn epoch_de_contexte(&self) -> u64 {
        let mut e = self.etat();
        if let Some(t) = e.1 {
            if Instant::now() < t {
                return self.epoch.fetch_add(1, Ordering::Relaxed) + 1;
            }
            *e = (0, None, Vec::new());
            self.epoch.fetch_add(1, Ordering::Relaxed);
        }
        self.epoch.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn expirer_maintenant(&self) {
        let mut e = self.etat();
        if e.1.is_some() {
            e.1 = Some(Instant::now());
        }
    }
}

/// Commande « Amboary » (corriger ce que Sooavoice vient de taper) : réglages vus par le thread
/// de sortie.
pub struct CorrectCtx {
    pub matcher: CorrectCommand,
    /// Partagé avec l'App (case du menu).
    pub enabled: Arc<AtomicBool>,
    /// Service de correction (thread `sv-correct`) ; None = indisponible (tests, banc).
    pub service: Option<CorrectHandle>,
    /// Mode « correction auto » (partagé avec l'App).
    pub auto: AutoPartage,
    prev_forced_cut: AtomicBool,
}

/// Mode « correction auto » : réglages et blocage, écrits par l'App, lus par `sv-output`.
#[derive(Clone, Default)]
pub struct AutoPartage {
    /// Mode allumé (`[correcteur] correction_auto`).
    pub actif: Arc<AtomicBool>,
    /// Silence (s) avant la correction (`[correcteur] delai_silence_s`).
    pub delai_s: Arc<AtomicU32>,
    /// Mode pilote ou réunion : jamais de correction auto.
    pub bloque: Arc<AtomicBool>,
}

impl AutoPartage {
    pub fn new(s: &CorrectorSettings) -> Self {
        Self {
            actif: Arc::new(AtomicBool::new(s.correction_auto)),
            delai_s: Arc::new(AtomicU32::new(s.delai_silence_s)),
            bloque: Arc::default(),
        }
    }
}

impl CorrectCtx {
    pub fn new(settings: &CommandSettings, enabled: Arc<AtomicBool>, service: Option<CorrectHandle>, auto: AutoPartage) -> Self {
        Self { matcher: CorrectCommand::from_settings(settings), enabled, service, auto, prev_forced_cut: AtomicBool::new(false) }
    }

    /// Avec les réglages de la configuration, activée, sans service ni mode auto (tests).
    #[cfg(test)]
    pub fn for_tests(settings: &CommandSettings) -> Self {
        Self::new(settings, Arc::new(AtomicBool::new(true)), None, AutoPartage::default())
    }

    /// La correction auto peut tourner : mode allumé, hors pilote et réunion, service présent.
    fn auto_possible(&self) -> bool {
        self.auto.actif.load(Ordering::Relaxed)
            && !self.auto.bloque.load(Ordering::Relaxed)
            && !crate::vad::pilot_capture()
            && self.service.is_some()
    }

    /// `Correct` si ce segment est « Amboary » prononcé seul entre deux pauses, et si la commande
    /// est activée. À appeler pour CHAQUE segment (suivi des coupes forcées).
    fn command(&self, t: &Transcript) -> Option<Command> {
        let after_cut = self.prev_forced_cut.swap(t.forced_cut, Ordering::Relaxed);
        if t.forced_cut || after_cut {
            return None;
        }
        (self.enabled.load(Ordering::Relaxed) && self.matcher.matches_in(&t.text, t.malagasy)).then_some(Command::Correct)
    }
}

/// Libellés de « Amboary » dans l'historique.
pub const CORRECT_COMMAND_LABEL: &str = "[Amboary]";
pub const CORRECT_UNDO_LABEL: &str = "[Amboary annulé]";
/// Longueur maximale de chaque côté de l'écart montré dans la bulle.
const ECART_MAX_CHARS: usize = 60;

/// Correction lancée : son jeton d'annulation, et « la réponse est traitée ».
struct Lancee {
    annulation: Annulation,
    fini: Arc<AtomicBool>,
}

/// « Amboary » reconnu : la correction est demandée tout de suite.
fn correction_demandee(t: &Transcript, ctx: &OutputCtx) {
    let _ = lancer_correction(ctx, t.segment_id, t.backend, false);
}

/// Capture, sous le verrou du tampon, ce que Sooavoice a tapé dans ce champ depuis la dernière
/// correction (et depuis la dernière frappe ou le dernier clic de l'utilisateur), l'envoie au
/// service (thread `sv-correct`, hors `INPUT_LOCK` : la dictée continue), qui garde au plus les 3
/// dernières phrases. La réponse est écrite par [`Ecrivain::ecrire`]. « Amboary » (`auto` faux) :
/// une bulle le confirme tout de suite. Mode auto : rien n'est dit tant que rien n'est corrigé.
/// None si rien n'a été demandé.
fn lancer_correction(ctx: &OutputCtx, segment: u64, backend: BackendKind, auto: bool) -> Option<Lancee> {
    let nom = if auto { "correction auto" } else { "commande « Amboary »" };
    let (Some(service), Some(cc)) = (ctx.correct.as_ref().and_then(|c| c.service.as_ref()), ctx.clean.as_ref()) else {
        info!(segment, "{nom} : correcteur indisponible");
        return None;
    };
    let fg = foreground::foreground_window();
    let hwnd = fg.as_ref().map_or(0, |w| w.hwnd);
    if ctx.only_into.is_some_and(|h| h != hwnd) {
        return None;
    }
    let focus = fg.as_ref().map(foreground::target_details).map_or(0, |d| d.focus);
    let tctx = cc.context(hwnd, focus);
    let notify = |text: &str, kind| {
        if !auto {
            ctx.events.send(AppEvent::Notify { text: text.into(), kind });
        }
    };
    // Curseur Synergy sur une autre machine : la correction n'existe pas pour le relais, et les
    // frappes partiraient dans la fenêtre Windows restée au premier plan (comme « Fafao » : refus).
    if let Some(reecriture::Refus::EcranDistant(ecran)) = reecriture::bloque(false, false, &synergy::active_screen().screen) {
        info!(segment, ecran = %ecran, "{nom} : curseur sur un autre écran, rien corrigé");
        notify(&format!("« Amboary » : curseur sur l'écran {ecran}, rien corrigé."), ToastKind::Info);
        return None;
    }
    // Wayland : jamais possible. Le dire, plutôt que « rien de nouveau ».
    #[cfg(target_os = "linux")]
    if let Err(r) = cc.effacement_permis() {
        info!(segment, "{nom} : {}", r.describe());
        notify(&format!("« Amboary » : {}, rien corrigé.", r.describe()), ToastKind::Info);
        return None;
    }
    // Sans suivi des frappes, impossible de savoir si le curseur a bougé : rien.
    let capture = if cc.effacement_permis().is_ok() && userinput::active() {
        let b = cc.buffer();
        b.a_corriger(&tctx).map(|(debut, reste)| {
            (b.text_in(&tctx).unwrap_or_default().to_string(), debut, reste.to_string(), b.segments_depuis(debut))
        })
    } else {
        None
    };
    let Some((attendu, debut, texte, segments)) = capture else {
        if auto {
            debug!(segment, "{nom} : rien de nouveau à corriger dans ce champ");
        } else {
            info!(segment, "{nom} : rien de nouveau à corriger dans ce champ");
        }
        notify("« Amboary » : rien de nouveau à corriger ici.", ToastKind::Info);
        return None;
    };
    // Champ de mot de passe : texte masqué, jamais réécrit ni montré dans une bulle. Il ne sera
    // plus repris. Nature illisible : rien non plus, mais rien de marqué.
    match champ_mot_de_passe(focus) {
        NatureChamp::Ordinaire => {}
        NatureChamp::MotDePasse => {
            cc.buffer().marquer_corrige(usize::MAX, &tctx);
            info!(segment, "{nom} : champ de mot de passe, rien corrigé");
            notify("« Amboary » : champ de mot de passe, rien corrigé.", ToastKind::Info);
            return None;
        }
        NatureChamp::Inconnue => {
            info!(segment, "{nom} : nature du champ illisible (UI Automation), rien corrigé");
            notify(
                "« Amboary » : le champ ne se laisse pas lire (application qui ne répond pas, ou lancée en administrateur), rien corrigé.",
                ToastKind::Info,
            );
            return None;
        }
    }
    // Emojis, accents décomposés : le nombre de Retour arrière serait incertain.
    if erase::composed_risk(&texte) {
        cc.buffer().marquer_corrige(usize::MAX, &tctx);
        info!(segment, "{nom} : caractères composés, pas de correction");
        notify("« Amboary » : emojis ou caractères composés, texte laissé tel quel.", ToastKind::Info);
        return None;
    }
    info!(segment, segments, chars = texte.chars().count(), "{nom} : correction demandée");
    notify("« Amboary » : correction…", ToastKind::Info);
    let ecrivain = Ecrivain {
        clean: cc.clone(),
        injection: ctx.injection.clone(),
        history: ctx.history.clone(),
        events: ctx.events.clone(),
        only_into: ctx.only_into,
        backend,
        auto,
        pilot: ctx.pilot.clone(),
    };
    let jeton: Arc<std::sync::OnceLock<Annulation>> = Arc::default();
    let fini = Arc::new(AtomicBool::new(false));
    let (j, f) = (jeton.clone(), fini.clone());
    // Fragment au milieu d'une phrase : le modèle le juge seul, il n'y met pas de majuscule.
    let suite = crate::correct::continue_une_phrase(&attendu[..debut]);
    let a = service.corriger(texte, suite, Some(tctx), move |r| {
        ecrivain.ecrire(r, attendu, debut, &|| j.get().is_some_and(Annulation::est_annulee), segment);
        f.store(true, Ordering::SeqCst);
    });
    let _ = jeton.set(a.clone());
    Some(Lancee { annulation: a, fini })
}

/// Mode « correction auto » sur le thread `sv-output` : la minuterie de silence
/// ([`correction_auto::Minuterie`]) et la correction qu'elle a lancée.
#[derive(Default)]
struct AutoCorrection {
    minuterie: Minuterie,
    lancee: Option<Lancee>,
    /// Dernière phrase tapée (journal, historique).
    derniere: Option<(u64, BackendKind)>,
}

impl AutoCorrection {
    /// L'état du monde : frappes et clics, paroles.
    fn observer() -> Observation {
        Observation {
            saisie: userinput::strict_seq(),
            parole: crate::vad::last_dictation_onset(),
            parle: crate::vad::user_speaking(),
        }
    }

    /// Après chaque phrase : une phrase tapée arme la minuterie (et prépare le modèle), toute
    /// autre la désarme.
    fn apres_phrase(&mut self, t: &Transcript, envoye: &str, ctx: &OutputCtx) {
        let Some(cc) = ctx.correct.as_ref().filter(|c| c.auto_possible()) else {
            return;
        };
        // Dictée en malgache : jamais de correction auto (le correcteur est français).
        if envoye.is_empty() || t.pilot || t.meeting || t.malagasy {
            self.minuterie.autre_phrase();
            return;
        }
        self.minuterie.phrase_tapee(Instant::now(), Self::observer());
        self.derniere = Some((t.segment_id, t.backend));
        if let Some(s) = cc.service.as_ref() {
            s.prechauffer();
        }
    }

    /// Un tic : lance ou annule la correction. Renvoie l'attente avant le prochain tic (None :
    /// attendre la prochaine phrase).
    fn tic(&mut self, ctx: &OutputCtx) -> Option<Duration> {
        let cc = ctx.correct.as_ref()?;
        if self.lancee.as_ref().is_some_and(|l| l.fini.load(Ordering::SeqCst)) {
            self.lancee = None;
            self.minuterie.terminee();
        }
        // Tâche du pilote en cours (lancée à sa touche, hors mode pilote) : rien n'est tapé.
        if !cc.auto_possible() || ctx.pilot.as_ref().is_some_and(PilotHandle::task_active) {
            if self.minuterie.couper() {
                self.annuler("mode coupé ou bloqué");
            }
            return None;
        }
        let delai = correction_auto::delai(cc.auto.delai_s.load(Ordering::Relaxed));
        match self.minuterie.tic(Instant::now(), Self::observer(), delai) {
            AutoAction::Attendre(d) => d,
            AutoAction::Lancer => {
                let (segment, backend) = self.derniere.unwrap_or((0, BackendKind::Gpu));
                // Comme « Amboary » (appelé depuis `deliver`) : capture sous `INPUT_LOCK`.
                self.lancee = {
                    let _guard = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                    lancer_correction(ctx, segment, backend, true)
                };
                if self.lancee.is_none() {
                    self.minuterie.terminee();
                    return None;
                }
                Some(correction_auto::SONDE)
            }
            AutoAction::Annuler => {
                self.annuler("parole, frappe ou clic");
                None
            }
        }
    }

    fn annuler(&mut self, pourquoi: &str) {
        if let Some(l) = self.lancee.take() {
            l.annulation.annuler();
            info!(motif = pourquoi, "correction auto : abandonnée");
        }
    }
}

/// Nature du champ qui a le focus, pour la correction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NatureChamp {
    Ordinaire,
    /// Texte masqué : jamais corrigé, plus jamais repris.
    MotDePasse,
    /// UI Automation n'a pas pu dire si c'est un mot de passe (application qui ne répond pas,
    /// fenêtre d'un processus élevé) : rien n'est corrigé, mais rien n'est marqué (ce n'est pas un
    /// mot de passe connu, une correction plus tard reste possible).
    Inconnue,
}

/// `masquee` : contrôle d'édition Win32 au style `ES_PASSWORD` ; `uia` : `IsPassword` selon UI
/// Automation (None : lecture impossible).
fn nature_champ(masquee: bool, uia: Option<bool>) -> NatureChamp {
    match (masquee, uia) {
        (true, _) | (_, Some(true)) => NatureChamp::MotDePasse,
        (false, Some(false)) => NatureChamp::Ordinaire,
        (false, None) => NatureChamp::Inconnue,
    }
}

/// Champ de mot de passe : le contrôle qui a le focus est un contrôle d'édition Win32 au style
/// `ES_PASSWORD`, ou UI Automation dit de l'élément qui a le focus qu'il est un mot de passe
/// (navigateurs, applications modernes). Lecture impossible : nature inconnue, pas corrigé non
/// plus (comme le pilote, `pilot/outils/ui.rs`), mais annoncé comme tel.
fn champ_mot_de_passe(focus: isize) -> NatureChamp {
    nature_champ(false, crate::sys::champ::mot_de_passe(focus))
}

/// Le clavier réel de la réécriture : la fenêtre relevée au moment d'écrire.
struct ClavierReel<'a> {
    cc: &'a CleanCtx,
    injection: &'a InjectionSettings,
    cible: Option<WindowInfo>,
    details: foreground::TargetDetails,
    /// Une frappe interrompue a laissé son reste au presse-papiers (`inject::leave_in_clipboard`) :
    /// la copie de l'utilisateur est remplacée.
    presse_papiers: bool,
}

impl reecriture::Clavier for ClavierReel<'_> {
    fn contexte(&self) -> TypingContext {
        let fg = foreground::foreground_window();
        let focus = fg.as_ref().map(foreground::target_details).map_or(0, |d| d.focus);
        self.cc.context(fg.as_ref().map_or(0, |w| w.hwnd), focus)
    }

    fn modificateurs_relaches(&mut self) -> bool {
        foreground::wait_modifiers_released(Duration::from_millis(self.injection.modifier_wait_ms as u64))
    }

    fn effacer(&mut self, n: usize) -> Result<(), (usize, NotTypedReason)> {
        self.cc.effacement_permis().map_err(|r| (0, r))?;
        let hwnd = self.cible.as_ref().map_or(0, |w| w.hwnd);
        inject::send_backspaces(n, false, hwnd, self.injection)
    }

    fn taper(&mut self, texte: &str) -> Result<(), (usize, NotTypedReason)> {
        let Some(w) = self.cible.as_ref() else {
            return Err((0, NotTypedReason::NoWindow));
        };
        match inject::inject_into(texte, self.injection, w, &self.details) {
            o if o.delivered() => Ok(()),
            InjectOutcome::NotTyped(n) => {
                self.presse_papiers |= n.in_clipboard;
                Err((n.typed_chars, n.reason))
            }
            _ => Err((0, NotTypedReason::NoWindow)),
        }
    }

    fn lire_champ(&mut self, n: usize) -> Option<reecriture::Champ> {
        crate::sys::champ::lire(n)
    }

    /// L'application traite les frappes à son rythme : relu jusqu'à ce que le champ soit conforme,
    /// pendant 1 s au plus (une application lente n'est pas prise pour une application qui a
    /// changé le texte). Arrêté dès que l'utilisateur tape ou clique.
    fn relire(&mut self, attendu: &str) -> reecriture::Relecture {
        let n = attendu.chars().count() + 2;
        let debut = Instant::now();
        let avant = reecriture::Clavier::contexte(self);
        let mut r = reecriture::relecture(crate::sys::champ::lire(n).as_ref(), attendu);
        while r != reecriture::Relecture::Conforme
            && debut.elapsed() < Duration::from_millis(1000)
            && reecriture::Clavier::contexte(self) == avant
        {
            std::thread::sleep(Duration::from_millis(80));
            r = reecriture::relecture(crate::sys::champ::lire(n).as_ref(), attendu);
        }
        r
    }
}

/// Le clavier de la frappe en direct : frappe sans presse-papiers, terminal jamais relu (UI
/// Automation y donne l'écran entier, pas la ligne de saisie).
struct ClavierDirect<'a> {
    reel: ClavierReel<'a>,
    terminal: bool,
}

impl<'a> ClavierDirect<'a> {
    fn nouveau(cc: &'a CleanCtx, injection: &'a InjectionSettings, cible: WindowInfo, details: foreground::TargetDetails) -> Self {
        let terminal = foreground::is_terminal(&cible.process_name, &details.class);
        Self { reel: ClavierReel { cc, injection, cible: Some(cible), details, presse_papiers: false }, terminal }
    }
}

impl reecriture::Clavier for ClavierDirect<'_> {
    fn contexte(&self) -> TypingContext {
        self.reel.contexte()
    }
    fn modificateurs_relaches(&mut self) -> bool {
        self.reel.modificateurs_relaches()
    }
    fn effacer(&mut self, n: usize) -> Result<(), (usize, NotTypedReason)> {
        self.reel.effacer(n)
    }
    fn taper(&mut self, texte: &str) -> Result<(), (usize, NotTypedReason)> {
        inject::taper_provisoire(texte, self.reel.injection, self.reel.cible.as_ref().map_or(0, |w| w.hwnd))
    }
    fn lire_champ(&mut self, n: usize) -> Option<reecriture::Champ> {
        if self.terminal { None } else { crate::sys::champ::lire(n) }
    }
}

/// Écriture d'une correction (thread `sv-correct`) et de son annulation (thread `sv-annuler`).
#[derive(Clone)]
struct Ecrivain {
    clean: Arc<CleanCtx>,
    injection: InjectionSettings,
    history: Option<Arc<History>>,
    events: EventSink,
    only_into: Option<isize>,
    backend: BackendKind,
    /// Lancée par le mode auto : bulle seulement quand le texte a été touché.
    auto: bool,
    /// Rien n'est écrit pendant une tâche du pilote (comme la dictée, `deliver`).
    pilot: Option<PilotHandle>,
}

/// Libellé de la correction auto dans l'historique.
pub const CORRECT_AUTO_LABEL: &str = "[Correction auto]";

impl Ecrivain {
    fn notify(&self, text: String, kind: ToastKind) {
        self.events.send(AppEvent::Notify { text, kind });
    }

    /// Début des bulles : « « Amboary » » ou « Correction auto ».
    fn nom(&self) -> &'static str {
        if self.auto { "Correction auto" } else { "« Amboary »" }
    }

    fn label(&self) -> &'static str {
        if self.auto { CORRECT_AUTO_LABEL } else { CORRECT_COMMAND_LABEL }
    }

    fn historique(&self, app: String, text: String, delivered: bool, latency_ms: u32) {
        if let Some(h) = &self.history {
            let entry = HistoryEntry {
                at: chrono::Local::now(),
                app,
                text,
                delivered,
                in_clipboard: false,
                latency_ms,
                backend: self.backend,
                dest: None,
            };
            if let Err(e) = h.append(&entry) {
                warn!("historique : {e:#}");
            }
        }
    }

    /// Sous `INPUT_LOCK` : annulation (relue une fois le verrou obtenu : une phrase ou un ordre du
    /// pilote a pu passer pendant l'attente), tâche du pilote, garde-fous de la dictée, puis
    /// réécriture sous le verrou du tampon ; la jonction de la phrase suivante (`*last` de
    /// `sv-output`) suit. Renvoie aussi l'application cible (historique) et « le presse-papiers a
    /// été remplacé ».
    fn appliquer(&self, d: &Demande, ecrit: bool, annulee: &dyn Fn() -> bool) -> (reecriture::Resultat, String, bool) {
        let _guard = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // L'écran Synergy a pu changer pendant le calcul : relu ici.
        let ecran = synergy::active_screen().screen;
        if let Some(refus) = reecriture::bloque(annulee(), self.pilot.as_ref().is_some_and(PilotHandle::task_active), &ecran) {
            return (reecriture::Resultat::Refuse(refus), String::new(), false);
        }
        let fg = foreground::foreground_window();
        let details = fg.as_ref().map(foreground::target_details);
        let app = fg.as_ref().map(|w| w.process_name.clone()).unwrap_or_default();
        let hwnd = fg.as_ref().map_or(0, |w| w.hwnd);
        if self.only_into.is_some_and(|h| h != hwnd) {
            return (reecriture::Resultat::NonEcrit(NotTypedReason::TestWindowLost), app, false);
        }
        if ecrit && let Err(r) = inject::erase_guards(fg.as_ref(), details.as_ref(), &self.injection) {
            return (reecriture::Resultat::NonEcrit(r), app, false);
        }
        // Champ de mot de passe (le focus a pu changer de champ dans la même fenêtre) : jamais
        // réécrit, plus jamais repris.
        if ecrit {
            match champ_mot_de_passe(details.as_ref().map_or(0, |x| x.focus)) {
                NatureChamp::Ordinaire => {}
                NatureChamp::MotDePasse => {
                    self.clean.buffer().marquer_corrige(usize::MAX, &d.ctx);
                    return (reecriture::Resultat::Refuse(reecriture::Refus::MotDePasse), app, false);
                }
                NatureChamp::Inconnue => {
                    return (reecriture::Resultat::Refuse(reecriture::Refus::NatureInconnue), app, false);
                }
            }
        }
        let mut clavier = ClavierReel {
            cc: &self.clean,
            injection: &self.injection,
            cible: fg,
            details: details.unwrap_or_default(),
            presse_papiers: false,
        };
        let mut buf = self.clean.buffer();
        let res = reecriture::reecrire(&mut clavier, &mut buf, d);
        match &res {
            reecriture::Resultat::Reecrit { suivi: true, .. } | reecriture::Resultat::Restaure(_) => {
                self.clean.set_last(buf.last_injection(d.ctx, Instant::now(), userinput::seq()));
            }
            reecriture::Resultat::Reecrit { suivi: false, .. } | reecriture::Resultat::Perdu { .. } | reecriture::Resultat::Different { .. } => {
                self.clean.set_last(None)
            }
            _ => {}
        }
        (res, app, clavier.presse_papiers)
    }

    /// Réponse du service : écrit la correction si rien n'a changé depuis la demande, sinon rien
    /// (et le dit). Une bulle montre l'écart avec « Annuler ».
    /// `annulee` : le jeton de la requête (relu sous `INPUT_LOCK`).
    fn ecrire(&self, r: Reponse, attendu: String, debut: usize, annulee: &dyn Fn() -> bool, segment: u64) {
        let latency_ms = r.duree.as_millis().min(u32::MAX as u128) as u32;
        if r.annulee || annulee() {
            info!(segment, requete = r.id, auto = self.auto, "commande « Amboary » : correction abandonnée (le texte a changé)");
            if !self.auto {
                self.notify("« Amboary » : correction abandonnée, le texte a changé.".into(), ToastKind::Info);
            }
            return;
        }
        let Some(ctx) = r.contexte else { return };
        // Phrases que le modèle n'a pas jugées (délai, erreur, modèle absent) : jamais marquées
        // « corrigé », et la bulle le dit.
        let (non_jugees, non_jugee) = non_jugees(&r);
        let d = Demande {
            ctx,
            attendu,
            debut: debut + r.debut,
            source: r.source.clone(),
            nouveau: r.texte.clone(),
            non_jugee,
            relecture_exigee: self.auto,
        };
        let (res, app, presse_papiers) = self.appliquer(&d, r.change(), annulee);
        let editions: usize = r.phrases.iter().map(|p| p.editions.len()).sum();
        info!(
            segment,
            requete = r.id,
            editions,
            refusees = r.refus(),
            non_jugees,
            ms = latency_ms,
            resultat = %resultat_label(&res),
            auto = self.auto,
            "commande « Amboary » (corriger)"
        );
        let sans_modele = sans_modele(&r.moteur, non_jugees, r.phrases.iter().filter(|p| !p.source.trim().is_empty()).count());
        use reecriture::Resultat as R;
        match res {
            R::Reecrit { garde, avant, apres, suivi, relu, .. } => {
                let ecart = reecriture::resume(&r.source, &r.texte, ECART_MAX_CHARS);
                self.historique(
                    app,
                    format!("{} « {} » → « {} »", self.label(), r.source.trim(), r.texte.trim()),
                    true,
                    latency_ms,
                );
                // « Corrigé » seulement si le modèle a tout jugé et que le champ relu montre le
                // texte attendu ; sinon la bulle le dit.
                let text = match (&sans_modele, relu) {
                    (None, true) => format!("Corrigé : {ecart}"),
                    (None, false) => format!("Corrigé, champ non relu (vérifiez) : {ecart}"),
                    (Some(pourquoi), true) => format!("Correction simple seulement ({pourquoi}) : {ecart}"),
                    (Some(pourquoi), false) => format!("Correction simple seulement ({pourquoi}), champ non relu (vérifiez) : {ecart}"),
                };
                if suivi {
                    let annul = reecriture::annulation(&d, garde, &avant, &apres);
                    let moi = self.clone();
                    let fait = Arc::new(AtomicBool::new(false));
                    let run = Arc::new(move || {
                        if fait.swap(true, Ordering::SeqCst) {
                            return;
                        }
                        let (moi, annul) = (moi.clone(), annul.clone());
                        let r = std::thread::Builder::new().name("sv-annuler".into()).spawn(move || moi.annuler(&annul));
                        if let Err(e) = r {
                            warn!("thread sv-annuler : {e}");
                        }
                    });
                    self.events.send(AppEvent::NotifyAction {
                        text,
                        kind: ToastKind::Info,
                        action: ToastAction { label: "Annuler".into(), run },
                    });
                } else {
                    self.notify(text, ToastKind::Info);
                }
            }
            // Mode auto : rien n'est dit ni gardé quand rien ne change (chaque pause en ferait une
            // ligne).
            R::Inchange if self.auto => {}
            R::Inchange => {
                let refus = match r.refus() {
                    0 => String::new(),
                    1 => " (une proposition refusée par le gardien)".into(),
                    n => format!(" ({n} propositions refusées par le gardien)"),
                };
                match &sans_modele {
                    None => {
                        self.historique(app, format!("{CORRECT_COMMAND_LABEL} rien à corriger"), true, latency_ms);
                        self.notify(format!("« Amboary » : rien à corriger{refus}."), ToastKind::Info);
                    }
                    // Pas un « rien à corriger » : le modèle n'a pas vu ces phrases, elles restent
                    // à corriger (marque non posée).
                    Some(pourquoi) => {
                        self.historique(app, format!("{CORRECT_COMMAND_LABEL} non vérifié ({pourquoi})"), true, latency_ms);
                        self.notify(format!("« Amboary » : rien de vérifié, {pourquoi}{refus}."), ToastKind::Info);
                    }
                }
            }
            res => self.echec(&res, app, latency_ms, "rien corrigé", false, presse_papiers),
        }
    }

    /// « Annuler » : retape l'original par le même mécanisme, tant que rien n'a changé.
    fn annuler(&self, d: &Demande) {
        let (res, app, presse_papiers) = self.appliquer(d, true, &|| false);
        info!(resultat = %resultat_label(&res), "commande « Amboary » : annulation");
        match res {
            reecriture::Resultat::Reecrit { .. } => {
                self.historique(
                    app,
                    format!("{CORRECT_UNDO_LABEL} « {} » → « {} »", d.source.trim(), d.nouveau.trim()),
                    true,
                    0,
                );
                self.notify("Correction annulée : texte d'origine rétabli.".into(), ToastKind::Info);
            }
            reecriture::Resultat::Inchange => {}
            res => self.echec(&res, app, 0, "annulation impossible", true, presse_papiers),
        }
    }

    /// Bulle et historique d'une réécriture non faite ou interrompue.
    /// `demande` : l'utilisateur a cliqué (« Annuler ») : il a une réponse, même en mode auto.
    /// `presse_papiers` : une frappe interrompue y a laissé son reste (copie de l'utilisateur
    /// remplacée), ce que la bulle dit.
    fn echec(&self, res: &reecriture::Resultat, app: String, latency_ms: u32, quoi: &str, demande: bool, presse_papiers: bool) {
        use reecriture::{Refus, Resultat as R};
        // Mode auto : un refus ou un champ protégé ne se dit pas (rien n'a été touché) ; seule une
        // réécriture interrompue se dit, comme pour « Amboary ».
        if self.auto && !demande && matches!(res, R::Refuse(_) | R::NonEcrit(_)) {
            return;
        }
        let nom = self.nom();
        let (text, kind) = match res {
            R::Refuse(Refus::ContexteChange) => (format!("{nom} : {quoi}, le curseur a pu bouger (frappe, clic ou autre fenêtre)."), ToastKind::Info),
            R::Refuse(Refus::TexteChange | Refus::Incoherente | Refus::Annulee) => (format!("{nom} : {quoi}, le texte a changé entre-temps."), ToastKind::Info),
            R::Refuse(Refus::TachePilote) => (format!("{nom} : {quoi}, tâche du pilote en cours."), ToastKind::Info),
            R::Refuse(Refus::Composes) => (format!("{nom} : {quoi}, emojis ou caractères composés."), ToastKind::Info),
            R::Refuse(Refus::EcranDistant(ecran)) => (format!("{nom} : {quoi}, curseur sur l'écran {ecran}."), ToastKind::Info),
            R::Refuse(Refus::MotDePasse) => (format!("{nom} : {quoi}, champ de mot de passe."), ToastKind::Info),
            R::Refuse(Refus::NatureInconnue) => (
                format!("{nom} : {quoi}, le champ ne se laisse pas lire (application qui ne répond pas, ou lancée en administrateur)."),
                ToastKind::Info,
            ),
            R::Refuse(Refus::ChampDifferent) => (
                format!("{nom} : {quoi}, le champ ne finit pas par ce que Sooavoice a tapé (complétion, sélection ou mise en forme de l'application)."),
                ToastKind::Info,
            ),
            R::Refuse(Refus::ChampIllisible) => (format!("{nom} : {quoi}, le champ ne se relit pas."), ToastKind::Info),
            R::Refuse(Refus::PositionIncertaine) => (
                format!("{nom} : {quoi}, le champ contient le texte mais le curseur n'est peut-être pas juste après (complétion ou texte qui suit) : rien n'est effacé."),
                ToastKind::Info,
            ),
            R::Different { original } => {
                let copie = crate::win::clipboard::set_text_private(original).is_ok();
                let fin = if copie { format!(" La fin d'origine est dans le presse-papiers ({}), à la place de votre copie.", textes::COLLER) } else { String::new() };
                (format!("{nom} : correction tapée, mais le champ ne montre pas le texte attendu (l'application l'a modifié ?) : vérifiez le texte.{fin}"), ToastKind::Warning)
            }
            R::NonEcrit(r) => (format!("{nom} : {quoi}, {}.", r.describe()), ToastKind::Warning),
            R::Restaure(r) => (texte_restaure(nom, quoi, r, presse_papiers), ToastKind::Warning),
            R::Perdu { original, raison } => {
                let copie = crate::win::clipboard::set_text_private(original).is_ok();
                let fin = if copie { format!(" La fin d'origine est dans le presse-papiers ({}).", textes::COLLER) } else { String::new() };
                (format!("{nom} : réécriture interrompue ({}), vérifiez le texte.{fin}", raison.describe()), ToastKind::Warning)
            }
            R::Reecrit { .. } | R::Inchange => return,
        };
        let interrompu = matches!(res, R::Perdu { .. } | R::Restaure(_) | R::Different { .. });
        if interrompu || matches!(res, R::NonEcrit(_)) {
            self.historique(app, format!("{} {quoi} : {}", self.label(), resultat_label(res)), false, latency_ms);
        }
        self.notify(text, kind);
    }
}

/// Phrases que le modèle n'a pas jugées (délai dépassé, erreur, modèle absent ; phrases vides
/// exclues) : leur nombre, et le début de la première (octets dans `source`, puis dans `texte`).
fn non_jugees(r: &Reponse) -> (usize, Option<(usize, usize)>) {
    use sooavoice_correcteur::Issue;
    let (mut s, mut n, mut nombre, mut premiere) = (0, 0, 0, None);
    for p in &r.phrases {
        if !p.source.trim().is_empty() && matches!(p.issue, Issue::Erreur(_) | Issue::SansModele) {
            nombre += 1;
            premiere.get_or_insert((s, n));
        }
        s += p.source.len() + p.separateur.len();
        n += p.finale.len() + p.separateur.len();
    }
    (nombre, premiere)
}

/// Pourquoi le modèle n'a pas tout jugé (bulles), ou None s'il a tout jugé. `non_jugees` sur
/// `phrases` (non vides).
fn sans_modele(moteur: &Moteur, non_jugees: usize, phrases: usize) -> Option<String> {
    match moteur {
        Moteur::PasseSeule(raison) => Some(format!("sans modèle : {raison}")),
        Moteur::Modele(_) if non_jugees == 0 => None,
        Moteur::Modele(_) if non_jugees >= phrases => Some("le modèle n'a pas répondu à temps".into()),
        Moteur::Modele(_) if non_jugees == 1 => Some(format!("le modèle n'a pas répondu à temps pour 1 phrase sur {phrases}")),
        Moteur::Modele(_) => Some(format!("le modèle n'a pas répondu à temps pour {non_jugees} phrases sur {phrases}")),
    }
}

/// Bulle d'une frappe interrompue puis défaite (original retapé). Le reste non tapé a pu être
/// laissé au presse-papiers par l'injection : on le dit, la copie de l'utilisateur est perdue.
fn texte_restaure(nom: &str, quoi: &str, raison: &NotTypedReason, presse_papiers: bool) -> String {
    let pp = if presse_papiers {
        " Le presse-papiers contient maintenant un morceau de la correction (votre copie précédente a été remplacée)."
    } else {
        ""
    };
    format!("{nom} : {quoi} ({}), texte d'origine rétabli.{pp}", raison.describe())
}

/// Bulle affichée quand la frappe en direct change d'état.
fn texte_apercu(on: bool, backend: &BackendState, malgache: bool, autre_pc: bool) -> &'static str {
    match (on, backend) {
        (false, _) => "Frappe en direct éteinte.",
        (true, _) if malgache => "Frappe en direct allumée. Elle marche en français seulement, pas en malgache.",
        (true, _) if autre_pc => "Frappe en direct allumée. Elle ne marche pas tant qu'un autre PC est réglé pour transcrire vos phrases.",
        (true, BackendState::CpuFallback { .. } | BackendState::Distant { .. }) => {
            "Frappe en direct allumée. Elle ne marche que quand la carte graphique de ce PC transcrit, ce qui n'est pas le cas en ce moment."
        }
        (true, _) => "Frappe en direct allumée : vos mots s'écrivent pendant que vous parlez.",
    }
}

/// Audio de la dictée, relié à la frappe en direct.
fn ouvrir_audio(
    vad_path: PathBuf,
    cfg: &Config,
    segments: Sender<SpeechSegment>,
    sink: EventSink,
    apercu: &Apercu,
) -> Result<AudioHandle> {
    let opts = audio::AudioOptions { apercu: Some(apercu.clone()), ..Default::default() };
    AudioHandle::spawn_with(vad_path, cfg.vad.clone(), segments, sink, None, opts)
}

/// Fin des bulles d'un raccourci refusé. Sans la grande fenêtre, le dialogue « Raccourcis » ne règle que
/// ceux de la dictée et de l'ajout d'un mot : les autres (`cle`) restent dans config.toml.
fn ou_changer_le_raccourci(sans_fenetre: bool, cle: &str) -> String {
    if sans_fenetre {
        format!("Choisissez-en un autre dans config.toml ({cle}), puis relancez Sooavoice.")
    } else {
        "Choisissez-en un autre dans Sooavoice : Réglages, Raccourcis clavier.".into()
    }
}

/// Bulle au changement d'état du mode « correction auto ».
fn texte_correction_auto(on: bool, delai_s: u32) -> String {
    if on {
        let s = if delai_s == 1 { "1 seconde".to_string() } else { format!("{delai_s} secondes") };
        format!("Correction automatique allumée : après {s} de silence, Sooavoice corrige ce qu'il vient de taper.")
    } else {
        "Correction automatique éteinte.".into()
    }
}

/// Résumé court d'une réécriture pour le journal (sans texte).
fn resultat_label(r: &reecriture::Resultat) -> String {
    use reecriture::Resultat as R;
    match r {
        R::Reecrit { efface, apres, suivi, .. } => {
            format!("{efface} Retour arrière, {} caractères tapés{}", apres.chars().count(), if *suivi { "" } else { " (saisie pendant)" })
        }
        R::Inchange => "inchangé".into(),
        R::Refuse(f) => format!("refusé : {f:?}"),
        R::NonEcrit(r) => format!("non écrit : {}", r.describe()),
        R::Restaure(r) => format!("frappe interrompue, original retapé : {}", r.describe()),
        R::Perdu { raison, .. } => format!("interrompu : {}", raison.describe()),
        R::Different { .. } => "tapé, champ relu différent".into(),
    }
}

/// Fichier posé à la première demande « sooavoice basculer » : sous Wayland, un raccourci du bureau y est lié.
#[cfg(not(windows))]
const BASCULER_LIE: &str = "raccourci-du-bureau";

/// Un raccourci du bureau est lié à « sooavoice basculer » : plus la peine de le demander à chaque lancement.
#[cfg(not(windows))]
fn raccourci_du_bureau(data_dir: &std::path::Path) -> bool {
    #[cfg(target_os = "linux")]
    let wayland = foreground::sous_wayland();
    #[cfg(not(target_os = "linux"))]
    let wayland = false;
    wayland && data_dir.join(BASCULER_LIE).exists()
}

/// Boucle du thread `sv-output` : se termine quand le moteur ferme son canal.
/// Entre deux phrases, la minuterie du mode « correction auto » est sondée (`AutoCorrection`).
/// Les textes provisoires de la frappe en direct passent après les phrases finales en attente, qui
/// sont toujours celles d'avant.
///
/// `injection` : réglages de saisie partagés avec l'App, relus avant chaque texte (ils changent dans
/// la page Dictée sans relancer l'application).
pub fn output_loop(rx: Receiver<Transcript>, mut ctx: OutputCtx, apercu: Apercu, injection: Arc<Mutex<InjectionSettings>>) {
    let mut last: Option<LastInjection> = None;
    let mut auto = AutoCorrection::default();
    let textes = apercu.textes();
    let relire = |ctx: &mut OutputCtx| ctx.injection.clone_from(&injection.lock().unwrap_or_else(|e| e.into_inner()));
    let livrer = |t: Transcript, ctx: &OutputCtx, last: &mut Option<LastInjection>, auto: &mut AutoCorrection| {
        let envoye = deliver(&t, ctx, last);
        auto.apres_phrase(&t, &envoye, ctx);
    };
    loop {
        let attente = auto.tic(&ctx).map_or_else(crossbeam_channel::never, crossbeam_channel::after);
        crossbeam_channel::select! {
            recv(rx) -> t => match t {
                Ok(t) => {
                    relire(&mut ctx);
                    livrer(t, &ctx, &mut last, &mut auto);
                }
                Err(_) => break,
            },
            recv(textes) -> p => {
                relire(&mut ctx);
                while let Ok(t) = rx.try_recv() {
                    livrer(t, &ctx, &mut last, &mut auto);
                }
                match p {
                    Ok(Provisoire::Texte { phrase, prise, text }) => {
                        taper_en_direct(&ctx, &mut last, phrase, prise, &text, &|| apercu.actif() && apercu.phrase() == phrase);
                    }
                    Ok(Provisoire::Rejetee { debut, fin }) => {
                        let _guard = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                        oublier_autre_phrase(&ctx, debut, fin);
                        retirer_direct(&ctx);
                    }
                    Err(_) => {}
                }
            },
            recv(attente) -> _ => {}
        }
    }
    debug!("sv-output terminé");
}

/// Frappe en direct : tape les mots sûrs de la phrase en cours. Sans effet, et sans message, là où
/// la dictée ne taperait pas ; la phrase finale s'en charge.
pub fn taper_en_direct(
    ctx: &OutputCtx,
    last: &mut Option<LastInjection>,
    phrase: u64,
    prise: Instant,
    texte: &str,
    en_cours: &dyn Fn() -> bool,
) {
    let Some(cc) = ctx.clean.as_ref() else { return };
    // Ce texte se reprend en effaçant.
    if cc.effacement_permis().is_err() {
        return;
    }
    // Saisie en cours ailleurs (correction, pilote) : ce texte est sauté, le suivant le remplacera.
    let Ok(_guard) = INPUT_LOCK.try_lock() else { return };
    if !en_cours() || !userinput::active() {
        return;
    }
    if ctx.pilot.as_ref().is_some_and(|p| p.task_active() || p.accord_ouvert_avant(Instant::now())) {
        return;
    }
    if route(&synergy::active_screen().screen, ctx.relays.as_deref()) != Route::Local {
        return;
    }
    let Some(fg) = foreground::foreground_window() else { return };
    let details = foreground::target_details(&fg);
    if ctx.only_into.is_some_and(|h| h != fg.hwnd) || !inject::provisoire_possible(&ctx.injection, &fg, &details) {
        return;
    }
    let mut direct = cc.direct();
    let commence = direct.as_ref().is_some_and(|e| e.phrase == phrase);
    let Some(sur) = en_direct::mots_surs(texte, commence) else { return };
    if !commence {
        // « Amboary » a réécrit la fin du texte depuis la dernière phrase : la jonction suit.
        if let Some(l) = cc.take_last() {
            *last = l;
        }
        annuler_corrections(ctx);
        let prev = last.as_ref().filter(|l| l.hwnd == fg.hwnd && l.focus == details.focus && l.input_seq == userinput::seq());
        *direct = Some(EnDirect::nouveau(phrase, cc.context(fg.hwnd, details.focus), prev.cloned(), prise));
        direct.as_mut().unwrap().clics = userinput::clics();
    }
    let Some(e) = direct.as_mut() else { return };
    let cible = joindre(ctx, sur, e.prev.as_ref(), fg.hwnd, e.debut, false);
    e.avancer(&mut ClavierDirect::nouveau(cc, &ctx.injection, fg, details), &mut cc.buffer(), &cible);
}

/// Frappe en direct d'une autre phrase que celle dite de `debut` à `fin`, jamais conclue (erreur de
/// transcription, session verrouillée) : elle reste comme elle est dans le champ.
fn oublier_autre_phrase(ctx: &OutputCtx, debut: Instant, fin: Instant) {
    if let Some(cc) = ctx.clean.as_ref() {
        cc.direct().take_if(|e| !e.est(debut, fin));
    }
}

/// Retire ce que la frappe en direct a tapé pour la phrase en cours. Faux : c'est resté dans le
/// champ (l'utilisateur a tapé, cliqué ou changé de fenêtre). À appeler sous `INPUT_LOCK`.
fn retirer_direct(ctx: &OutputCtx) -> bool {
    let Some(cc) = ctx.clean.as_ref() else { return true };
    let Some(mut e) = cc.direct().take() else { return true };
    let Some(fg) = foreground::foreground_window() else { return e.tape.is_empty() };
    let details = foreground::target_details(&fg);
    if ctx.only_into.is_some_and(|h| h != fg.hwnd) {
        return e.tape.is_empty();
    }
    e.retirer(&mut ClavierDirect::nouveau(cc, &ctx.injection, fg, details), &mut cc.buffer())
}

/// Comme [`retirer_direct`], avant une commande vocale : faux, et une bulle, si le texte est resté
/// (la commande agirait sur un champ qui n'est pas celui que l'utilisateur croit).
fn place_a_la_commande(ctx: &OutputCtx) -> bool {
    let fait = retirer_direct(ctx);
    if !fait {
        ctx.events.send(AppEvent::Notify {
            text: "Commande non exécutée : elle a été écrite dans le texte et n'a pas pu en être retirée.".into(),
            kind: ToastKind::Warning,
        });
    }
    fait
}

/// Jonction d'une phrase avec la précédente (espace, casse).
fn joindre(ctx: &OutputCtx, texte: &str, prev: Option<&LastInjection>, hwnd: isize, quand: Instant, malgache: bool) -> String {
    let mots = ctx.vocab.lock().map(|v| v.words.clone()).unwrap_or_default();
    // Casse « intelligente » : règle française, coupée pour une phrase en malgache (contrat, D3).
    let smart = !malgache && ctx.injection.continuation_case.eq_ignore_ascii_case("smart");
    vocab::join_with_previous(texte, prev, hwnd, quand, Duration::from_secs(ctx.injection.join_window_s as u64), smart, &mots)
}

/// Début de la parole d'une phrase : sa fin réelle moins la durée de son son.
fn debut_parole(t: &Transcript) -> Instant {
    t.speech_end_at.checked_sub(Duration::from_millis(u64::from(t.audio_ms))).unwrap_or(t.speech_end_at)
}

/// Tape une phrase dans la fenêtre au premier plan À CET INSTANT, l'inscrit dans l'historique et
/// prévient l'App. Renvoie le texte réellement envoyé (avec l'espace de jonction).
pub fn deliver(t: &Transcript, ctx: &OutputCtx, last: &mut Option<LastInjection>) -> String {
    // Mode réunion : jamais tapé ni mis dans l'historique, affiché dans la fenêtre réunion.
    if t.meeting {
        ctx.events.send(AppEvent::MeetingLive(t.clone()));
        return String::new();
    }
    let _guard = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // « Amboary » a réécrit la fin du texte depuis la dernière phrase : la jonction suit.
    if let Some(l) = ctx.clean.as_ref().and_then(|cc| cc.take_last()) {
        *last = l;
    }
    // Session verrouillée pendant la transcription : rien n'est tapé ni gardé.
    if crate::vad::is_discarded(t.segment_id) {
        debug!(segment = t.segment_id, "phrase annulée (session verrouillée)");
        return String::new();
    }
    oublier_autre_phrase(ctx, t.speech_start_at, t.detected_at);
    // Mode pilote (marqué au début de la parole) : un ordre, JAMAIS tapé. Il abandonne une
    // correction en cours et invalide le tampon : l'ordre (Ctrl+V, Ctrl+Z, Entrée…) changera le
    // champ par des frappes injectées, que ni le contexte ni le tampon ne voient.
    if t.pilot {
        ordre_du_pilote(ctx);
        match ctx.pilot.as_ref() {
            Some(p) => p.utterance(Utterance {
                segment_id: t.segment_id,
                text: t.text.clone(),
                detected_at: t.detected_at,
                backend: t.backend,
                forced_cut: t.forced_cut,
                ptt: t.ptt,
                origine: Origine::Micro,
                speech_end_at: t.speech_end_at,
                transcribed_at: t.transcribed_at,
                audio_ms: t.audio_ms,
                inference_ms: t.inference_ms,
            }),
            None => debug!(segment = t.segment_id, "ordre du pilote ignoré (pilote indisponible)"),
        }
        return String::new();
    }
    // Accord vocal en attente hors du mode pilote : un oui ou un non dit seul va au pilote, jamais
    // tapé dans la fenêtre active (le pilote n'accepte le oui que touche maintenue). Seulement si
    // sa parole a commencé après l'ouverture de l'accord : un mot dicté juste avant reste de la
    // dictée (il n'est ni avalé, ni pris pour un refus).
    // Dictée en malgache : jamais (« Eny », « Tsia » y sont des mots ordinaires) ; l'accord se
    // donne touche maintenue, et ce segment-là passe par Whisper (`malagasy` faux).
    if let Some(p) = ctx.pilot.as_ref().filter(|p| p.accord_ouvert_avant(debut_parole(t)))
        && !t.forced_cut
        && !t.malagasy
        && p.mot_d_accord(&t.text)
    {
        info!(segment = t.segment_id, "réponse transmise au pilote (accord en attente)");
        retirer_direct(ctx);
        ordre_du_pilote(ctx);
        p.utterance(Utterance {
            segment_id: t.segment_id,
            text: t.text.clone(),
            detected_at: t.detected_at,
            backend: t.backend,
            forced_cut: false,
            ptt: false,
            origine: Origine::Micro,
            speech_end_at: t.speech_end_at,
            transcribed_at: t.transcribed_at,
            audio_ms: t.audio_ms,
            inference_ms: t.inference_ms,
        });
        return String::new();
    }
    // Tâche du pilote en cours hors du mode pilote (sortie pendant la tâche) : « Ajanony »,
    // « Eny », « Tsia » dits seuls vont au pilote, jamais tapés.
    // Dictée en malgache : « Ajanony » seul (l'arrêt), jamais « Eny » ni « Tsia » (mots ordinaires
    // en malgache, qui ne doivent rien confirmer ; ils passent par le mode pilote).
    if let Some(p) = ctx.pilot.as_ref().filter(|p| p.task_active())
        && !t.forced_cut
        && if t.malagasy { p.is_stop_word(&t.text) } else { p.is_control_word(&t.text) }
    {
        info!(segment = t.segment_id, "mot de contrôle transmis au pilote (tâche en cours)");
        retirer_direct(ctx);
        ordre_du_pilote(ctx);
        p.utterance(Utterance {
            segment_id: t.segment_id,
            text: t.text.clone(),
            detected_at: t.detected_at,
            backend: t.backend,
            forced_cut: false,
            ptt: false,
            origine: Origine::Micro,
            speech_end_at: t.speech_end_at,
            transcribed_at: t.transcribed_at,
            audio_ms: t.audio_ms,
            inference_ms: t.inference_ms,
        });
        return String::new();
    }
    // Tâche du pilote en cours (Freefall agit sur l'écran) : rien n'est tapé, Freefall prendrait
    // ces frappes pour l'utilisateur et s'interromprait. La phrase reste dans l'historique.
    if ctx.pilot.as_ref().is_some_and(|p| p.task_active()) {
        info!(segment = t.segment_id, "phrase non tapée : tâche du pilote en cours");
        if let Some(h) = &ctx.history {
            let entry = HistoryEntry {
                at: chrono::Local::now(),
                app: String::new(),
                text: t.text.clone(),
                delivered: false,
                in_clipboard: false,
                latency_ms: ms_between(t.detected_at, Instant::now()),
                backend: t.backend,
                dest: Some("→ non tapée (tâche du pilote en cours)".into()),
            };
            if let Err(e) = h.append(&entry) {
                warn!("historique : {e:#}");
            }
        }
        ctx.events.send(AppEvent::Notify {
            text: "Tâche du pilote en cours : phrase non tapée (retrouvez-la dans l'historique).".into(),
            kind: ToastKind::Warning,
        });
        return String::new();
    }
    // Les reconnaisseurs voient chaque segment (suivi des coupes forcées), avant la sortie
    // anticipée d'Apetaho et d'Alefa.
    let clean_cmd = ctx.clean.as_ref().and_then(|cc| cc.command(t));
    let correct_cmd = ctx.correct.as_ref().and_then(|c| c.command(t));
    // Toute autre phrase (dictée ou commande) abandonne une correction en cours : le texte va
    // changer, rien ne doit être réécrit par-dessus (contrat §1 bis).
    if correct_cmd.is_none() {
        annuler_corrections(ctx);
    }
    if let Some(pc) = ctx.paste.as_ref()
        && let Some(cmd) = pc.key_command(t)
    {
        if !place_a_la_commande(ctx) {
            return String::new();
        }
        let cmd = match cmd {
            Ok(cmd) => cmd,
            Err(r) => {
                // Jamais tapé non plus (« Soit valide » au milieu du texte serait du bruit).
                info!(segment = t.segment_id, motif = %r.describe(), "commande Entrée ignorée (pause insuffisante)");
                ctx.events.send(AppEvent::Notify {
                    text: if t.malagasy { "Dites « Envoie » seul, après une pause." } else { "Dites « Alefa » seul, après une pause." }
                        .into(),
                    kind: ToastKind::Info,
                });
                return String::new();
            }
        };
        // Après un collage ou une ligne validée, « Sooaclean » n'efface plus rien d'avant.
        if let Some(cc) = ctx.clean.as_ref() {
            cc.reset();
        }
        match cmd {
            Command::Enter => run_enter_command(t, ctx, last),
            _ => run_paste_command(t, ctx, pc, last),
        }
        return String::new();
    }
    if let (Some(cc), Some(cmd)) = (ctx.clean.as_ref(), clean_cmd) {
        if place_a_la_commande(ctx) {
            run_clean_command(t, ctx, cc, cmd, last);
        }
        return String::new();
    }
    if correct_cmd == Some(Command::Correct) {
        if !place_a_la_commande(ctx) {
            return String::new();
        }
        correction_demandee(t, ctx);
        return String::new();
    }
    // Curseur Synergy sur une autre machine : JAMAIS de frappe ici (le 02/11/2026, 4 phrases
    // dictées pour le portable sont arrivées dans Windows Terminal). Relais ou presse-papiers.
    let det = synergy::active_screen();
    // Tests (garde-fou `only_into: Some(-1)`) : jamais le vrai presse-papiers, même si le
    // curseur Synergy est sur une autre machine pendant `cargo test`.
    #[cfg(test)]
    let det = if ctx.only_into == Some(-1) { synergy::Detection { screen: ActiveScreen::Local, ..det } } else { det };
    match route(&det.screen, ctx.relays.as_deref()) {
        Route::Local => {}
        Route::Relay(name) | Route::CopyOnly(name) => {
            deliver_remote(t, ctx, &name, det.source, last);
            return String::new();
        }
    }
    let fg = foreground::foreground_window();
    let details = fg.as_ref().map(foreground::target_details).unwrap_or_default();
    let hwnd = fg.as_ref().map_or(0, |w| w.hwnd);
    let app = fg.as_ref().map(|w| w.process_name.clone()).unwrap_or_default();
    // Jonction (espace, casse) seulement si le curseur n'a pas pu bouger : même fenêtre, même
    // contrôle avec le focus, et aucune frappe ni aucun clic de l'utilisateur depuis.
    let input_seq = userinput::seq();
    let typing_ctx = ctx.clean.as_ref().map(|cc| cc.context(hwnd, details.focus));
    let prev = last.as_ref().filter(|l| l.focus == details.focus && l.input_seq == input_seq);
    let prev_owned = prev.cloned();
    let text = joindre(ctx, &t.text, prev, hwnd, Instant::now(), t.malagasy);
    // Terminal (autorisé par allow_terminals) : jamais d'Entrée ni de Tab, le texte dicté ne
    // s'exécute pas tout seul. Le tampon de « Sooaclean » garde le texte réellement envoyé.
    let terminal = fg.as_ref().is_some_and(|w| foreground::is_terminal(&w.process_name, &details.class));
    let text = if terminal { inject::terminal_safe(&text).into_owned() } else { text };
    // Frappe en direct : le début est déjà dans le champ ; la fin qui diffère vient d'être effacée,
    // il reste `a_taper`.
    let mut direct = ctx.clean.as_ref().and_then(|cc| cc.direct().take()).filter(|e| !e.tape.is_empty());
    let suite = match (direct.as_mut(), ctx.clean.as_ref(), fg.as_ref()) {
        (Some(e), Some(cc), Some(w)) if ctx.only_into.is_none_or(|h| h == hwnd) => {
            let finale = joindre(ctx, &t.text, e.prev.as_ref(), e.ctx.hwnd, e.debut, t.malagasy);
            let finale = if terminal { inject::terminal_safe(&finale).into_owned() } else { finale };
            let mut cl = ClavierDirect::nouveau(cc, &ctx.injection, w.clone(), details.clone());
            let s = e.conclure(&mut cl, &mut cc.buffer(), &finale, userinput::clics() != e.clics);
            Some((s, finale))
        }
        _ => None,
    };
    let suite_label = suite.as_ref().map_or("non", |(s, _)| match s {
        Suite::Corrige(_) => "oui",
        Suite::Reste(_) => "fin ajoutée sans correction",
        Suite::Entier => "commencée dans une autre fenêtre",
        Suite::Perdu(_) => "correction interrompue",
    });
    // Même si rien n'est ajouté, la phrase suivante se joint à la fin de celle-ci.
    let dernier = suite.as_ref().map_or(text.as_str(), |(_, finale)| finale).chars().last();
    // `text` : ce que le champ montre pour cette phrase ; `a_taper` : ce qu'il y manque.
    let (text, a_taper, corrige) = match suite {
        Some((Suite::Corrige(r), finale)) => (finale, Ok(r), true),
        Some((Suite::Reste(r), _)) => (r.clone(), Ok(r), false),
        Some((Suite::Perdu(r), finale)) => (finale, Err(r), false),
        Some((Suite::Entier, _)) | None => (text.clone(), Ok(text), false),
    };
    let outcome = match (ctx.only_into, fg.as_ref(), &a_taper) {
        (Some(h), _, _) if h != hwnd => InjectOutcome::not_typed(NotTypedReason::TestWindowLost, false),
        (_, _, Err(r)) => inject::leave_in_clipboard(&t.text, r.clone(), 0, 0),
        (_, Some(w), Ok(s)) => inject::inject_into(s, &ctx.injection, w, &details),
        (_, None, Ok(s)) => inject::inject_text(s, &ctx.injection),
    };
    let done = Instant::now();
    let latency_ms = ms_between(t.detected_at, done);
    let delivered = outcome.delivered();
    if let (Some(cc), Some(before)) = (ctx.clean.as_ref(), typing_ctx) {
        match direct.as_ref().filter(|_| corrige && delivered && userinput::strict_seq() == before.input_seq) {
            Some(e) => e.finie(&mut cc.buffer(), &text),
            None => cc.after_delivery(&text, delivered && !corrige, before, prev_owned.as_ref(), t.malagasy),
        }
    }
    *last = delivered.then(|| LastInjection {
        hwnd,
        at: done,
        last_char: dernier,
        focus: details.focus,
        input_seq: userinput::seq(),
    });
    info!(
        segment = t.segment_id,
        chars = text.chars().count(),
        audio_ms = t.audio_ms,
        inference_ms = t.inference_ms,
        transcription_ms = ms_between(t.detected_at, t.transcribed_at),
        latence_totale_ms = latency_ms,
        backend = ?t.backend,
        resultat = %outcome_label(&outcome),
        en_direct = suite_label,
        "phrase livrée"
    );
    // L'application cible est une trace d'activité : seulement au niveau debug.
    debug!(segment = t.segment_id, app = %app, "application cible");
    if ctx.log_text {
        info!(segment = t.segment_id, "texte : {text}");
    }
    if let Some(h) = &ctx.history {
        let entry = HistoryEntry {
            at: chrono::Local::now(),
            app: app.clone(),
            text: t.text.clone(),
            delivered,
            in_clipboard: outcome.in_clipboard(),
            latency_ms,
            backend: t.backend,
            dest: None,
        };
        if let Err(e) = h.append(&entry) {
            warn!("historique : {e:#}");
        }
    }
    ctx.events.send(AppEvent::Output(OutputEvent::Injected {
        segment_id: t.segment_id,
        app,
        outcome,
        latency_ms,
    }));
    text
}

/// Abandonne les corrections en file ou en cours (rien ne sera réécrit par-dessus).
fn annuler_corrections(ctx: &OutputCtx) {
    if let Some(s) = ctx.correct.as_ref().and_then(|c| c.service.as_ref()) {
        s.annuler_tout();
    }
}

/// Phrase confiée au pilote : correction en cours abandonnée, tampon invalidé (le pilote agira
/// par des saisies injectées). L'App invalide encore à la fin de l'action (`PilotEvent::Handled`,
/// `TaskEnded`) : ce qui est dicté entre la phrase et l'action ne reste pas effaçable.
fn ordre_du_pilote(ctx: &OutputCtx) {
    annuler_corrections(ctx);
    if let Some(cc) = ctx.clean.as_ref() {
        cc.invalider();
    }
}

/// Destination d'une phrase selon l'écran Synergy actif.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Curseur sur ce PC : frappe locale (avec ses garde-fous).
    Local,
    /// Autre machine avec relais appairé : envoi au relais.
    Relay(String),
    /// Autre machine sans relais : presse-papiers + bulle, rien n'est tapé ici.
    CopyOnly(String),
}

pub fn route(screen: &ActiveScreen, relays: Option<&RelayHub>) -> Route {
    match screen {
        ActiveScreen::Local => Route::Local,
        ActiveScreen::Remote(name) if relays.is_some_and(|h| h.has(name)) => Route::Relay(name.clone()),
        ActiveScreen::Remote(name) => Route::CopyOnly(name.clone()),
    }
}

/// Phrase pour un écran Synergy distant : envoyée au relais de cette machine s'il est appairé et
/// joignable (il la tape au curseur, avec ses propres garde-fous) ; sinon mise dans le
/// presse-papiers (partagé par Synergy : Ctrl+V sur l'autre machine) avec une bulle.
fn deliver_remote(t: &Transcript, ctx: &OutputCtx, screen: &str, source: synergy::Source, last: &mut Option<LastInjection>) {
    // Le curseur de ce PC n'a pas bougé, mais la phrase suivante ici ne continue pas celle-ci.
    *last = None;
    let snap = ctx.vocab.lock().map(|v| v.clone()).unwrap_or_default();
    // Casse « intelligente » : règle française, coupée pour une phrase en malgache (contrat, D3).
    let smart = !t.malagasy && ctx.injection.continuation_case.eq_ignore_ascii_case("smart");
    let window = Duration::from_secs(ctx.injection.join_window_s as u64);
    let epoch = ctx.clean.as_ref().map(|c| c.epoch.load(Ordering::Relaxed));
    let result = match ctx.relays.as_ref() {
        Some(h) if h.has(screen) => h.send_text(screen, &t.text, epoch, |prev| {
            // Variante avec espace de jonction, calculée comme ici ; le relais ne la prend que si
            // son curseur n'a pas bougé.
            let (at, last_char) = prev?;
            let p = LastInjection { hwnd: 0, at, last_char, focus: 0, input_seq: 0 };
            let j = vocab::join_with_previous(&t.text, Some(&p), 0, Instant::now(), window, smart, &snap.words);
            (j != t.text).then_some(j)
        }),
        _ => SendResult::NoRelay,
    };
    let latency_ms = ms_between(t.detected_at, Instant::now());
    let (dest, delivered, in_clipboard, bubble, label) = match &result {
        SendResult::Done { outcome, detail, ms } => {
            let bubble = (!outcome.delivered()).then(|| {
                format!(
                    "Écran {screen} : phrase non tapée par le relais ({}){}.",
                    if detail.is_empty() { outcome.label() } else { detail },
                    if *outcome == sooavoice_proto::Outcome::Clipboard { ", elle est dans le presse-papiers de cette machine" } else { "" }
                )
            });
            (
                format!("→ écran {screen} : envoyé au relais ({})", outcome.label()),
                outcome.delivered(),
                *outcome == sooavoice_proto::Outcome::Clipboard,
                bubble,
                format!("relais : {} en {ms} ms", outcome.label()),
            )
        }
        SendResult::Received { ms } => (
            format!("→ écran {screen} : envoyé au relais (résultat inconnu)"),
            true,
            false,
            None,
            format!("relais : reçu en {ms} ms, résultat inconnu"),
        ),
        SendResult::NoRelay | SendResult::Failed(_) => {
            let why = match &result {
                SendResult::Failed(e) => format!("relais injoignable : {e}"),
                _ => "relais non configuré".to_string(),
            };
            let (copied, count) = copy_for_remote(ctx, screen, &t.text, window);
            let bubble = if copied {
                format!(
                    "Curseur sur l'écran {screen} : {} ({why}). {} sur cette machine pour coller.",
                    if count > 1 { format!("{count} phrases copiées") } else { "phrase copiée".to_string() },
                    textes::COLLER
                )
            } else {
                format!("Curseur sur l'écran {screen} : phrase NON tapée ({why}), presse-papiers inaccessible : voir l'historique.")
            };
            (format!("→ écran {screen} : copié"), false, copied, Some(bubble), why)
        }
    };
    info!(
        segment = t.segment_id,
        ecran = screen,
        detection = source.label(),
        chars = t.text.chars().count(),
        latence_totale_ms = latency_ms,
        resultat = %label,
        "phrase pour une autre machine"
    );
    if ctx.log_text {
        info!(segment = t.segment_id, "texte : {}", t.text);
    }
    if let Some(h) = &ctx.history {
        let entry = HistoryEntry {
            at: chrono::Local::now(),
            app: "Synergy".into(),
            text: t.text.clone(),
            delivered,
            in_clipboard,
            latency_ms,
            backend: t.backend,
            dest: Some(dest),
        };
        if let Err(e) = h.append(&entry) {
            warn!("historique : {e:#}");
        }
    }
    if let Some(text) = bubble {
        ctx.events.send(AppEvent::Notify { text, kind: ToastKind::Warning });
    }
}

/// Met la phrase dans le presse-papiers, à la suite des précédentes pour le même écran (moins de
/// `window` entre deux phrases). Renvoie (copié, nombre de phrases cumulées).
fn copy_for_remote(ctx: &OutputCtx, screen: &str, text: &str, window: Duration) -> (bool, usize) {
    let mut g = ctx.remote_copy.lock().unwrap_or_else(|e| e.into_inner());
    let (full, count) = match g.as_ref() {
        Some(p) if p.screen == screen && p.at.elapsed() <= window => (format!("{} {text}", p.text), p.count + 1),
        _ => (text.to_string(), 1),
    };
    let ok = crate::win::clipboard::set_text_private(&full).is_ok();
    *g = ok.then(|| RemoteCopy { screen: screen.to_string(), at: Instant::now(), text: full, count });
    (ok, if ok { count } else { 0 })
}

/// Libellé de la commande dans l'historique.
pub const PASTE_COMMAND_LABEL: &str = "[Apetaho]";

/// « Sooa colle » : Ctrl+V vers l'écran actif (Windows ou, via Synergy, une autre machine). Le
/// presse-papiers n'est ni lu ni modifié. Inscrit dans l'historique ; bulle en cas d'échec.
fn run_paste_command(t: &Transcript, ctx: &OutputCtx, pc: &PasteCtx, last: &mut Option<LastInjection>) {
    let det = synergy::active_screen();
    let fg = foreground::foreground_window();
    let details = fg.as_ref().map(foreground::target_details);
    let result = match &det.screen {
        ActiveScreen::Remote(_) if !pc.remote => Err(NotTypedReason::RemoteDisabled),
        // Autre machine : par son relais, jamais par un Ctrl+V simulé ici (Synergy ne relaie pas
        // les frappes simulées : il arriverait dans la dernière fenêtre active de Windows).
        ActiveScreen::Remote(name) => match ctx.relays.as_ref().filter(|h| h.has(name)) {
            None => Err(NotTypedReason::RemoteNoRelay(name.clone())),
            Some(h) => match h.send_paste(name) {
                SendResult::Done { outcome, .. } if outcome.delivered() => Ok(()),
                SendResult::Received { .. } => Ok(()),
                SendResult::Done { outcome, detail, .. } => {
                    Err(NotTypedReason::RelayFailed(if detail.is_empty() { outcome.label().into() } else { detail }))
                }
                SendResult::Failed(e) => Err(NotTypedReason::RelayFailed(e)),
                SendResult::NoRelay => Err(NotTypedReason::RemoteNoRelay(name.clone())),
            },
        },
        ActiveScreen::Local => inject::paste_shortcut(&det.screen, fg.as_ref(), details.as_ref(), &ctx.injection),
    };
    // Le texte collé a déplacé le curseur : pas de jonction avec la phrase suivante.
    *last = None;
    let latency_ms = ms_between(t.detected_at, Instant::now());
    let app = match &det.screen {
        ActiveScreen::Local => fg.as_ref().map(|w| w.process_name.clone()).unwrap_or_default(),
        ActiveScreen::Remote(_) => "Synergy".to_string(),
    };
    info!(
        segment = t.segment_id,
        ecran = %det.screen.label(),
        detection = det.source.label(),
        latence_totale_ms = latency_ms,
        resultat = %match &result { Ok(()) => "Ctrl+V envoyé".to_string(), Err(r) => format!("refusé : {}", r.describe()) },
        "commande vocale « Apetaho » (coller)"
    );
    debug!(segment = t.segment_id, app = %app, "application cible");
    if let Some(h) = &ctx.history {
        let entry = HistoryEntry {
            at: chrono::Local::now(),
            app,
            text: format!("{PASTE_COMMAND_LABEL} → {}", det.screen.label()),
            delivered: result.is_ok(),
            in_clipboard: false,
            latency_ms,
            backend: t.backend,
            dest: None,
        };
        if let Err(e) = h.append(&entry) {
            warn!("historique : {e:#}");
        }
    }
    if let Err(r) = result {
        let mut text = format!("« Apetaho » (coller) non exécuté : {}.", r.describe());
        if matches!(r, NotTypedReason::RemoteNoRelay(_)) {
            text.push_str(&format!(" Collez avec {} sur cette machine, ou associez-la à Sooavoice (Réglages, Réglages rares).", textes::COLLER));
        }
        if matches!(r, NotTypedReason::OwnWindow | NotTypedReason::Shell | NotTypedReason::MenuOpen) {
            text.push_str(" Cliquez dans la fenêtre où coller.");
        }
        ctx.events.send(AppEvent::Notify { text, kind: ToastKind::Warning });
    }
}

/// Libellé de « Sooa valide » dans l'historique.
pub const ENTER_COMMAND_LABEL: &str = "[Alefa]";

/// « Sooa valide » : touche Entrée réelle là où est le curseur (mêmes garde-fous que la dictée ;
/// dans un terminal seulement si `allow_terminals`), ou, curseur Synergy sur une autre machine,
/// par son relais (jamais d'Entrée simulée ici). Sans relais : bulle, rien n'est envoyé. Le
/// contexte d'espace entre phrases est remis à zéro (ligne validée).
fn run_enter_command(t: &Transcript, ctx: &OutputCtx, last: &mut Option<LastInjection>) {
    let det = synergy::active_screen();
    let fg = foreground::foreground_window();
    let details = fg.as_ref().map(foreground::target_details);
    let result = match &det.screen {
        ActiveScreen::Remote(name) => match ctx.relays.as_ref().filter(|h| h.has(name)) {
            None => Err(NotTypedReason::RemoteNoRelay(name.clone())),
            Some(h) => match h.send_key(name, sooavoice_proto::KEY_RETURN) {
                SendResult::Done { outcome, .. } if outcome.delivered() => Ok(()),
                SendResult::Received { .. } => Ok(()),
                SendResult::Done { outcome, detail, .. } => {
                    Err(NotTypedReason::RelayFailed(if detail.is_empty() { outcome.label().into() } else { detail }))
                }
                SendResult::Failed(e) => Err(NotTypedReason::RelayFailed(e)),
                SendResult::NoRelay => Err(NotTypedReason::RemoteNoRelay(name.clone())),
            },
        },
        ActiveScreen::Local => match ctx.only_into {
            // Banc d'essai : seulement dans la fenêtre de test.
            Some(h) if fg.as_ref().map_or(0, |w| w.hwnd) != h => Err(NotTypedReason::TestWindowLost),
            _ => inject::enter_key(fg.as_ref(), details.as_ref(), &ctx.injection),
        },
    };
    *last = None;
    let latency_ms = ms_between(t.detected_at, Instant::now());
    let app = match &det.screen {
        ActiveScreen::Local => fg.as_ref().map(|w| w.process_name.clone()).unwrap_or_default(),
        ActiveScreen::Remote(_) => "Synergy".to_string(),
    };
    info!(
        segment = t.segment_id,
        ecran = %det.screen.label(),
        detection = det.source.label(),
        latence_totale_ms = latency_ms,
        resultat = %match &result { Ok(()) => "Entrée envoyée".to_string(), Err(r) => format!("refusé : {}", r.describe()) },
        "commande vocale « Alefa » (Entrée)"
    );
    debug!(segment = t.segment_id, app = %app, "application cible");
    if let Some(h) = &ctx.history {
        let entry = HistoryEntry {
            at: chrono::Local::now(),
            app,
            text: format!("{ENTER_COMMAND_LABEL} → {}", det.screen.label()),
            delivered: result.is_ok(),
            in_clipboard: false,
            latency_ms,
            backend: t.backend,
            dest: None,
        };
        if let Err(e) = h.append(&entry) {
            warn!("historique : {e:#}");
        }
    }
    if let Err(r) = result {
        let mut text = format!("« Alefa » (Entrée) non exécuté : {}.", r.describe());
        if matches!(r, NotTypedReason::RemoteNoRelay(_)) {
            text.push_str(" Appuyez sur Entrée sur cette machine, ou associez-la à Sooavoice (Réglages, Réglages rares).");
        }
        if matches!(r, NotTypedReason::OwnWindow | NotTypedReason::Shell | NotTypedReason::MenuOpen) {
            text.push_str(" Cliquez dans la fenêtre à valider.");
        }
        ctx.events.send(AppEvent::Notify { text, kind: ToastKind::Warning });
    }
}

/// Libellés des commandes dans l'historique.
pub const CLEAN_COMMAND_LABEL: &str = "[Fafao]";
pub const CLEAN_ALL_COMMAND_LABEL: &str = "[Fafao daholo]";

/// Ce que « Sooaclean » a fait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CleanDone {
    /// Texte de Sooavoice effacé (`all_typed` : tout le tampon y est passé).
    Erased { words: usize, chars: usize, backspaces: usize, all_typed: bool },
    /// Repli configuré : Ctrl+Retour arrière × N.
    Fallback { words: u32 },
    /// Effacé par le relais de l'autre machine (`simulated` : relais en mode essai).
    Remote { simulated: bool },
}

/// « Sooaclean » / « Sooaclean full » : efface, par des Retour arrière, ce que Sooavoice a tapé
/// dans le contexte courant (jamais au-delà). Rien n'est tapé ; historique ; bulle si rien n'a été
/// effacé. Curseur Synergy sur une autre machine : jamais rien ici ; le relais de cette machine
/// efface ce qu'IL a tapé (son tampon, son contexte : fenêtre X11, frappes et clics là-bas).
fn run_clean_command(t: &Transcript, ctx: &OutputCtx, cc: &CleanCtx, cmd: Command, last: &mut Option<LastInjection>) {
    let label = if cmd == Command::CleanAll { CLEAN_ALL_COMMAND_LABEL } else { CLEAN_COMMAND_LABEL };
    let det = synergy::active_screen();
    let fg = foreground::foreground_window();
    let details = fg.as_ref().map(foreground::target_details);
    let hwnd = fg.as_ref().map_or(0, |w| w.hwnd);
    let mut interrupted = false;
    let mut remote_detail = String::new();
    let result: Result<CleanDone, NotTypedReason> = (|| {
        if let ActiveScreen::Remote(name) = &det.screen {
            // Le curseur de ce PC n'a pas bougé, mais la phrase suivante ici ne continue pas.
            *last = None;
            let Some(h) = ctx.relays.as_ref().filter(|h| h.has(name)) else {
                return Err(NotTypedReason::RemoteNoRelay(name.clone()));
            };
            let words = match cmd {
                Command::Clean { words } => Some(words),
                _ => None,
            };
            return match h.send_erase(name, words, Some(cc.epoch.load(Ordering::Relaxed))) {
                SendResult::Done { outcome, detail, .. } if outcome.delivered() => {
                    remote_detail = detail;
                    Ok(CleanDone::Remote { simulated: outcome == sooavoice_proto::Outcome::Simulated })
                }
                SendResult::Received { .. } => {
                    remote_detail = "reçu par le relais, résultat inconnu".into();
                    Ok(CleanDone::Remote { simulated: false })
                }
                SendResult::Done { outcome, detail, .. } => {
                    Err(NotTypedReason::RelayFailed(if detail.is_empty() { outcome.label().into() } else { detail }))
                }
                SendResult::Failed(e) => Err(NotTypedReason::RelayFailed(e)),
                SendResult::NoRelay => Err(NotTypedReason::RemoteNoRelay(name.clone())),
            };
        }
        // Avant tout le reste, repli par Ctrl+Retour arrière compris.
        cc.effacement_permis()?;
        if let Some(h) = ctx.only_into
            && h != hwnd
        {
            return Err(NotTypedReason::TestWindowLost);
        }
        inject::erase_guards(fg.as_ref(), details.as_ref(), &ctx.injection)?;
        let focus = details.as_ref().map_or(0, |d| d.focus);
        let mut buf = cc.buffer();
        // Sans suivi des frappes, impossible de savoir si le curseur a bougé : rien.
        let tctx = cc.context(hwnd, focus);
        let text = if userinput::active() { buf.text_in(&tctx).filter(|s| !s.is_empty()).map(str::to_owned) } else { None };
        let Some(text) = text else {
            if let (true, Command::Clean { words }) = (cc.fallback_ctrl_backspace, cmd) {
                buf.clear();
                *last = None;
                return match inject::send_backspaces(words as usize, true, hwnd, &ctx.injection) {
                    Ok(()) => Ok(CleanDone::Fallback { words }),
                    Err((n, r)) => {
                        interrupted = n > 0;
                        Err(r)
                    }
                };
            }
            return Err(if userinput::active() { NotTypedReason::NothingToErase } else { NotTypedReason::InputTrackingOff });
        };
        let scope = match cmd {
            Command::Clean { words } => EraseScope::Words(words as usize),
            _ => EraseScope::All,
        };
        let p = erase::plan(&text, scope);
        match inject::send_backspaces(p.backspaces, false, hwnd, &ctx.injection) {
            Ok(()) => {
                // L'utilisateur a tapé ou cliqué pendant l'effacement : position incertaine.
                if cc.context(hwnd, focus) == tctx {
                    *last = buf.truncate(p.keep, tctx, Instant::now(), userinput::seq());
                } else {
                    buf.clear();
                    *last = None;
                }
                Ok(CleanDone::Erased { words: p.words, chars: p.chars, backspaces: p.backspaces, all_typed: p.keep == 0 })
            }
            Err((n, r)) => {
                interrupted = n > 0;
                buf.clear();
                *last = None;
                Err(r)
            }
        }
    })();
    let latency_ms = ms_between(t.detected_at, Instant::now());
    let app = match &det.screen {
        ActiveScreen::Local => fg.as_ref().map(|w| w.process_name.clone()).unwrap_or_default(),
        ActiveScreen::Remote(_) => "Synergy".to_string(),
    };
    let summary = match &result {
        Ok(CleanDone::Erased { words, all_typed, .. }) => {
            let mut s = format!("{label} {}", words_erased(*words));
            if *all_typed && cmd != Command::CleanAll {
                s.push_str(" (tout ce que Sooavoice avait tapé ici)");
            }
            s
        }
        Ok(CleanDone::Fallback { words }) => format!("{label} Ctrl+Retour arrière ×{words} (repli : contexte perdu)"),
        Ok(CleanDone::Remote { simulated }) => format!(
            "{label} → écran {} : {}{}",
            det.screen.label(),
            if remote_detail.is_empty() { "effacé par le relais" } else { &remote_detail },
            if *simulated { " (relais en mode essai)" } else { "" }
        ),
        Err(r) if interrupted => format!("{label} effacement interrompu : {}", r.describe()),
        Err(r) => format!("{label} rien effacé : {}", r.describe()),
    };
    info!(
        segment = t.segment_id,
        commande = ?cmd,
        ecran = %det.screen.label(),
        latence_totale_ms = latency_ms,
        resultat = %match &result {
            Ok(CleanDone::Erased { words, chars, backspaces, .. }) => format!("{words} mots, {chars} caractères, {backspaces} Retour arrière"),
            Ok(CleanDone::Fallback { words }) => format!("repli Ctrl+Retour arrière ×{words}"),
            Ok(CleanDone::Remote { .. }) => format!("relais : {remote_detail}"),
            Err(r) => format!("refusé : {}", r.describe()),
        },
        "commande vocale « Fafao » (effacer)"
    );
    debug!(segment = t.segment_id, app = %app, "application cible");
    if let Some(h) = &ctx.history {
        let entry = HistoryEntry {
            at: chrono::Local::now(),
            app,
            text: summary,
            delivered: result.is_ok(),
            in_clipboard: false,
            latency_ms,
            backend: t.backend,
            dest: None,
        };
        if let Err(e) = h.append(&entry) {
            warn!("historique : {e:#}");
        }
    }
    if let Err(r) = result {
        let name = if cmd == Command::CleanAll { "Fafao daholo" } else { "Fafao" };
        let what = if interrupted { "effacement interrompu" } else { "rien effacé" };
        ctx.events.send(AppEvent::Notify { text: format!("« {name} » : {what}, {}.", r.describe()), kind: ToastKind::Warning });
    }
}

/// « 1 mot effacé », « 5 mots effacés ».
fn words_erased(n: usize) -> String {
    if n <= 1 { format!("{n} mot effacé") } else { format!("{n} mots effacés") }
}

/// Résumé court pour le journal (sans texte).
fn outcome_label(o: &InjectOutcome) -> String {
    match o {
        InjectOutcome::Typed { utf16_units } => format!("tapé ({utf16_units} unités)"),
        InjectOutcome::Pasted => "collé".into(),
        InjectOutcome::NotTyped(n) => format!(
            "non tapé : {} ; {} car. tapés ; presse-papiers : {}",
            n.reason.describe(),
            n.typed_chars,
            if n.in_clipboard { "oui" } else { "non" }
        ),
    }
}

pub fn ms_between(a: Instant, b: Instant) -> u32 {
    b.saturating_duration_since(a).as_millis().min(u32::MAX as u128) as u32
}

// ======================================================================= application

struct App {
    cfg: Config,
    cfg_path: PathBuf,
    data_dir: PathBuf,
    sink: EventSink,
    vocab: VocabStore,
    shared_vocab: SharedVocab,
    history: Arc<History>,
    /// Réglages de saisie lus par le thread de sortie avant chaque texte.
    injection: Arc<Mutex<InjectionSettings>>,
    engine: Option<EngineHandle>,
    audio: Option<AudioHandle>,
    /// Pourquoi l'audio est indisponible (modèle VAD absent…).
    audio_unavailable: Option<String>,
    /// Pour recréer l'audio si le modèle VAD manquait au lancement (scripts\fetch-models.ps1).
    seg_tx: Option<Sender<SpeechSegment>>,
    vad_path: PathBuf,
    /// Écoute coupée par le verrouillage de la session (pour prévenir au déverrouillage).
    stopped_by_lock: bool,
    /// Dernier clic gauche sur l'icône (un double-clic ne bascule qu'une fois).
    last_tray_click: Option<Instant>,
    output: Option<std::thread::JoinHandle<()>>,
    hotkeys: Option<hotkeys::Hotkeys>,
    /// Raccourcis réellement enregistrés (diffèrent de la config si un repli a été nécessaire).
    active_hotkeys: HotkeySettings,
    tray: Option<Tray>,
    float: Option<FloatButton>,
    /// Coupé, dictée ou pilote (l'écoute du micro est active en dictée et en pilote).
    mode: Mode,
    /// État d'avant l'entrée en mode pilote (retour par le raccourci du pilote).
    pilot_before: Mode,
    /// Thread du pilote (None : création impossible, mode pilote indisponible).
    pilot: Option<PilotHandle>,
    /// Phase du pilote (icône).
    pilot_phase: PilotPhase,
    /// Raccourci actif du mode pilote (affichage ; vide = aucun).
    pilot_hotkey: String,
    /// Touche à maintenir pour parler au pilote (None : aucune, ou inconnue).
    ptt_key: Option<crate::win::ptt::PttKey>,
    /// Cette touche est maintenue (icône du pilote dans tous les états).
    ptt_held: bool,
    /// Micro ouvert seulement pour la phrase dite touche maintenue.
    ptt_mic: bool,
    /// Voix du pilote (None : `[pilot] voix = false`, ou pilote indisponible).
    voix: Option<Voix>,
    /// Accord vocal en attente : la voix ne dit que sa question (rien ne doit parler avant elle).
    accord_voix: bool,
    /// Dernière bulle demandée par `AppEvent::Notify` (la réponse écrite du pilote passe par là) :
    /// l'avertissement de lecture la reprend au lieu de l'effacer.
    derniere_bulle: Option<(String, ToastKind, Instant)>,
    /// L'avertissement de lecture a déjà été montré dans cet état d'écoute.
    lecture_annoncee: std::cell::Cell<bool>,
    /// Session verrouillée : la voix se tait.
    locked: bool,
    busy: bool,
    backend: BackendState,
    error: Option<String>,
    devices: Vec<InputDeviceInfo>,
    autostart: bool,
    ticks: u32,
    /// Commande « Sooa colle » active (partagé avec le thread de sortie).
    paste_enabled: Arc<AtomicBool>,
    enter_enabled: Arc<AtomicBool>,
    enter_accept_soit: Arc<AtomicBool>,
    /// Relais vers les autres machines (partagé avec le thread de sortie).
    relays: Arc<RelayHub>,
    /// Secret proposé dans le dialogue d'appairage (gardé tant que l'appairage n'a pas abouti).
    pending_pair: Option<sooavoice_proto::Secret>,
    /// Recherche d'appairage en cours (les messages des précédentes sont ignorés).
    pair_generation: u64,
    /// « Sooaclean », « Sooaclean full », nombre de mots (partagés avec le thread de sortie).
    clean_enabled: Arc<AtomicBool>,
    clean_all_enabled: Arc<AtomicBool>,
    clean_words: Arc<AtomicU32>,
    /// « Amboary » (corriger), partagé avec le thread de sortie.
    correct_enabled: Arc<AtomicBool>,
    /// Service de correction (thread `sv-correct` et serveur du modèle).
    correct_service: Option<CorrectService>,
    /// Mode « correction auto », partagé avec le thread de sortie.
    correction_auto: AutoPartage,
    /// Frappe en direct (partagée avec l'audio, le moteur et la sortie).
    apercu: Apercu,
    /// Incrémenté à chaque mise en route de l'écoute : ce qui a été tapé avant n'est plus effaçable.
    listen_epoch: Arc<AtomicU64>,
    /// Mode réunion.
    meeting: MeetingState,
    /// Case « Dictée en malgache » : bascule en cours, bulles.
    mg_menu: crate::malgache::MenuSwitch,
    /// Grande fenêtre (None : fermée, rien en mémoire).
    fenetre: Option<crate::ui::principale::Fenetre>,
    /// Lus à l'ouverture de la grande fenêtre seulement : dernières dictées, et ordinateur qui
    /// transcrit à la place de celui-ci.
    dernieres: Vec<HistoryEntry>,
    autre_pc: Option<String>,
    page: page::Suivi,
    destination: Option<fin::Destination>,
    /// Fenêtre de fin de réunion (mots à vérifier, puis terminé).
    fin: Option<crate::ui::principale::Fenetre>,
    /// WebView2 absent, ou grande fenêtre en panne : le menu de l'icône garde tous les réglages.
    sans_webview2: bool,
    /// Remplacement risqué déjà signalé dans le dialogue « Remplacements ».
    regle_a_confirmer: Option<(Option<String>, Replacement)>,
    maj: crate::maj::suivi::Suivi,
    /// Rapport de problème montré par la page.
    rapport: Arc<crate::rapport::Atelier>,
}

pub(crate) mod fin;
mod maj;
mod page;
mod recherche;
mod resume;
mod rapport;
mod reglages;

use reglages::{Commande, ouvrir_dossier};

/// Lance l'application (mode normal). Renvoie le code de sortie. `ouvrir` : lancée par l'utilisateur,
/// elle montre sa grande fenêtre.
pub fn run(autostart_flag: bool, after_crash: Option<u32>, ouvrir: bool) -> Result<i32> {
    // Un trousseau fermé ne doit pas figer les fenêtres.
    #[cfg(unix)]
    crate::sys::secret::fil_de_l_interface();
    // 1. Instance unique : la 2e instance prévient la 1re (bulle) et s'arrête.
    let Some(_instance) = instance::acquire(!autostart_flag)? else {
        return Ok(0);
    };
    // WebView2 exige COM en STA sur le fil de sa fenêtre : fait avant tout autre usage de COM ici.
    let com = crate::sys::bureau::preparer_fil_principal();

    // 2. Configuration, journaux, historique.
    let data_dir = config::data_dir()?;
    let cfg_path = config::config_path()?;
    let (cfg, cfg_warnings) = Config::load_or_default(&cfg_path);
    let _log_guard = crate::logging::init(&config::logs_dir()?, &cfg.log.level, false)?;
    info!(version = env!("CARGO_PKG_VERSION"), autostart = autostart_flag, "démarrage de Sooavoice");
    if let Some(code) = after_crash {
        warn!(code = format!("0x{code:08X}"), "relancé par le surveillant après un arrêt brutal");
    }
    for w in &cfg_warnings {
        warn!("configuration : {w}");
    }
    if let Err(com) = com {
        warn!("COM sur le fil principal : {com} (la grande fenêtre peut ne pas s'ouvrir)");
    }
    crate::ui::theme::set_apparence(cfg.ui.apparence);
    if cfg.migrated {
        match Config::backup(&cfg_path) {
            Ok(Some(b)) => info!("configuration : copie de sauvegarde {}", b.display()),
            Ok(None) => {}
            Err(e) => warn!("copie de sauvegarde de la configuration : {e:#}"),
        }
        match cfg.save(&cfg_path) {
            Ok(()) => info!("configuration mise à jour (version {})", config::CONFIG_VERSION),
            Err(e) => warn!("écriture de la configuration mise à jour : {e:#}"),
        }
    }
    if !cfg_path.exists() {
        // Premier lancement : on écrit les valeurs par défaut pour qu'elles soient modifiables.
        match cfg.save(&cfg_path) {
            Ok(()) => info!("configuration par défaut écrite dans {}", cfg_path.display()),
            Err(e) => warn!("écriture de la configuration : {e:#}"),
        }
    }
    if win::in_service_session() {
        warn!("processus en session 0 (lancé depuis WSL ou un service) : ni raccourcis, ni frappe, ni icône");
    }
    whisper_rs::install_logging_hooks();
    // Historique dans %LOCALAPPDATA% (jamais synchronisé avec un profil itinérant).
    #[cfg(windows)]
    match config::migrate_history_to_local(crate::history::HISTORY_DIR_NAME) {
        Ok(n) if n > 0 => info!("historique : {n} fichier(s) déplacé(s) de %APPDATA% vers %LOCALAPPDATA%"),
        Ok(_) => {}
        Err(e) => warn!("déplacement de l'historique vers %LOCALAPPDATA% : {e:#}"),
    }
    let history = Arc::new(History::open(&config::local_data_dir()?, cfg.history.retention_days)?);
    history.set_actif(cfg.history.enabled);
    match history.purge() {
        Ok(n) if n > 0 => info!("historique : {n} fichier(s) de plus de {} jours supprimé(s)", cfg.history.retention_days),
        Ok(_) => {}
        Err(e) => warn!("purge de l'historique : {e:#}"),
    }

    // Audio temporaire laissé par un plantage : supprimé, sauf celui d'une réunion à reprendre.
    let purged = crate::meeting::recorder::purge_temp();
    if purged > 0 {
        info!(dossiers = purged, "audio temporaire de réunion supprimé");
    }
    // Empreintes vocales : la lecture fusionne les doublons (même nom), une ligne de journal par
    // fusion. Fait en arrière-plan (DPAPI, quelques fichiers) pour ne pas retarder le démarrage.
    let _ = std::thread::Builder::new().name("sv-empreintes".into()).spawn(|| {
        if let Ok(store) = crate::meeting::voiceprint::default_dir().and_then(|d| crate::meeting::voiceprint::VoiceprintStore::open(&d)) {
            let (all, bad) = store.list();
            info!(empreintes = all.len(), illisibles = bad, "empreintes vocales vérifiées");
        }
    });

    // 3. Fenêtre de messages et canal d'événements.
    let msgwin = msgloop::MsgWindow::create()?;
    let (tx, rx) = unbounded::<AppEvent>();
    let sink = EventSink::new(tx, msgwin.waker());
    history.prevenir({
        let sink = sink.clone();
        move || {
            sink.send(AppEvent::HistoriqueAjout);
        }
    });
    {
        let s = sink.clone();
        msgwin.on_second_instance(Box::new(move || s.send(AppEvent::SecondInstance)));
        #[cfg(not(windows))]
        {
            let (s, marque) = (sink.clone(), data_dir.join(BASCULER_LIE));
            msgwin.on_basculer(Box::new(move || {
                let _ = std::fs::write(&marque, "");
                s.send(AppEvent::Hotkey(HotkeyAction::ToggleListening))
            }));
        }
    }

    // 4. Vocabulaire et canaux du pipeline.
    let vocab = VocabStore::load(&data_dir).context("chargement du vocabulaire")?;
    let snap = vocab.snapshot(cfg.engine.use_prompt, cfg.engine.max_prompt_chars as usize, cfg.commands.correct_enabled);
    info!(
        mots = snap.words.len(),
        remplacements = snap.replacements.len(),
        prompt_caracteres = snap.prompt.chars().count(),
        "vocabulaire chargé"
    );
    let shared_vocab: SharedVocab = Arc::new(Mutex::new(snap.clone()));
    let (seg_tx, seg_rx) = crossbeam_channel::bounded::<SpeechSegment>(16);
    let (tr_tx, tr_rx) = unbounded::<Transcript>();

    // 5. Moteur (chargement en arrière-plan) et audio (inactif).
    let models_dir = config::models_dir()?;
    let engine = EngineHandle::spawn(cfg.engine.clone(), models_dir.clone(), snap, seg_rx, tr_tx, sink.clone())?;
    let apercu = Apercu::new(cfg.ui.apercu_direct);
    engine.brancher_apercu(apercu.clone());
    // Dictée à distance : ce PC transcrit pour les appareils autorisés (aucun port ouvert sinon).
    crate::distant::lancer_service(engine.job_sender());
    let vad_path = model_path(&models_dir, &cfg.engine.vad_model);
    // Sur Mac, ouvrir ce modèle fait compiler les programmes de la carte graphique au premier lancement (18 s
    // mesurées) : hors de ce fil, que la fenêtre attend. La première écoute l'ouvre (`retry_audio`).
    #[cfg(target_os = "macos")]
    let en_attente = vad_path.is_file();
    #[cfg(target_os = "macos")]
    if en_attente {
        let (vad, cadres) = (vad_path.clone(), cfg.vad.context_frames as usize);
        let _ = std::thread::Builder::new().name("sv-metal".into()).spawn(move || {
            let debut = Instant::now();
            match crate::vad::WhisperSileroVad::new(&vad, cadres) {
                Ok(_) => info!(ms = debut.elapsed().as_millis() as u64, "carte graphique prête"),
                Err(e) => warn!("modèle VAD : {e:#}"),
            }
        });
    }
    #[cfg(not(target_os = "macos"))]
    let en_attente = false;
    let ouverture = (!en_attente).then(|| ouvrir_audio(vad_path.clone(), &cfg, seg_tx.clone(), sink.clone(), &apercu));
    let (audio, audio_unavailable) = match ouverture {
        None => (None, None),
        Some(Ok(a)) => (Some(a), None),
        Some(Err(e)) => {
            let msg = format!(
                "modèle VAD introuvable ou invalide ({}) : {} ({e:#})",
                vad_path.display(),
                crate::engine::OBTENIR_LES_MODELES
            );
            error!("{msg}");
            (None, Some(msg))
        }
    };

    // 6. Thread de sortie, et compteur de frappes de l'utilisateur (espace de jonction).
    userinput::start();
    let paste_enabled = Arc::new(AtomicBool::new(cfg.commands.paste_enabled));
    let enter_enabled = Arc::new(AtomicBool::new(cfg.commands.enter_enabled));
    let enter_accept_soit = Arc::new(AtomicBool::new(cfg.commands.enter_accept_soit));
    let clean_enabled = Arc::new(AtomicBool::new(cfg.commands.clean_enabled));
    let clean_all_enabled = Arc::new(AtomicBool::new(cfg.commands.clean_all_enabled));
    let clean_words = Arc::new(AtomicU32::new(cfg.commands.clean_words));
    let correct_enabled = Arc::new(AtomicBool::new(cfg.commands.correct_enabled));
    let correction_auto = AutoPartage::new(&cfg.correcteur);
    // Correcteur : thread `sv-correct` (serveur du modèle lancé à la première correction).
    let correct_service = match CorrectService::spawn(cfg.correcteur.clone(), shared_vocab.clone(), sink.clone()) {
        Ok(s) => Some(s),
        Err(e) => {
            error!("correcteur indisponible : {e:#}");
            None
        }
    };
    let listen_epoch = Arc::new(AtomicU64::new(0));
    // Suivi du bord de sortie du curseur : nomme l'écran Synergy distant (relais, historique).
    synergy::start_tracker();
    let relays = RelayHub::new(&cfg.relays, Some(sink.clone()));
    if !cfg.relays.is_empty() {
        info!(relais = %cfg.relays.iter().map(|r| format!("{} ({}:{})", r.screen, r.host, r.port)).collect::<Vec<_>>().join(", "), "relais appairés");
    }
    // Mode pilote : thread `sv-pilote` (ordres simples, tâches Freefall). Windows seulement.
    let local = config::local_data_dir()?;
    let clean = Arc::new(CleanCtx::new(&cfg.commands, clean_enabled.clone(), clean_all_enabled.clone(), clean_words.clone(), listen_epoch.clone()));
    // Geste injecté par `pilote-souris` ou `pilote-ui` (processus à part) : ce qui a été dicté
    // avant, et pendant, n'est plus effaçable ni corrigeable (voir [`Gestes`]).
    let gestes = clean.gestes();
    let pilot = crate::pilot::demarrer_pilote(&cfg, &local, &history, &sink, move |fin, ordre| {
        if fin {
            gestes.finir();
            Ok(())
        } else {
            gestes.annoncer(&INPUT_LOCK, ATTENTE_GESTE, ordre)
        }
    });
    let ctx = OutputCtx {
        pilot: pilot.clone(),
        injection: cfg.injection.clone(),
        // Toujours donné : l'historique sait lui-même s'il est actif (réglable sans relancer).
        history: Some(history.clone()),
        vocab: shared_vocab.clone(),
        log_text: cfg.log.log_text,
        events: sink.clone(),
        only_into: None,
        paste: Some(Arc::new(
            PasteCtx::new(&cfg.commands, paste_enabled.clone())
                .with_enter(enter_enabled.clone())
                .with_enter_soit(enter_accept_soit.clone()),
        )),
        relays: Some(relays.clone()),
        remote_copy: Mutex::new(None),
        clean: Some(clean),
        correct: Some(Arc::new(CorrectCtx::new(
            &cfg.commands,
            correct_enabled.clone(),
            correct_service.as_ref().map(CorrectService::handle),
            correction_auto.clone(),
        ))),
    };
    let textes = apercu.clone();
    let injection = Arc::new(Mutex::new(cfg.injection.clone()));
    let saisie = injection.clone();
    let output = std::thread::Builder::new()
        .name("sv-output".into())
        .spawn(move || output_loop(tr_rx, ctx, textes, saisie))
        .context("création du thread sv-output")?;

    let mg_menu = crate::malgache::MenuSwitch::at_startup(&cfg.engine.dictation_language);
    let mut app = App {
        cfg,
        cfg_path,
        data_dir,
        sink: sink.clone(),
        vocab,
        shared_vocab,
        history,
        injection,
        engine: Some(engine),
        audio,
        audio_unavailable: audio_unavailable.clone(),
        seg_tx: Some(seg_tx),
        vad_path,
        stopped_by_lock: false,
        last_tray_click: None,
        output: Some(output),
        hotkeys: None,
        active_hotkeys: HotkeySettings::default(),
        tray: None,
        float: None,
        mode: Mode::Coupe,
        pilot_before: Mode::Coupe,
        pilot,
        pilot_phase: PilotPhase::Ready,
        pilot_hotkey: String::new(),
        ptt_key: None,
        ptt_held: false,
        ptt_mic: false,
        voix: None,
        accord_voix: false,
        derniere_bulle: None,
        lecture_annoncee: std::cell::Cell::new(false),
        locked: false,
        busy: false,
        backend: BackendState::Loading,
        error: audio_unavailable,
        devices: audio::list_input_devices().unwrap_or_default(),
        autostart: autostart::is_enabled().unwrap_or(false),
        ticks: 0,
        paste_enabled,
        enter_enabled,
        enter_accept_soit,
        relays,
        pending_pair: None,
        pair_generation: 0,
        clean_enabled,
        clean_all_enabled,
        clean_words,
        correct_enabled,
        correct_service,
        correction_auto,
        apercu,
        listen_epoch,
        meeting: MeetingState::default(),
        mg_menu,
        fenetre: None,
        dernieres: Vec::new(),
        autre_pc: None,
        page: Default::default(),
        destination: None,
        fin: None,
        sans_webview2: crate::ui::principale::version_installee().is_none(),
        regle_a_confirmer: None,
        maj: maj::suivi(),
        rapport: Default::default(),
    };

    // Démarrage avec Windows : la clé Run n'est réécrite que si l'exe qu'elle désigne a disparu
    // (déplacé, `cargo clean`) ; un autre exe lancé à la main (build de test) ne la détourne pas.
    app.meeting.interrompues = meeting::recorder::interrompues();
    if !app.meeting.interrompues.is_empty() {
        info!(reunions = app.meeting.interrompues.len(), "réunion interrompue : enregistrement gardé, compte rendu proposé");
    }
    if app.autostart {
        match autostart::refresh_if_missing() {
            #[cfg(windows)]
            Ok(Some(autostart::RunKeyCheck::OtherExisting(p))) => info!(
                inscrit = %p.display(),
                "démarrage avec Windows : la clé Run désigne un autre exécutable, laissée telle quelle"
            ),
            #[cfg(windows)]
            Ok(Some(autostart::RunKeyCheck::Missing(p))) => {
                warn!(ancien = %p.display(), "démarrage avec Windows : exécutable inscrit introuvable, remplacé par celui-ci")
            }
            #[cfg(not(windows))]
            Ok(Some(autostart::RunKeyCheck::OtherExisting(p))) => {
                info!(inscrit = %p.display(), "démarrage avec la session : un autre exécutable est inscrit, laissé tel quel")
            }
            #[cfg(not(windows))]
            Ok(Some(autostart::RunKeyCheck::Missing(p))) => {
                warn!(ancien = %p.display(), "démarrage avec la session : exécutable inscrit introuvable, remplacé par celui-ci")
            }
            Ok(_) => {}
            #[cfg(windows)]
            Err(e) => warn!("vérification du démarrage avec Windows : {e:#}"),
            #[cfg(not(windows))]
            Err(e) => warn!("vérification du démarrage avec la session : {e:#}"),
        }
    }

    // 7. Raccourcis, icône, bouton flottant.
    app.init_ui();
    app.maj_voix_possible();
    app.demarrer_maj();
    // Démarrage en malgache : "fr" sur le disque pendant le chargement du modèle (`save_config`),
    // "mg" de nouveau à sa réussite. Un arrêt brutal pendant ce chargement ne se répète pas à
    // chaque relance.
    if app.mg_menu.awaiting_load() {
        app.save_config();
    }
    for w in cfg_warnings {
        toast::show(&w, ToastKind::Warning);
    }
    if let Some(code) = after_crash {
        let sink = app.sink.clone();
        // Hors de Windows, le code est celui d'un signal, qui ne dit rien de la carte graphique.
        let cause = if cfg!(windows) { format!(" (code 0x{code:08X}, erreur probable de la carte graphique)") } else { String::new() };
        toast::show_action(
            &format!(
                "Sooavoice s'est arrêté brutalement{cause} et a été \
                 relancé, sur le processeur si la carte transcrivait à ce moment-là. Écoute coupée."
            ),
            ToastKind::Warning,
            ToastAction { label: "Signaler un problème".into(), run: Arc::new(move || sink.send(AppEvent::SignalerProbleme)) },
        );
    }

    if ouvrir && !win::in_service_session() {
        app.ouvrir_fenetre();
    }

    // Essai du surveillant (scripts\essai-appli.ps1 -Plantage N) : simule, au premier lancement
    // seulement, un abort de ggml-cuda pendant une inférence GPU (marqueur posé, puis abort()).
    if after_crash.is_none()
        && let Some(secs) = std::env::var("SOOAVOICE_ESSAI_PLANTAGE_S").ok().and_then(|v| v.parse::<u64>().ok())
    {
        let marker = config::local_data_dir()?.join(format!("gpu-en-cours-{}", std::process::id()));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(secs));
            warn!("ESSAI : arrêt brutal simulé pendant une inférence GPU");
            let _ = std::fs::write(&marker, std::process::id().to_string());
            std::process::abort();
        });
    }

    // 8. Boucle de messages, et événements de session (verrouillage, fermeture de session).
    let app = Rc::new(RefCell::new(app));
    let session_win = {
        let s = sink.clone();
        match session::SessionWindow::create(Box::new(move |locked| s.send(AppEvent::SessionLocked(locked)))) {
            Ok(w) => {
                let a = app.clone();
                #[cfg(windows)]
                w.on_end_session(Box::new(move || {
                    // Windows termine le processus au retour de WM_ENDSESSION : arrêt rapide ici.
                    info!("fermeture de la session Windows : arrêt rapide");
                    if let Ok(mut a) = a.try_borrow_mut() {
                        a.shutdown_now();
                    }
                }));
                // L'arrêt du poste attend que ce rappel rende vrai : tout est alors enregistré.
                #[cfg(target_os = "linux")]
                w.on_end_session(Box::new(move || {
                    let Ok(mut a) = a.try_borrow_mut() else { return false };
                    info!("fermeture de la session : arrêt rapide");
                    a.shutdown_now();
                    msgloop::quit();
                    true
                }));
                #[cfg(target_os = "macos")]
                {
                    let s = sink.clone();
                    w.on_end_session(Box::new(move || match a.try_borrow_mut() {
                        Ok(mut a) => {
                            info!("fermeture de la session : arrêt rapide");
                            a.shutdown_now();
                        }
                        Err(_) => {
                            warn!("fermeture de la session : l'application est occupée, arrêt demandé de nouveau");
                            s.send(AppEvent::FinDeSession);
                        }
                    }));
                }
                Some(w)
            }
            Err(e) => {
                warn!("fenêtre de session : {e:#}");
                None
            }
        }
    };
    // Un signal d'arrêt vaut une fin de session : une réunion en cours garde son enregistrement.
    #[cfg(unix)]
    {
        let s = sink.clone();
        let sur_arret = move |_| {
            // Une question ouverte occupe ce fil-là : elle vaut un refus.
            crate::sys::bureau::refuser_les_questions();
            s.send(AppEvent::FinDeSession);
        };
        if let Err(e) = crate::supervisor::sur_arret(sur_arret) {
            warn!("signaux d'arrêt non suivis : {e}");
        }
    }
    let a1 = app.clone();
    let a2 = app.clone();
    let mut on_wake = move || {
        let mut a = a1.borrow_mut();
        while let Ok(ev) = rx.try_recv() {
            a.handle(ev);
            a.maj_voix_possible();
            a.suivre_resumes();
        }
        a.refresh_ui();
    };
    let mut on_tick = move || {
        let mut a = a2.borrow_mut();
        a.housekeeping();
        a.suivre_resumes();
        a.refresh_ui();
    };
    info!("prêt (écoute coupée)");
    let code = msgloop::run(&mut on_wake, &mut on_tick);
    drop(on_wake);
    drop(on_tick);

    // 9. Arrêt dans l'ordre : UI, audio, moteur, sortie.
    drop(session_win);
    let app = Rc::try_unwrap(app).ok().map(RefCell::into_inner);
    if let Some(mut app) = app {
        app.shutdown_now();
    }
    drop(msgwin);
    info!(code, "arrêt propre");
    Ok(code)
}

fn model_path(models_dir: &std::path::Path, p: &std::path::Path) -> PathBuf {
    if p.is_absolute() { p.to_path_buf() } else { models_dir.join(p) }
}

/// Raccourcis de repli si un défaut est déjà pris par une autre application (ex. Ctrl+Alt+M).
const TOGGLE_FALLBACKS: &[&str] = &["Ctrl+Alt+Shift+Space", "Ctrl+Alt+Shift+F9"];
const ADD_FALLBACKS: &[&str] = &["Ctrl+Alt+Shift+M", "Ctrl+Alt+Shift+F10"];
/// Dit au choix d'une voix dans le menu.
const VOIX_EXEMPLE: &str = "Bonjour, voici ma voix. Le rendez-vous est à 14h30 : je le confirme ?";

/// Replis du raccourci du mode pilote (« O » comme ordre ; M, R, P déjà pris).
const PILOT_FALLBACKS: &[&str] = &["Ctrl+Alt+Shift+O", "Ctrl+Alt+Shift+F8"];

/// Erreur qui justifie d'essayer un raccourci de repli (pris ailleurs, ou caractère AltGr sur
/// cette disposition de clavier).
fn fallback_worthy(e: &hotkeys::HotkeyError) -> bool {
    matches!(e, hotkeys::HotkeyError::AlreadyRegistered(_) | hotkeys::HotkeyError::AltGrConflict(_))
}

/// Enregistre les raccourcis demandés ; si l'un est pris, essaie des replis pour celui-là seulement
/// (l'autre reste celui de l'utilisateur). En dernier recours, la bascule de l'écoute SEULE.
/// Renvoie les raccourcis réellement actifs (chaîne vide = aucun pour cette action).
fn apply_with_fallback(hk: &mut hotkeys::Hotkeys, wanted: &HotkeySettings) -> Result<HotkeySettings, hotkeys::HotkeyError> {
    let first = match hk.apply(wanted) {
        Ok(()) => return Ok(wanted.clone()),
        Err(e) => e,
    };
    if !fallback_worthy(&first) {
        return Err(first);
    }
    let mut candidates: Vec<HotkeySettings> = Vec::new();
    for a in ADD_FALLBACKS {
        candidates.push(HotkeySettings { toggle: wanted.toggle.clone(), add_selection: (*a).into() });
    }
    for t in TOGGLE_FALLBACKS {
        candidates.push(HotkeySettings { toggle: (*t).into(), add_selection: wanted.add_selection.clone() });
    }
    for t in TOGGLE_FALLBACKS {
        for a in ADD_FALLBACKS {
            candidates.push(HotkeySettings { toggle: (*t).into(), add_selection: (*a).into() });
        }
    }
    for c in candidates {
        if hk.apply(&c).is_ok() {
            return Ok(c);
        }
    }
    // Dernier recours : au moins la bascule de l'écoute, sans raccourci d'ajout.
    for t in std::iter::once(wanted.toggle.as_str()).chain(TOGGLE_FALLBACKS.iter().copied()) {
        if hk.apply_single(HotkeyAction::ToggleListening, t).is_ok() {
            return Ok(HotkeySettings { toggle: t.to_string(), add_selection: String::new() });
        }
    }
    Err(first)
}

/// Libellé d'un raccourci actif pour le menu et les bulles (« aucun » s'il n'y en a pas).
fn hotkey_label(spec: &str) -> String {
    if spec.trim().is_empty() { "aucun".into() } else { hotkeys::display_hotkey(spec) }
}

/// Ce qui dit un texte et rend son numéro : la voix du pilote (un compteur dans les tests).
trait Diseur {
    fn dire(&self, texte: &str) -> u64;
    /// Lecture demandée : attend plus longtemps la fin de la parole de l'utilisateur.
    fn lire(&self, texte: &str) -> u64;
}

impl Diseur for Voix {
    fn dire(&self, texte: &str) -> u64 {
        Voix::dire(self, texte)
    }
    fn lire(&self, texte: &str) -> u64 {
        Voix::lire(self, texte)
    }
}

/// Au-delà (une vingtaine de secondes de voix), un texte est une lecture longue : réponse de
/// ChatGPT ou bloc `[lire]`. Une première ligne ne dépasse jamais cette longueur.
const LECTURE_LONGUE: usize = 300;

/// Vrai si ce texte est une lecture demandée (elle attend plus longtemps la fin de la parole).
fn est_une_lecture(texte: &str, lecture: bool) -> bool {
    lecture || texte.chars().count() > LECTURE_LONGUE
}

/// Avertissement du début d'une lecture longue pendant que le micro écoute : il n'entend rien tant
/// que la voix parle, et voici comment la couper (sans la touche du pilote aussi). Une ligne, une
/// seule fois par état d'écoute (`deja`). None : texte court, micro coupé (rien ne se perd), ou
/// déjà montré.
fn bulle_de_lecture(texte: &str, ecoute: bool, touche: Option<&str>, deja: bool) -> Option<String> {
    if deja || !ecoute || texte.chars().count() <= LECTURE_LONGUE {
        return None;
    }
    let touche = touche.map(|t| format!("touche du pilote ({t}), ou ")).unwrap_or_default();
    Some(format!("Lecture à voix haute, rien n'est dicté pendant ce temps. Pour la couper : {touche}changez d'état d'écoute."))
}

/// Une bulle plus récente que cela est encore à lire : l'avertissement de lecture la reprend.
const BULLE_RECENTE: Duration = Duration::from_secs(2);

/// Ce que montre la bulle de l'avertissement de lecture : une bulle chasse la précédente, donc la
/// réponse écrite qui vient d'être affichée (`derniere` : texte, genre, âge) est reprise au-dessus
/// de l'avertissement, avec son genre. Sans bulle récente : l'avertissement seul.
fn bulle_avec_reponse(derniere: Option<(&str, ToastKind, Duration)>, avertissement: &str) -> (String, ToastKind) {
    match derniere {
        Some((t, genre, age)) if age < BULLE_RECENTE && !t.trim().is_empty() => (format!("{t}\n{avertissement}"), genre),
        _ => (avertissement.to_string(), ToastKind::Info),
    }
}

/// Bulle d'une lecture abandonnée : rien n'a été lu, et voici où la retrouver (la bulle de la
/// réponse a disparu depuis longtemps).
const LECTURE_ABANDONNEE: &str =
    "Lecture abandonnée (vous parliez encore) : rien n'a été lu. Dites « montre Claude », ou ouvrez ChatGPT, pour la lire.";

/// Un changement d'état d'écoute (raccourci, icône, raccourci du pilote) fait taire la voix : il
/// existe toujours un geste sans la touche du pilote. Sauf pendant un accord vocal : sa question
/// doit être dite en entier.
fn changement_d_etat_coupe_la_voix(accord_voix: bool) -> bool {
    !accord_voix
}

/// Applique cette règle à la voix `voix` (appelé à chaque changement d'état d'écoute).
fn couper_au_changement_d_etat(accord_voix: bool, voix: &crate::voix::Poignee) {
    if changement_d_etat_coupe_la_voix(accord_voix) {
        voix.couper();
    }
}

/// Confie `texte` à la voix, ou non : jamais pendant un accord vocal (`accord` : seule sa question
/// est dite, elle-même confiée avec `accord` à faux), ni quand la voix n'est pas permise (réunion,
/// session verrouillée) ou absente. Rend son numéro s'il lui a été confié.
fn confier<D: Diseur>(accord: bool, permise: bool, voix: Option<&D>, texte: &str) -> Option<u64> {
    confier_texte(accord, permise, voix, texte, false)
}

/// Le même ; `lecture` : lecture demandée (`Diseur::lire`).
fn confier_texte<D: Diseur>(accord: bool, permise: bool, voix: Option<&D>, texte: &str, lecture: bool) -> Option<u64> {
    if accord || !permise {
        return None;
    }
    voix.map(|v| if lecture { v.lire(texte) } else { v.dire(texte) })
}

/// Validation des raccourcis pour le dialogue (fonction simple, sans capture).
fn validate_hotkey(spec: &str) -> Result<(), String> {
    hotkeys::Hotkeys::validate(spec).map_err(|e| e.to_string())
}

impl App {
    fn init_ui(&mut self) {
        self.active_hotkeys = HotkeySettings { toggle: String::new(), add_selection: String::new() };
        match hotkeys::Hotkeys::new(self.sink.clone()) {
            Ok(mut hk) => {
                match apply_with_fallback(&mut hk, &self.cfg.hotkeys) {
                    Ok(used) => {
                        info!(
                            bascule = %hotkey_label(&used.toggle),
                            ajout = %hotkey_label(&used.add_selection),
                            "raccourcis enregistrés"
                        );
                        if used != self.cfg.hotkeys {
                            self.on_hotkey_fallback(&used);
                        }
                        self.active_hotkeys = used;
                    }
                    Err(e) => {
                        warn!("raccourcis : {e}");
                        toast::show(&format!("Aucun raccourci actif : {e}. Choisissez-en un dans Sooavoice : Réglages, Raccourcis clavier."), ToastKind::Warning);
                    }
                }
                self.apply_meeting_hotkeys(&mut hk);
                // Le mode pilote n'existe que sous Windows : ailleurs, la combinaison reste aux autres.
                if cfg!(windows) {
                    self.apply_pilot_hotkey(&mut hk);
                }
                self.hotkeys = Some(hk);
            }
            Err(e) => {
                warn!("raccourcis globaux indisponibles : {e:#}");
                #[cfg(not(windows))]
                if !raccourci_du_bureau(&self.data_dir) {
                    toast::show(
                        &format!("Raccourcis clavier indisponibles : {e:#}. Pour dicter, cliquez sur le bouton flottant ou passez par la fenêtre de Sooavoice."),
                        ToastKind::Warning,
                    );
                }
            }
        }
        // Sans cette demande, macOS livre du silence au lieu du micro.
        #[cfg(target_os = "macos")]
        if !sooavoice_mac::accordee(sooavoice_mac::Autorisation::Micro) {
            sooavoice_mac::demander(sooavoice_mac::Autorisation::Micro);
        }
        self.apply_pilot_key();
        self.apply_voix();
        let status = self.ui_status();
        match Tray::new(&status, &self.menu_state(), self.sink.clone()) {
            Ok(t) => {
                info!("icône de notification créée");
                self.tray = Some(t);
            }
            Err(e) => error!("icône de notification : {e:#}"),
        }
        if self.cfg.ui.float_visible {
            self.ensure_float();
        }
    }

    /// Un raccourci de la configuration est pris sur ce PC. Si c'était le raccourci PAR DÉFAUT,
    /// le repli est enregistré dans la configuration (la bulle ne reviendra pas à chaque démarrage) ;
    /// si l'utilisateur l'avait choisi lui-même, son choix est gardé et le repli ne vaut que pour
    /// cette session.
    fn on_hotkey_fallback(&mut self, used: &HotkeySettings) {
        let d = HotkeySettings::default();
        let mut persisted = self.cfg.hotkeys.clone();
        let mut changed = false;
        if used.toggle != self.cfg.hotkeys.toggle && self.cfg.hotkeys.toggle == d.toggle && !used.toggle.is_empty() {
            persisted.toggle = used.toggle.clone();
            changed = true;
        }
        if used.add_selection != self.cfg.hotkeys.add_selection
            && self.cfg.hotkeys.add_selection == d.add_selection
            && !used.add_selection.is_empty()
        {
            persisted.add_selection = used.add_selection.clone();
            changed = true;
        }
        let msg = if changed {
            self.cfg.hotkeys = persisted;
            self.save_config();
            format!(
                "Raccourci par défaut déjà pris sur ce PC : {} / {} enregistrés à la place (modifiables dans Réglages, Raccourcis clavier).",
                hotkey_label(&used.toggle),
                hotkey_label(&used.add_selection)
            )
        } else {
            format!(
                "Raccourci déjà pris par une autre application : {} / {} utilisés pour cette session. Pour en choisir un autre : Réglages, Raccourcis clavier.",
                hotkey_label(&used.toggle),
                hotkey_label(&used.add_selection)
            )
        };
        warn!("{msg}");
        toast::show(&msg, ToastKind::Warning);
    }

    fn ensure_float(&mut self) {
        if let Some(f) = self.float.as_mut() {
            f.set_visible(true);
            return;
        }
        let status = self.ui_status();
        match create_float_shown(self.cfg.ui.float_pos, self.cfg.ui.float_size, &status, self.sink.clone()) {
            Ok(f) => self.float = Some(f),
            Err(e) => error!("bouton flottant : {e:#}"),
        }
    }

    fn ui_status(&self) -> UiStatus {
        let listen = if self.busy {
            ListenState::Transcribing
        } else if self.mode.listening() || self.ptt_held {
            ListenState::Listening
        } else {
            ListenState::Off
        };
        // Une tâche du pilote se voit (point ambre) même hors du mode pilote.
        let task = matches!(self.pilot_phase, PilotPhase::Task | PilotPhase::Confirm);
        let pilot = (self.mode == Mode::Pilote || self.ptt_held || task).then_some(self.pilot_phase);
        UiStatus {
            listen,
            backend: self.backend.clone(),
            error: self.error.clone(),
            pilot,
            correction_auto: self.cfg.correcteur.correction_auto,
            reunion: self.meeting.live.as_ref().map(|l| l.is_paused()),
        }
    }

    fn menu_state(&self) -> MenuState {
        MenuState {
            mode: self.mode,
            hotkey_pilot: self.pilot_hotkey.clone(),
            pilot_hands_free: self.cfg.pilot.ecoute == PilotListen::MainsLibres,
            pilot_key: self.ptt_key.as_ref().map(|k| k.label.clone()).unwrap_or_default(),
            voix: self.cfg.pilot.voix,
            voix_nom: self.cfg.pilot.voix_nom.clone(),
            float_visible: self.cfg.ui.float_visible,
            autostart: self.autostart,
            cpu_only: !self.cfg.engine.prefer_gpu,
            quality_first: self.cfg.engine.gpu_slow_ms == 0,
            devices: self.devices.clone(),
            selected_device: self.cfg.audio.device.clone(),
            hotkey_toggle: if self.active_hotkeys.toggle.trim().is_empty() {
                String::new()
            } else {
                hotkeys::display_hotkey(&self.active_hotkeys.toggle)
            },
            backend: self.backend.clone(),
            sans_fenetre: self.sans_webview2,
            paste_command: self.cfg.commands.paste_enabled,
            clean_command: self.cfg.commands.clean_enabled,
            clean_all_command: self.cfg.commands.clean_all_enabled,
            enter_command: self.cfg.commands.enter_enabled,
            correct_command: self.cfg.commands.correct_enabled,
            correction_auto: self.cfg.correcteur.correction_auto,
            apercu_direct: self.cfg.ui.apercu_direct,
            delai_silence_s: self.cfg.correcteur.delai_silence_s,
            enter_accept_soit: self.cfg.commands.enter_accept_soit,
            legacy_sooa: self.cfg.commands.legacy_sooa,
            clean_words: self.cfg.commands.clean_words,
            meeting: MeetingMenu {
                active: self.meeting.live.is_some(),
                paused: self.meeting.live.as_ref().is_some_and(|l| l.is_paused()),
                finishing: self.meeting.finishing(),
                naming: self.meeting.finished.is_some(),
                hotkey_toggle: self.meeting.hotkey_toggle.clone(),
                hotkey_pause: self.meeting.hotkey_pause.clone(),
            },
            dictation_malagasy: crate::malgache::wants_malagasy(&self.cfg.engine.dictation_language),
        }
    }

    fn refresh_ui(&mut self) {
        // Jamais de correction auto en mode pilote ni pendant une réunion.
        let bloque = self.mode == Mode::Pilote || self.meeting.live.is_some();
        self.correction_auto.bloque.store(bloque, Ordering::Relaxed);
        let status = self.ui_status();
        let menu = self.menu_state();
        if let Some(t) = self.tray.as_mut() {
            t.set_status(&status);
            t.set_menu_state(&menu);
        }
        if let Some(f) = self.float.as_mut() {
            f.set_status(&status);
            f.set_meeting(self.meeting.live.is_some());
        }
        self.installer_maj();
        self.montrer_etat();
    }

    /// Carré du bouton flottant ou case du menu : allume ou éteint le mode « correction auto ».
    fn toggle_correction_auto(&mut self) {
        let on = !self.cfg.correcteur.correction_auto;
        self.regler_correction_auto(on);
        toast::show(&texte_correction_auto(on, self.cfg.correcteur.delai_silence_s), ToastKind::Info);
        self.refresh_ui();
    }

    /// Vrai si le réglage est enregistré (de même pour les autres `regler_…`).
    fn regler_correction_auto(&mut self, on: bool) -> bool {
        self.cfg.correcteur.correction_auto = on;
        self.correction_auto.actif.store(on, Ordering::Relaxed);
        info!(actif = on, "mode correction auto");
        let enregistre = self.save_config();
        if on && let Some(s) = self.correct_service.as_ref() {
            // Le modèle se charge pendant que l'utilisateur dicte sa première phrase.
            s.handle().prechauffer();
        }
        enregistre
    }

    fn montrer_bouton(&mut self, on: bool) -> bool {
        self.cfg.ui.float_visible = on;
        if on {
            self.ensure_float();
        } else if let Some(f) = self.float.as_mut() {
            f.set_visible(false);
        }
        self.save_config()
    }

    fn regler_demarrage(&mut self, on: bool) -> Result<(), String> {
        autostart::set_enabled(on).map_err(|e| format!("{} : {e:#}", textes::DEMARRAGE))?;
        self.autostart = autostart::is_enabled().unwrap_or(on);
        #[cfg(windows)]
        info!(actif = self.autostart, "démarrage avec Windows");
        #[cfg(not(windows))]
        info!(actif = self.autostart, "démarrage avec la session");
        Ok(())
    }

    fn choisir_micro(&mut self, d: Option<DeviceId>) -> bool {
        self.cfg.audio.device = d.clone();
        let enregistre = self.save_config();
        if self.mode.listening()
            && let Some(a) = self.audio.as_ref()
        {
            a.start(CaptureSource::Microphone(d));
        }
        enregistre
    }

    fn regler_priorite_qualite(&mut self, on: bool) -> bool {
        self.cfg.engine.gpu_slow_ms = if on { 0 } else { crate::types::EngineSettings::default().gpu_slow_ms };
        let enregistre = self.save_config();
        if let Some(e) = self.engine.as_ref() {
            e.set_slow_ms(self.cfg.engine.gpu_slow_ms);
        }
        info!(actif = on, "priorité à la qualité");
        enregistre
    }

    fn regler_processeur_seul(&mut self, cpu: bool) -> bool {
        self.cfg.engine.prefer_gpu = !cpu;
        let enregistre = self.save_config();
        if let Some(e) = self.engine.as_ref() {
            e.force_cpu(cpu);
        }
        info!(processeur = cpu, "choix du processeur ou de la carte graphique");
        enregistre
    }

    /// Enregistre config.toml. Pendant un chargement du modèle malgache (menu ou démarrage),
    /// `dictation_language` y est écrit "fr" quoi que dise la mémoire : si sherpa termine le
    /// processus pendant ce chargement, le lancement suivant repart en français au lieu de
    /// replanter. "mg" n'est écrit qu'à la réponse `DictationMode` réussie. Faux (et une bulle) si
    /// l'écriture échoue.
    fn save_config(&self) -> bool {
        let saved = if self.mg_menu.awaiting_load() && !self.cfg.engine.dictation_language.eq_ignore_ascii_case("fr") {
            let mut c = self.cfg.clone();
            c.engine.dictation_language = "fr".into();
            c.save(&self.cfg_path)
        } else {
            self.cfg.save(&self.cfg_path)
        };
        if let Err(e) = &saved {
            warn!("sauvegarde de la configuration : {e:#}");
            toast::show(&format!("Configuration non enregistrée : {e:#}"), ToastKind::Error);
        }
        saved.is_ok()
    }

    fn handle(&mut self, ev: AppEvent) {
        // Essais en cours par le canal du pilote : bulles et questions leur sont rendues (la voix
        // l'est par `prononcer`, qui sait si le texte a vraiment été confié à la voix).
        if let Some(p) = self.pilot.as_ref() {
            crate::pilot::canal::observer(p, &ev);
        }
        match ev {
            AppEvent::TrayClick if self.meeting.live.is_some() => self.dictation_blocked(),
            AppEvent::Hotkey(HotkeyAction::ToggleListening | HotkeyAction::TogglePilot) | AppEvent::Float(FloatEvent::Clicked)
                if self.meeting.live.is_some() =>
            {
                self.dictation_blocked()
            }
            AppEvent::Hotkey(HotkeyAction::TogglePilot) => self.toggle_pilot(),
            AppEvent::Pilot(ev) => self.on_pilot(ev),
            AppEvent::PilotKey(down) => self.on_pilot_key(down),
            AppEvent::Hotkey(HotkeyAction::MeetingToggle) => self.meeting_toggle(),
            AppEvent::Hotkey(HotkeyAction::MeetingPause) => self.meeting_pause_toggle(),
            AppEvent::MeetingLive(t) => self.on_meeting_live(t),
            AppEvent::MeetingAudio(origin, ev) => self.on_meeting_audio(origin, ev),
            AppEvent::MeetingUi(a) => self.on_meeting_ui(a),
            AppEvent::MeetingProgress(p) => {
                if let Some(w) = &self.meeting.window {
                    w.set_phase(MeetingPhase::Finalizing(p));
                }
            }
            AppEvent::MeetingFinal(r) => self.on_meeting_final(r),
            AppEvent::MotsTrouves(o) => self.on_mots_trouves(&o),
            AppEvent::VoirMots => self.voir_les_mots(),
            AppEvent::Resume { dossier, quoi } => self.on_resume(dossier, quoi),
            AppEvent::LireReunion(nom) => self.aller_a(fin::Destination::Lire(nom)),
            AppEvent::ReprendreReunion(id) => {
                if let Err(e) = self.reprendre_interrompue(&id) {
                    toast::show(e, ToastKind::Warning);
                }
            }
            AppEvent::Maj(e) => self.on_maj(e),
            AppEvent::SignalerProbleme => self.signaler_un_probleme(),
            AppEvent::HistoriqueAjout => self.relire_dictees(),
            AppEvent::Form(f) => self.on_form(f),
            AppEvent::TrayClick => {
                // Un double-clic (geste courant sur une icône) ne doit basculer qu'une fois.
                let dbl = crate::sys::bureau::delai_double_clic();
                if self.last_tray_click.is_some_and(|t| t.elapsed() < dbl) {
                    self.last_tray_click = None;
                    return;
                }
                self.last_tray_click = Some(Instant::now());
                self.set_mode(self.mode.after_toggle());
            }
            AppEvent::Hotkey(HotkeyAction::ToggleListening) | AppEvent::Float(FloatEvent::Clicked) => {
                self.set_mode(self.mode.after_toggle())
            }
            AppEvent::SelectionCaptured(t) => {
                // Ajout à confirmer : une sélection prise par erreur n'entre pas dans le prompt.
                let words: Vec<String> = self.vocab.words().iter().rev().cloned().collect();
                dialogs::open_add_word(Some(&t), &words, self.sink.clone());
            }
            AppEvent::SessionLocked(locked) => self.on_session_lock(locked),
            #[cfg(unix)]
            AppEvent::FinDeSession => {
                info!("signal d'arrêt reçu : arrêt rapide");
                self.shutdown_now();
                msgloop::quit();
            }
            AppEvent::Hotkey(HotkeyAction::AddSelectionToVocab) => self.capture_selection(),
            AppEvent::Menu(m) => self.on_menu(m),
            AppEvent::Float(FloatEvent::ToggleCorrectionAuto) => self.toggle_correction_auto(),
            AppEvent::Float(FloatEvent::Moved { x, y }) => {
                self.cfg.ui.float_pos = Some((x, y));
                self.save_config();
            }
            AppEvent::Float(FloatEvent::ContextMenu { x, y }) => {
                self.refresh_devices();
                self.refresh_ui();
                if let (Some(t), Some(f)) = (self.tray.as_ref(), self.float.as_ref()) {
                    // Sous Windows et Linux, bloquant jusqu'à la fermeture du menu, qui a mis le bouton au
                    // premier plan : on rend la main à la fenêtre où l'utilisateur travaillait.
                    t.show_menu_at(f.hwnd(), x, y);
                    userinput::restore_foreground_after_menu();
                }
            }
            AppEvent::Audio(a) => self.on_audio(a),
            AppEvent::Engine(e) => self.on_engine(e),
            AppEvent::Output(o) => self.on_output(o),
            AppEvent::Dialog(d) => self.on_dialog(d),
            AppEvent::SecondInstance => self.ouvrir_fenetre(),
            AppEvent::Principale(e) => self.on_principale(e),
            AppEvent::Fin(e) => self.on_fin(e),
            AppEvent::Housekeeping => self.housekeeping(),
            AppEvent::Notify { text, kind } => {
                toast::show(&text, kind);
                self.derniere_bulle = Some((text, kind, Instant::now()));
            }
            AppEvent::NotifyAction { text, kind, action } => toast::show_action(&text, kind, action),
            AppEvent::Relay(r) => self.on_relay(r),
        }
    }

    /// Passe dans l'état demandé : micro coupé, dictée ou pilote (trois états exclusifs). Sortir
    /// du mode pilote arrête sa tâche en cours.
    fn set_mode(&mut self, m: Mode) {
        if m == self.mode {
            return;
        }
        if m == Mode::Pilote && self.pilot.is_none() {
            toast::show("Mode pilote indisponible (voir le journal).", ToastKind::Error);
            return;
        }
        if m.listening() && !self.mode.listening() {
            if !self.start_listening() {
                return;
            }
        } else if !m.listening() && self.mode.listening() {
            self.stop_listening();
        }
        let was = self.mode;
        self.mode = m;
        couper_au_changement_d_etat(self.accord_voix, crate::voix::poignee());
        // Nouvel état : la prochaine lecture longue y est annoncée de nouveau.
        self.lecture_annoncee.set(false);
        // Le micro suit maintenant l'état, plus la touche du pilote.
        self.ptt_mic = false;
        crate::vad::set_pilot_capture(m == Mode::Pilote);
        if let Some(p) = self.pilot.as_ref() {
            // Avant toute phrase encore en cours de transcription : celle-ci n'agira pas, même si
            // le mode pilote est rouvert avant la fin de sa transcription (segments d'avant).
            p.set_active_since(m == Mode::Pilote, crate::vad::next_segment_id());
        }
        if was == Mode::Pilote {
            self.pilot_stop("sortie du mode pilote");
        }
        if m == Mode::Pilote {
            self.pilot_before = was;
            if let Some(p) = self.pilot.as_ref() {
                p.check_model();
            }
        }
        info!(etat = m.label(), "état d'écoute");
    }

    /// Raccourci du mode pilote : entre en pilote, ou revient à l'état d'avant.
    fn toggle_pilot(&mut self) {
        self.set_mode(self.mode.after_pilot_toggle(self.pilot_before));
    }

    /// Touche du pilote (`[pilot] touche`) : fil de surveillance, et pilote sourd hors de la touche
    /// si c'est l'écoute choisie. Sans touche utilisable, il reste mains libres.
    fn apply_pilot_key(&mut self) {
        let name = self.cfg.pilot.touche.trim().to_string();
        self.lacher_la_touche();
        if self.pilot.is_some() && !name.is_empty() {
            match crate::win::ptt::PttKey::spawn(&name, self.sink.clone()) {
                Ok(k) => {
                    info!(touche = %k.label, "touche du pilote surveillée");
                    self.ptt_key = Some(k);
                }
                Err(e) => warn!("touche du pilote : {e:#}"),
            }
        }
        self.apply_pilot_listen();
    }

    /// N'écoute plus la touche. Si elle est enfoncée, son relâchement ne sera plus vu : le micro
    /// ouvert pour elle seule est refermé ici.
    fn lacher_la_touche(&mut self) {
        self.ptt_key = None;
        if self.ptt_held {
            self.on_pilot_key(false);
            self.ptt_held = false;
        }
    }

    fn apply_pilot_listen(&self) {
        crate::vad::set_pilot_key_only(self.cfg.pilot.ecoute == PilotListen::Touche && self.ptt_key.is_some());
    }

    /// Touche du pilote enfoncée ou relâchée : le découpage suit la touche de lui-même
    /// (`vad::set_ptt`) ; ici, le micro est ouvert le temps de la phrase s'il était coupé.
    fn on_pilot_key(&mut self, down: bool) {
        if self.meeting.live.is_some() {
            if down {
                self.dictation_blocked();
            }
            return;
        }
        if down {
            // Touche du pilote (Ctrl droit par défaut, touche de modification que `userinput` ne
            // compte pas) : un ordre va suivre, ce qui a été tapé n'est plus effaçable.
            self.listen_epoch.fetch_add(1, Ordering::Relaxed);
            if !self.mode.listening() && !self.ptt_mic {
                if !self.start_listening() {
                    return;
                }
                self.ptt_mic = true;
            }
            self.ptt_held = true;
        } else {
            self.ptt_held = false;
            if std::mem::take(&mut self.ptt_mic) {
                self.stop_listening();
            }
        }
    }

    /// Démarre ou arrête la voix du pilote selon `[pilot] voix`, ou lui donne ses réglages.
    fn apply_voix(&mut self) {
        if !self.cfg.pilot.voix || self.pilot.is_none() {
            if let Some(v) = self.voix.take() {
                v.arreter();
            }
            return;
        }
        let r = Reglage::new(&self.cfg.pilot.voix_nom, self.cfg.pilot.voix_vitesse as f32);
        match &self.voix {
            Some(v) => v.regler(r),
            // Une lecture demandée attend le vrai silence d'une dictée (`lecture_doit_attendre`).
            None => {
                let (occupe, occupe_lecture) = (crate::vad::user_speaking, crate::vad::lecture_doit_attendre);
                match Voix::demarrer_avec(r, crate::voix::poignee().clone(), occupe, occupe_lecture, Some(self.abandon_de_lecture())) {
                    Ok(v) => self.voix = Some(v),
                    Err(e) => warn!("voix du pilote indisponible : {e:#}"),
                }
            }
        }
    }

    /// Ce que fait la voix quand elle abandonne une lecture demandée : une bulle, jamais le silence.
    fn abandon_de_lecture(&self) -> crate::voix::Abandon {
        let sink = self.sink.clone();
        Box::new(move || sink.send(AppEvent::Notify { text: LECTURE_ABANDONNEE.into(), kind: ToastKind::Warning }))
    }

    /// Dit ce qui se dit de `texte` : la première ligne, puis le bloc `[lire]` en entier s'il y en
    /// a un.
    fn dire(&self, texte: &str) {
        for t in crate::pilot::parole::dits(texte) {
            self.prononcer(&t, false);
        }
    }

    /// Dit `texte` tel quel (déjà préparé pour la voix). Une lecture (réponse de ChatGPT, bloc
    /// `[lire]`) attend jusqu'à une minute que l'utilisateur se taise ; longue, elle est annoncée
    /// par une bulle si le micro écoute (une fois par état d'écoute, sous la réponse écrite qui
    /// vient d'être affichée). Jamais pendant une réunion (elle
    /// enregistre les haut-parleurs), ni session verrouillée, ni pendant un accord vocal (seule sa
    /// question est dite, quel que soit le chemin du texte) : la bulle suffit. Les essais en cours
    /// apprennent si le texte a été confié à la voix, et sous quel numéro. `lecture` : réponse de
    /// ChatGPT à lire.
    fn prononcer(&self, texte: &str, lecture: bool) {
        let n = confier_texte(self.accord_voix, self.voix_permise(), self.voix.as_ref(), texte, est_une_lecture(texte, lecture));
        // Lecture longue confiée à la voix alors que le micro écoute : il sera sourd tout ce temps.
        if n.is_some()
            && let Some(b) =
                bulle_de_lecture(texte, self.mode.listening(), self.ptt_key.as_ref().map(|k| k.label.as_str()), self.lecture_annoncee.get())
        {
            self.lecture_annoncee.set(true);
            let derniere = self.derniere_bulle.as_ref().map(|(t, genre, quand)| (t.as_str(), *genre, quand.elapsed()));
            let (bulle, genre) = bulle_avec_reponse(derniere, &b);
            toast::show(&bulle, genre);
        }
        // Mesure : relie la phrase (journal du pilote) au texte numéro `n` de la voix. Jamais le texte.
        info!(texte = ?n, lecture, caracteres = texte.chars().count(), "voix : texte du pilote à dire");
        if let Some(p) = self.pilot.as_ref() {
            crate::pilot::canal::voix_observee(p, texte, n, lecture);
        }
    }

    /// Bureau relu aussi : Windows signale une reconnexion alors que l'écran reste verrouillé.
    fn voix_permise(&self) -> bool {
        self.meeting.live.is_none() && !self.locked && foreground::input_desktop_is_default()
    }

    /// Dit au pilote si une question peut être dite maintenant (mêmes conditions que `dire`, le
    /// bureau de saisie étant relu par le pilote lui-même) et si un oui peut lui parvenir : sinon,
    /// un accord vocal demandé est refusé au lieu d'attendre une réponse impossible. Lui dit aussi
    /// si ce oui peut être dit sans la touche (mode pilote en mains libres).
    fn maj_voix_possible(&self) {
        if let Some(p) = self.pilot.as_ref() {
            let touche = self.ptt_key.is_some();
            let sans_touche = self.mode == Mode::Pilote && !(self.cfg.pilot.ecoute == PilotListen::Touche && touche);
            p.set_sans_touche(sans_touche);
            p.set_voix_possible(self.voix.is_some() && self.meeting.live.is_none() && !self.locked && (sans_touche || touche));
        }
    }

    /// Arrête la tâche du pilote en cours, s'il y en a une.
    fn pilot_stop(&self, why: &'static str) {
        if let Some(p) = self.pilot.as_ref() {
            p.stop_task(why);
        }
    }

    /// Coupe tout (verrouillage, erreur audio) sans passer par l'audio : état coupé, pilote arrêté.
    fn force_off(&mut self, why: &'static str) {
        self.mode = Mode::Coupe;
        self.ptt_mic = false;
        self.ptt_held = false;
        crate::vad::set_pilot_capture(false);
        if let Some(p) = self.pilot.as_ref() {
            p.set_active(false);
        }
        self.pilot_stop(why);
    }

    fn on_pilot(&mut self, ev: PilotEvent) {
        match ev {
            PilotEvent::Phase(p) => {
                self.pilot_phase = p;
                // Pendant une tâche, les bulles laissent passer les clics de Freefall.
                toast::set_click_through(matches!(p, PilotPhase::Task | PilotPhase::Confirm));
            }
            // Question gardée à l'écran jusqu'à la réponse, réaffichée après une autre bulle.
            PilotEvent::Question(q) => {
                if q.is_none() {
                    self.accord_voix = false;
                }
                toast::set_sticky(q.as_deref().map(|t| (t, ToastKind::Warning)));
                if let Some(q) = q {
                    self.dire(&q);
                }
            }
            // Question d'un accord : affichée jusqu'à la réponse. La voix est coupée et sa file
            // vidée, puis la question lui est confiée mot pour mot (sans `parole::dits`, qui
            // abrège), suivie de la consigne ; jusqu'à la fin de l'accord, elle ne dira rien d'autre.
            // Le pilote reçoit les numéros des deux textes : il suit ce qui en est réellement sorti
            // avant d'accepter un oui. Impossible à dire : il refuse l'accord.
            PilotEvent::QuestionAccord { id, texte, consigne } => {
                // Ce qui se disait (réponse de Claude, lecture de ChatGPT) est coupé et ne sera
                // pas repris : dit par une bulle, jamais perdu sans un mot.
                if !self.accord_voix && crate::voix::poignee().parle() {
                    toast::show("Ce qui se disait est coupé par la demande d'accord et ne sera pas repris : le texte reste à l'écran.", ToastKind::Info);
                }
                self.accord_voix = true;
                let entier = format!("{texte} {consigne}");
                toast::set_sticky(Some((&entier, ToastKind::Warning)));
                crate::voix::poignee().couper();
                let permise = self.voix_permise();
                let confiee = confier(false, permise, self.voix.as_ref(), &texte).zip(confier(false, permise, self.voix.as_ref(), &consigne));
                if let Some(p) = self.pilot.as_ref() {
                    match confiee {
                        Some((question, consigne)) => p.question_confiee(id, question, consigne),
                        None => p.question_muette(id),
                    }
                    crate::pilot::canal::voix_observee(p, &entier, confiee.map(|c| c.0), false);
                }
            }
            PilotEvent::Dire(t) => self.dire(&t),
            PilotEvent::Lire(t) => self.prononcer(&t, true),
            PilotEvent::Taire => crate::voix::poignee().couper(),
            // Ordre exécuté, tâche finie : le pilote a pu changer le champ par des saisies
            // injectées, que `userinput` ne compte pas. Ce qui a été tapé n'est plus effaçable ni
            // corrigeable (« Fafao », « Amboary », correction auto).
            PilotEvent::Handled { .. } | PilotEvent::TaskEnded { .. } => {
                self.listen_epoch.fetch_add(1, Ordering::Relaxed);
            }
            PilotEvent::Progress(_) | PilotEvent::AutoConfirmed(_) | PilotEvent::Resultat { .. } => {}
        }
    }

    /// Met le micro en route (dictée ou pilote). Faux si impossible (audio, moteur).
    fn start_listening(&mut self) -> bool {
        if self.audio.is_none() {
            self.retry_audio();
        }
        let Some(audio) = self.audio.as_ref() else {
            let why = self.audio_unavailable.clone().unwrap_or_else(|| "audio indisponible".into());
            toast::show(&format!("Écoute impossible : {why}"), ToastKind::Error);
            return false;
        };
        if matches!(self.backend, BackendState::Unavailable { .. }) {
            toast::show(
                &format!("Transcription impossible : {}. « Réessayer la transcription » est dans le menu de l'icône.", self.backend.motif()),
                ToastKind::Error,
            );
            return false;
        }
        // Ce qui a été tapé avant cette mise en route n'est plus effaçable par « Sooaclean ».
        self.listen_epoch.fetch_add(1, Ordering::Relaxed);
        audio.start(CaptureSource::Microphone(self.cfg.audio.device.clone()));
        info!("écoute activée");
        if let Some(e) = self.engine.as_ref() {
            e.set_listening(true);
        }
        true
    }

    /// Coupe le micro : la phrase en cours est vidée, transcrite puis livrée (audio.rs).
    fn stop_listening(&mut self) {
        if let Some(audio) = self.audio.as_ref() {
            audio.stop();
        }
        self.error = self.audio_unavailable.clone();
        info!("écoute coupée");
        if let Some(e) = self.engine.as_ref() {
            e.set_listening(false);
        }
    }

    /// Le modèle VAD manquait au lancement : nouvel essai (après scripts\fetch-models.ps1).
    fn retry_audio(&mut self) {
        let Some(tx) = self.seg_tx.clone() else { return };
        match ouvrir_audio(self.vad_path.clone(), &self.cfg, tx, self.sink.clone(), &self.apercu) {
            Ok(a) => {
                info!("audio disponible (modèle VAD chargé)");
                self.audio = Some(a);
                self.audio_unavailable = None;
                self.error = None;
            }
            Err(e) => {
                let msg = format!(
                    "modèle VAD introuvable ou invalide ({}) : {} ({e:#})",
                    self.vad_path.display(),
                    crate::engine::OBTENIR_LES_MODELES
                );
                self.audio_unavailable = Some(msg);
            }
        }
    }

    /// Verrouillage (Win+L), déconnexion de la console ou d'une session à distance : l'écoute est
    /// coupée SANS garder la phrase en cours ni les phrases en attente (rien n'est tapé, rien n'entre
    /// dans l'historique). Au retour, l'écoute reste coupée et une bulle le dit.
    fn on_session_lock(&mut self, locked: bool) {
        self.locked = locked;
        if locked {
            crate::voix::poignee().couper();
            // Une tâche du pilote s'arrête aussi (rien ne doit agir sur une session verrouillée).
            self.pilot_stop("session verrouillée");
            if self.mode.listening() || self.ptt_mic {
                if let Some(a) = self.audio.as_ref() {
                    a.stop_discard();
                } else {
                    crate::vad::discard_all_pending();
                }
                if let Some(e) = self.engine.as_ref() {
                    e.set_listening(false);
                }
                self.force_off("session verrouillée");
                self.busy = false;
                self.stopped_by_lock = true;
                info!("session verrouillée : écoute coupée, phrases en cours jetées");
            }
        } else if std::mem::take(&mut self.stopped_by_lock) {
            info!("session rouverte : écoute toujours coupée");
            toast::show(
                "L'écoute a été coupée au verrouillage de la session (rien de ce qui a été dit n'a été tapé). Réactivez-la avec le raccourci.",
                ToastKind::Info,
            );
        }
    }

    fn capture_selection(&self) {
        let sink = self.sink.clone();
        let r = std::thread::Builder::new().name("sv-selection".into()).spawn(move || {
            let res = {
                let _g = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                selection::capture_selection(Duration::from_millis(400))
            };
            match res {
                Ok(Some(t)) => sink.send(AppEvent::SelectionCaptured(t)),
                Ok(None) => sink.send(AppEvent::Notify {
                    text: "Aucun texte sélectionné : sélectionnez un mot puis refaites le raccourci.".into(),
                    kind: ToastKind::Warning,
                }),
                Err(e) => sink.send(AppEvent::Notify {
                    text: format!("Copie de la sélection impossible : {e:#}"),
                    kind: ToastKind::Error,
                }),
            }
        });
        if let Err(e) = r {
            warn!("thread de capture : {e}");
        }
    }

    fn on_menu(&mut self, m: MenuAction) {
        match m {
            MenuAction::SetMode(m) if self.meeting.live.is_some() => {
                // Seul « Micro coupé » reste cliquable : c'est déjà le cas.
                if m != self.mode {
                    self.dictation_blocked();
                }
                userinput::restore_foreground_after_menu();
            }
            MenuAction::OuvrirFenetre => self.ouvrir_fenetre(),
            MenuAction::MeetingToggle => {
                self.meeting_toggle();
                userinput::restore_foreground_after_menu();
            }
            MenuAction::MeetingPause => {
                self.meeting_pause_toggle();
                userinput::restore_foreground_after_menu();
            }
            MenuAction::Nommer => self.nommer(),
            MenuAction::Voiceprints => self.open_voiceprints(),
            MenuAction::OpenMeetingsDir => {
                let dir = self.dossier_reunions();
                let _ = std::fs::create_dir_all(&dir);
                if let Err(e) = ouvrir_dossier(&dir) {
                    toast::show(&e, ToastKind::Error);
                }
            }
            MenuAction::Quit if !self.confirm_quit_meeting() => {}
            MenuAction::SetMode(m) => {
                self.set_mode(m);
                // Le menu a pris le premier plan : on le rend à la fenêtre de travail.
                userinput::restore_foreground_after_menu();
            }
            MenuAction::TogglePilotHandsFree => {
                let free = self.cfg.pilot.ecoute != PilotListen::MainsLibres;
                self.regler_ecoute(free);
                let key = self.ptt_key.as_ref().map_or("la touche", |k| k.label.as_str());
                let msg = if free {
                    "Pilote mains libres : en mode pilote, tout ce que vous dites est un ordre.".to_string()
                } else {
                    format!("Pilote : maintenez {key} pour parler, relâchez pour envoyer.")
                };
                toast::show(&msg, ToastKind::Info);
                userinput::restore_foreground_after_menu();
            }
            MenuAction::ToggleVoix => {
                let on = !self.cfg.pilot.voix;
                self.regler_voix(on);
                toast::show(if on { "Réponses à voix haute activées." } else { "Réponses à voix haute coupées." }, ToastKind::Info);
                userinput::restore_foreground_after_menu();
            }
            MenuAction::SetVoix(nom) => {
                self.regler_voix_nom(nom);
                userinput::restore_foreground_after_menu();
            }
            MenuAction::AddWord => {
                let words: Vec<String> = self.vocab.words().iter().rev().cloned().collect();
                dialogs::open_add_word(None, &words, self.sink.clone())
            }
            MenuAction::Replacements => {
                self.regle_a_confirmer = None;
                dialogs::open_replacements(self.vocab.replacements(), self.sink.clone())
            }
            MenuAction::History => match self.history.recent(dialogs::HISTORY_MAX) {
                Ok(entries) => dialogs::open_history(&entries),
                Err(e) => toast::show(&format!("Historique illisible : {e:#}"), ToastKind::Error),
            },
            MenuAction::Hotkeys => dialogs::open_hotkeys(&self.active_hotkeys, validate_hotkey, self.sink.clone()),
            MenuAction::ToggleFloat => {
                self.montrer_bouton(!self.cfg.ui.float_visible);
                userinput::restore_foreground_after_menu();
            }
            MenuAction::ToggleAutostart => {
                if let Err(e) = self.regler_demarrage(!self.autostart) {
                    toast::show(&e, ToastKind::Error);
                }
            }
            MenuAction::SelectDevice(d) => {
                self.choisir_micro(d);
            }
            MenuAction::ToggleQualityFirst => {
                let on = self.cfg.engine.gpu_slow_ms != 0;
                self.regler_priorite_qualite(on);
                let msg = if on { "Priorité à la qualité : la carte graphique est gardée, même lente." } else { "Priorité à la vitesse : repli sur le processeur si la carte est lente." };
                toast::show(msg, ToastKind::Info);
                userinput::restore_foreground_after_menu();
            }
            MenuAction::ToggleCpuOnly => {
                let cpu = self.cfg.engine.prefer_gpu;
                self.regler_processeur_seul(cpu);
                let msg = if cpu { "Transcription sur le processeur." } else { "Transcription sur la carte graphique, si elle convient." };
                toast::show(msg, ToastKind::Info);
                userinput::restore_foreground_after_menu();
            }
            MenuAction::RetryGpu => {
                if let Some(e) = self.engine.as_ref() {
                    e.retry_gpu();
                }
            }
            MenuAction::TogglePasteCommand => {
                self.regler_commande(Commande::Colle, !self.cfg.commands.paste_enabled);
                userinput::restore_foreground_after_menu();
            }
            MenuAction::PairRelay => self.open_pairing(),
            MenuAction::ToggleCleanCommand => {
                self.regler_commande(Commande::Efface, !self.cfg.commands.clean_enabled);
                userinput::restore_foreground_after_menu();
            }
            MenuAction::ToggleCleanAllCommand => {
                self.regler_commande(Commande::EffaceTout, !self.cfg.commands.clean_all_enabled);
                userinput::restore_foreground_after_menu();
            }
            MenuAction::ToggleEnterCommand => {
                self.regler_commande(Commande::Entree, !self.cfg.commands.enter_enabled);
                userinput::restore_foreground_after_menu();
            }
            MenuAction::ToggleCorrectCommand => {
                self.regler_commande(Commande::Corrige, !self.cfg.commands.correct_enabled);
                userinput::restore_foreground_after_menu();
            }
            MenuAction::ToggleApercu => {
                let on = !self.cfg.ui.apercu_direct;
                self.regler_apercu(on);
                let malgache = crate::malgache::wants_malagasy(&self.cfg.engine.dictation_language);
                let autre_pc = on && crate::distant::Distant::nouveau().is_some_and(|d| d.nom().is_some());
                toast::show(texte_apercu(on, &self.backend, malgache, autre_pc), ToastKind::Info);
                userinput::restore_foreground_after_menu();
            }
            MenuAction::ToggleCorrectionAuto => {
                self.toggle_correction_auto();
                userinput::restore_foreground_after_menu();
            }
            MenuAction::SetDelaiSilence(n) => {
                self.regler_delai_silence(n);
                if self.cfg.correcteur.correction_auto {
                    toast::show(&texte_correction_auto(true, self.cfg.correcteur.delai_silence_s), ToastKind::Info);
                }
                userinput::restore_foreground_after_menu();
            }
            MenuAction::ToggleEnterSoit => {
                let on = !self.cfg.commands.enter_accept_soit;
                self.cfg.commands.enter_accept_soit = on;
                self.enter_accept_soit.store(on, Ordering::Relaxed);
                info!(actif = on, "« Soit valide » accepté pour « Sooa valide »");
                self.save_config();
                userinput::restore_foreground_after_menu();
            }
            MenuAction::SetCleanWords(n) => {
                self.regler_mots_effaces(n);
                userinput::restore_foreground_after_menu();
            }
            MenuAction::OpenDataDir => {
                if let Err(e) = ouvrir_dossier(&self.data_dir) {
                    toast::show(&e, ToastKind::Error);
                }
            }
            MenuAction::LearnCommands => self.learn_commands(),
            MenuAction::ToggleDictationMalagasy => self.toggle_dictation_malagasy(),
            MenuAction::Quit => msgloop::quit(),
        }
    }

    /// « Apprendre les commandes vocales… » : console `apprendre-commandes`, qui arrête cette
    /// instance (micro, carte graphique et config.toml libres) puis la relance à la fin.
    fn learn_commands(&mut self) {
        if self.meeting.live.is_some() || self.meeting.finishing() {
            toast::show("Réunion en cours : terminez-la avant d'apprendre les commandes.", ToastKind::Warning);
            return;
        }
        let r = std::env::current_exe()
            .and_then(|exe| std::process::Command::new(exe).args(["apprendre-commandes", "--depuis-menu"]).spawn());
        match r {
            Ok(_) => info!("apprentissage des commandes lancé"),
            Err(e) => toast::show(&format!("Apprentissage des commandes impossible : {e}"), ToastKind::Error),
        }
    }

    /// Case « Dictée en malgache » (logique : `malgache::MenuSwitch`). Refusée pendant une réunion :
    /// le moteur la transcrit en français et ne doit pas charger 1 Go à ce moment ; la case revient
    /// à son état au rafraîchissement du menu.
    fn toggle_dictation_malagasy(&mut self) {
        let on = !crate::malgache::wants_malagasy(&self.cfg.engine.dictation_language);
        match self.regler_malgache(on) {
            Ok(Some((msg, kind))) => toast::show(msg, kind),
            Ok(None) => {}
            Err(msg) => toast::show(msg, ToastKind::Warning),
        }
        userinput::restore_foreground_after_menu();
    }

    /// Demande la langue de la dictée. Rend la bulle à montrer, ou pourquoi c'est refusé.
    fn regler_malgache(&mut self, on: bool) -> Result<Option<(&'static str, ToastKind)>, &'static str> {
        if self.meeting.live.is_some() || self.meeting.finishing() {
            Err(crate::malgache::MSG_MEETING)
        } else if self.pilot.as_ref().is_some_and(|p| p.task_active() || p.accord_ouvert()) {
            // Tâche du pilote ou accord vocal en cours : ses mots (Ajanony, Eny, Tsia) changeraient
            // de sens en pleine attente.
            Err(crate::malgache::MSG_PILOT_BUSY)
        } else {
            let bubble = self.mg_menu.request(on, &mut self.cfg.engine.dictation_language);
            // Pendant le chargement, `save_config` écrit "fr" (voir sa note) : "mg" n'atteint
            // config.toml qu'une fois le modèle chargé.
            self.save_config();
            if let Some(e) = self.engine.as_ref() {
                e.set_dictation_mode(on);
            }
            info!(malagasy = on, "langue de la dictée demandée");
            Ok(bubble)
        }
    }

    fn on_audio(&mut self, a: AudioEvent) {
        match a {
            AudioEvent::Started(info) => {
                self.error = None;
                info!(micro = %info.name, "flux audio ouvert");
            }
            AudioEvent::Stopped => debug!("flux audio fermé"),
            AudioEvent::DeviceLost { reason } => {
                warn!("micro perdu : {reason}");
                toast::show(&reason, ToastKind::Warning);
                self.error = Some(reason);
            }
            AudioEvent::Error(e) => {
                // Erreur fatale : la source est arrêtée par le thread audio.
                error!("audio : {e}");
                toast::show(&e, ToastKind::Error);
                self.error = Some(e);
                self.force_off("erreur audio");
                if let Some(eng) = self.engine.as_ref() {
                    eng.set_listening(false);
                }
            }
            AudioEvent::Warning(w) => {
                // Erreur passagère (déjà limitée en fréquence par le thread audio) : l'écoute continue.
                toast::show(&w, ToastKind::Warning);
            }
            AudioEvent::Speech(s) => debug!(parole = s, "VAD"),
            AudioEvent::OutputChanged(_) => {}
        }
    }

    fn on_engine(&mut self, e: EngineEvent) {
        match e {
            EngineEvent::Backend(s) => {
                // Pas de bulle répétée pour l'état renvoyé après le chargement du modèle malgache.
                let bubble = self.mg_menu.backend_toast(&self.backend, &s);
                match &s {
                    BackendState::Loading => info!("chargement du modèle"),
                    BackendState::Gpu { device_name } => {
                        info!(gpu = %device_name, "modèle chargé sur GPU");
                        if matches!(self.backend, BackendState::CpuFallback { .. }) {
                            toast::show("La carte graphique est de nouveau utilisée.", ToastKind::Info);
                        }
                    }
                    BackendState::CpuFallback { reason } => {
                        warn!("mode CPU de secours : {reason}");
                        if bubble {
                            toast::show(&format!("Transcription ralentie, le processeur est utilisé : {}.", s.motif()), ToastKind::Warning);
                        }
                    }
                    BackendState::Distant { nom } => info!(serveur = %nom, "phrases transcrites par un autre PC"),
                    BackendState::Unavailable { reason } => {
                        error!("transcription indisponible : {reason}");
                        let stopped = self.mode.listening();
                        if stopped {
                            // Sinon chaque phrase finirait en erreur, avec une bulle à chaque fois.
                            self.set_mode(Mode::Coupe);
                        }
                        if bubble || stopped {
                            toast::show(
                                &format!(
                                    "Transcription impossible : {}.{} « Réessayer la transcription » est dans le menu de l'icône.",
                                    s.motif(),
                                    if stopped { " Écoute coupée." } else { "" }
                                ),
                                ToastKind::Error,
                            );
                        }
                    }
                }
                self.backend = s;
                self.annoncer_interrompue();
            }
            EngineEvent::Busy { .. } => self.busy = true,
            EngineEvent::Idle => self.busy = false,
            EngineEvent::Discarded { segment_id, reason } => {
                debug!(segment = segment_id, "segment jeté : {reason}");
            }
            EngineEvent::Error(e) => {
                error!("moteur : {e}");
                toast::show(&format!("Erreur de transcription : {e}"), ToastKind::Error);
            }
            // Langue effective de la dictée (mode malgache) ; échec : la dictée reste en français.
            EngineEvent::DictationMode { malagasy, error } => {
                info!(malagasy, "langue de la dictée");
                if let Some(e) = &error {
                    error!("mode malgache : {e}");
                }
                let (bubble, changed) =
                    self.mg_menu.on_engine(malagasy, error.as_deref(), &mut self.cfg.engine.dictation_language);
                if changed || (malagasy && error.is_none()) {
                    // Échec : la case se décoche, le réglage revient au français. Réussite :
                    // « mg » est enregistré maintenant seulement (voir `save_config`).
                    self.save_config();
                }
                if let Some((msg, kind)) = bubble {
                    toast::show(&msg, kind);
                }
            }
        }
    }

    fn on_output(&mut self, o: OutputEvent) {
        let OutputEvent::Injected { outcome, .. } = o;
        if let InjectOutcome::NotTyped(n) = outcome {
            // Le message dépend de ce qui s'est réellement passé (partiel, presse-papiers ou non).
            let mut msg = n.message();
            if matches!(n.reason, NotTypedReason::OwnWindow | NotTypedReason::Shell | NotTypedReason::MenuOpen) {
                msg.push_str(" Cliquez dans la fenêtre où taper avant de dicter.");
            }
            toast::show(&msg, ToastKind::Warning);
        }
    }

    fn on_dialog(&mut self, d: DialogResult) {
        match d {
            DialogResult::AddWord(raw) => self.add_word(&raw),
            DialogResult::RemoveWord(w) => match self.vocab.remove_word(&w) {
                Ok(true) => {
                    self.push_vocab();
                    info!("mot retiré du vocabulaire");
                    let words: Vec<String> = self.vocab.words().iter().rev().cloned().collect();
                    dialogs::refresh_words(&words);
                }
                Ok(false) => toast::show(&format!("Absent du vocabulaire : {w}"), ToastKind::Info),
                Err(e) => toast::show(&format!("Vocabulaire : {e:#}"), ToastKind::Error),
            },
            DialogResult::AddReplacement(r) => {
                if let Some((ok, texte)) = self.demander_remplacement(None, None, r) {
                    dialogs::reponse_remplacement(ok, &texte);
                }
            }
            DialogResult::RemoveReplacement { from } => match self.vocab.remove_replacement(&from) {
                Ok(_) => {
                    self.push_vocab();
                    dialogs::refresh_replacements(self.vocab.replacements());
                }
                Err(e) => toast::show(&format!("Remplacement : {e:#}"), ToastKind::Error),
            },
            DialogResult::SetHotkeys(h) => {
                let canon = HotkeySettings {
                    toggle: hotkeys::canonical_hotkey(&h.toggle).unwrap_or(h.toggle),
                    add_selection: hotkeys::canonical_hotkey(&h.add_selection).unwrap_or(h.add_selection),
                };
                let Some(hk) = self.hotkeys.as_mut() else {
                    toast::show("Raccourcis globaux indisponibles dans cette session.", ToastKind::Error);
                    return;
                };
                match hk.apply(&canon) {
                    Ok(()) => {
                        toast::show(
                            &format!(
                                "Raccourcis : {} / {}",
                                hotkeys::display_hotkey(&canon.toggle),
                                hotkeys::display_hotkey(&canon.add_selection)
                            ),
                            ToastKind::Info,
                        );
                        self.cfg.hotkeys = canon.clone();
                        self.active_hotkeys = canon;
                        self.save_config();
                    }
                    Err(e) => toast::show(&format!("{e} — anciens raccourcis conservés."), ToastKind::Error),
                }
            }
            DialogResult::PairSearch { host, screen } => self.start_pair_search(host, screen),
        }
    }

    // ------------------------------------------------------------------ relais

    /// Dialogue « Appairer une machine Linux » : code à saisir sur l'autre machine, recherche
    /// automatique du relais sur le réseau local.
    fn open_pairing(&mut self) {
        let secret = match self.pending_pair.clone() {
            Some(s) => s,
            None => match sooavoice_proto::Secret::generate() {
                Ok(s) => {
                    self.pending_pair = Some(s.clone());
                    s
                }
                Err(e) => {
                    toast::show(&format!("Génération du code impossible : {e}"), ToastKind::Error);
                    return;
                }
            },
        };
        let paired: Vec<String> = self.cfg.relays.iter().map(|r| format!("{} ({}:{})", r.screen, r.host, r.port)).collect();
        dialogs::open_pairing(&secret.to_code(), &paired, self.sink.clone());
        self.start_pair_search(String::new(), String::new());
    }

    fn start_pair_search(&mut self, host: String, screen: String) {
        let Some(secret) = self.pending_pair.clone() else { return };
        info!(adresse = %host, ecran = %screen, "recherche d'un relais à appairer");
        self.pair_generation = relay::spawn_pair_search(secret, host, screen, self.sink.clone());
    }

    fn on_relay(&mut self, ev: RelayEvent) {
        match ev {
            RelayEvent::PairProgress { generation, text } if generation == self.pair_generation => dialogs::pairing_status(&text),
            RelayEvent::PairFailed { generation, text } if generation == self.pair_generation => {
                warn!("appairage : {text}");
                dialogs::pairing_status(&text);
            }
            RelayEvent::Paired { generation, relay, summary } if generation == self.pair_generation => {
                info!(ecran = %relay.screen, adresse = %relay.host, port = relay.port, "relais appairé");
                self.cfg.relays.retain(|r| !r.screen.eq_ignore_ascii_case(&relay.screen));
                self.cfg.relays.push(relay);
                self.save_config();
                self.relays.replace(&self.cfg.relays);
                self.pending_pair = None;
                dialogs::pairing_status(&summary);
                toast::show(&summary, ToastKind::Info);
            }
            RelayEvent::AddressChanged { screen, host } => {
                if let Some(r) = self.cfg.relays.iter_mut().find(|r| r.screen.eq_ignore_ascii_case(&screen)) {
                    r.host = host;
                    self.save_config();
                    self.relays.replace(&self.cfg.relays);
                }
            }
            _ => debug!("message d'une recherche d'appairage périmée"),
        }
    }

    fn add_word(&mut self, raw: &str) {
        match self.ajouter_mot(raw) {
            Ok(AddOutcome::Added) => {}
            Ok(AddOutcome::AlreadyPresent) => toast::show(&format!("Déjà dans le vocabulaire : {}", raw.trim()), ToastKind::Info),
            Err(msg) => toast::show(&format!("Non ajouté : {msg}"), ToastKind::Warning),
        }
    }

    fn ajouter_mot(&mut self, raw: &str) -> Result<AddOutcome, String> {
        let word = dialogs::validate_word(raw)?;
        let r = self.vocab.add_word(&word).map_err(|e| format!("{e:#}"))?;
        match r {
            AddOutcome::Added => {
                self.push_vocab();
                info!(caracteres = word.chars().count(), "mot ajouté au vocabulaire");
                let words: Vec<String> = self.vocab.words().iter().rev().cloned().collect();
                dialogs::refresh_words(&words);
            }
            AddOutcome::AlreadyPresent => {}
        }
        Ok(r)
    }

    /// Nouveau vocabulaire → moteur (segment suivant) et thread de sortie.
    fn push_vocab(&mut self) {
        let snap = self.vocab.snapshot(self.cfg.engine.use_prompt, self.cfg.engine.max_prompt_chars as usize, self.cfg.commands.correct_enabled);
        if let Some(e) = self.engine.as_ref() {
            e.update_vocab(snap.clone());
        }
        if let Ok(mut v) = self.shared_vocab.lock() {
            *v = snap;
        }
        self.donner_vocabulaire();
    }

    fn refresh_devices(&mut self) {
        match audio::list_input_devices() {
            Ok(d) => self.devices = d,
            Err(e) => debug!("liste des micros : {e:#}"),
        }
    }

    fn housekeeping(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        self.meeting.mots.tic(Instant::now());
        self.refresh_devices();
        if let Ok(on) = autostart::is_enabled() {
            self.autostart = on;
        }
        if self.ticks % PURGE_EVERY_TICKS == 0 {
            self.purger_historique();
        }
        self.tic_maj();
    }

    fn purger_historique(&self) {
        match self.history.purge() {
            Ok(n) if n > 0 => info!("historique : {n} fichier(s) purgé(s)"),
            Ok(_) => {}
            Err(e) => warn!("purge de l'historique : {e:#}"),
        }
        if let Ok(dir) = config::local_data_dir() {
            let n = crate::pilot::purge_runs(&dir.join("pilote").join("runs"), self.cfg.history.retention_days);
            if n > 0 {
                info!(traces = n, "pilote : traces de Freefall purgées");
            }
        }
    }

    /// Arrêt dans l'ordre : UI, audio (la phrase en cours est vidée), moteur (transcrit ce qui
    /// reste en file, délai borné), sortie (tape les dernières phrases). Idempotent : appelé à la
    /// sortie normale, ou directement par WM_ENDSESSION (fermeture de session Windows).
    fn shutdown_now(&mut self) {
        if self.engine.is_none() && self.audio.is_none() && self.output.is_none() {
            return;
        }
        info!("arrêt demandé");
        self.meeting_shutdown();
        self.fermer_fenetre();
        dialogs::close_all();
        toast::close();
        if let Some(f) = self.float.as_ref()
            && self.cfg.ui.float_visible
        {
            let pos = f.position();
            if self.cfg.ui.float_pos != Some(pos) {
                self.cfg.ui.float_pos = Some(pos);
                self.save_config();
            }
        }
        self.float = None;
        self.tray = None;
        self.hotkeys = None;
        crate::voix::poignee().couper();
        if let Some(a) = self.audio.take() {
            a.stop();
            a.shutdown();
        }
        // Tâche du pilote arrêtée (Échap Échap, puis fin forcée) avant la fin de la sortie.
        if let Some(p) = self.pilot.take() {
            p.shutdown();
        }
        // Après la tâche du pilote : attend la fin de la phrase en préparation.
        self.voix = None;
        // Dernier émetteur de segments : le moteur voit la fin du flux et s'arrête dès la file vide.
        self.seg_tx = None;
        if let Some(e) = self.engine.take() {
            e.shutdown();
        }
        if let Some(o) = self.output.take() {
            let _ = o.join();
        }
        // Après la sortie : plus aucune correction ne peut être demandée ; le serveur est arrêté.
        if let Some(c) = self.correct_service.take() {
            c.shutdown();
        }
        info!("arrêt terminé");
    }
}

// ======================================================================= mode réunion

use crate::meeting::mots::{self, ActionMots};
use crate::meeting::{self, session::LiveSession};
use crate::ui::forms::{self, FormResult, NamingData, NamingSpeaker};
#[cfg(windows)]
use crate::ui::forms::VoiceprintRow;
use crate::ui::meeting_window::{LiveSpeaker, MeetingUiAction, MeetingWindow, Phase as MeetingPhase};

/// État du mode réunion dans l'App (thread principal).
#[derive(Default)]
struct MeetingState {
    live: Option<LiveSession>,
    window: Option<MeetingWindow>,
    /// Passe finale en cours (titre, début, fin).
    running_final: bool,
    /// Résultat de la passe finale en attente du nommage.
    finished: Option<meeting::session::Finished>,
    /// Dossier où la transcription a été écrite (provisoire puis définitive).
    folder: Option<PathBuf>,
    /// La dictée était active au démarrage de la réunion : elle reprend à l'arrêt.
    dictation_before: bool,
    /// Raccourcis réellement actifs (affichage du menu).
    hotkey_toggle: String,
    hotkey_pause: String,
    /// Un extrait a été lancé et pas encore arrêté (son tampon est gardé par `sys::son`).
    playing: bool,
    /// Intervenants en direct déjà nommés par une voix reconnue (index → nom).
    live_names: std::collections::HashMap<usize, String>,
    /// Interlocuteurs distants annoncés pour la réunion en cours (None = automatique).
    remote: Option<usize>,
    /// Réunions arrêtées net, à reprendre (la plus récente d'abord).
    interrompues: Vec<meeting::recorder::Interrompue>,
    /// La bulle qui les annonce a été montrée.
    interrompues_dites: bool,
    /// « Mots à vérifier » de la dernière réunion. Hors de `finishing` : n'empêche jamais une
    /// nouvelle réunion.
    mots: fin::Parcours,
    resumes: resume::Resumes,
    /// Le son de l'ordinateur est arrivé au moins une fois pendant cette réunion.
    #[cfg(target_os = "macos")]
    son_du_pc: Arc<AtomicBool>,
}

impl MeetingState {
    fn finishing(&self) -> bool {
        self.running_final || self.finished.is_some()
    }
}

impl App {
    /// Raccourci du mode pilote (`[pilot] hotkey`), avec replis s'il est déjà pris. Un repli du
    /// raccourci PAR DÉFAUT est enregistré dans la configuration (comme pour la bascule).
    fn apply_pilot_hotkey(&mut self, hk: &mut hotkeys::Hotkeys) {
        let wanted = self.cfg.pilot.hotkey.clone();
        let mut res = hk.set_extra(HotkeyAction::TogglePilot, &wanted).map(|()| wanted.clone());
        // Pris aussi par un autre raccourci de Sooavoice (réunion, dictée) : replis essayés.
        if let Err(e) = &res
            && (fallback_worthy(e) || matches!(e, hotkeys::HotkeyError::UsedBySooavoice(_)))
        {
            for fb in PILOT_FALLBACKS.iter().filter(|f| !f.eq_ignore_ascii_case(&wanted)) {
                if hk.set_extra(HotkeyAction::TogglePilot, fb).is_ok() {
                    res = Ok((*fb).to_string());
                    break;
                }
            }
        }
        match res {
            Ok(used) => {
                self.pilot_hotkey = hotkeys::display_hotkey(&used);
                info!(pilote = %self.pilot_hotkey, "raccourci du mode pilote enregistré");
                if used != wanted {
                    let msg = if wanted == PilotSettings::default().hotkey {
                        self.cfg.pilot.hotkey = used.clone();
                        self.save_config();
                        format!("Raccourci du mode pilote déjà pris sur ce PC : {} enregistré à la place.", self.pilot_hotkey)
                    } else {
                        format!("Raccourci du mode pilote déjà pris : {} utilisé pour cette session.", self.pilot_hotkey)
                    };
                    warn!("{msg}");
                    toast::show(&msg, ToastKind::Warning);
                }
            }
            Err(e) => {
                self.pilot_hotkey = String::new();
                let msg = format!(
                    "Raccourci du mode pilote indisponible ({}, {e}). {}",
                    hotkey_label(&wanted),
                    ou_changer_le_raccourci(self.sans_webview2, "[pilot] hotkey")
                );
                warn!("{msg}");
                toast::show(&msg, ToastKind::Warning);
            }
        }
    }

    fn apply_meeting_hotkeys(&mut self, hk: &mut hotkeys::Hotkeys) {
        let m = self.cfg.meeting.clone();
        let mut fails = Vec::new();
        for (action, spec, slot) in [
            (HotkeyAction::MeetingToggle, m.hotkey_toggle.clone(), 0),
            (HotkeyAction::MeetingPause, m.hotkey_pause.clone(), 1),
        ] {
            let ok = match hk.set_extra(action, &spec) {
                Ok(()) => spec.clone(),
                Err(e) => {
                    fails.push(format!("{} ({e})", hotkey_label(&spec)));
                    String::new()
                }
            };
            let label = if ok.is_empty() { String::new() } else { hotkeys::display_hotkey(&ok) };
            if slot == 0 {
                self.meeting.hotkey_toggle = label;
            } else {
                self.meeting.hotkey_pause = label;
            }
        }
        if !fails.is_empty() {
            let msg = format!(
                "Raccourci de réunion indisponible : {}. {}",
                fails.join(", "),
                ou_changer_le_raccourci(self.sans_webview2, "[meeting] hotkey_toggle et hotkey_pause")
            );
            warn!("{msg}");
            toast::show(&msg, ToastKind::Warning);
        } else {
            info!(reunion = %self.meeting.hotkey_toggle, pause = %self.meeting.hotkey_pause, "raccourcis de réunion enregistrés");
        }
    }

    fn dictation_blocked(&self) {
        toast::show("Dictée suspendue pendant la réunion : elle reprendra à l'arrêt de la réunion.", ToastKind::Info);
    }

    fn meeting_toggle(&mut self) {
        if self.meeting.live.is_some() {
            self.stop_meeting();
        } else if self.meeting.finishing() {
            if self.meeting.finished.is_some() {
                toast::show("Nommez d'abord les intervenants de la réunion précédente.", ToastKind::Info);
                self.nommer();
                return;
            }
            toast::show("Le compte rendu de la réunion précédente est en préparation.", ToastKind::Info);
            if let Some(w) = &self.meeting.window {
                w.show();
            }
        } else {
            self.start_meeting();
        }
    }

    fn meeting_pause_toggle(&mut self) {
        let Some(live) = self.meeting.live.as_mut() else {
            toast::show("Aucune réunion en cours.", ToastKind::Info);
            return;
        };
        let now = chrono::Local::now().format("%H:%M").to_string();
        if live.is_paused() {
            live.resume();
            if let Some(w) = &self.meeting.window {
                w.push_pause_end(&now);
                w.set_phase(MeetingPhase::Recording);
            }
        } else {
            live.pause();
            if let Some(w) = &self.meeting.window {
                w.push_pause_start(&now);
                w.set_phase(MeetingPhase::Paused);
            }
        }
    }

    fn start_meeting(&mut self) {
        if self.maj.en_installation() {
            toast::show(maj::EN_INSTALLATION, ToastKind::Warning);
            return;
        }
        if matches!(self.backend, BackendState::Unavailable { .. }) {
            toast::show(&format!("Réunion impossible : {}.", self.backend.motif()), ToastKind::Error);
            return;
        }
        let Some(seg_tx) = self.seg_tx.clone() else { return };
        let models_dir = match config::models_dir() {
            Ok(d) => d,
            Err(e) => {
                toast::show(&format!("Réunion impossible : {e:#}"), ToastKind::Error);
                return;
            }
        };
        let title = meeting::title::detect_meeting_title();
        // La dictée est suspendue (la phrase en cours est tapée) et reprendra à l'arrêt.
        // Le mode pilote ne reprend pas après la réunion (sa tâche éventuelle est arrêtée).
        self.meeting.dictation_before = self.mode == Mode::Dictee;
        if self.mode.listening() {
            self.set_mode(Mode::Coupe);
        }
        let prints = self.voix_memorisees();
        let ctx = meeting::session::StartCtx {
            vad_model: self.vad_path.clone(),
            vad: self.cfg.vad.clone(),
            mic_device: self.cfg.audio.device.clone(),
            segments: seg_tx,
            sink: self.sink.clone(),
            settings: self.cfg.meeting.clone(),
            models_dir,
            prints,
            sources: None,
        };
        crate::voix::poignee().couper();
        // Un extrait en cours d'écoute serait enregistré avec le son de l'ordinateur.
        self.stop_sound();
        match LiveSession::start(ctx, title.clone()) {
            Ok(live) => {
                self.meeting.mots.nouvelle_reunion();
                self.meeting.live = Some(live);
                self.meeting.folder = None;
                self.meeting.live_names.clear();
                self.meeting.remote = (self.cfg.meeting.remote_speakers > 0).then_some(self.cfg.meeting.remote_speakers as usize);
                if let Some(e) = self.engine.as_ref() {
                    // Pas de rechargement automatique du GPU pendant la réunion.
                    e.set_listening(true);
                }
                self.meeting.window = None;
                match MeetingWindow::create(&title, self.cfg.meeting.window, self.cfg.meeting.always_on_top, self.sink.clone()) {
                    Ok(w) => {
                        w.set_remote(self.meeting.remote);
                        self.meeting.window = Some(w);
                    }
                    Err(e) => error!("fenêtre réunion : {e:#}"),
                }
                info!(titre_caracteres = title.chars().count(), "réunion démarrée");
                #[cfg(target_os = "macos")]
                self.prevenir_sans_son_du_pc();
                match meeting::diarize::sherpa_status() {
                    Ok(()) => toast::show(&format!("Réunion « {title} » : enregistrement et transcription en cours."), ToastKind::Info),
                    Err(e) => {
                        warn!("diarisation indisponible : {e}");
                        toast::show(
                            &format!("Réunion « {title} » en cours, mais les autres intervenants ne seront pas distingués : {e}"),
                            ToastKind::Warning,
                        );
                    }
                }
            }
            Err(e) => {
                error!("démarrage de la réunion : {e:#}");
                toast::show(&format!("Réunion impossible : {e:#}"), ToastKind::Error);
                self.restore_dictation();
            }
        }
    }

    /// Voix mémorisées, pour reconnaître les personnes.
    #[cfg(windows)]
    fn voix_memorisees(&self) -> meeting::session::Voix {
        let voix = meeting::voiceprint::default_dir()
            .and_then(|d| meeting::voiceprint::VoiceprintStore::open(&d))
            .map(|s| s.list().0)
            .unwrap_or_default();
        Box::new(move || voix)
    }

    /// Lues par le fil qui s'en sert : le trousseau peut attendre son mot de passe. S'il ne s'ouvre pas, les
    /// personnes ne seront pas reconnues, et l'utilisateur le sait.
    #[cfg(not(windows))]
    fn voix_memorisees(&self) -> meeting::session::Voix {
        let sink = self.sink.clone();
        Box::new(move || {
            let lues = meeting::voiceprint::default_dir().and_then(|d| meeting::voiceprint::VoiceprintStore::open(&d)).map(|s| s.list());
            let (voix, illisibles) = lues.unwrap_or_else(|e| {
                warn!("voix mémorisées : {e:#}");
                (Vec::new(), 1)
            });
            if illisibles > 0 {
                let text = format!(
                    "Des voix mémorisées sont illisibles ({}). Ces personnes ne seront pas reconnues dans cette réunion : vous pourrez les nommer à la fin.",
                    textes::AUTRE_COMPTE
                );
                sink.send(AppEvent::Notify { text, kind: ToastKind::Warning });
            }
            voix
        })
    }

    /// Le moteur peut-il faire un compte rendu maintenant ?
    fn moteur_pret(&self) -> bool {
        !matches!(self.backend, BackendState::Loading | BackendState::Unavailable { .. })
    }

    /// Bulle « réunion interrompue », une fois par démarrage, quand le moteur est prêt.
    fn annoncer_interrompue(&mut self) {
        if self.meeting.interrompues_dites || !self.moteur_pret() {
            return;
        }
        let Some(i) = self.meeting.interrompues.first() else { return };
        self.meeting.interrompues_dites = true;
        let (sink, id) = (self.sink.clone(), i.id());
        let action = ToastAction { label: "Faire le compte rendu".into(), run: Arc::new(move || sink.send(AppEvent::ReprendreReunion(id.clone()))) };
        toast::show_action(
            &format!("La réunion « {} » s'est arrêtée avant la fin. Son enregistrement est gardé.", i.fiche.titre),
            ToastKind::Warning,
            action,
        );
    }

    /// Compte rendu d'une réunion interrompue, à partir de son enregistrement.
    fn reprendre_interrompue(&mut self, id: &str) -> Result<(), &'static str> {
        if self.maj.en_installation() {
            return Err(maj::EN_INSTALLATION);
        }
        if self.meeting.live.is_some() || self.meeting.finishing() {
            return Err("Terminez d'abord la réunion en cours.");
        }
        if !self.moteur_pret() {
            return Err("La transcription n'est pas prête. Réessayez dans un instant.");
        }
        let Some(n) = self.meeting.interrompues.iter().position(|i| i.id() == id) else {
            return Err("Cette réunion n'est plus disponible.");
        };
        let i = self.meeting.interrompues.remove(n);
        info!(audio_s = format!("{:.0}", i.recorded.seconds), "réunion interrompue : compte rendu demandé");
        self.stop_sound();
        self.meeting.mots.nouvelle_reunion();
        self.meeting.window = None;
        self.meeting.folder = None;
        self.meeting.live_names.clear();
        self.meeting.remote = i.fiche.personnes;
        let fin = i.fin();
        self.lancer_passe_finale(i.recorded, i.fiche.titre, i.fiche.debut, fin);
        Ok(())
    }

    fn oublier_interrompue(&mut self, id: &str) -> bool {
        let Some(n) = self.meeting.interrompues.iter().position(|i| i.id() == id) else { return false };
        meeting::recorder::delete_recording(&self.meeting.interrompues.remove(n).recorded.dir);
        info!("réunion interrompue : enregistrement supprimé");
        true
    }

    fn restore_dictation(&mut self) {
        if std::mem::take(&mut self.meeting.dictation_before) {
            self.set_mode(Mode::Dictee);
        } else if let Some(e) = self.engine.as_ref() {
            e.set_listening(false);
        }
    }

    /// Tant que l'on n'a pas répondu à la demande de macOS, seul le micro est enregistré, et rien ne le dit.
    #[cfg(target_os = "macos")]
    fn prevenir_sans_son_du_pc(&mut self) {
        let arrive = Arc::new(AtomicBool::new(false));
        self.meeting.son_du_pc = arrive.clone();
        let sink = self.sink.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(5));
            if !arrive.load(Ordering::Relaxed) {
                let texte = "pas encore enregistré. Répondez à la demande de macOS ; sans votre accord, seule votre voix est transcrite.";
                sink.send(AppEvent::MeetingAudio(AudioOrigin::Loopback, AudioEvent::Warning(texte.into())));
            }
        });
    }

    fn stop_meeting(&mut self) {
        let Some(live) = self.meeting.live.take() else { return };
        let title = live.title.clone();
        let start = live.start_wall;
        if let Some(w) = &self.meeting.window {
            w.set_phase(MeetingPhase::Finalizing("préparation…".into()));
        }
        let stopped = live.stop();
        // La dictée revient à son état d'avant la réunion, pendant la passe finale (elle passe
        // en priorité entre deux morceaux).
        self.restore_dictation();
        let (rec, end) = match stopped {
            Ok(r) => r,
            Err(e) => {
                error!("arrêt de la réunion : {e:#}");
                if let Some(w) = &self.meeting.window {
                    w.set_phase(MeetingPhase::Failed(format!("{e:#}")));
                }
                self.meeting.interrompues = meeting::recorder::interrompues();
                return;
            }
        };
        self.lancer_passe_finale(rec, title, start, end);
    }

    fn lancer_passe_finale(
        &mut self,
        rec: meeting::recorder::Recorded,
        title: String,
        start: chrono::DateTime<chrono::Local>,
        end: chrono::DateTime<chrono::Local>,
    ) {
        let Some(engine) = self.engine.as_ref() else { return };
        let models_dir = config::models_dir().unwrap_or_default();
        let mut settings = meeting::final_settings(&self.cfg.meeting, &models_dir, self.vad_path.clone());
        settings.remote_speakers = self.meeting.remote;
        let prints = self.voix_memorisees();
        let beam = self.cfg.meeting.final_beam_size.filter(|b| *b > 0).map(|b| b as i32);
        let asr = meeting::session::EngineAsr::new(engine.job_sender(), beam);
        self.meeting.running_final = true;
        meeting::session::spawn_final_pass(rec, title, start, end, settings, prints, asr, self.sink.clone());
    }

    fn on_meeting_live(&mut self, t: Transcript) {
        let Some(live) = self.meeting.live.as_ref() else { return };
        let Some(w) = self.meeting.window.as_ref() else { return };
        let speaker = if t.origin == AudioOrigin::Microphone {
            LiveSpeaker { index: 0, label: self.cfg.meeting.self_name.clone() }
        } else {
            match live.labels.lock().ok().and_then(|m| m.get(&t.segment_id).cloned()) {
                Some(l) => {
                    if let Some(n) = &l.name
                        && self.meeting.live_names.get(&l.index) != Some(n)
                    {
                        self.meeting.live_names.insert(l.index, n.clone());
                        w.relabel(l.index, n);
                    }
                    LiveSpeaker { index: l.index, label: l.display() }
                }
                None => LiveSpeaker { index: 1, label: "Autres".into() },
            }
        };
        let back = std::time::Duration::from_millis(t.audio_ms as u64) + Instant::now().saturating_duration_since(t.speech_end_at);
        let at = chrono::Local::now() - chrono::Duration::from_std(back).unwrap_or_default();
        w.push_entry(at, speaker, &t.text);
    }

    fn on_meeting_audio(&mut self, origin: AudioOrigin, ev: AudioEvent) {
        #[cfg(target_os = "macos")]
        if origin == AudioOrigin::Loopback {
            self.meeting.son_du_pc.fetch_or(!matches!(ev, AudioEvent::Warning(_)), Ordering::Relaxed);
            if self.meeting.live.is_none() {
                return;
            }
        }
        let what = if origin == AudioOrigin::Microphone { "micro" } else { "son de l'ordinateur" };
        let notice = match ev {
            AudioEvent::Started(info) => {
                info!(piste = what, peripherique = %info.name, "réunion : capture ouverte");
                None
            }
            AudioEvent::OutputChanged(name) => Some(format!(
                "La sortie audio par défaut a changé : {name}. La capture du son de l'ordinateur suit la nouvelle sortie."
            )),
            AudioEvent::DeviceLost { reason } => Some(format!("Réunion, {what} : {reason}")),
            AudioEvent::Error(e) => Some(format!("Réunion, {what} : capture impossible ({e}). La réunion continue avec l'autre piste.")),
            AudioEvent::Warning(w) => Some(format!("Réunion, {what} : {w}")),
            AudioEvent::Stopped | AudioEvent::Speech(_) => None,
        };
        if let Some(n) = notice {
            warn!("{n}");
            toast::show(&n, ToastKind::Warning);
            if let Some(w) = &self.meeting.window {
                w.push_notice(&n);
            }
        }
    }

    fn on_meeting_ui(&mut self, a: MeetingUiAction) {
        match a {
            MeetingUiAction::Pause | MeetingUiAction::Resume => {
                let paused = self.meeting.live.as_ref().is_some_and(|l| l.is_paused());
                if (a == MeetingUiAction::Pause) != paused {
                    self.meeting_pause_toggle();
                }
            }
            MeetingUiAction::Stop => self.stop_meeting(),
            MeetingUiAction::EditTitle => {
                let t = self.meeting.live.as_ref().map(|l| l.title.clone()).unwrap_or_default();
                forms::open_title(&t, self.sink.clone());
            }
            MeetingUiAction::TogglePin => {
                self.regler_reunion_dessus(!self.cfg.meeting.always_on_top);
            }
            MeetingUiAction::OpenFolder => {
                if let Some(d) = &self.meeting.folder
                    && let Err(e) = crate::sys::bureau::ouvrir(d.as_os_str())
                {
                    toast::show(&format!("Ouverture du dossier impossible : {e}"), ToastKind::Error);
                }
            }
            MeetingUiAction::Closed => {
                if let Some(w) = self.meeting.window.take() {
                    self.cfg.meeting.window = Some(w.placement());
                    self.save_config();
                }
            }
            MeetingUiAction::Remote(n) => {
                self.meeting.remote = n;
                if let Some(w) = &self.meeting.window {
                    w.set_remote(n);
                }
                if let Some(l) = &self.meeting.live {
                    l.noter(n);
                }
                info!(interlocuteurs = n.map(|n| n as i64).unwrap_or(-1), "interlocuteurs distants annoncés");
            }
            MeetingUiAction::Placed(x, y, w, h) => {
                self.cfg.meeting.window = Some((x, y, w, h));
                self.save_config();
            }
        }
    }

    fn on_meeting_final(&mut self, r: Result<Opaque, String>) {
        self.meeting.running_final = false;
        let fin = match r.as_ref().map(meeting::session::take_finished) {
            Ok(Some(f)) => f,
            Ok(None) => return,
            Err(e) => {
                // Le son reste : la réunion est proposée à nouveau.
                self.meeting.interrompues = meeting::recorder::interrompues();
                let suite = if self.meeting.interrompues.is_empty() { "" } else { " Le son est gardé : réessayez depuis la page Réunions." };
                toast::show(&format!("Compte rendu impossible : {e}.{suite}"), ToastKind::Error);
                if let Some(w) = &self.meeting.window {
                    w.set_phase(MeetingPhase::Failed(e.clone()));
                }
                return;
            }
        };
        info!(
            secondes = format!("{:.1}", fin.out.timings.total.as_secs_f64()),
            audio_s = format!("{:.0}", fin.out.timings.audio_seconds),
            "transcription finale de la réunion prête"
        );
        // Écriture immédiate (provisoire) : rien n'est perdu si l'appli s'arrête pendant le nommage.
        let root = crate::meeting::output::meetings_root(self.cfg.meeting.output_dir.as_deref());
        match crate::meeting::output::write(&fin.out.doc, &root, None) {
            Ok(d) => {
                self.meeting.folder = Some(d);
                crate::meeting::recorder::compte_rendu_ecrit(&fin.recorded.dir);
            }
            Err(e) => {
                error!("écriture de la transcription : {e:#}");
                toast::show(&format!("Transcription non enregistrée : {e:#}"), ToastKind::Error);
            }
        }
        self.meeting.finished = Some(fin);
        self.open_naming_screen(None);
        if let Some(w) = &self.meeting.window {
            w.set_phase(MeetingPhase::Naming);
        }
        toast::show("Transcription finale prête : nommez les intervenants (fenêtre ouverte à côté).", ToastKind::Info);
    }

    /// Montre l'écran de nommage, sans perdre ce qui y est déjà saisi.
    fn nommer(&self) {
        if !forms::montrer_nommage() {
            self.open_naming_screen(None);
        }
    }

    /// Ouvre (ou rouvre, après « Ils étaient N ») l'écran de nommage. `title` : titre déjà saisi.
    fn open_naming_screen(&self, title: Option<String>) {
        let Some(fin) = &self.meeting.finished else { return };
        let doc = &fin.out.doc;
        let speakers: Vec<NamingSpeaker> = fin
            .out
            .details
            .iter()
            .filter(|d| doc.segments.iter().any(|s| s.speaker_id == d.id))
            .map(|d| {
                let sp = doc.speakers.iter().find(|s| s.id == d.id);
                let index: usize = d.id.trim_start_matches('s').parse().unwrap_or(1);
                NamingSpeaker {
                    id: d.id.clone(),
                    label: format!("Intervenant {index}"),
                    color_index: index,
                    name: sp.filter(|s| s.voiceprint_matched).map(|s| s.name.clone()).unwrap_or_default(),
                    matched: sp.filter(|s| s.voiceprint_matched).map(|s| (s.name.clone(), s.score.unwrap_or(0.0))),
                    best_score: sp.and_then(|s| s.score),
                    has_embedding: d.embedding.is_some(),
                    excerpt: d.excerpt.clone(),
                    can_listen: d.excerpt_audio.is_some(),
                    speech_seconds: d.speech_seconds,
                }
            })
            .collect();
        let others = speakers.len();
        let data = NamingData {
            title: title.unwrap_or_else(|| doc.meeting.title.clone()),
            summary: format!(
                "{} · {} intervenant{}",
                crate::meeting::doc::format_duration(doc.meeting.duration),
                others,
                if others > 1 { "s" } else { "" }
            ),
            speakers,
            remote: fin.out.grouping.remote,
            can_regroup: !fin.out.grouping.units.is_empty(),
        };
        forms::open_naming(&data, self.sink.clone());
    }

    /// « Ils étaient N » : nouveau regroupement sur les empreintes déjà calculées, fichiers
    /// provisoires réécrits, écran de nommage rouvert.
    fn regroup_meeting(&mut self, n: Option<usize>, title: String) {
        self.stop_sound();
        let Some(fin) = self.meeting.finished.as_mut() else { return };
        fin.out.regroup(n);
        let root = crate::meeting::output::meetings_root(self.cfg.meeting.output_dir.as_deref());
        match crate::meeting::output::write(&fin.out.doc, &root, self.meeting.folder.as_deref()) {
            Ok(d) => self.meeting.folder = Some(d),
            Err(e) => error!("écriture de la transcription : {e:#}"),
        }
        self.open_naming_screen(Some(title).filter(|t| !t.trim().is_empty()));
    }

    fn on_form(&mut self, f: FormResult) {
        match f {
            FormResult::Title(t) => {
                let t = if t.trim().is_empty() { meeting::title::DEFAULT_TITLE.to_string() } else { t };
                if let Some(l) = self.meeting.live.as_mut() {
                    l.title = t.clone();
                    l.noter(self.meeting.remote);
                }
                if let Some(w) = &self.meeting.window {
                    w.set_title(&t);
                }
            }
            FormResult::Listen(id) => self.play_excerpt(&id),
            FormResult::Named(res) => self.apply_naming(res),
            FormResult::Regroup { remote, title } => self.regroup_meeting(remote, title),
            FormResult::DeleteVoiceprint { id, name } => {
                match meeting::voiceprint::default_dir().and_then(|d| meeting::voiceprint::VoiceprintStore::open(&d)).and_then(|s| s.delete(&id)) {
                    Ok(_) => {
                        info!("empreinte vocale supprimée");
                        toast::show(&format!("Empreinte vocale de « {name} » supprimée."), ToastKind::Info);
                    }
                    Err(e) => toast::show(&format!("Suppression impossible : {e:#}"), ToastKind::Error),
                }
                self.open_voiceprints();
            }
        }
    }

    /// Écoute d'un court extrait (audio temporaire, avant sa suppression).
    fn play_excerpt(&mut self, id: &str) {
        let Some(fin) = &self.meeting.finished else { return };
        let Some((a, b)) = fin.out.details.iter().find(|d| d.id == id).and_then(|d| d.excerpt_audio) else { return };
        let piste = fin.recorded.sys.clone();
        self.jouer(&piste, a, b);
    }

    /// Joue un passage d'une piste enregistrée (secondes).
    fn jouer(&mut self, piste: &std::path::Path, debut: f64, fin: f64) {
        let wav = match mots::lire_extrait(piste, debut, fin) {
            Ok(s) => wav_bytes(&s),
            Err(e) => {
                toast::show(&format!("Extrait illisible : {e:#}"), ToastKind::Error);
                return;
            }
        };
        match crate::sys::son::jouer_wav(wav) {
            Ok(()) => self.meeting.playing = true,
            Err(e) => toast::show(&format!("Écoute impossible : {e:#}"), ToastKind::Error),
        }
    }

    fn stop_sound(&mut self) {
        crate::sys::son::arreter();
        self.meeting.playing = false;
    }

    /// Validation du nommage : noms, empreintes des personnes qui ont accepté, réécriture des
    /// fichiers, puis recherche des mots à vérifier (l'audio temporaire est gardé jusque-là).
    fn apply_naming(&mut self, res: forms::NamingResult) {
        self.stop_sound();
        let Some(mut fin) = self.meeting.finished.take() else { return };
        let doc = &mut fin.out.doc;
        if !res.title.trim().is_empty() {
            doc.meeting.title = res.title.trim().to_string();
        }
        let store = meeting::voiceprint::default_dir().and_then(|d| meeting::voiceprint::VoiceprintStore::open(&d));
        let entries: Vec<meeting::naming::Entry> =
            res.entries.iter().map(|(id, name, consent)| meeting::naming::Entry { id: id.clone(), name: name.clone(), consent: *consent }).collect();
        // Homonymes fusionnés (un seul intervenant, une seule empreinte par personne).
        let applied = meeting::naming::apply(doc, &fin.out.details, &entries);
        if applied.consent_without_name > 0 {
            toast::show("Voix non mémorisée : un nom est nécessaire.", ToastKind::Warning);
        }
        #[cfg(windows)]
        let remembered = {
            let mut n = 0;
            for r in &applied.remember {
                let Ok(store) = &store else { break };
                match store.remember(&r.name, r.matched_id.as_deref(), &r.embedding, &fin.out.embedding_model) {
                    Ok(_) => n += 1,
                    Err(err) => toast::show(&format!("Empreinte non enregistrée : {err:#}"), ToastKind::Error),
                }
            }
            n
        };
        // Le trousseau peut attendre son mot de passe : l'enregistrement se fait et s'annonce à part.
        #[cfg(unix)]
        let remembered = {
            let (voix, modele, sink) = (applied.remember.clone(), fin.out.embedding_model.clone(), self.sink.clone());
            if !voix.is_empty() {
                let fil = std::thread::Builder::new().name("sv-empreintes".into()).spawn(move || {
                    let dire = |text: String, kind| sink.send(AppEvent::Notify { text, kind });
                    let echec = |e: anyhow::Error| dire(format!("Empreinte non enregistrée : {e:#}"), ToastKind::Error);
                    let store = match store {
                        Ok(s) => s,
                        Err(e) => return echec(e),
                    };
                    let mut faites = 0;
                    for r in &voix {
                        match store.remember(&r.name, r.matched_id.as_deref(), &r.embedding, &modele) {
                            Ok(_) => faites += 1,
                            Err(e) => echec(e),
                        }
                    }
                    match faites {
                        0 => {}
                        1 => dire("Une voix mémorisée.".into(), ToastKind::Info),
                        _ => dire("Voix mémorisées.".into(), ToastKind::Info),
                    }
                });
                if let Err(e) = fil {
                    toast::show(&format!("Empreinte non enregistrée : {e}"), ToastKind::Error);
                }
            }
            0
        };
        if applied.merged > 0 {
            info!(fusionnes = applied.merged, "intervenants de même nom fusionnés");
        }
        let root = crate::meeting::output::meetings_root(self.cfg.meeting.output_dir.as_deref());
        let mut ecrit = None;
        match crate::meeting::output::write(&fin.out.doc, &root, self.meeting.folder.as_deref()) {
            Ok(d) => {
                ecrit = Some(d.clone());
                info!(empreintes = remembered, "transcription de la réunion enregistrée");
                self.meeting.folder = Some(d.clone());
                if let Some(w) = &self.meeting.window {
                    w.set_title(&fin.out.doc.meeting.title);
                    w.set_phase(MeetingPhase::Done(d));
                }
            }
            Err(e) => {
                error!("écriture de la transcription : {e:#}");
                toast::show(&format!("Transcription non enregistrée : {e:#}"), ToastKind::Error);
            }
        }
        match ecrit {
            Some(dossier) => {
                let voix = match remembered {
                    0 => "",
                    1 => " Une voix mémorisée.",
                    _ => " Voix mémorisées.",
                };
                // La fenêtre qui s'ouvre dit déjà que le compte rendu est prêt.
                if !self.apres_les_noms(fin, dossier, res.suite) {
                    toast::show(&format!("Compte rendu enregistré ({} › Sooavoice › Réunions).{voix}", textes::DOCUMENTS), ToastKind::Info);
                }
            }
            // Rien n'a jamais été écrit : le son est tout ce qui reste de la réunion.
            None if cfg!(not(windows)) && self.meeting.folder.is_none() => {
                self.meeting.interrompues = meeting::recorder::interrompues();
                if !self.meeting.interrompues.is_empty() {
                    toast::show("Le son de la réunion est gardé : réessayez depuis la page Réunions.", ToastKind::Info);
                }
            }
            None => crate::meeting::recorder::delete_recording(&fin.recorded.dir),
        }
    }

    /// La grande fenêtre lit elle-même les voix, sans bloquer celle-ci.
    #[cfg(not(windows))]
    fn open_voiceprints(&self) {
        forms::open_voiceprints(&[], "", self.sink.clone());
    }

    #[cfg(windows)]
    fn open_voiceprints(&self) {
        let dir = match meeting::voiceprint::default_dir() {
            Ok(d) => d,
            Err(e) => {
                toast::show(&format!("Empreintes : {e:#}"), ToastKind::Error);
                return;
            }
        };
        let (list, bad) = meeting::voiceprint::VoiceprintStore::open(&dir).map(|s| s.list()).unwrap_or_default();
        if bad > 0 {
            toast::show(&format!("{bad} empreinte(s) illisible(s) ignorée(s) ({}).", textes::AUTRE_COMPTE), ToastKind::Warning);
        }
        let rows: Vec<VoiceprintRow> = list
            .iter()
            .map(|v| VoiceprintRow {
                id: v.id.clone(),
                name: v.name.clone(),
                detail: format!(
                    "{} réunion{} · mise à jour le {}",
                    v.count,
                    if v.count > 1 { "s" } else { "" },
                    v.updated.format("%d/%m/%Y")
                ),
            })
            .collect();
        forms::open_voiceprints(&rows, &dir.display().to_string(), self.sink.clone());
    }

    /// Quitter pendant une réunion : confirmation (le compte rendu attendrait le prochain démarrage).
    fn confirm_quit_meeting(&self) -> bool {
        if self.meeting.live.is_none() && !self.meeting.finishing() {
            return true;
        }
        let texte = if self.meeting.finished.is_some() && self.meeting.live.is_none() {
            "Les intervenants de la réunion ne sont pas encore nommés. Le compte rendu est déjà enregistré, mais sans leurs noms.\n\nQuitter quand même ?"
        } else {
            "Une réunion est en cours, ou son compte rendu est en préparation. Si vous quittez maintenant, la réunion s'arrête là. Son enregistrement est gardé : vous pourrez faire le compte rendu au prochain démarrage.\n\nQuitter quand même ?"
        };
        crate::sys::bureau::confirmer(texte)
    }

    /// Arrêt de l'appli : formulaires fermés, audio temporaire supprimé, sauf celui d'une réunion sans
    /// compte rendu (à reprendre au prochain démarrage).
    fn meeting_shutdown(&mut self) {
        self.stop_sound();
        forms::close_all();
        if let Some(live) = self.meeting.live.take() {
            info!("arrêt de l'appli pendant une réunion : audio gardé");
            drop(live);
        }
        self.meeting.finished = None;
        self.meeting.window = None;
        self.fin = None;
        self.meeting.mots.quitter();
        self.meeting.resumes.quitter();
        crate::meeting::recorder::purge_temp();
    }
}

/// WAV PCM 16 bits mono 16 kHz en mémoire (lecture d'un extrait par PlaySound).
fn wav_bytes(samples: &[f32]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    v.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for &x in samples {
        v.extend_from_slice(&((x.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    v
}

/// Crée le bouton flottant ET l'affiche (la fenêtre est créée sans WS_VISIBLE).
fn create_float_shown(pos: Option<(i32, i32)>, size: u32, status: &UiStatus, sink: EventSink) -> Result<FloatButton> {
    let mut f = FloatButton::create(pos, size, status, sink)?;
    f.set_visible(true);
    Ok(f)
}

#[cfg(test)]
mod tests_geste {
    use super::*;

    /// Contre-relecture (B1) : un geste annoncé par le canal attend la fin de ce que Sooavoice est
    /// en train d'écrire, et change l'epoch (le tampon n'est plus valable) avant de partir.
    /// Contre-relecture V1 : au-delà de l'attente, le geste est refusé et l'epoch ne change pas (la
    /// réécriture en cours n'est pas coupée entre ses Retour arrière et sa frappe).
    #[test]
    fn geste_attend_l_ecriture_en_cours() {
        let verrou = Arc::new(Mutex::new(()));
        let epoch = Arc::new(AtomicU64::new(7));
        let g = Gestes::new(epoch.clone());
        // Verrou libre : epoch changé, geste permis.
        assert_eq!(g.annoncer(&verrou, Duration::from_millis(50), None), Ok(()));
        assert_eq!(epoch.load(Ordering::SeqCst), 8);
        g.finir();
        assert_eq!(epoch.load(Ordering::SeqCst), 9);
        // Écriture en cours (verrou tenu 150 ms) : le geste attend, puis part.
        let (v, pris) = (verrou.clone(), Arc::new(AtomicBool::new(false)));
        let p = pris.clone();
        let t = std::thread::spawn(move || {
            let _g = v.lock().unwrap();
            p.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(150));
        });
        while !pris.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        let t0 = Instant::now();
        assert_eq!(g.annoncer(&verrou, Duration::from_secs(2), None), Ok(()));
        assert!(t0.elapsed() >= Duration::from_millis(100), "le geste n'a pas attendu");
        assert_eq!(epoch.load(Ordering::SeqCst), 10);
        t.join().unwrap();
        g.finir();
        // Verrou tenu trop longtemps : geste refusé, epoch inchangé, aucun geste en cours.
        let _v = verrou.lock().unwrap();
        let avant = epoch.load(Ordering::SeqCst);
        assert!(g.annoncer(&verrou, Duration::from_millis(60), None).is_err());
        assert_eq!(epoch.load(Ordering::SeqCst), avant);
        assert_eq!(g.epoch_de_contexte(), g.epoch_de_contexte());
    }

    /// Contre-relecture V2 : du préavis à la fin du geste, aucun contexte lu n'en vaut un autre (une
    /// phrase tapée entre le préavis et le clic n'est jamais effaçable ni corrigeable), et après la
    /// fin rien de ce qui a été lu pendant ne vaut plus. Un geste jamais dit fini expire.
    #[test]
    fn contexte_jamais_valable_pendant_un_geste() {
        let verrou = Mutex::new(());
        let epoch = Arc::new(AtomicU64::new(0));
        let g = Gestes::new(epoch.clone());
        let stable = g.epoch_de_contexte();
        assert_eq!(g.epoch_de_contexte(), stable);
        g.annoncer(&verrou, Duration::from_millis(50), None).unwrap();
        let pendant: Vec<u64> = (0..4).map(|_| g.epoch_de_contexte()).collect();
        assert!(pendant.windows(2).all(|w| w[0] != w[1]) && !pendant.contains(&stable));
        // Deux sous-commandes : la fin de l'une laisse l'autre en cours.
        g.annoncer(&verrou, Duration::from_millis(50), None).unwrap();
        g.finir();
        assert_ne!(g.epoch_de_contexte(), g.epoch_de_contexte());
        g.finir();
        let apres = g.epoch_de_contexte();
        assert_eq!(g.epoch_de_contexte(), apres);
        assert!(!pendant.contains(&apres));
        // Sous-commande tuée sans fin : le geste expire, l'epoch change une dernière fois.
        g.annoncer(&verrou, Duration::from_millis(50), None).unwrap();
        let dans = g.epoch_de_contexte();
        g.expirer_maintenant();
        let fini = g.epoch_de_contexte();
        assert_ne!(fini, dans);
        assert_eq!(g.epoch_de_contexte(), fini);
    }

    /// Relecture I2 : un préavis d'une AUTRE sous-commande, pendant qu'un geste est en cours et que
    /// Sooavoice écrit (verrou des saisies tenu), attend le verrou et, au-delà, est refusé : seul
    /// le renouvellement du même ordre passe sans attendre.
    #[test]
    fn geste_d_une_autre_sous_commande_attend_le_verrou() {
        let verrou = Mutex::new(());
        let g = Gestes::new(Arc::new(AtomicU64::new(0)));
        g.annoncer(&verrou, Duration::from_millis(50), Some("12-1")).unwrap();
        let tenu = verrou.lock().unwrap();
        assert!(g.annoncer(&verrou, Duration::from_millis(60), None).is_err(), "geste parti pendant la frappe");
        assert!(g.annoncer(&verrou, Duration::from_millis(60), Some("13-1")).is_err(), "un autre ordre attend aussi");
        // Le renouvellement du même ordre passe sans attendre.
        assert_eq!(g.annoncer(&verrou, Duration::from_millis(60), Some("12-1")), Ok(()));
        drop(tenu);
        // Plus aucun geste en cours : l'identifiant ne vaut plus rien, le verrou est de nouveau attendu.
        g.finir();
        g.finir();
        let _tenu = verrou.lock().unwrap();
        assert!(g.annoncer(&verrou, Duration::from_millis(60), Some("12-1")).is_err());
    }

    /// Quatrième relecture (V1, V4) : le compte du client (`capture::prevenir_par`, `fins_par`)
    /// et celui de l'application (`Gestes`) s'accordent, préavis répétés compris (`defiler` en
    /// envoie deux) ; le renouvellement d'un ordre en cours est compté sans attendre le
    /// verrou des saisies (une longue phrase ne fait pas tomber l'échéance d'un ordre) ; le geste
    /// expiré, un préavis attend de nouveau le verrou.
    #[cfg(windows)]
    #[test]
    fn compte_du_client_et_gestes_d_accord() {
        use crate::pilot::outils::souris::capture;
        use std::sync::atomic::AtomicUsize;
        let verrou = Arc::new(Mutex::new(()));
        let g = Arc::new(Gestes::new(Arc::new(AtomicU64::new(0))));
        let (gv, vv) = (g.clone(), verrou.clone());
        let canal = move |req: &serde_json::Value, _: Duration| -> std::result::Result<serde_json::Value, String> {
            if req.get("fin").and_then(serde_json::Value::as_bool) == Some(true) {
                gv.finir();
                Ok(serde_json::json!({}))
            } else {
                gv.annoncer(&vv, Duration::from_millis(60), req.get("ordre").and_then(serde_json::Value::as_str))
                    .map(|()| serde_json::json!({}))
                    .or_else(|e| Ok(serde_json::json!({ "erreur": e })))
            }
        };
        let compte = AtomicUsize::new(0);
        let stable = g.epoch_de_contexte();
        capture::prevenir_par(&canal, || true, &compte, Some("40-1")).unwrap();
        capture::prevenir_par(&canal, || true, &compte, None).unwrap();
        assert_eq!(compte.load(Ordering::SeqCst), 2);
        assert_ne!(g.epoch_de_contexte(), g.epoch_de_contexte());
        // Une longue phrase s'écrit (verrou tenu) : le renouvellement de l'ordre passe quand même,
        // pas le geste d'une autre sous-commande (relecture I2).
        let tenu = verrou.lock().unwrap();
        capture::prevenir_par(&canal, || true, &compte, Some("40-1")).unwrap();
        assert!(capture::prevenir_par(&canal, || true, &compte, None).is_err());
        assert_eq!(compte.load(Ordering::SeqCst), 3);
        capture::fins_par(&canal, &compte);
        assert_eq!(compte.load(Ordering::SeqCst), 0);
        let apres = g.epoch_de_contexte();
        assert_eq!(g.epoch_de_contexte(), apres);
        assert_ne!(apres, stable);
        // Plus de geste en cours, verrou tenu : le préavis attend, puis est refusé, rien compté.
        assert!(capture::prevenir_par(&canal, || true, &compte, None).is_err());
        assert_eq!(compte.load(Ordering::SeqCst), 0);
        // Un geste expiré (sous-commande tuée) ne se prolonge pas sans le verrou.
        drop(tenu);
        capture::prevenir_par(&canal, || true, &compte, None).unwrap();
        g.expirer_maintenant();
        let tenu = verrou.lock().unwrap();
        assert!(capture::prevenir_par(&canal, || true, &compte, None).is_err());
        drop(tenu);
        capture::fins_par(&canal, &compte);
        assert_eq!(g.epoch_de_contexte(), g.epoch_de_contexte());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pendant un accord vocal, aucun texte n'est confié à la voix, quel que soit son chemin
    /// (`Dire`, `Lire`, question de Freefall) ; pas non plus en réunion ni session verrouillée.
    #[test]
    fn rien_n_est_confie_a_la_voix_pendant_un_accord() {
        struct Compteur(std::cell::Cell<u64>);
        impl Diseur for Compteur {
            fn dire(&self, _texte: &str) -> u64 {
                self.0.set(self.0.get() + 1);
                self.0.get()
            }
            fn lire(&self, _texte: &str) -> u64 {
                self.0.set(self.0.get() + 100);
                self.0.get()
            }
        }
        let v = Compteur(std::cell::Cell::new(0));
        assert_eq!(confier(true, true, Some(&v), "réponse de ChatGPT"), None);
        assert_eq!(confier(false, false, Some(&v), "en réunion"), None);
        assert_eq!(v.0.get(), 0, "rien n'a atteint la voix");
        assert_eq!(confier(false, true, None::<&Compteur>, "voix coupée"), None);
        // Hors accord : confié, avec son numéro (la question de l'accord passe par ce chemin).
        assert_eq!(confier(false, true, Some(&v), "question"), Some(1));
        assert_eq!(confier(false, true, Some(&v), "consigne"), Some(2));
        // Lecture demandée : même règle (jamais pendant un accord), par la voie qui attend plus.
        assert_eq!(confier_texte(true, true, Some(&v), "lecture", true), None);
        assert_eq!(confier_texte(false, true, Some(&v), "lecture", true), Some(102));
    }

    /// Lecture longue : annoncée quand le micro écoute, avec un geste qui la coupe sans la touche ;
    /// une réponse courte et la dictée ordinaire ne changent pas.
    #[test]
    fn lecture_longue_annoncee_et_coupable() {
        let court = "C'est fait.";
        let long = "mot ".repeat(200);
        // Texte court : dit comme avant, sans bulle, quel que soit l'état du micro.
        assert!(!est_une_lecture(court, false));
        assert_eq!(bulle_de_lecture(court, true, Some("F9"), false), None);
        assert_eq!(bulle_de_lecture(&"x".repeat(LECTURE_LONGUE), true, None, false), None, "une première ligne n'est jamais annoncée");
        // Réponse de ChatGPT, même courte, et bloc long : lectures (attente longue).
        assert!(est_une_lecture(court, true) && est_une_lecture(&long, false));
        // Micro coupé : rien ne se perd, pas de bulle.
        assert_eq!(bulle_de_lecture(&long, false, Some("F9"), false), None);
        // Micro ouvert : la bulle dit que rien n'est dicté et donne toujours un geste sans touche.
        let sans = bulle_de_lecture(&long, true, None, false).unwrap();
        assert!(sans.contains("rien n'est dicté") && sans.contains("changez d'état d'écoute") && !sans.contains("touche"), "{sans}");
        let avec = bulle_de_lecture(&long, true, Some("F9"), false).unwrap();
        assert!(avec.contains("touche du pilote (F9)") && avec.contains("changez d'état d'écoute"), "{avec}");
        // Une ligne, et une seule fois par état d'écoute.
        assert!(!avec.contains('\n') && avec.chars().count() < 140, "{avec}");
        assert_eq!(bulle_de_lecture(&long, true, Some("F9"), true), None, "déjà montrée dans cet état");
        // Changer d'état coupe la voix, sauf la question d'un accord.
        assert!(changement_d_etat_coupe_la_voix(false));
        assert!(!changement_d_etat_coupe_la_voix(true));
        // L'abandon ne prétend pas que le texte est à l'écran : il dit où le retrouver.
        assert!(LECTURE_ABANDONNEE.contains("rien n'a été lu") && LECTURE_ABANDONNEE.contains("montre Claude"));
        assert!(!LECTURE_ABANDONNEE.contains("à l'écran"));
    }

    /// L'avertissement de lecture n'efface pas la réponse écrite qui vient d'être affichée : il
    /// s'y ajoute. Une bulle ancienne n'est pas reprise.
    #[test]
    fn avertissement_de_lecture_sous_la_reponse() {
        let av = "Lecture à voix haute.";
        let ms = Duration::from_millis;
        // Réponse affichée à l'instant : reprise en entier, question finale comprise, puis l'avertissement.
        let reponse = "Claude : le message est prêt.\nJe l'envoie ?";
        let (b, genre) = bulle_avec_reponse(Some((reponse, ToastKind::Info, ms(5))), av);
        assert_eq!(b, format!("{reponse}\n{av}"));
        assert_eq!(genre, ToastKind::Info);
        // Son genre est gardé (un avertissement reste un avertissement).
        assert_eq!(bulle_avec_reponse(Some(("Attention.", ToastKind::Warning, ms(100))), av).1, ToastKind::Warning);
        // Bulle ancienne (déjà lue ou disparue), vide, ou aucune : l'avertissement seul.
        for d in [Some((reponse, ToastKind::Warning, BULLE_RECENTE)), Some((reponse, ToastKind::Info, ms(60_000))), Some((" ", ToastKind::Info, ms(5))), None] {
            assert_eq!(bulle_avec_reponse(d, av), (av.to_string(), ToastKind::Info));
        }
    }

    /// Changement d'état d'écoute : la voix en cours est réellement coupée, sauf pendant un accord
    /// vocal (sa question est dite en entier).
    #[test]
    fn changement_d_etat_coupe_reellement() {
        let p = crate::voix::Poignee::default();
        let n = p.numero_d_essai();
        couper_au_changement_d_etat(true, &p);
        assert!(!p.coupee(n), "question d'accord : jamais coupée");
        couper_au_changement_d_etat(false, &p);
        assert!(p.coupee(n), "lecture en cours : coupée");
    }

    /// Accord vocal hors pilote : le début de la parole est sa fin moins sa durée. Un mot commencé
    /// avant l'ouverture de l'accord n'est pas détourné vers le pilote (il est tapé) ; un mot
    /// commencé après l'est.
    #[cfg(windows)]
    #[test]
    fn debut_de_parole_et_ouverture_de_l_accord() {
        let base = Instant::now();
        let s = Duration::from_millis;
        let ouverture = Some(base + s(10_000));
        let mot = |fin_ms: u64, audio_ms: u32| Transcript { speech_end_at: base + s(fin_ms), audio_ms, ..transcript("oui", false) };
        // Commencé 2 s avant l'ouverture, fini après elle : dictée.
        let avant = mot(10_500, 2_500);
        assert_eq!(debut_parole(&avant), base + s(8_000));
        assert!(!crate::pilot::parole_apres(ouverture, debut_parole(&avant)));
        // Commencé après l'ouverture : réponse à l'accord.
        let apres = mot(13_000, 2_500);
        assert_eq!(debut_parole(&apres), base + s(10_500));
        assert!(crate::pilot::parole_apres(ouverture, debut_parole(&apres)));
        // Aucun accord ouvert : jamais détourné.
        assert!(!crate::pilot::parole_apres(None, debut_parole(&apres)));
    }

    /// Le bouton flottant doit être VISIBLE dès sa création par l'App (défaut float_visible = true).
    /// Crée une petite fenêtre ~0,1 s dans la session de l'utilisateur
    /// (scripts/test-interactive.ps1 -Filter bouton_flottant -IncludeIgnored).
    /// L'étape des mots n'est pas une réunion « en cours de finalisation » : la suivante peut
    /// commencer, et quitter ne demande rien.
    #[test]
    fn mots_a_verifier_ne_bloquent_pas_une_nouvelle_reunion() {
        let dir = std::env::temp_dir().join(format!("sooavoice-test-mots-app-{}", std::process::id()));
        let son = dir.join("son");
        std::fs::create_dir_all(&son).unwrap();
        let rec = meeting::recorder::Recorded { mic: son.join("m"), sys: son.join("s"), dir: son.clone(), timeline: Default::default(), seconds: 1.0 };
        let mut m = MeetingState::default();
        let tour = m.mots.garder_son(rec, Instant::now());
        assert!(!m.finishing(), "pendant la recherche");
        let mot = mots::Mot {
            id: 1,
            entendu: "Kervadeck".into(),
            proposition: None,
            fois: 2,
            avant: String::new(),
            apres: String::new(),
            courant: false,
            deja_corrige: false,
            remplacable: true,
        };
        let place = meeting::output::Place { segment: 0, rang: 0 };
        assert!(m.mots.ouvrir(mots::Trouves { titre: "Essai".into(), dossier: dir.clone(), mots: vec![(mot, place)], tour }));
        assert!(!m.finishing(), "liste ouverte");
        m.mots.nouvelle_reunion();
        assert!(!son.exists() && m.mots.liste().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wav_en_memoire() {
        let w = wav_bytes(&[0.0, 0.5, -1.0]);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(w.len(), 44 + 6);
        assert_eq!(i16::from_le_bytes([w[46], w[47]]), 16383);
        assert_eq!(i16::from_le_bytes([w[48], w[49]]), -32767);
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn bouton_flottant_visible_au_demarrage() {
        if crate::win::in_service_session() {
            eprintln!("session 0 : pas de bureau, test ignoré");
            return;
        }
        let (tx, _rx) = unbounded();
        let status =
            UiStatus { listen: ListenState::Off, backend: BackendState::Loading, error: None, pilot: None, correction_auto: false, reunion: None };
        let f = create_float_shown(Some((40, 40)), 48, &status, EventSink::detached(tx)).unwrap();
        let hwnd = windows::Win32::Foundation::HWND(f.hwnd() as *mut core::ffi::c_void);
        let visible = unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd) }.as_bool();
        drop(f);
        assert!(visible, "bouton flottant créé mais invisible");
    }
    thread_local! {
        /// Début de parole du dernier segment fabriqué par les tests.
        static SPACED: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    }

    /// Début de parole d'un segment de test : 5 s après le précédent, le tout dans le passé (les
    /// garde-fous de « Sooa valide » voient de vraies pauses avant et après, sans attente).
    fn spaced_start() -> Instant {
        let next = SPACED.with(|c| {
            let t = c.get().map_or_else(|| Instant::now() - Duration::from_secs(1_000), |t| t + Duration::from_secs(5));
            c.set(Some(t));
            t
        });
        next
    }

    /// Fin de parole du dernier segment de test (0,9 s après son début).
    fn spaced_end() -> Instant {
        SPACED.with(|c| c.get()).expect("spaced_start d'abord") + Duration::from_millis(900)
    }

    fn transcript(text: &str, forced_cut: bool) -> Transcript {
        let now = Instant::now();
        Transcript {
            segment_id: 1,
            origin: AudioOrigin::Microphone,
            text: text.into(),
            raw_text: text.into(),
            speech_start_at: spaced_start(),
            pause_before_ms: 10_000,
            speech_end_at: spaced_end(),
            detected_at: now,
            transcribed_at: now,
            audio_ms: 900,
            inference_ms: 50,
            backend: BackendKind::Gpu,
            forced_cut,
            meeting: false,
            pilot: false,
            ptt: false,
            malagasy: false,
        }
    }

    /// Réglages avec les anciennes commandes « Sooa » actives.
    fn legacy() -> CommandSettings {
        CommandSettings { legacy_sooa: true, ..Default::default() }
    }

    /// Mots-clés malgaches (réglages par défaut) : Apetaho, Fafao, Fafao daholo, Alefa ; les
    /// anciennes commandes « Sooa » sont tapées comme du texte tant que `legacy_sooa = false`.
    #[test]
    fn mots_cles_malgaches_par_defaut() {
        let pc = PasteCtx::new(&CommandSettings::default(), Arc::new(AtomicBool::new(true)));
        assert_eq!(pc.command(&transcript("Apetaho.", false)), Some(Command::Paste));
        assert_eq!(pc.command(&transcript("À pétaou.", false)), Some(Command::Paste));
        assert_eq!(pc.command(&transcript("Alefa.", false)), Some(Command::Enter));
        assert_eq!(pc.command(&transcript("Alpha.", false)), Some(Command::Enter));
        assert_eq!(pc.command(&transcript("La version alpha.", false)), None);
        assert_eq!(pc.command(&transcript("Sooa colle.", false)), None, "ancienne commande désactivée");
        assert_eq!(pc.command(&transcript("Soit col.", false)), None);
        assert_eq!(pc.command(&transcript("Sooa valide.", false)), None);
        assert_eq!(pc.command(&transcript("Soit valide.", false)), None);
        let cc = CleanCtx::for_tests(&CommandSettings::default());
        assert_eq!(cc.command(&transcript("Fafao.", false)), Some(Command::Clean { words: 5 }));
        assert_eq!(cc.command(&transcript("Fafao daholo.", false)), Some(Command::CleanAll));
        assert_eq!(cc.command(&transcript("Fafaou daoulou.", false)), Some(Command::CleanAll));
        assert_eq!(cc.command(&transcript("Sooa clean.", false)), None);
        assert_eq!(cc.command(&transcript("Sooa clean full.", false)), None);
        // Variantes « Sooa » de la configuration : inactives sans legacy_sooa.
        let s = CommandSettings { paste_variants: vec!["so colle".into()], clean_variants: vec!["so clean".into()], ..Default::default() };
        let pc = PasteCtx::new(&s, Arc::new(AtomicBool::new(true)));
        assert_eq!(pc.command(&transcript("So colle.", false)), None);
        assert_eq!(CleanCtx::for_tests(&s).command(&transcript("So clean.", false)), None);
        // … actives avec, et les mots malgaches restent reconnus.
        let s = CommandSettings { legacy_sooa: true, ..s };
        let pc = PasteCtx::new(&s, Arc::new(AtomicBool::new(true)));
        assert_eq!(pc.command(&transcript("So colle.", false)), Some(Command::Paste));
        assert_eq!(pc.command(&transcript("Apetaho.", false)), Some(Command::Paste));
        assert_eq!(CleanCtx::for_tests(&s).command(&transcript("So clean.", false)), Some(Command::Clean { words: 5 }));
        // Variantes malgaches apprises.
        let s = CommandSettings {
            apetaho_variants: vec!["Appétit haut".into()],
            fafao_variants: vec!["Fafaille".into()],
            fafao_daholo_variants: vec!["Fafaille dolo".into()],
            alefa_variants: vec!["Halefa".into()],
            ..Default::default()
        };
        let pc = PasteCtx::new(&s, Arc::new(AtomicBool::new(true)));
        assert_eq!(pc.command(&transcript("Appétit, haut !", false)), Some(Command::Paste));
        assert_eq!(pc.command(&transcript("Halefa.", false)), Some(Command::Enter));
        let cc = CleanCtx::for_tests(&s);
        assert_eq!(cc.command(&transcript("Fafaille.", false)), Some(Command::Clean { words: 5 }));
        assert_eq!(cc.command(&transcript("Fafaille dolo.", false)), Some(Command::CleanAll));
    }

    /// « Amboary » : seulement prononcé seul, jamais après une coupe forcée, et si activé.
    #[test]
    fn amboary_reconnaissance_et_activation() {
        let k = CorrectCtx::for_tests(&CommandSettings::default());
        assert_eq!(k.command(&transcript("Amboary.", false)), Some(Command::Correct));
        assert_eq!(k.command(&transcript("Amboarny.", false)), Some(Command::Correct));
        assert_eq!(k.command(&transcript("Amboary le texte.", false)), None);
        assert_eq!(k.command(&transcript("Une très longue phrase sans pause", true)), None);
        assert_eq!(k.command(&transcript("Amboary.", false)), None, "suite d'un segment coupé de force");
        assert_eq!(k.command(&transcript("Amboary.", false)), Some(Command::Correct));
        k.enabled.store(false, Ordering::Relaxed);
        assert_eq!(k.command(&transcript("Amboary.", false)), None, "désactivée dans le menu");
        // Les autres reconnaisseurs ne la prennent pas pour eux.
        let pc = PasteCtx::new(&CommandSettings::default(), Arc::new(AtomicBool::new(true)));
        assert_eq!(pc.command(&transcript("Amboary.", false)), None);
        let cc = CleanCtx::for_tests(&CommandSettings::default());
        assert_eq!(cc.command(&transcript("Amboary.", false)), None);
        // Variantes apprises.
        let s = CommandSettings { amboary_variants: vec!["En bois rit".into()], ..Default::default() };
        assert_eq!(CorrectCtx::for_tests(&s).command(&transcript("En bois, rit !", false)), Some(Command::Correct));
    }

    #[test]
    fn textes_de_l_apercu() {
        assert_eq!(texte_apercu(false, &BackendState::Loading, true, true), "Frappe en direct éteinte.");
        assert!(texte_apercu(true, &BackendState::CpuFallback { reason: "x".into() }, false, false).contains("pas le cas"));
        let gpu = BackendState::Gpu { device_name: "x".into() };
        assert!(texte_apercu(true, &gpu, false, false).contains("pendant que vous parlez"));
        assert!(texte_apercu(true, &gpu, true, false).contains("malgache"));
        assert!(texte_apercu(true, &gpu, false, true).contains("autre PC"));
    }

    /// Mode auto : seulement allumé, hors pilote et réunion, avec un service ; sinon la minuterie
    /// ne s'arme pas et rien n'est sondé.
    #[test]
    fn correction_auto_conditions() {
        let mut k = CorrectCtx::for_tests(&CommandSettings::default());
        assert!(!k.auto_possible(), "éteint par défaut");
        k.auto.actif.store(true, Ordering::Relaxed);
        assert!(!k.auto_possible(), "sans service");
        let auto = AutoPartage::new(&CorrectorSettings { correction_auto: true, delai_silence_s: 4, ..Default::default() });
        assert!(auto.actif.load(Ordering::Relaxed) && !auto.bloque.load(Ordering::Relaxed));
        assert_eq!(auto.delai_s.load(Ordering::Relaxed), 4);
        k.auto = auto;
        let (tx, _rx) = unbounded();
        let ctx = OutputCtx {
            pilot: None,
            injection: InjectionSettings::default(),
            history: None,
            vocab: SharedVocab::default(),
            log_text: false,
            events: EventSink::detached(tx),
            only_into: Some(-1),
            paste: None,
            relays: None,
            remote_copy: Mutex::new(None),
            clean: None,
            correct: Some(Arc::new(k)),
        };
        let mut a = AutoCorrection::default();
        a.apres_phrase(&transcript("Bonjour.", false), "Bonjour.", &ctx);
        assert!(!a.minuterie.armee(), "sans service, rien n'est armé");
        assert_eq!(a.tic(&ctx), None);
        assert_eq!(texte_correction_auto(false, 2), "Correction automatique éteinte.");
        assert!(texte_correction_auto(true, 1).contains("après 1 seconde de silence"));
        assert!(texte_correction_auto(true, 3).contains("après 3 secondes de silence"));
    }

    /// Un ordre du pilote abandonne la correction en cours (il changera le champ par des frappes
    /// injectées que ni le contexte ni le tampon ne voient) ; une frappe interrompue qui a laissé
    /// son reste au presse-papiers le dit.
    #[test]
    fn ordre_du_pilote_abandonne_la_correction() {
        let service = CorrectHandle::detachee();
        let k = CorrectCtx::new(&CommandSettings::default(), Arc::new(AtomicBool::new(true)), Some(service.clone()), AutoPartage::default());
        let (tx, _rx) = unbounded();
        let ctx = OutputCtx {
            pilot: None,
            injection: InjectionSettings::default(),
            history: None,
            vocab: SharedVocab::default(),
            log_text: false,
            events: EventSink::detached(tx),
            only_into: Some(-1),
            paste: None,
            relays: None,
            remote_copy: Mutex::new(None),
            clean: None,
            correct: Some(Arc::new(k)),
        };
        let a = service.corriger(" il viens demain".into(), false, None, |_| {});
        assert!(!a.est_annulee());
        let mut last = None;
        let t = Transcript { segment_id: u64::MAX / 2 + 950, pilot: true, ..transcript("Colle.", false) };
        assert_eq!(deliver(&t, &ctx, &mut last), "");
        assert!(a.est_annulee(), "l'ordre du pilote annule la correction");
        // … et invalide le tampon : le Ctrl+V injecté n'est vu ni par le contexte ni par le
        // tampon, rien de ce qui précède n'est plus effaçable ni corrigeable.
        let cc = Arc::new(CleanCtx::for_tests(&CommandSettings::default()));
        let ctx = OutputCtx { clean: Some(cc.clone()), ..ctx };
        let avant = cc.context(5, 6);
        cc.after_delivery(" il viens demain", true, avant, None, false);
        assert!(cc.buffer().a_corriger(&cc.context(5, 6)).is_some());
        let t = Transcript { segment_id: u64::MAX / 2 + 952, ..t };
        assert_eq!(deliver(&t, &ctx, &mut last), "");
        assert_eq!(cc.buffer().a_corriger(&cc.context(5, 6)), None, "tampon invalidé par l'ordre du pilote");
        assert_eq!(cc.buffer().a_corriger(&avant), None, "même dans l'ancien contexte");
        // Bulle d'une frappe interrompue puis défaite.
        let r = NotTypedReason::ModifiersHeld;
        let sans = texte_restaure("Correction auto", "rien corrigé", &r, false);
        assert!(sans.ends_with("texte d'origine rétabli."), "{sans}");
        let avec = texte_restaure("Correction auto", "rien corrigé", &r, true);
        assert!(avec.contains("presse-papiers") && avec.contains("remplacée"), "{avec}");
    }

    /// Un oui ou un non dit hors du mode pilote pendant un accord vocal va au pilote ET abandonne
    /// la correction en cours (contrat §1 bis : le pilote va agir sur le champ).
    #[cfg(windows)]
    #[test]
    fn reponse_a_l_accord_abandonne_la_correction() {
        use crate::pilot::{Desktop, PilotEnv, PilotHandle, fake_command};
        use crate::pilot::quick::QuickCommand;
        struct NoDesk;
        impl Desktop for NoDesk {
            fn quick(&mut self, _c: &QuickCommand) -> Result<crate::pilot::quick::Effet, String> {
                Ok(crate::pilot::quick::Effet::default())
            }
            fn escape_twice(&mut self) {}
        }
        let dir = std::env::temp_dir().join(format!("sooavoice-test-accord-correction-{}", std::process::id()));
        let (ptx, _prx) = unbounded();
        let s = PilotSettings { command: fake_command(), check_model: false, stop_grace_s: 1, cerveau: PilotBrain::Freefall, ..Default::default() };
        let env = PilotEnv { desktop: Box::new(NoDesk), record: None, work_dir: dir.join("pilote"), status_file: None, freefall_config: None, log_text: false, kb: None };
        let pilot = PilotHandle::spawn(s, env, EventSink::detached(ptx)).unwrap();
        let service = CorrectHandle::detachee();
        let k = CorrectCtx::new(&CommandSettings::default(), Arc::new(AtomicBool::new(true)), Some(service.clone()), AutoPartage::default());
        let (tx, _rx) = unbounded();
        let ctx = OutputCtx {
            pilot: Some(pilot.clone()),
            injection: InjectionSettings::default(),
            history: None,
            vocab: SharedVocab::default(),
            log_text: false,
            events: EventSink::detached(tx),
            only_into: Some(-1),
            paste: None,
            relays: None,
            remote_copy: Mutex::new(None),
            clean: None,
            correct: Some(Arc::new(k)),
        };
        let fin = Instant::now();
        pilot.marquer_accord_pour_essai(Some(fin - Duration::from_secs(5)));
        let a = service.corriger(" il viens demain".into(), false, None, |_| {});
        assert!(!a.est_annulee());
        let t = Transcript { segment_id: u64::MAX / 2 + 951, speech_end_at: fin, audio_ms: 500, ..transcript("Oui.", false) };
        assert!(pilot.accord_ouvert_avant(debut_parole(&t)) && pilot.mot_d_accord(&t.text));
        let mut last = None;
        assert_eq!(deliver(&t, &ctx, &mut last), "");
        assert!(a.est_annulee(), "la réponse à l'accord annule la correction");
        pilot.marquer_accord_pour_essai(None);
        pilot.shutdown();
        std::fs::remove_dir_all(dir).ok();
    }

    /// Le modèle n'a pas répondu (délai, erreur) ou est absent : jamais « Corrigé » ni « rien à
    /// corriger », et la marque « corrigé jusqu'ici » s'arrête à la première phrase non jugée.
    #[test]
    fn reponse_sans_modele_jamais_annoncee_corrigee() {
        use crate::correct::{Palier, PhraseCorrigee};
        use sooavoice_correcteur::Issue;
        let ph = |source: &str, finale: &str, sep: &str, issue| PhraseCorrigee {
            source: source.into(),
            finale: finale.into(),
            separateur: sep.into(),
            editions: Vec::new(),
            issue,
        };
        let reponse = |phrases: Vec<PhraseCorrigee>, moteur| Reponse {
            id: 1,
            contexte: None,
            debut: 0,
            source: phrases.iter().map(|p| format!("{}{}", p.source, p.separateur)).collect(),
            texte: phrases.iter().map(|p| format!("{}{}", p.finale, p.separateur)).collect(),
            phrases,
            moteur,
            duree: Duration::ZERO,
            annulee: false,
        };
        // Première phrase jugée (et raccourcie), seconde hors délai : la marque s'arrête à son début.
        let r = reponse(
            vec![
                ph("", "", " ", Issue::SansModele),
                ph("Bonjour bonjour.", "Bonjour.", " ", Issue::Accepte),
                ph("Il viens.", "Il viens.", "", Issue::Erreur("délai dépassé".into())),
            ],
            Moteur::Modele(Palier::Processeur),
        );
        assert_eq!(non_jugees(&r), (1, Some((18, 10))));
        assert_eq!(&r.source[18..], "Il viens.");
        assert_eq!(&r.texte[10..], "Il viens.");
        let pourquoi = sans_modele(&r.moteur, 1, 2).expect("pas tout jugé");
        assert!(pourquoi.contains("pas répondu") && pourquoi.contains("1 phrase sur 2"), "{pourquoi}");
        // Tout hors délai, ou sans modèle : rien n'est annoncé vérifié.
        assert_eq!(sans_modele(&r.moteur, 2, 2).as_deref(), Some("le modèle n'a pas répondu à temps"));
        let r = reponse(vec![ph("Il viens.", "Il viens.", "", Issue::SansModele)], Moteur::PasseSeule("modèle absent".into()));
        assert_eq!(non_jugees(&r), (1, Some((0, 0))));
        assert_eq!(sans_modele(&r.moteur, 1, 1).as_deref(), Some("sans modèle : modèle absent"));
        // Tout jugé : « Corrigé » permis, marque jusqu'au bout.
        let r = reponse(vec![ph("Il viens.", "Il vient.", "", Issue::Accepte)], Moteur::Modele(Palier::Nvidia));
        assert_eq!(non_jugees(&r), (0, None));
        assert_eq!(sans_modele(&r.moteur, 0, 1), None);
    }

    /// Une phrase dictée en malgache entre dans le tampon (« Fafao » peut l'effacer) mais le
    /// correcteur, français, ne la reprend jamais : seule la phrase française qui suit est corrigée.
    #[test]
    fn correction_ne_prend_pas_le_malgache() {
        let cc = CleanCtx::for_tests(&CommandSettings::default());
        let ctx = cc.context(5, 6);
        cc.after_delivery("Tsara tsara ny andro.", true, ctx, None, true);
        assert_eq!(cc.buffer().a_corriger(&ctx), None);
        cc.after_delivery(" Il viens demain.", true, ctx, None, false);
        assert_eq!(cc.buffer().a_corriger(&ctx), Some((21, " Il viens demain.")));
        assert_eq!(cc.buffer().text_in(&ctx), Some("Tsara tsara ny andro. Il viens demain."), "toujours effaçable");
    }

    /// Contre-relecture : un champ dont UI Automation ne dit pas s'il est un mot de passe n'est pas
    /// annoncé « mot de passe » (et n'est donc pas marqué jugé).
    #[test]
    fn nature_du_champ() {
        assert_eq!(nature_champ(true, None), NatureChamp::MotDePasse);
        assert_eq!(nature_champ(true, Some(false)), NatureChamp::MotDePasse);
        assert_eq!(nature_champ(false, Some(true)), NatureChamp::MotDePasse);
        assert_eq!(nature_champ(false, Some(false)), NatureChamp::Ordinaire);
        assert_eq!(nature_champ(false, None), NatureChamp::Inconnue);
    }

    /// Champ de mot de passe Win32 (style `ES_PASSWORD`) reconnu ; un champ ordinaire, non. Fenêtres
    /// cachées créées par le test, jamais affichées.
    #[cfg(windows)]
    #[test]
    fn champ_mot_de_passe_win32() {
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WINDOW_STYLE};
        use windows::core::w;
        const ES_PASSWORD: u32 = 0x20;
        let creer = |style: u32| {
            // SAFETY : fenêtre d'édition cachée (sans WS_VISIBLE), détruite plus bas.
            unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), WINDOW_STYLE(style), 0, 0, 10, 10, None, None, None, None) }
        };
        let (Ok(masque), Ok(clair)) = (creer(ES_PASSWORD), creer(0)) else {
            eprintln!("création des champs impossible : test ignoré");
            return;
        };
        assert!(crate::sys::win32::champ::edition_masquee(masque.0 as isize));
        assert!(!crate::sys::win32::champ::edition_masquee(clair.0 as isize));
        assert!(!crate::sys::win32::champ::edition_masquee(0));
        // SAFETY : fenêtres créées ci-dessus par ce fil.
        unsafe {
            let _ = DestroyWindow(masque);
            let _ = DestroyWindow(clair);
        }
    }

    /// « Amboary » n'est jamais tapé ni mis dans l'historique (point d'entrée du correcteur).
    #[test]
    fn amboary_jamais_tape() {
        let dir = std::env::temp_dir().join(format!("sooavoice-test-amboary-{}", std::process::id()));
        let history = Arc::new(History::open(&dir, 30).unwrap());
        let (tx, rx) = unbounded();
        let ctx = OutputCtx {
            pilot: None,
            injection: InjectionSettings::default(),
            history: Some(history.clone()),
            vocab: SharedVocab::default(),
            log_text: false,
            events: EventSink::detached(tx),
            // Garde-fou du test : aucune fenêtre ne correspond, rien ne peut être tapé.
            only_into: Some(-1),
            paste: None,
            relays: None,
            remote_copy: Mutex::new(None),
            clean: None,
            correct: Some(Arc::new(CorrectCtx::for_tests(&CommandSettings::default()))),
        };
        let mut last = None;
        let t = Transcript { segment_id: u64::MAX / 2 + 900, ..transcript("Amboary.", false) };
        assert_eq!(deliver(&t, &ctx, &mut last), "");
        assert!(rx.try_iter().next().is_none(), "aucune bulle");
        assert!(history.recent(10).unwrap().is_empty(), "rien dans l'historique");
        assert!(last.is_none());
        std::fs::remove_dir_all(dir).ok();
    }

    /// Règle d'effacement : « Fafao », réglage de repli activé et fenêtre inconnue (ou frappes non
    /// suivies), donc aucun Retour arrière. Le refus vient avant tout le reste : sans lui, la réponse serait
    /// celle du garde-fou de cet essai (aucune fenêtre ne correspond), et rien ne partirait non plus.
    #[test]
    fn fafao_sans_fenetre_connue_n_efface_rien() {
        if synergy::active_screen().screen != ActiveScreen::Local {
            eprintln!("curseur sur une autre machine : test non exécuté");
            return;
        }
        let reglages = CommandSettings { clean_fallback_ctrl_backspace: true, ..CommandSettings::default() };
        let essai = |c: win::Capacites, cmd| {
            // Les capacités changent après la création du contexte : c'est leur valeur au moment d'agir qui compte.
            let actuelles = Arc::new(Mutex::new(win::Capacites { fenetre_lisible: !c.fenetre_lisible, saisies_suivies: !c.saisies_suivies, ..c }));
            let lues = actuelles.clone();
            let cc = Arc::new(CleanCtx { capacites: Box::new(move || *lues.lock().unwrap()), ..CleanCtx::for_tests(&reglages) });
            *actuelles.lock().unwrap() = c;
            assert!(cc.fallback_ctrl_backspace);
            let (tx, rx) = unbounded();
            let ctx = OutputCtx {
                pilot: None,
                injection: InjectionSettings::default(),
                history: None,
                vocab: SharedVocab::default(),
                log_text: false,
                events: EventSink::detached(tx),
                only_into: Some(-1),
                paste: None,
                relays: None,
                remote_copy: Mutex::new(None),
                clean: Some(cc.clone()),
                correct: None,
            };
            run_clean_command(&transcript("Fafao.", false), &ctx, &cc, cmd, &mut None);
            // La correction et la frappe en direct passent par ce clavier.
            let mut k = ClavierReel { cc: &cc, injection: &ctx.injection, cible: None, details: Default::default(), presse_papiers: false };
            let clavier = if win::effacement_permis(c).is_err() { reecriture::Clavier::effacer(&mut k, 3) } else { Ok(()) };
            match rx.try_recv() {
                Ok(AppEvent::Notify { text, .. }) => (text, clavier),
                e => panic!("{e:?}"),
            }
        };
        let tout = win::Capacites { fenetre_lisible: true, saisies_suivies: true, raccourcis_globaux: true, champ_lisible: true, icone_notification: true };
        for c in [win::Capacites { fenetre_lisible: false, ..tout }, win::Capacites { saisies_suivies: false, ..tout }] {
            for cmd in [Command::Clean { words: 5 }, Command::CleanAll] {
                let (bulle, clavier) = essai(c, cmd);
                assert!(bulle.contains(&NotTypedReason::InputTrackingOff.describe()), "{bulle}");
                assert_eq!(clavier, Err((0, NotTypedReason::InputTrackingOff)));
            }
        }
        // Tout est connu, comme sous Windows : la règle ne change rien, c'est la suite qui décide.
        assert!(essai(tout, Command::Clean { words: 5 }).0.contains(&NotTypedReason::TestWindowLost.describe()));
        #[cfg(windows)]
        assert!(win::effacement_permis(win::capacites()).is_ok());
    }

    /// « Alefa » (et « Alpha ») : garde-fous complets de la touche Entrée.
    #[test]
    fn alefa_garde_fous_des_pauses() {
        let base = Instant::now() - Duration::from_secs(2_000);
        let at = |ms: u64| base + Duration::from_millis(ms);
        let seg = |text: &str, start: u64, end: u64, pause: u32| Transcript {
            speech_start_at: at(start),
            pause_before_ms: pause,
            speech_end_at: at(end),
            ..transcript(text, false)
        };
        let mut pc = PasteCtx::new(&CommandSettings::default(), Arc::new(AtomicBool::new(true)));
        pc.onset = || None;
        // « on passe en version » + 0,4 s + « alpha » : phrase inachevée, refusé (jamais tapé).
        assert_eq!(pc.key_command(&seg("on passe en version", 0, 1_000, 5_000)), None);
        assert!(matches!(pc.key_command(&seg("Alpha.", 1_400, 2_000, 400)), Some(Err(EnterRefusal::Unfinished { .. }))));
        // Mot de liaison à moins de 3 s.
        assert_eq!(pc.key_command(&seg("Il faut que", 10_000, 11_000, 5_000)), None);
        assert!(matches!(pc.key_command(&seg("Alefa.", 12_500, 13_000, 1_500)), Some(Err(EnterRefusal::LinkingWord { .. }))));
        // Phrase complète + 1,5 s : Entrée.
        assert_eq!(pc.key_command(&seg("C'est bon.", 20_000, 21_000, 5_000)), None);
        assert_eq!(pc.key_command(&seg("Alefa.", 22_500, 23_000, 1_500)), Some(Ok(Command::Enter)));
        assert_eq!(pc.key_command(&seg("C'est bon.", 25_000, 26_000, 5_000)), None);
        assert_eq!(pc.key_command(&seg("Alpha.", 27_500, 28_000, 1_500)), Some(Ok(Command::Enter)));
        // Début d'écoute : 1,2 s de silence exigées (mesure de la détection de voix), même sans
        // phrase précédente (contrairement à l'ancien « Sooa valide »).
        let mut pc = PasteCtx::new(&CommandSettings::default(), Arc::new(AtomicBool::new(true)));
        pc.onset = || None;
        assert!(matches!(pc.key_command(&seg("Alefa.", 30_000, 30_600, 300)), Some(Err(EnterRefusal::PauseBefore { ms: 300 }))));
        let mut pc = PasteCtx::new(&CommandSettings::default(), Arc::new(AtomicBool::new(true)));
        pc.onset = || None;
        assert_eq!(pc.key_command(&seg("Alefa.", 40_000, 40_600, 2_000)), Some(Ok(Command::Enter)));
        // Reprise de parole 0,3 s après : refusé.
        pc.onset = || Some(Instant::now() - Duration::from_secs(2_000) + Duration::from_millis(52_900));
        assert_eq!(pc.key_command(&seg("C'est bon.", 48_000, 49_000, 5_000)), None);
        let r = pc.key_command(&seg("Alpha", 51_000, 52_600, 2_000));
        assert!(matches!(r, Some(Err(EnterRefusal::PauseAfter { .. }))), "{r:?}");
        // enter_accept_soit ne concerne que « Soit valide » : « Alefa » reste accepté.
        let off = CommandSettings { enter_accept_soit: false, ..Default::default() };
        let mut pc = PasteCtx::new(&off, Arc::new(AtomicBool::new(true)));
        pc.onset = || None;
        assert_eq!(pc.key_command(&seg("Alefa", 60_000, 60_600, 5_000)), Some(Ok(Command::Enter)));
    }

    #[test]
    fn destination_selon_l_ecran_actif() {
        assert_eq!(route(&ActiveScreen::Local, None), Route::Local);
        assert_eq!(route(&ActiveScreen::Remote("ubuntu-2823a28e".into()), None), Route::CopyOnly("ubuntu-2823a28e".into()));
        let hub = RelayHub::new(&[], None);
        assert_eq!(route(&ActiveScreen::Remote("ubuntu-2823a28e".into()), Some(&hub)), Route::CopyOnly("ubuntu-2823a28e".into()));
        let s = sooavoice_proto::Secret::generate().unwrap();
        let hub = RelayHub::new(
            &[RelaySettings { screen: "ubuntu-2823a28e".into(), host: "127.0.0.1".into(), port: 47310, key: relay::protect(&s).unwrap(), ..Default::default() }],
            None,
        );
        assert_eq!(route(&ActiveScreen::Remote("ubuntu-2823a28e".into()), Some(&hub)), Route::Relay("ubuntu-2823a28e".into()));
        // Autre écran (portable Windows non appairé), ou écran non identifié : jamais le relais d'Ubuntu.
        assert_eq!(route(&ActiveScreen::Remote("laptop1-42e20686".into()), Some(&hub)), Route::CopyOnly("laptop1-42e20686".into()));
        assert_eq!(route(&ActiveScreen::Remote(win::commun::UNKNOWN_REMOTE.into()), Some(&hub)), Route::CopyOnly(win::commun::UNKNOWN_REMOTE.into()));
        assert_eq!(route(&ActiveScreen::Local, Some(&hub)), Route::Local);
    }

    /// Phrase pour l'écran distant avec relais (en mémoire) : envoyée au relais, rien tapé ici,
    /// historique « → écran … : envoyé au relais », pas de bulle.
    #[test]
    fn phrase_distante_envoyee_au_relais() {
        use sooavoice_proto::{Handler, Outcome, PeerInfo, Request, Secret};
        struct Fake(Secret, Mutex<Vec<Request>>);
        impl Handler for Fake {
            fn secrets(&self) -> Vec<Secret> {
                vec![self.0.clone()]
            }
            fn info(&self) -> PeerInfo {
                PeerInfo::default()
            }
            fn handle(&self, r: &Request) -> (Outcome, String) {
                self.1.lock().unwrap().push(r.clone());
                (Outcome::Typed, String::new())
            }
        }
        let s = Secret::generate().unwrap();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let fake = Arc::new(Fake(s.clone(), Mutex::new(Vec::new())));
        let h: Arc<dyn Handler> = fake.clone();
        std::thread::spawn(move || sooavoice_proto::net::serve(l, h));
        let hub = RelayHub::new(
            &[RelaySettings { screen: "ubuntu-2823a28e".into(), host: addr.to_string(), port: addr.port(), key: relay::protect(&s).unwrap(), ..Default::default() }],
            None,
        );
        let dir = std::env::temp_dir().join(format!("sooavoice-test-remote-{}", std::process::id()));
        let history = Arc::new(History::open(&dir, 30).unwrap());
        let (tx, rx) = unbounded();
        let ctx = OutputCtx {
            pilot: None,
            injection: InjectionSettings::default(),
            history: Some(history.clone()),
            vocab: SharedVocab::default(),
            log_text: false,
            events: EventSink::detached(tx),
            only_into: None,
            paste: None,
            relays: Some(hub),
            remote_copy: Mutex::new(None),
            clean: None,
            correct: None,
        };
        let mut last = None;
        deliver_remote(&transcript("Bonjour.", false), &ctx, "ubuntu-2823a28e", synergy::Source::DeskWindow, &mut last);
        deliver_remote(&transcript("Suite de la phrase", false), &ctx, "ubuntu-2823a28e", synergy::Source::DeskWindow, &mut last);
        let seen = fake.1.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        assert!(matches!(&seen[1], Request::Text { text, joined: Some(j), .. } if text == "Suite de la phrase" && j == " Suite de la phrase"), "{seen:?}");
        assert!(rx.try_iter().next().is_none(), "aucune bulle quand le relais a tapé");
        let h = history.recent(10).unwrap();
        assert_eq!(h.len(), 2);
        assert!(h.iter().all(|e| e.delivered && e.dest.as_deref() == Some("→ écran ubuntu-2823a28e : envoyé au relais (tapé)")), "{h:?}");
        std::fs::remove_dir_all(dir).ok();
    }

    /// Mode pilote : une phrase marquée pilote n'est JAMAIS tapée (même sans pilote) ; pendant une
    /// tâche du pilote, une phrase de dictée n'est pas tapée non plus (historique « non tapée »).
    #[cfg(windows)]
    #[test]
    fn phrase_pilote_jamais_tapee() {
        use crate::pilot::{Desktop, PilotEnv, PilotHandle, fake_command};
        use crate::pilot::quick::QuickCommand;
        struct NoDesk(Arc<Mutex<Vec<String>>>);
        impl Desktop for NoDesk {
            fn quick(&mut self, c: &QuickCommand) -> Result<crate::pilot::quick::Effet, String> {
                self.0.lock().unwrap().push(c.describe());
                Ok(crate::pilot::quick::Effet::default())
            }
            fn escape_twice(&mut self) {}
        }
        let dir = std::env::temp_dir().join(format!("sooavoice-test-pilote-{}", std::process::id()));
        let history = Arc::new(History::open(&dir, 30).unwrap());
        let (tx, rx) = unbounded();
        let mk = |pilot: Option<PilotHandle>, tx: Sender<AppEvent>| OutputCtx {
            pilot,
            injection: InjectionSettings::default(),
            history: Some(history.clone()),
            vocab: SharedVocab::default(),
            log_text: false,
            events: EventSink::detached(tx),
            // Garde-fou du test : aucune fenêtre ne correspond, rien ne peut être tapé.
            only_into: Some(-1),
            paste: None,
            relays: None,
            remote_copy: Mutex::new(None),
            clean: None,
            correct: None,
        };
        // Identifiants hors de portée de `discard_all_pending` (appelé par d'autres tests en parallèle).
        let seg = |text: &str, id: u64, pilot: bool| Transcript { segment_id: u64::MAX / 2 + id, pilot, ..transcript(text, false) };
        let t = seg("Onglet suivant.", 1, true);
        let mut last = None;
        // Sans pilote : ignorée, rien dans l'historique, aucune bulle.
        assert_eq!(deliver(&t, &mk(None, tx.clone()), &mut last), "");
        assert!(rx.try_iter().next().is_none());
        assert!(history.recent(10).unwrap().is_empty());
        // Avec le pilote : ordre simple exécuté par lui.
        let done = Arc::new(Mutex::new(Vec::new()));
        let (ptx, prx) = unbounded();
        let s = PilotSettings { command: fake_command(), check_model: false, stop_grace_s: 1, cerveau: PilotBrain::Freefall, ..Default::default() };
        let env = PilotEnv { desktop: Box::new(NoDesk(done.clone())), record: None, work_dir: dir.join("pilote"), status_file: None, freefall_config: None, log_text: false, kb: None };
        let pilot = PilotHandle::spawn(s, env, EventSink::detached(ptx)).unwrap();
        pilot.set_active(true);
        let ctx = mk(Some(pilot.clone()), tx.clone());
        assert_eq!(deliver(&t, &ctx, &mut last), "");
        let wait = |f: &dyn Fn(&AppEvent) -> bool| {
            let end = Instant::now() + Duration::from_secs(20);
            while Instant::now() < end {
                if let Ok(e) = prx.recv_timeout(Duration::from_millis(100))
                    && f(&e)
                {
                    return;
                }
            }
            panic!("événement du pilote attendu");
        };
        wait(&|e| matches!(e, AppEvent::Pilot(PilotEvent::Handled { .. })));
        assert_eq!(*done.lock().unwrap(), vec!["Ctrl+Tab".to_string()]);
        // Tâche lente en cours : la dictée n'est pas tapée.
        deliver(&seg("Fais une tâche lente", 2, true), &ctx, &mut last);
        wait(&|e| matches!(e, AppEvent::Pilot(PilotEvent::Phase(PilotPhase::Task))));
        assert!(pilot.task_active());
        assert_eq!(deliver(&seg("Bonjour à tous.", 3, false), &ctx, &mut last), "");
        let h = history.recent(10).unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].dest.as_deref(), Some("→ non tapée (tâche du pilote en cours)"));
        assert!(!h[0].delivered);
        assert!(rx.try_iter().any(|e| matches!(e, AppEvent::Notify { .. })));
        // Dictée en malgache : « Eny », « Tsia » y sont des mots ordinaires, jamais transmis au
        // pilote ; non tapés non plus, la tâche continue.
        let mg = |text: &str, id: u64| Transcript { malagasy: true, ..seg(text, id, false) };
        assert_eq!(deliver(&mg("Eny.", 5), &ctx, &mut last), "");
        assert_eq!(deliver(&mg("Tsia.", 6), &ctx, &mut last), "");
        assert!(pilot.task_active());
        assert_eq!(history.recent(10).unwrap().len(), 3, "phrases malgaches « non tapées »");
        // « Ajanony » dit seul pendant la tâche, en dictée malgache comme en français : transmis
        // au pilote (arrêt), pas tapé.
        assert_eq!(deliver(&mg("Ajanony.", 4), &ctx, &mut last), "");
        wait(&|e| matches!(e, AppEvent::Pilot(PilotEvent::TaskEnded { .. })));
        assert!(!pilot.task_active());
        assert_eq!(history.recent(10).unwrap().len(), 3, "le mot de contrôle n'est pas « non tapé »");
        // Accord vocal en attente : « Tsia. » dicté en malgache n'y répond pas (mot ordinaire,
        // jamais un refus ; « Eny » non plus, et un oui sans la touche serait ignoré de toute
        // façon) ; en français, « Non. » le refuse.
        let d = crate::pilot::AccordDemande { categorie: "envoi".into(), question: "Envoyer ?".into(), resume: "envoi".into(), retenir: vec![], fichier: None, delai: Duration::from_secs(20) };
        pilot.set_voix_possible(true);
        let (_id, verdict) = pilot.accord(d);
        let end = Instant::now() + Duration::from_secs(10);
        while !pilot.accord_ouvert() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(pilot.accord_ouvert());
        std::thread::sleep(Duration::from_millis(50));
        let apres = |t: Transcript| Transcript { speech_end_at: Instant::now() + Duration::from_secs(1), audio_ms: 100, ..t };
        deliver(&apres(mg("Tsia.", 7)), &ctx, &mut last);
        assert!(verdict.recv_timeout(Duration::from_millis(500)).is_err(), "« Tsia » malgache pris pour une réponse");
        assert!(pilot.accord_ouvert());
        assert_eq!(deliver(&apres(seg("Non.", 8, false)), &ctx, &mut last), "");
        let v = verdict.recv_timeout(Duration::from_secs(10)).expect("verdict attendu");
        // Motif « non » : le refus vient bien de la phrase, pas du délai de l'accord « muet ».
        assert!(!v.accorde && v.motif == "non", "{v:?}");
        pilot.shutdown();
        assert!(!pilot.task_active());
        std::fs::remove_dir_all(dir).ok();
    }

    /// Mode malgache (segments transcrits par le modèle malgache) : « Colle », « Efface », « Efface
    /// tout », « Envoie » ; les mots malgaches et les anciennes commandes y sont du texte. Mêmes
    /// règles (coupes forcées, cases du menu) ; le français ne change pas.
    #[test]
    fn mode_malgache_commandes_francaises() {
        let mg = |text: &str, forced: bool| Transcript { malagasy: true, ..transcript(text, forced) };
        let on = Arc::new(AtomicBool::new(true));
        let pc = PasteCtx::new(&legacy(), on.clone());
        assert_eq!(pc.command(&mg("Kaola.", false)), Some(Command::Paste));
        for t in ["Apetaho.", "Alefa.", "Alpha.", "Sooa colle.", "Sooa valide.", "Kala."] {
            assert_eq!(pc.command(&mg(t, false)), None, "{t:?}");
        }
        assert_eq!(pc.command(&mg("Aovoa.", false)), Some(Command::Enter));
        assert_eq!(pc.command(&mg("Tena lava be ity fehezanteny ity", true)), None);
        assert_eq!(pc.command(&mg("Kaola.", false)), None, "suite d'un segment coupé de force");
        assert_eq!(pc.command(&mg("Kaola.", false)), Some(Command::Paste));
        on.store(false, Ordering::Relaxed);
        assert_eq!(pc.command(&mg("Kaola.", false)), None, "désactivée dans le menu");
        let pc = PasteCtx::new(&CommandSettings::default(), Arc::new(AtomicBool::new(true)));
        assert_eq!(pc.command(&transcript("Kaola.", false)), None);
        assert_eq!(pc.command(&transcript("Apetaho.", false)), Some(Command::Paste));
        let cc = CleanCtx::for_tests(&CommandSettings::default());
        assert_eq!(cc.command(&mg("Efasa.", false)), Some(Command::Clean { words: 5 }));
        assert_eq!(cc.command(&mg("Efa stoa.", false)), Some(Command::CleanAll));
        assert_eq!(cc.command(&mg("Fafao.", false)), None);
        assert_eq!(cc.command(&mg("Fafao daholo.", false)), None);
        assert_eq!(cc.command(&transcript("Fafao.", false)), Some(Command::Clean { words: 5 }));
        assert_eq!(cc.command(&transcript("Efasa.", false)), None);
        cc.all_enabled.store(false, Ordering::Relaxed);
        assert_eq!(cc.command(&mg("Efa stoa.", false)), None, "désactivée dans le menu");
    }

    /// Commande seulement si prononcée seule : pas dans un segment coupé de force, ni juste après
    /// (le segment continue alors une phrase) ; pas si désactivée dans le menu.
    #[test]
    fn sooa_colle_seulement_apres_une_pause() {
        let on = Arc::new(AtomicBool::new(true));
        let pc = PasteCtx::new(&legacy(), on.clone());
        assert_eq!(pc.command(&transcript("Sooa colle.", false)), Some(Command::Paste));
        assert_eq!(pc.command(&transcript("Je dicte une très longue phrase sans pause", true)), None);
        assert_eq!(pc.command(&transcript("Sooa colle.", false)), None, "suite d'un segment coupé de force");
        assert_eq!(pc.command(&transcript("Sooa colle.", false)), Some(Command::Paste));
        assert_eq!(pc.command(&transcript("Sooa colle", true)), None);
        assert_eq!(pc.command(&transcript("Ça colle.", false)), None);
        on.store(false, Ordering::Relaxed);
        assert_eq!(pc.command(&transcript("Sooa colle.", false)), None, "désactivée dans le menu");
        // Variantes de la configuration.
        let s = CommandSettings { paste_variants: vec!["Sois colle".into()], ..legacy() };
        let pc = PasteCtx::new(&s, Arc::new(AtomicBool::new(true)));
        assert_eq!(pc.command(&transcript("Sois, colle !", false)), Some(Command::Paste));
        // « Sooa valide » : même mécanique, case du menu séparée.
        let enter = Arc::new(AtomicBool::new(true));
        let pc = PasteCtx::new(&legacy(), Arc::new(AtomicBool::new(true))).with_enter(enter.clone());
        assert_eq!(pc.command(&transcript("Sooa valide.", false)), Some(Command::Enter));
        assert_eq!(pc.command(&transcript("Soit valide.", false)), Some(Command::Enter));
        assert_eq!(pc.command(&transcript("Soit col.", false)), Some(Command::Paste));
        assert_eq!(pc.command(&transcript("Je valide.", false)), None);
        assert_eq!(pc.command(&transcript("Une phrase coupée de force", true)), None);
        assert_eq!(pc.command(&transcript("Sooa valide.", false)), None, "suite d'un segment coupé de force");
        enter.store(false, Ordering::Relaxed);
        assert_eq!(pc.command(&transcript("Sooa valide.", false)), None, "désactivée dans le menu");
        assert_eq!(pc.command(&transcript("Sooa colle.", false)), Some(Command::Paste));
    }

    /// Garde-fous de « Sooa valide » vus du thread de sortie : horodatages des segments, phrase
    /// précédente, silence après (détection de voix simulée).
    #[test]
    fn sooa_valide_garde_fous_des_pauses() {
        let base = Instant::now() - Duration::from_secs(1_000);
        let at = |ms: u64| base + Duration::from_millis(ms);
        // Segment parlé de `start` à `end` (ms depuis `base`), pause avant mesurée par la VAD.
        let seg = |text: &str, start: u64, end: u64, pause: u32| Transcript {
            speech_start_at: at(start),
            pause_before_ms: pause,
            speech_end_at: at(end),
            ..transcript(text, false)
        };
        let mut pc = PasteCtx::new(&legacy(), Arc::new(AtomicBool::new(true)));
        pc.onset = || None;
        // « il faut que ce » + 0,4 s + « soit valide » : refusé, jamais tapé.
        assert_eq!(pc.key_command(&seg("il faut que ce", 0, 1_000, 5_000)), None);
        assert!(matches!(pc.key_command(&seg("soit valide", 1_400, 2_000, 400)), Some(Err(EnterRefusal::Unfinished { .. }))));
        // « il faut que ce » + 1,5 s + « soit valide » : mot de liaison.
        assert_eq!(pc.key_command(&seg("il faut que ce", 10_000, 11_000, 5_000)), None);
        assert!(matches!(pc.key_command(&seg("soit valide", 12_500, 13_000, 1_500)), Some(Err(EnterRefusal::LinkingWord { .. }))));
        // « C'est bon. » + 1,5 s + « soit valide » : Entrée.
        assert_eq!(pc.key_command(&seg("C'est bon.", 20_000, 21_000, 5_000)), None);
        assert_eq!(pc.key_command(&seg("soit valide", 22_500, 23_000, 1_500)), Some(Ok(Command::Enter)));
        // « Sooa valide » 0,5 s après une phrase complète : refusé.
        assert_eq!(pc.key_command(&seg("C'est bon.", 30_000, 31_000, 5_000)), None);
        assert!(matches!(pc.key_command(&seg("Sooa valide.", 31_500, 32_000, 500)), Some(Err(EnterRefusal::PauseBefore { .. }))));
        // « Soit valide » suivi d'une reprise de parole 0,3 s après : refusé.
        pc.onset = || Some(Instant::now() - Duration::from_secs(1_000) + Duration::from_millis(43_300));
        assert_eq!(pc.key_command(&seg("C'est bon.", 40_000, 41_000, 5_000)), None);
        let r = pc.key_command(&seg("soit valide", 42_500, 43_000, 1_500));
        assert!(matches!(r, Some(Err(EnterRefusal::PauseAfter { .. }))), "{r:?}");
        // « Sooa valide » en début d'écoute (aucune phrase précédente) : Entrée.
        let pc = PasteCtx::new(&legacy(), Arc::new(AtomicBool::new(true)));
        assert_eq!(pc.key_command(&seg("Sooa valide.", 50_000, 51_000, 200)), Some(Ok(Command::Enter)));
        // enter_accept_soit = false : « Soit valide » n'est pas une commande (tapé comme du texte).
        let off = CommandSettings { enter_accept_soit: false, ..legacy() };
        let mut pc = PasteCtx::new(&off, Arc::new(AtomicBool::new(true)));
        pc.onset = || None;
        assert_eq!(pc.key_command(&seg("soit valide", 60_000, 61_000, 5_000)), None);
        assert_eq!(pc.key_command(&seg("Sooa valide", 70_000, 71_000, 5_000)), Some(Ok(Command::Enter)));
    }

    /// « Apetaho » réel : Ctrl+V envoyé dans une zone de texte créée par le test, qui doit
    /// recevoir le contenu du presse-papiers ; le presse-papiers ne doit pas être modifié par la
    /// commande. Celui de l'utilisateur est sauvegardé avant et restauré à la fin, quoi qu'il
    /// arrive ; le test ne fait RIEN si la sauvegarde est incomplète (image, format exotique), si le
    /// curseur Synergy est sur une autre machine (le Ctrl+V partirait là-bas) ou si Windows refuse
    /// le premier plan. scripts/test-interactive.ps1 -Filter app::tests::sooa_colle -IncludeIgnored
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn sooa_colle_reel() {
        use crate::win::clipboard;
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::*;
        use windows::core::w;
        if crate::win::in_service_session() {
            eprintln!("session 0 : pas de bureau d'entrée, test ignoré");
            return;
        }
        let det = synergy::active_screen();
        eprintln!("écran actif : {:?} ({})", det.screen, det.source.label());
        if det.screen.is_remote() {
            eprintln!("curseur Synergy sur une autre machine : rien n'est envoyé");
            return;
        }
        let saved = match clipboard::backup() {
            Ok(b) if !b.is_partial() => b,
            Ok(_) => {
                eprintln!("presse-papiers non sauvegardable entièrement (image ?) : test non lancé, rien n'est touché");
                return;
            }
            Err(e) => {
                eprintln!("presse-papiers illisible ({e:#}) : test non lancé");
                return;
            }
        };
        struct Rendre(Option<clipboard::ClipboardBackup>);
        impl Drop for Rendre {
            fn drop(&mut self) {
                if let Some(b) = self.0.take() {
                    match clipboard::restore(b, None) {
                        Ok(_) => eprintln!("presse-papiers de l'utilisateur restauré"),
                        Err(e) => eprintln!("RESTAURATION DU PRESSE-PAPIERS ÉCHOUÉE : {e:#}"),
                    }
                }
            }
        }
        let _rendre = Rendre(Some(saved));
        let contenu = "Contenu du presse-papiers : Sooatek à Nosy Be ✓";
        let seq = clipboard::set_text_private(contenu).unwrap();

        // SAFETY : fenêtre créée et détruite par ce test, messages pompés sur ce thread.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST, w!("EDIT"), w!(""),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE | WINDOW_STYLE(0x0004 /* ES_MULTILINE */),
                0, 0, 400, 200, None, None, None, None,
            )
            .unwrap();
            let _ = SetForegroundWindow(hwnd);
            let ours = || foreground::foreground_window().map(|f| f.hwnd) == Some(hwnd.0 as isize);
            if !ours() {
                use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
                let fg_tid = GetWindowThreadProcessId(GetForegroundWindow(), None);
                let me = GetCurrentThreadId();
                let _ = AttachThreadInput(me, fg_tid, true);
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
                let _ = AttachThreadInput(me, fg_tid, false);
            }
            if !ours() {
                let _ = DestroyWindow(hwnd);
                eprintln!("Windows a refusé le premier plan à la fenêtre de test : rien n'est envoyé");
                return;
            }
            let pump = || {
                let t = Instant::now();
                let mut msg = MSG::default();
                while t.elapsed() < Duration::from_millis(400) {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            let read = || {
                let mut buf = vec![0u16; 1024];
                let n = SendMessageW(hwnd, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0;
                String::from_utf16_lossy(&buf[..n as usize])
            };
            let (tx, rx) = unbounded();
            let ctx = OutputCtx {
                pilot: None,
                injection: InjectionSettings::default(),
                history: None,
                vocab: SharedVocab::default(),
                log_text: false,
                events: EventSink::detached(tx),
                only_into: Some(hwnd.0 as isize),
                paste: Some(Arc::new(PasteCtx::new(&CommandSettings::default(), Arc::new(AtomicBool::new(true))))),
                relays: None,
                remote_copy: Mutex::new(None),
                clean: None,
                correct: None,
            };
            let now = Instant::now();
            let tr = |text: &str, id: u64| Transcript {
                segment_id: id,
                origin: AudioOrigin::Microphone,
                text: text.into(),
                raw_text: text.into(),
                speech_start_at: spaced_start(),
                pause_before_ms: 10_000,
                speech_end_at: spaced_end(),
                detected_at: now,
                transcribed_at: now,
                audio_ms: 900,
                inference_ms: 50,
                backend: BackendKind::Gpu,
                forced_cut: false,
                meeting: false,
                pilot: false,
                ptt: false,
                malagasy: false,
            };
            let mut last = None;
            let sent = deliver(&tr("Apetaho.", 1), &ctx, &mut last);
            pump();
            let got = read();
            let seq_after = clipboard::sequence_number();
            let clip_after = clipboard::get_text().ok().flatten();
            let notes: Vec<String> = rx.try_iter().map(|e| format!("{e:?}")).collect();
            let _ = DestroyWindow(hwnd);
            eprintln!("collé : {got:?} ; bulles : {notes:?}");
            assert_eq!(sent, "", "la commande ne doit rien taper");
            assert!(notes.is_empty(), "échec signalé : {notes:?}");
            assert_eq!(got, contenu, "la zone de texte doit contenir le presse-papiers");
            assert_eq!(seq_after, seq, "la commande ne doit pas écrire dans le presse-papiers");
            assert_eq!(clip_after.as_deref(), Some(contenu));
        }
    }

    /// « Alefa » réel : une phrase dictée, « Alefa. » (Entrée réelle), « Fafao. »
    /// (qui ne doit RIEN effacer d'avant la ligne validée), puis une autre phrase, dans une zone de
    /// texte multiligne créée par le test (< 1 s à l'écran). Rien n'est envoyé si le curseur
    /// Synergy est sur une autre machine ou si Windows refuse le premier plan.
    /// scripts/test-interactive.ps1 -Filter app::tests::sooa_valide_reel -IncludeIgnored
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn sooa_valide_reel() {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::*;
        use windows::core::w;
        if crate::win::in_service_session() {
            eprintln!("session 0 : pas de bureau d'entrée, test ignoré");
            return;
        }
        if synergy::active_screen().screen.is_remote() {
            eprintln!("curseur Synergy sur une autre machine : rien n'est envoyé");
            return;
        }
        // SAFETY : fenêtre créée et détruite par ce test, messages pompés sur ce thread.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST, w!("EDIT"), w!(""),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE | WINDOW_STYLE(0x0004 /* ES_MULTILINE */ | 0x1000 /* ES_WANTRETURN */),
                0, 0, 400, 200, None, None, None, None,
            )
            .unwrap();
            let _ = SetForegroundWindow(hwnd);
            let ours = || foreground::foreground_window().map(|f| f.hwnd) == Some(hwnd.0 as isize);
            if !ours() {
                use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
                let fg_tid = GetWindowThreadProcessId(GetForegroundWindow(), None);
                let me = GetCurrentThreadId();
                let _ = AttachThreadInput(me, fg_tid, true);
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
                let _ = AttachThreadInput(me, fg_tid, false);
            }
            if !ours() {
                let _ = DestroyWindow(hwnd);
                eprintln!("Windows a refusé le premier plan à la fenêtre de test : rien n'est envoyé");
                return;
            }
            let pump = || {
                let t = Instant::now();
                let mut msg = MSG::default();
                while t.elapsed() < Duration::from_millis(300) {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            let read = || {
                let mut buf = vec![0u16; 1024];
                let n = SendMessageW(hwnd, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0;
                String::from_utf16_lossy(&buf[..n as usize])
            };
            let (tx, rx) = unbounded();
            let s = CommandSettings::default();
            let ctx = OutputCtx {
                pilot: None,
                injection: InjectionSettings::default(),
                history: None,
                vocab: SharedVocab::default(),
                log_text: false,
                events: EventSink::detached(tx),
                only_into: Some(hwnd.0 as isize),
                paste: Some(Arc::new(PasteCtx::new(&s, Arc::new(AtomicBool::new(true))))),
                relays: None,
                remote_copy: Mutex::new(None),
                clean: Some(Arc::new(CleanCtx::for_tests(&s))),
                correct: None,
            };
            let now = Instant::now();
            let tr = |text: &str, id: u64| Transcript {
                segment_id: id,
                origin: AudioOrigin::Microphone,
                text: text.into(),
                raw_text: text.into(),
                speech_start_at: spaced_start(),
                pause_before_ms: 10_000,
                speech_end_at: spaced_end(),
                detected_at: now,
                transcribed_at: now,
                audio_ms: 900,
                inference_ms: 50,
                backend: BackendKind::Gpu,
                forced_cut: false,
                meeting: false,
                pilot: false,
                ptt: false,
                malagasy: false,
            };
            let mut last = None;
            let mut sent = Vec::new();
            for (i, t) in ["Première ligne.", "Alefa.", "Fafao.", "Deuxième ligne."].iter().enumerate() {
                sent.push(deliver(&tr(t, i as u64 + 1), &ctx, &mut last));
                pump();
            }
            let got = read();
            let notes: Vec<String> = rx.try_iter().map(|e| format!("{e:?}")).collect();
            let _ = DestroyWindow(hwnd);
            eprintln!("zone de texte : {got:?} ; envoyé : {sent:?} ; bulles : {notes:?}");
            assert_eq!(sent[1], "", "« Alefa » ne tape aucun texte");
            assert_eq!(got, "Première ligne.\r\nDeuxième ligne.", "Entrée réelle, rien d'effacé avant la ligne validée");
            assert!(notes.iter().all(|n| !n.contains("Alefa")), "échec signalé : {notes:?}");
        }
    }

    /// « Sooaclean » : seulement prononcé seul, et seulement si activé ; nombre de mots du menu.
    #[test]
    fn sooaclean_reconnaissance_et_activation() {
        let s = legacy();
        let cc = CleanCtx::for_tests(&s);
        assert_eq!(cc.command(&transcript("Sooa clean.", false)), Some(Command::Clean { words: 5 }));
        assert_eq!(cc.command(&transcript("Sooa clean full.", false)), Some(Command::CleanAll));
        assert_eq!(cc.command(&transcript("Le code est clean.", false)), None);
        assert_eq!(cc.command(&transcript("Une très longue phrase sans pause", true)), None);
        assert_eq!(cc.command(&transcript("Sooa clean.", false)), None, "suite d'un segment coupé de force");
        assert_eq!(cc.command(&transcript("Sooa clean", true)), None);
        assert_eq!(cc.command(&transcript("Sooa clean.", false)), None);
        assert_eq!(cc.command(&transcript("Sooa clean.", false)), Some(Command::Clean { words: 5 }));
        cc.words.store(4, Ordering::Relaxed);
        assert_eq!(cc.command(&transcript("Swa clean.", false)), Some(Command::Clean { words: 4 }));
        cc.enabled.store(false, Ordering::Relaxed);
        assert_eq!(cc.command(&transcript("Sooa clean.", false)), None, "désactivée dans le menu");
        assert_eq!(cc.command(&transcript("Sooa clean full.", false)), Some(Command::CleanAll));
        cc.all_enabled.store(false, Ordering::Relaxed);
        assert_eq!(cc.command(&transcript("Sooa clean full.", false)), None);
        // Variantes de la configuration.
        let s = CommandSettings { clean_variants: vec!["Sois clean".into()], ..legacy() };
        assert_eq!(CleanCtx::for_tests(&s).command(&transcript("Sois, clean !", false)), Some(Command::Clean { words: 5 }));
    }

    /// Le tampon ne garde que ce qui a été entièrement tapé, sans saisie de l'utilisateur pendant.
    #[test]
    fn sooaclean_tampon_apres_livraison() {
        let cc = CleanCtx::for_tests(&CommandSettings::default());
        let ctx = cc.context(5, 6);
        cc.after_delivery("Bonjour.", true, ctx, None, false);
        assert_eq!(cc.buffer().text_in(&ctx), Some("Bonjour."));
        cc.after_delivery(" Encore.", false, ctx, None, false);
        assert_eq!(cc.buffer().text_in(&ctx), None, "phrase non tapée : position incertaine");
        cc.after_delivery("Bonjour.", true, ctx, None, false);
        cc.reset();
        assert_eq!(cc.buffer().text_in(&ctx), None);
        // Nouvelle mise en route de l'écoute : plus rien d'effaçable.
        cc.after_delivery("Bonjour.", true, ctx, None, false);
        cc.epoch.fetch_add(1, Ordering::Relaxed);
        assert_eq!(cc.buffer().text_in(&cc.context(5, 6)), None);
    }

    /// « Sooaclean » réel, dans une zone de texte créée par le test et qui contient déjà du texte
    /// « de l'utilisateur » : deux phrases dictées (la seconde, longue, COLLÉE par le
    /// presse-papiers), « Sooaclean » deux fois, puis « Sooaclean full » : il doit rester
    /// exactement le texte de l'utilisateur ; un dernier « Sooaclean » n'efface rien (bulle).
    /// Presse-papiers de l'utilisateur sauvegardé avant et restauré à la fin ; rien n'est fait s'il
    /// n'est pas sauvegardable entièrement, si le curseur Synergy est ailleurs ou si Windows refuse
    /// le premier plan. Un clic ou une frappe de l'utilisateur pendant le test le fait échouer
    /// (c'est voulu : le contexte est perdu).
    /// scripts/test-interactive.ps1 -Filter app::tests::sooaclean_reel -IncludeIgnored
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn sooaclean_reel() {
        use crate::win::clipboard;
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::*;
        use windows::core::w;
        if crate::win::in_service_session() {
            eprintln!("session 0 : pas de bureau d'entrée, test ignoré");
            return;
        }
        if synergy::active_screen().screen.is_remote() {
            eprintln!("curseur Synergy sur une autre machine : rien n'est envoyé");
            return;
        }
        let saved = match clipboard::backup() {
            Ok(b) if !b.is_partial() => b,
            Ok(_) => {
                eprintln!("presse-papiers non sauvegardable entièrement (image ?) : test non lancé, rien n'est touché");
                return;
            }
            Err(e) => {
                eprintln!("presse-papiers illisible ({e:#}) : test non lancé");
                return;
            }
        };
        struct Rendre(Option<clipboard::ClipboardBackup>);
        impl Drop for Rendre {
            fn drop(&mut self) {
                if let Some(b) = self.0.take() {
                    match clipboard::restore(b, None) {
                        Ok(_) => eprintln!("presse-papiers de l'utilisateur restauré"),
                        Err(e) => eprintln!("RESTAURATION DU PRESSE-PAPIERS ÉCHOUÉE : {e:#}"),
                    }
                }
            }
        }
        let _rendre = Rendre(Some(saved));
        userinput::start();
        let t0 = Instant::now();
        while !userinput::active() && t0.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(userinput::active(), "crochets clavier/souris non posés");

        // SAFETY : fenêtre créée et détruite par ce test, messages pompés sur ce thread.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST, w!("EDIT"), w!(""),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE | WINDOW_STYLE(0x0004 /* ES_MULTILINE */),
                0, 0, 700, 240, None, None, None, None,
            )
            .unwrap();
            let _ = SetForegroundWindow(hwnd);
            let ours = || foreground::foreground_window().map(|f| f.hwnd) == Some(hwnd.0 as isize);
            if !ours() {
                use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
                let fg_tid = GetWindowThreadProcessId(GetForegroundWindow(), None);
                let me = GetCurrentThreadId();
                let _ = AttachThreadInput(me, fg_tid, true);
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
                let _ = AttachThreadInput(me, fg_tid, false);
            }
            if !ours() {
                let _ = DestroyWindow(hwnd);
                eprintln!("Windows a refusé le premier plan à la fenêtre de test : rien n'est envoyé");
                return;
            }
            let pump = |d: Duration| {
                let t = Instant::now();
                let mut msg = MSG::default();
                while t.elapsed() < d {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            let read = || {
                let mut buf = vec![0u16; 4096];
                let n = SendMessageW(hwnd, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0;
                String::from_utf16_lossy(&buf[..n as usize])
            };
            // Texte « de l'utilisateur », curseur à la fin (EM_SETSEL).
            let user = "Texte de l'utilisateur à garder.";
            let _ = SendMessageW(hwnd, WM_SETTEXT, None, Some(LPARAM(w!("Texte de l'utilisateur à garder.").as_ptr() as isize)));
            let len = user.encode_utf16().count();
            let _ = SendMessageW(hwnd, 0x00B1 /* EM_SETSEL */, Some(WPARAM(len)), Some(LPARAM(len as isize)));
            pump(Duration::from_millis(100));

            let (tx, rx) = unbounded();
            let mut injection = InjectionSettings::default();
            injection.mode = InjectMode::Auto;
            injection.paste_threshold_chars = 60;
            let ctx = OutputCtx {
                pilot: None,
                injection,
                history: None,
                vocab: SharedVocab::default(),
                log_text: false,
                events: EventSink::detached(tx),
                only_into: Some(hwnd.0 as isize),
                paste: Some(Arc::new(PasteCtx::new(&CommandSettings::default(), Arc::new(AtomicBool::new(true))))),
                relays: None,
                remote_copy: Mutex::new(None),
                clean: Some(Arc::new(CleanCtx::for_tests(&CommandSettings::default()))),
                correct: None,
            };
            let now = Instant::now();
            let tr = |text: &str, id: u64| Transcript {
                segment_id: id,
                origin: AudioOrigin::Microphone,
                text: text.into(),
                raw_text: text.into(),
                speech_start_at: spaced_start(),
                pause_before_ms: 10_000,
                speech_end_at: spaced_end(),
                detected_at: now,
                transcribed_at: now,
                audio_ms: 900,
                inference_ms: 50,
                backend: BackendKind::Gpu,
                forced_cut: false,
                meeting: false,
                pilot: false,
                ptt: false,
                malagasy: false,
            };
            // Livraison sur un autre thread pendant que celui-ci pompe les messages (le collage attend
            // que la zone de texte lise le presse-papiers).
            let mut last: Option<LastInjection> = None;
            let mut say = |text: &str, id: u64| -> (String, String) {
                let sent = std::thread::scope(|sc| {
                    let h = sc.spawn(|| deliver(&tr(text, id), &ctx, &mut last));
                    while !h.is_finished() {
                        pump(Duration::from_millis(20));
                    }
                    h.join().unwrap()
                });
                pump(Duration::from_millis(300));
                let got = read();
                eprintln!("{text:?} → envoyé {sent:?} → fenêtre {got:?}");
                (sent, got)
            };
            let p1 = "Bonjour à tous, voici une première phrase.";
            let p2 = "Et voici une seconde phrase nettement plus longue, collée par le presse-papiers 😀 !";
            let (_, a) = say(p1, 1);
            let (_, b) = say(p2, 2);
            let (s3, c) = say("Fafao.", 3);
            let (s4, d) = say("Fafaou.", 4);
            let (s5, e) = say("Fafao daholo.", 5);
            let notes_before: Vec<String> = rx.try_iter().map(|e| format!("{e:?}")).collect();
            let (_, f) = say("Fafao.", 6);
            let notes_after: Vec<String> = rx.try_iter().map(|e| format!("{e:?}")).collect();
            let still_ours = ours();
            let _ = DestroyWindow(hwnd);
            assert!(still_ours, "premier plan perdu pendant le test");
            assert_eq!(a, format!("{user}{p1}"));
            assert_eq!(b, format!("{user}{p1} {p2}"));
            assert_eq!((s3.as_str(), s4.as_str(), s5.as_str()), ("", "", ""), "les commandes ne tapent rien");
            assert_eq!(c, format!("{user}{p1} Et voici une seconde phrase nettement plus longue,"));
            assert_eq!(d, format!("{user}{p1} Et voici une"));
            assert_eq!(e, user, "« Fafao daholo » doit laisser exactement le texte de l'utilisateur");
            assert_eq!(f, user, "plus rien à effacer : rien ne doit bouger");
            assert!(
                notes_before.iter().all(|n| !n.contains("Notify")),
                "pas de bulle tant que l'effacement réussit : {notes_before:?}"
            );
            assert!(
                notes_after.iter().any(|n| n.contains("rien à effacer")),
                "bulle attendue quand il n'y a rien à effacer : {notes_after:?}"
            );
        }
    }

    /// Frappe en direct dans une vraie zone de texte : mots tapés pendant la parole, fin corrigée,
    /// commande jamais laissée, texte de l'utilisateur intact.
    #[cfg(windows)]
    #[test]
    #[ignore = "ouvre une zone de texte au premier plan (~3 s) et y tape"]
    fn frappe_en_direct_reelle() {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::*;
        use windows::core::w;
        userinput::start();
        let t0 = Instant::now();
        while !userinput::active() && t0.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(userinput::active(), "crochets clavier/souris non posés");
        // SAFETY : fenêtre créée et détruite par ce test, messages pompés sur ce thread.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST, w!("EDIT"), w!("Texte de l'utilisateur."),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE | WINDOW_STYLE(0x0004 /* ES_MULTILINE */),
                0, 0, 700, 240, None, None, None, None,
            )
            .unwrap();
            let ours = || foreground::foreground_window().map(|f| f.hwnd) == Some(hwnd.0 as isize);
            let _ = SetForegroundWindow(hwnd);
            if !ours() {
                use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
                let fg_tid = GetWindowThreadProcessId(GetForegroundWindow(), None);
                let _ = AttachThreadInput(GetCurrentThreadId(), fg_tid, true);
                let _ = SetForegroundWindow(hwnd);
                let _ = AttachThreadInput(GetCurrentThreadId(), fg_tid, false);
            }
            if !ours() {
                let _ = DestroyWindow(hwnd);
                panic!("Windows a refusé le premier plan à la fenêtre de test : rien n'est envoyé");
            }
            let pump = |d: Duration| {
                let t = Instant::now();
                let mut msg = MSG::default();
                while t.elapsed() < d {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            let len = "Texte de l'utilisateur.".encode_utf16().count();
            let _ = SendMessageW(hwnd, 0x00B1 /* EM_SETSEL */, Some(WPARAM(len)), Some(LPARAM(len as isize)));
            pump(Duration::from_millis(100));
            let (tx, rx) = unbounded();
            let ctx = OutputCtx {
                pilot: None,
                injection: InjectionSettings::default(),
                history: None,
                vocab: SharedVocab::default(),
                log_text: false,
                events: EventSink::detached(tx),
                only_into: Some(hwnd.0 as isize),
                paste: None,
                relays: None,
                remote_copy: Mutex::new(None),
                clean: Some(Arc::new(CleanCtx::for_tests(&CommandSettings::default()))),
                correct: None,
            };
            let mut last: Option<LastInjection> = None;
            // Une phrase : textes provisoires, puis finale. Rend le champ avant et après la finale.
            let mut dire = |phrase: u64, provisoires: &[&str], finale: &str| -> (String, String) {
                let debut = Instant::now();
                let sur_un_fil = |f: &mut (dyn FnMut() + Send)| std::thread::scope(|sc| {
                    let h = sc.spawn(f);
                    while !h.is_finished() {
                        pump(Duration::from_millis(5));
                    }
                    h.join().unwrap();
                });
                let lire = || {
                    pump(Duration::from_millis(60));
                    let mut buf = vec![0u16; 4096];
                    let n = SendMessageW(hwnd, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0;
                    String::from_utf16_lossy(&buf[..n as usize])
                };
                for p in provisoires {
                    sur_un_fil(&mut || taper_en_direct(&ctx, &mut last, phrase, Instant::now(), p, &|| true));
                    pump(Duration::from_millis(30));
                }
                let avant = lire();
                let now = Instant::now();
                let t = Transcript {
                    segment_id: u64::MAX / 2 + phrase,
                    speech_start_at: debut,
                    speech_end_at: now,
                    detected_at: now,
                    transcribed_at: now,
                    pause_before_ms: 10_000,
                    ..transcript(finale, false)
                };
                sur_un_fil(&mut || drop(deliver(&t, &ctx, &mut last)));
                (avant, lire())
            };
            let a = dire(1, &["Je suis", "Je suis aller au marché", "Je suis allé au marché ce matin"], "Je suis allé au marché ce matin.");
            let b = dire(2, &["Il y avait beaucoup de monde devant"], "Il y avait beaucoup de monde, devant l'étal.");
            let c = dire(3, &["Fafao daholo tout de suite là"], "Fafao.");
            let ok = ours();
            let _ = DestroyWindow(hwnd);
            eprintln!("{a:?}\n{b:?}\n{c:?}");
            assert!(ok, "premier plan perdu pendant le test");
            let user = "Texte de l'utilisateur.";
            assert_eq!(a.0, format!("{user}Je suis allé au marché ce"));
            assert_eq!(a.1, format!("{user}Je suis allé au marché ce matin."));
            assert_eq!(b.0, format!("{} Il y avait beaucoup de monde", a.1));
            assert_eq!(b.1, format!("{} Il y avait beaucoup de monde, devant l'étal.", a.1));
            assert_eq!(c.0, format!("{} Fafao daholo tout de suite", b.1));
            assert_eq!(c.1, format!("{} Il y avait", a.1), "commande retirée, puis 5 mots effacés");
            assert!(rx.try_iter().all(|e| !matches!(e, AppEvent::Notify { .. })), "aucune bulle");
        }
    }
}

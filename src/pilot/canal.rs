//! Canal local du pilote : un tube nommé servi par l'application, pour les processus courts du
//! même utilisateur (sous-commande `pilote-essai`, hooks de la conversation Claude).
//!
//! - Tube `\\.\pipe\sooavoice-pilote-<SID>-s<session Windows>` : clients distants refusés, accès
//!   réservé à l'utilisateur courant, un tube par session Windows (comme l'instance unique). Un fil par connexion ; une ligne JSON (UTF-8) par message.
//! - Requêtes (champ `type`) : `essai` (phrase injectée dans le VRAI pilote, événements renvoyés au
//!   fil de l'eau), `accord` (oui ou non demandé à la voix), `connu` (destinataires déjà confirmés
//!   à la voix), `memoire_ecrire` / `memoire_lire` (petite mémoire en RAM), `outil` (premier outil
//!   appelé par Claude après une demande), `reponse` (réponse de Claude remise par son hook ; champ
//!   facultatif `session` : identifiant de la conversation qui répond, comparé à celui de la
//!   conversation du pilote, une réponse d'une autre conversation est acquittée puis jetée),
//!   `geste` (geste injecté de `pilote-souris` ou `pilote-ui` sur le point de partir : l'application
//!   invalide le tampon de « Fafao » et d'« Amboary » sous le verrou des saisies avant de répondre, et
//!   rien de ce qui est tapé ensuite n'est effaçable ni corrigeable jusqu'à la fin du geste ;
//!   `erreur` si elle écrit encore au bout de 2,5 s, et le geste ne part pas ; champ `fin` à vrai :
//!   la sous-commande a fini ses gestes ; champ `ordre` : identifiant de l'ordre de `pilote-ordre`
//!   qui renouvelle son préavis, compté sans attendre la fin de l'écriture pour cet ordre seul).
//! - Fin d'un essai (`evt: fin`), pour une machine, sans lire aucun texte :
//!   - `ok` : le chemin de la phrase est allé à son terme (ordre fait, réponse de Claude reçue,
//!     tâche Freefall finie, réponse de ChatGPT dite en entier). Ce n'est PAS « la demande est
//!     faite » : pour une réponse de Claude ou une tâche Freefall, rien n'est constaté ici.
//!   - `constat` : ce que Sooavoice a fait LUI-MÊME pour cette phrase : `fait_constate`,
//!     `fait_non_verifie`, `echec` ; `non_verifiable` : l'action revient à Claude ou à Freefall,
//!     Sooavoice ne constate pas son effet ; `aucun` : aucun ordre exécuté.
//!   - `ouverture` : l'ouverture faite par Sooavoice AVANT une demande à Claude (« Ouvre X et … ») :
//!     `constatee`, `non_verifiee`, `echec`, `aucune`. Elle ne dit rien de la demande elle-même.
//! - Une requête mal formée reçoit `{"erreur": "…"}`. Une panique d'un fil du canal est rattrapée :
//!   l'application ne s'arrête jamais à cause du tube.
//!
//! Journal : jamais le texte d'une phrase, d'une question ni d'une réponse ; longueurs, durées et
//! catégories seulement.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};
use serde_json::{Value, json};
use tracing::{debug, error, info, warn};

use super::{AccordDemande, Origine, PilotHandle, Utterance, Verdict, claude};
use crate::types::{AppEvent, PilotEvent, ToastKind};
use crate::voix::Suivi;

/// Ligne la plus longue acceptée (une valeur de mémoire de 256 Kio, échappée, y tient).
const LIGNE_MAX: u64 = 1024 * 1024;
/// Connexions servies en même temps ; au-delà, la connexion est fermée tout de suite.
const CONNEXIONS_MAX: usize = 16;
/// Paniques du fil d'accueil rattrapées au plus.
const PANIQUES_MAX: u32 = 5;
/// Question d'un accord : ce qui sera dit, en caractères.
pub const QUESTION_MAX: usize = 300;
/// Délai le plus long d'un accord, en secondes.
pub const ACCORD_DELAI_MAX_S: u64 = 60;
const ACCORD_DELAI_DEFAUT_S: u64 = 30;
/// Question telle qu'elle sera dite, caractères épelés compris (`epeler`).
const QUESTION_DITE_MAX: usize = 360;
/// Empreintes par requête (le verrou ne borne pas le nombre de destinataires d'un envoi).
const EMPREINTES_MAX: usize = 256;
/// Réponse de ChatGPT confiée à l'App : son texte doit arriver à la voix dans ce délai.
const LECTURE_CONFIEE_MAX: Duration = Duration::from_secs(5);
/// Mémoire : longueur d'une clé, nombre de clés, taille d'une valeur (JSON compact).
const CLE_MAX: usize = 64;
const CLES_MAX: usize = 64;
const VALEUR_MAX: usize = 256 * 1024;
/// Après la fin d'un essai : bulles et voix encore en route vers l'App.
const TRAINE_ESSAI: Duration = Duration::from_millis(400);
/// Après la fin d'un essai : attente au plus du premier son d'un texte déjà confié à la voix.
const VOIX_ESSAI_MAX: Duration = if cfg!(test) { Duration::from_secs(1) } else { Duration::from_secs(15) };
/// Pas du relevé de la voix pendant un essai.
const PAS_VOIX: Duration = Duration::from_millis(50);
/// Demandes à Claude dont la phrase d'origine est gardée (mesure depuis la fin de la parole).
const DEMANDES_NOTEES: usize = 16;
/// Observations gardées pour un essai qui ne les lit plus ; les suivantes sont perdues pour lui.
const ABONNE_MAX: usize = 1024;
/// Connexion sans requête depuis ce délai, ou écriture bloquée depuis ce délai (client qui ne lit
/// plus) : fermée par la garde, pour qu'un client inerte ne prenne pas la place des hooks.
const INACTIF_MAX: Duration = if cfg!(test) { Duration::from_secs(2) } else { Duration::from_secs(120) };
const ECRITURE_MAX: Duration = Duration::from_secs(10);
const PAS_GARDE: Duration = if cfg!(test) { Duration::from_millis(200) } else { Duration::from_secs(2) };
/// Pas de la surveillance du demandeur pendant un accord.
const PAS_ACCORD: Duration = Duration::from_millis(200);
/// Identifiants de segment des essais : au-dessus de tout segment du micro, donc de la session du
/// mode pilote en cours.
const SEGMENT_ESSAI: u64 = 1 << 62;
/// Erreur du client quand le tube n'existe pas.
pub const ABSENT: &str = "Sooavoice ne tourne pas, ou son pilote est indisponible (canal absent)";

/// Catégories d'un accord.
pub const CATEGORIES: &[&str] = &["paiement", "suppression", "envoi"];

// ------------------------------------------------------------------ diffusion

/// Ce que le canal observe du pilote pendant un essai.
#[derive(Debug, Clone, PartialEq)]
pub enum Obs {
    /// Phrase traitée (compte rendu du pilote) ; `tache` : tâche Freefall lancée ; `claude` : la
    /// demande est partie à la conversation Claude, avec son numéro d'ordre (0 : inconnu) ;
    /// `lecture` : la réponse de ChatGPT est attendue pour être lue (`Obs::Lecture` suivra) ;
    /// `differe` : rien n'est encore fait, la demande partira à la fin de la tâche Freefall en
    /// cours (`Obs::Differee` suivra).
    Traite { segment: u64, resultat: String, tache: bool, claude: Option<u64>, lecture: bool, differe: bool },
    /// Résultat réel d'un ordre exécuté par le pilote lui-même, avant son `Traite` (ou avant son
    /// `Differee`) : fait ou non, effet constaté ou non, détail.
    Resultat { segment: u64, ok: bool, verifie: bool, note: String },
    /// « Ouvre X et … » : X ouvert par le pilote AVANT la demande à Claude. À part de `Resultat` :
    /// elle ne dit rien de la demande elle-même.
    Ouverture { segment: u64, ok: bool, verifie: bool },
    /// Demande différée (`Traite { differe }`) enfin traitée, ou abandonnée (`ok` faux) ; `claude`
    /// et `lecture` : comme pour `Traite`.
    Differee { segment: u64, ok: bool, claude: Option<u64>, lecture: bool },
    Bulle { texte: String, genre: &'static str },
    /// Texte à dire, tel qu'il est donné à la voix (la question d'un accord, mot pour mot) ;
    /// `numero` : son numéro s'il lui a vraiment été confié (`voix::Poignee::suivi`), None s'il
    /// n'est pas dit (voix coupée, réunion, session verrouillée, accord vocal en cours) ;
    /// `lecture` : c'est la réponse de ChatGPT à lire (`PilotEvent::Lire`).
    Voix { texte: String, numero: Option<u64>, lecture: bool },
    Question(String),
    /// Tâche Freefall finie ; `claude` : reprise par la conversation Claude (numéro de la demande).
    FinTache { ok: bool, claude: Option<u64> },
    /// Fin de l'attente de la réponse de ChatGPT : `ok` : son texte part à la voix (nombre de
    /// caractères ; rien ne dit encore qu'il sera dit : `Voix { lecture }` suit), ou non (`motif` :
    /// catégorie) ; `claude` : échec repris par la conversation Claude.
    Lecture { ok: bool, caracteres: usize, motif: &'static str, claude: Option<u64> },
    /// Demande numéro `seq` écrite (ou non) dans la conversation Claude ; `attente` : demandes
    /// antérieures encore sans réponse.
    Demande { ok: bool, seq: u64, attente: u32 },
    /// Réponse de Claude relevée.
    Reponse(String),
}

/// Diffusion des observations aux essais en cours (aucun abonné : rien n'est copié).
#[derive(Default)]
pub struct Diffusion {
    abonnes: Mutex<Vec<(u64, Sender<Obs>)>>,
    nombre: AtomicUsize,
    suivant: AtomicU64,
    /// Demandes confiées à la conversation Claude : (numéro, segment de la phrase, fin réelle de
    /// sa parole, origine).
    demandes: Mutex<VecDeque<(u64, u64, Instant, &'static str)>>,
}

/// Abonnement à la diffusion, retiré à sa destruction.
pub struct Abonnement {
    id: u64,
    pub rx: Receiver<Obs>,
    source: Arc<Diffusion>,
}

impl Drop for Abonnement {
    fn drop(&mut self) {
        let mut a = self.source.abonnes.lock().unwrap_or_else(|e| e.into_inner());
        a.retain(|(id, _)| *id != self.id);
        self.source.nombre.store(a.len(), Ordering::SeqCst);
    }
}

impl Diffusion {
    pub fn abonner(self: &Arc<Self>) -> Abonnement {
        let (tx, rx) = bounded(ABONNE_MAX);
        let id = self.suivant.fetch_add(1, Ordering::SeqCst);
        let mut a = self.abonnes.lock().unwrap_or_else(|e| e.into_inner());
        a.push((id, tx));
        self.nombre.store(a.len(), Ordering::SeqCst);
        Abonnement { id, rx, source: self.clone() }
    }

    pub fn ecoutee(&self) -> bool {
        self.nombre.load(Ordering::SeqCst) > 0
    }

    pub fn diffuser(&self, o: Obs) {
        if !self.ecoutee() {
            return;
        }
        for (_, tx) in self.abonnes.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            // Jamais bloquant : un essai dont le client ne lit plus perd la suite.
            let _ = tx.try_send(o.clone());
        }
    }

    /// Le pilote va confier à la conversation Claude la demande numéro `seq`, née de la phrase
    /// `segment` dont la parole a fini à `fin_parole` : son écriture et sa réponse seront mesurées
    /// de là (`mesurer_releve`).
    pub fn noter_demande(&self, seq: u64, segment: u64, fin_parole: Instant, origine: &'static str) {
        let mut d = self.demandes.lock().unwrap_or_else(|e| e.into_inner());
        d.retain(|x| x.0 != seq);
        if d.len() == DEMANDES_NOTEES {
            d.pop_front();
        }
        d.push_back((seq, segment, fin_parole, origine));
    }

    /// La demande numéro `seq` n'est pas partie : sa note ne doit prêter sa phrase à aucune autre.
    pub fn oublier_demande(&self, seq: u64) {
        self.demandes.lock().unwrap_or_else(|e| e.into_inner()).retain(|x| x.0 != seq);
    }

    fn demande_notee(&self, seq: u64) -> Option<(u64, Instant, &'static str)> {
        self.demandes.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|d| d.0 == seq).map(|d| (d.1, d.2, d.3))
    }
}

/// Mesure d'un relevé du fil `sv-claude`, depuis la fin de la parole de la phrase qui a fait la
/// demande : (étape, segment, origine, durée en ms). `derniere` : la dernière demande écrite dont
/// la phrase est connue ; la réponse suivante lui est attribuée, une seule fois. Une demande sans
/// phrase connue (tâche Freefall reprise, lecture en échec) ne mesure rien et efface `derniere`.
fn mesurer_releve(d: &Diffusion, derniere: &mut Option<(u64, Instant, &'static str)>, r: &claude::Releve, maintenant: Instant) -> Option<(&'static str, u64, &'static str, u64)> {
    let ms = |t: Instant| maintenant.saturating_duration_since(t).as_millis() as u64;
    match r {
        claude::Releve::Demande { ok, seq, .. } => {
            let notee = d.demande_notee(*seq);
            *derniere = notee.filter(|_| *ok);
            notee.map(|(segment, t, origine)| (if *ok { "demande écrite" } else { "demande non écrite" }, segment, origine, ms(t)))
        }
        claude::Releve::Reponse(_) => derniere.take().map(|(segment, t, origine)| ("réponse", segment, origine, ms(t))),
    }
}

fn genre(k: ToastKind) -> &'static str {
    match k {
        ToastKind::Info => "info",
        ToastKind::Warning => "attention",
        ToastKind::Error => "erreur",
    }
}

/// Appelé par l'App pour chaque événement qu'elle traite : bulles et questions vont aux essais en
/// cours (ce qui se dit leur vient de `voix_observee`). Sans essai en cours, ne fait rien.
pub fn observer(pilot: &PilotHandle, ev: &AppEvent) {
    let d = pilot.diffusion();
    if !d.ecoutee() {
        return;
    }
    match ev {
        AppEvent::Notify { text, kind } => d.diffuser(Obs::Bulle { texte: text.clone(), genre: genre(*kind) }),
        AppEvent::Pilot(PilotEvent::Question(Some(q))) => d.diffuser(Obs::Question(q.clone())),
        AppEvent::Pilot(PilotEvent::QuestionAccord { texte, consigne, .. }) => d.diffuser(Obs::Question(format!("{texte} {consigne}"))),
        _ => {}
    }
}

/// Appelé par l'App chaque fois qu'un texte doit être dit : `numero` est celui que la voix lui a
/// donné, None s'il ne lui a pas été confié (il ne sera pas dit). `lecture` : réponse de ChatGPT.
pub fn voix_observee(pilot: &PilotHandle, texte: &str, numero: Option<u64>, lecture: bool) {
    let d = pilot.diffusion();
    if d.ecoutee() {
        d.diffuser(Obs::Voix { texte: texte.to_string(), numero, lecture });
    }
}

// ------------------------------------------------------------------ destinataires confirmés

/// Empreinte acceptée (celles que calcule `verrou::empreinte` : SHA-256 en hexadécimal ; le canal
/// ne reçoit jamais d'adresse) : 64 chiffres hexadécimaux, rendus en minuscules.
pub fn empreinte_valide(e: &str) -> Option<String> {
    let e = e.trim();
    (e.len() == 64 && e.bytes().all(|b| b.is_ascii_hexdigit())).then(|| e.to_ascii_lowercase())
}

/// Nom du fichier des destinataires confirmés, dans `%APPDATA%\Sooavoice`.
pub const FICHIER_DESTINATAIRES: &str = "pilote-destinataires.txt";

/// `%APPDATA%\Sooavoice\pilote-destinataires.txt` : une empreinte par ligne.
pub fn fichier_destinataires() -> Option<PathBuf> {
    crate::config::data_dir().ok().map(|d| d.join(FICHIER_DESTINATAIRES))
}

/// Empreintes déjà confirmées à la voix (fichier absent : aucune).
pub fn destinataires(fichier: &Path) -> HashSet<String> {
    std::fs::read_to_string(fichier).map(|t| t.lines().filter_map(empreinte_valide).collect()).unwrap_or_default()
}

/// Ajoute des empreintes à la liste (appelé par le pilote, à l'accord donné à la voix seulement).
pub fn retenir(fichier: &Path, empreintes: &[String]) -> Result<(), String> {
    let connus = destinataires(fichier);
    let mut vus = HashSet::new();
    let nouvelles: Vec<String> =
        empreintes.iter().filter_map(|e| empreinte_valide(e)).filter(|e| !connus.contains(e) && vus.insert(e.clone())).collect();
    if nouvelles.is_empty() {
        return Ok(());
    }
    if let Some(d) = fichier.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(fichier).map_err(|e| e.to_string())?;
    let texte: String = nouvelles.iter().map(|e| format!("{e}\n")).collect();
    f.write_all(texte.as_bytes()).and_then(|()| f.sync_all()).map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ requêtes

/// Sortie d'une connexion (le tube, ou un enregistreur dans les tests).
pub trait Sortie {
    /// Faux si le client est parti.
    fn ecrire(&mut self, v: &Value) -> bool;
    /// Le client est encore là.
    fn present(&mut self) -> bool;
}

/// État du serveur.
pub struct Etat {
    pilot: PilotHandle,
    memoire: Mutex<HashMap<String, Value>>,
    destinataires: Option<PathBuf>,
    essais: AtomicU64,
    /// Où en est un texte confié à la voix de l'application (voix simulée dans les tests).
    suivi: Box<dyn Fn(u64) -> Suivi + Send + Sync>,
    /// Identifiant de la conversation Claude du pilote (None : inconnu, rien n'est filtré).
    session: Box<dyn Fn() -> Option<String> + Send + Sync>,
    /// Requête `geste` : un geste injecté par `pilote-souris` ou `pilote-ui` va partir (l'App
    /// invalide le tampon de « Fafao » et d'« Amboary » avant de répondre).
    geste: Box<dyn Fn(bool, Option<&str>) -> Result<(), String> + Send + Sync>,
}

/// Identifiant de session écrit par `claude::Session` au lancement de la conversation du pilote.
fn session_ecrite(fichier: &Path) -> Option<String> {
    std::fs::read_to_string(fichier).ok().map(|s| s.trim().to_string()).filter(|s| s.len() == 36)
}

/// Vrai si une réponse annoncée par la conversation `annoncee` n'est pas celle du pilote
/// (`courante`). Champ absent ou conversation du pilote inconnue : rien ne permet de l'écarter.
fn autre_conversation(annoncee: Option<&str>, courante: Option<&str>) -> bool {
    match (annoncee.map(str::trim).filter(|a| !a.is_empty()), courante) {
        (Some(a), Some(c)) => !a.eq_ignore_ascii_case(c.trim()),
        _ => false,
    }
}

fn erreur(texte: &str) -> Value {
    json!({ "erreur": texte })
}

fn refus(motif: &str, pourquoi: &str) -> Value {
    json!({ "accorde": false, "motif": motif, "erreur": pourquoi })
}

/// Résumé d'un accord pour le journal : une ligne courte. Tout mot qui peut porter une donnée
/// personnelle est masqué : adresse, domaine, chemin, nombre (montant, téléphone), et tout mot à
/// majuscule après le premier (nom propre).
pub fn resume_pour_journal(resume: &str) -> String {
    let mots: Vec<String> = resume
        .split_whitespace()
        .enumerate()
        .map(|(i, m)| {
            let coeur = m.trim_end_matches(['.', ',', ';', ':', '!', '?']);
            let suspect = coeur.chars().any(|c| c.is_numeric() || c.is_control() || matches!(c, '@' | '.' | '/' | '\\' | ':' | '_' | '€' | '$'))
                || (i > 0 && coeur.chars().next().is_some_and(char::is_uppercase));
            if suspect { "‹masqué›".to_string() } else { m.to_string() }
        })
        .collect();
    crate::ui::icons::truncate_chars(&mots.join(" "), 80)
}

/// Nom d'outil pour le journal : lettres, chiffres, `_`, `-`, `.`, `:` ; 64 caractères au plus.
pub fn nom_d_outil(nom: &str) -> String {
    let n: String = nom.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')).take(64).collect();
    if n.is_empty() { "?".into() } else { n }
}

/// Compte rendu du pilote qui dit que rien n'a été fait.
pub fn echec(resultat: &str) -> bool {
    ["refusé", "non lancée", "ignoré", "rien retenu", "rien à confirmer", "aucune tâche", "vide :"].iter().any(|m| resultat.contains(m))
}

/// Caractère que la voix dit ou respecte (lettres, chiffres, ponctuation courante). Même liste que
/// le nettoyage de `voix::phrases` : tout autre caractère y est remplacé par une espace, donc tu.
pub(crate) fn dicible(c: char) -> bool {
    c.is_alphanumeric()
        || c == ' '
        || matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '…' | '\'' | '’' | '"' | '«' | '»' | '(' | ')' | '-' | '–' | '—' | '/' | '+' | '=' | '%' | '€' | '$' | '°' | '&' | '@')
}

/// Nom dit d'un caractère que la voix laisserait tomber, mais qu'un nom de fichier ou une adresse
/// porte couramment (le verrou les garde dans ses questions).
fn nom_dit(c: char) -> Option<&'static str> {
    Some(match c {
        '_' => "tiret bas",
        '#' => "dièse",
        '*' => "astérisque",
        '~' => "tilde",
        '[' => "crochet ouvrant",
        ']' => "crochet fermant",
        '\\' => "barre oblique inverse",
        _ => return None,
    })
}

/// Question telle qu'elle sera dite ET affichée : un caractère que la voix tairait est écrit en
/// toutes lettres (« a_b » → « a tiret bas b »), pour que le oui porte sur tout ce qui est
/// demandé. Err : caractère sans nom dit.
fn epeler(question: &str) -> Result<String, char> {
    let mut s = String::with_capacity(question.len());
    for c in question.chars() {
        match nom_dit(c) {
            Some(nom) => {
                s.push(' ');
                s.push_str(nom);
                s.push(' ');
            }
            None if dicible(c) => s.push(c),
            None => return Err(c),
        }
    }
    Ok(s.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Demande d'accord lue d'une requête (Err : réponse de refus à renvoyer telle quelle).
pub(crate) fn lire_accord(req: &Value, fichier: Option<PathBuf>) -> Result<AccordDemande, Value> {
    let texte = |c: &str| req.get(c).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
    let categorie = texte("categorie");
    if !CATEGORIES.contains(&categorie.as_str()) {
        return Err(refus("invalide", "catégorie inconnue (paiement, suppression, envoi)"));
    }
    let question = texte("question");
    if question.is_empty() {
        return Err(refus("invalide", "question vide"));
    }
    // Jamais tronquée : une question coupée ne dirait plus à quoi le oui s'applique.
    if question.chars().count() > QUESTION_MAX {
        return Err(refus("invalide", "question trop longue (300 caractères au plus)"));
    }
    // Dite en entier : une seule ligne, et rien que la voix laisserait tomber (le oui porte sur ce
    // que l'utilisateur a entendu). Seule réécriture : un caractère tu est épelé.
    if question.chars().any(char::is_control) {
        return Err(refus("invalide", "question sur plusieurs lignes : une seule ligne, dite en entier"));
    }
    let question = match epeler(&question) {
        Ok(q) => q,
        Err(c) => return Err(refus("invalide", &format!("question : caractère que la voix ne dit pas (« {c} ») ; écrivez-le en toutes lettres"))),
    };
    if question.chars().count() > QUESTION_DITE_MAX {
        return Err(refus("invalide", "question trop longue une fois ses caractères épelés"));
    }
    if crate::voix::phrases(&question).is_empty() {
        return Err(refus("invalide", "question sans rien à dire"));
    }
    let mut retenir = Vec::new();
    match req.get("retenir") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) if a.len() <= EMPREINTES_MAX => {
            for e in a {
                match e.as_str().and_then(empreinte_valide) {
                    Some(e) => retenir.push(e),
                    None => return Err(refus("invalide", "empreinte invalide (SHA-256 en hexadécimal attendu)")),
                }
            }
        }
        Some(_) => return Err(refus("invalide", "« retenir » : liste d'empreintes attendue (256 au plus)")),
    }
    let delai = req.get("delai_s").and_then(Value::as_u64).unwrap_or(ACCORD_DELAI_DEFAUT_S).clamp(1, ACCORD_DELAI_MAX_S);
    Ok(AccordDemande {
        categorie,
        question,
        resume: resume_pour_journal(&texte("resume")),
        retenir,
        fichier,
        delai: Duration::from_secs(delai),
    })
}

fn verdict_json(v: Verdict) -> Value {
    json!({ "accorde": v.accorde, "motif": v.motif, "retenu": v.retenu })
}

impl Etat {
    pub fn new(pilot: PilotHandle, destinataires: Option<PathBuf>) -> Self {
        Self {
            pilot,
            memoire: Mutex::default(),
            destinataires,
            essais: AtomicU64::new(0),
            suivi: Box::new(|n| crate::voix::poignee().suivi(n)),
            session: Box::new(|| None),
            geste: Box::new(|_, _| Ok(())),
        }
    }

    /// Ce que fait la requête `geste` (appelé avant la réponse : le geste part après ; argument
    /// vrai : la fin des gestes ; puis l'identifiant de l'ordre de `pilote-ordre` qui renouvelle son
    /// préavis, champ `ordre`). `Err` : rendu en `erreur`, le geste ne part pas.
    pub fn avec_geste(mut self, f: impl Fn(bool, Option<&str>) -> Result<(), String> + Send + Sync + 'static) -> Self {
        self.geste = Box::new(f);
        self
    }

    /// La conversation du pilote se reconnaît à l'identifiant écrit dans ce fichier (relu à chaque
    /// réponse : il change quand une conversation neuve est lancée).
    pub fn avec_session(mut self, fichier: Option<PathBuf>) -> Self {
        self.session = Box::new(move || fichier.as_deref().and_then(session_ecrite));
        self
    }

    /// Traite une requête : écrit sa réponse (ou ses événements) sur `s`.
    pub fn traiter(&self, req: &Value, s: &mut dyn Sortie) {
        let t0 = Instant::now();
        let genre = req.get("type").and_then(Value::as_str).unwrap_or_default();
        let rep = match genre {
            "essai" => {
                self.essai(req, s);
                debug!(ms = t0.elapsed().as_millis() as u64, "canal : essai servi");
                return;
            }
            "accord" => self.accord(req, s),
            "connu" => self.connu(req),
            "memoire_ecrire" => self.memoire_ecrire(req),
            "memoire_lire" => self.memoire_lire(req),
            "outil" => {
                claude::outil_appele(&nom_d_outil(req.get("nom").and_then(Value::as_str).unwrap_or_default()));
                json!({})
            }
            "reponse" => self.reponse(req),
            "geste" => match (self.geste)(req.get("fin").and_then(Value::as_bool) == Some(true), req.get("ordre").and_then(Value::as_str)) {
                Ok(()) => json!({}),
                Err(e) => erreur(&e),
            },
            _ => erreur("type de requête inconnu"),
        };
        debug!(requete = %nom_d_outil(genre), ms = t0.elapsed().as_millis() as u64, "canal : requête servie");
        s.ecrire(&rep);
    }

    fn connu(&self, req: &Value) -> Value {
        let Some(liste) = req.get("empreintes").and_then(Value::as_array).filter(|a| a.len() <= EMPREINTES_MAX) else {
            return erreur("« empreintes » : liste attendue (256 au plus)");
        };
        let connus = self.destinataires.as_deref().map(destinataires).unwrap_or_default();
        let r: Vec<bool> = liste.iter().map(|e| e.as_str().and_then(empreinte_valide).is_some_and(|e| connus.contains(&e))).collect();
        json!({ "connus": r })
    }

    fn memoire_ecrire(&self, req: &Value) -> Value {
        let Some(cle) = req.get("cle").and_then(Value::as_str).filter(|c| !c.is_empty() && c.chars().count() <= CLE_MAX) else {
            return erreur("clé absente ou trop longue (64 caractères au plus)");
        };
        let valeur = req.get("valeur").cloned().unwrap_or(Value::Null);
        let mut m = self.memoire.lock().unwrap_or_else(|e| e.into_inner());
        if valeur.is_null() {
            m.remove(cle);
            return json!({});
        }
        if valeur.to_string().len() > VALEUR_MAX {
            return erreur("valeur trop grande (256 Kio au plus)");
        }
        if !m.contains_key(cle) && m.len() >= CLES_MAX {
            return erreur("mémoire pleine (64 clés au plus)");
        }
        m.insert(cle.to_string(), valeur);
        json!({})
    }

    fn memoire_lire(&self, req: &Value) -> Value {
        let Some(cle) = req.get("cle").and_then(Value::as_str) else {
            return erreur("clé absente");
        };
        let m = self.memoire.lock().unwrap_or_else(|e| e.into_inner());
        json!({ "valeur": m.get(cle).cloned().unwrap_or(Value::Null) })
    }

    fn reponse(&self, req: &Value) -> Value {
        let Some(texte) = req.get("texte").and_then(Value::as_str) else {
            return erreur("texte absent");
        };
        if texte.trim().is_empty() {
            return json!({});
        }
        // Réponse d'une autre conversation (ancienne, encore ouverte après une relance) : jamais
        // affichée ni dite comme celle du pilote. Acquittée sans erreur, pour que le hook ne la
        // dépose pas non plus dans un fichier relevé plus tard.
        if autre_conversation(req.get("session").and_then(Value::as_str), (self.session)().as_deref()) {
            info!("canal : réponse d'une autre conversation Claude ignorée");
            return json!({ "ignoree": true });
        }
        let id = req.get("id").and_then(Value::as_str).unwrap_or_default();
        if claude::remettre(id, texte.to_string()) { json!({}) } else { erreur("conversation Claude du pilote absente") }
    }

    /// Accord vocal : attend le verdict du pilote ; si le demandeur part, l'accord est abandonné.
    fn accord(&self, req: &Value, s: &mut dyn Sortie) -> Value {
        let d = match lire_accord(req, self.destinataires.clone()) {
            Ok(d) => d,
            Err(r) => return r,
        };
        // Le délai de réponse ne court qu'une fois la question dite.
        let limite = Instant::now() + super::ACCORD_AVANT_DELAI + d.delai + Duration::from_secs(5);
        let (id, rx) = self.pilot.accord(d);
        loop {
            match rx.recv_timeout(PAS_ACCORD) {
                Ok(v) => return verdict_json(v),
                Err(RecvTimeoutError::Disconnected) => return refus("occupe", "pilote arrêté"),
                Err(RecvTimeoutError::Timeout) => {
                    let parti = !s.present();
                    if parti || Instant::now() >= limite {
                        self.pilot.annuler_accord(id);
                        // Le pilote a pu répondre à l'instant même : son verdict l'emporte, pour
                        // qu'un refus ne soit jamais annoncé derrière un accord déjà donné (et ses
                        // empreintes retenues).
                        return match rx.recv_timeout(Duration::from_secs(2)) {
                            Ok(v) if v.motif != "abandon" => verdict_json(v),
                            _ => refus("delai", if parti { "demandeur parti" } else { "pilote sans réponse" }),
                        };
                    }
                }
            }
        }
    }

    /// Essai : la phrase suit le chemin d'une phrase du micro dans le vrai pilote.
    fn essai(&self, req: &Value, s: &mut dyn Sortie) {
        let texte = req.get("texte").and_then(Value::as_str).unwrap_or_default().trim().to_string();
        if texte.is_empty() {
            s.ecrire(&json!({ "evt": "fin", "motif": "vide", "ok": false, "ms": 0 }));
            return;
        }
        let touche = req.get("touche").and_then(Value::as_bool).unwrap_or(false);
        let attendre = Duration::from_secs(req.get("attendre_s").and_then(Value::as_u64).unwrap_or(180).clamp(1, 3600));
        let segment = SEGMENT_ESSAI + self.essais.fetch_add(1, Ordering::SeqCst);
        info!(segment, caracteres = texte.chars().count(), touche, attendre_s = attendre.as_secs(), "canal : essai injecté dans le pilote");
        // Abonné AVANT l'injection : aucun événement de cette phrase n'est perdu.
        let abo = self.pilot.diffusion().abonner();
        let t0 = Instant::now();
        self.pilot.utterance(Utterance::neutre(segment, texte, t0, Origine::Essai, touche));
        let (motif, ok) = suivre_essai(&abo.rx, segment, t0, attendre, &*self.suivi, s);
        info!(segment, motif, ok, duree_ms = t0.elapsed().as_millis() as u64, "canal : essai terminé");
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Attente {
    Traite,
    Tache,
    /// Demande différée par une tâche Freefall : rien n'est encore fait.
    Differe,
    /// Réponse de ChatGPT attendue pour être lue.
    Lecture,
    /// Réponse de ChatGPT partie vers l'App : son texte doit être confié à la voix avant l'instant donné.
    LectureConfiee(Instant),
    /// Réponse de ChatGPT confiée à la voix sous ce numéro : dite en entier, ou coupée.
    LectureDite(u64),
    /// La demande numéro `n` (0 : inconnu) n'est pas encore écrite dans la conversation Claude.
    Ecriture(u64),
    /// Demande écrite : la prochaine réponse relevée. `incertaine` : une demande antérieure était
    /// encore sans réponse, la prochaine peut être la sienne.
    Reponse { incertaine: bool },
    /// Fin décidée : (instant de la fin, motif, réussi).
    Fin(Instant, &'static str, bool),
}

/// Ce que le pilote a constaté de l'ordre qu'il a exécuté lui-même (`Obs::Resultat`) : lisible par
/// une machine, sans lire le texte du compte rendu. « aucun » : pas d'ordre exécuté par le pilote
/// (mot de contrôle, phrase ignorée…).
pub fn constat(resultat: Option<(bool, bool)>) -> &'static str {
    match resultat {
        Some((true, true)) => "fait_constate",
        Some((true, false)) => "fait_non_verifie",
        Some((false, _)) => "echec",
        None => "aucun",
    }
}

/// Constat de la fin d'un essai : celui de l'ordre exécuté par le pilote ; à défaut, quand l'action
/// revient à Claude ou à Freefall, « non_verifiable » (Sooavoice n'en constate pas l'effet).
fn constat_final(resultat: Option<(bool, bool)>, motif: &str) -> &'static str {
    match resultat {
        None if matches!(motif, "reponse" | "reponse_incertaine" | "tache") => "non_verifiable",
        r => constat(r),
    }
}

/// Ouverture faite par le pilote avant une demande à Claude (`Obs::Ouverture`).
fn constat_ouverture(ouverture: Option<(bool, bool)>) -> &'static str {
    match ouverture {
        Some((true, true)) => "constatee",
        Some((true, false)) => "non_verifiee",
        Some((false, _)) => "echec",
        None => "aucune",
    }
}

/// Durées d'un essai depuis l'injection de la phrase, en ms (None : étape non atteinte).
#[derive(Default)]
struct Mesures {
    /// Phrase traitée par le pilote (ordre exécuté, ou demande confiée à Claude).
    traite: Option<u64>,
    /// Demande différée enfin traitée (ou abandonnée).
    differee: Option<u64>,
    /// Demande écrite dans la conversation Claude.
    demande: Option<u64>,
    /// Réponse de Claude relevée.
    reponse: Option<u64>,
    /// Fin de l'attente de la réponse de ChatGPT (confiée à la voix, ou non lue).
    lecture: Option<u64>,
    /// Réponse de ChatGPT dite en entier.
    lecture_dite: Option<u64>,
    /// Premier texte confié à la voix depuis l'injection.
    voix_demandee: Option<u64>,
    /// Premier son réellement sorti de ce texte.
    voix_debut: Option<u64>,
}

/// Suit un essai jusqu'à sa fin ; rend (motif, réussi). Motifs : « traite » (sans Claude),
/// « tache » (tâche Freefall finie), « reponse » (réponse de Claude reçue), « reponse_incertaine »
/// (réponse reçue alors qu'une demande antérieure était encore en cours : non réussi, car elle peut
/// être la sienne), « lecture » (réponse de ChatGPT DITE en entier par la voix), « lecture_non_dite »
/// (jamais confiée à la voix : voix coupée, réunion, session verrouillée, accord en cours),
/// « lecture_coupee » (coupée ou perdue avant sa fin), « lecture_en_cours » (délai écoulé pendant
/// qu'elle est dite), « lecture_echec » (réponse non lue), « claude_echec » (demande non écrite),
/// « delai », « client_parti », « arret ».
///
/// `suivi` : état d'un texte confié à la voix. La fin attend, au plus `VOIX_ESSAI_MAX`, le premier
/// son d'un texte déjà confié : l'essai dit s'il a été dit, et quand.
fn suivre_essai(rx: &Receiver<Obs>, segment: u64, t0: Instant, attendre: Duration, suivi: &dyn Fn(u64) -> Suivi, s: &mut dyn Sortie) -> (&'static str, bool) {
    let echeance = t0 + attendre;
    let ms = || t0.elapsed().as_millis() as u64;
    let depuis = |t: Instant| t.saturating_duration_since(t0).as_millis() as u64;
    let mut etat = Attente::Traite;
    // Demandes écrites depuis l'injection : l'écriture peut être annoncée avant le compte rendu.
    let mut demandes: Vec<(bool, u64, u32)> = Vec::new();
    // Résultat réel de l'ordre de cet essai : (fait, constaté) ; à part, celui de l'ouverture faite
    // avant une demande à Claude.
    let mut resultat: Option<(bool, bool)> = None;
    let mut ouverture: Option<(bool, bool)> = None;
    let mut mes = Mesures::default();
    // Textes confiés à la voix dont le premier son n'est pas encore sorti.
    let mut voix: Vec<u64> = Vec::new();
    loop {
        let apres = |motif, ok| Attente::Fin(Instant::now() + TRAINE_ESSAI, motif, ok);
        // Voix : premier son sorti, ou texte perdu.
        let mut lignes = Vec::new();
        voix.retain(|n| match suivi(*n) {
            Suivi::Attente => true,
            Suivi::EnCours { debut } | Suivi::Dit { debut, .. } => {
                let ms = depuis(debut);
                if mes.voix_debut.is_none() {
                    mes.voix_debut = Some(ms);
                }
                lignes.push(json!({ "evt": "voix_debut", "ms": ms }));
                false
            }
            Suivi::Perdu => {
                lignes.push(json!({ "evt": "voix_perdue", "ms": ms() }));
                false
            }
        });
        // Réponse de ChatGPT : seule la voix dit si elle a été dite, jamais le fait de la lui confier.
        match etat {
            Attente::LectureDite(n) => match suivi(n) {
                Suivi::Dit { fin, .. } => {
                    mes.lecture_dite = Some(depuis(fin));
                    lignes.push(json!({ "evt": "lecture_dite", "ok": true, "ms": depuis(fin) }));
                    etat = apres("lecture", true);
                }
                Suivi::Perdu => {
                    lignes.push(json!({ "evt": "lecture_dite", "ok": false, "ms": ms() }));
                    etat = apres("lecture_coupee", false);
                }
                Suivi::Attente | Suivi::EnCours { .. } => {}
            },
            Attente::LectureConfiee(limite) if Instant::now() >= limite => etat = apres("lecture_non_dite", false),
            _ => {}
        }
        for l in &lignes {
            if !s.ecrire(l) {
                return ("client_parti", false);
            }
        }
        let fin = match etat {
            Attente::Fin(at, ..) if voix.is_empty() => Some(at),
            Attente::Fin(at, ..) => Some(at + VOIX_ESSAI_MAX),
            _ => None,
        };
        let limite = fin.unwrap_or(echeance);
        let attente = match etat {
            Attente::LectureConfiee(l) => limite.min(l),
            Attente::LectureDite(_) => limite.min(Instant::now() + PAS_VOIX),
            _ if !voix.is_empty() => limite.min(Instant::now() + PAS_VOIX),
            _ => limite,
        };
        let obs = match rx.recv_deadline(attente) {
            Ok(o) => o,
            Err(RecvTimeoutError::Timeout) if Instant::now() < limite => continue,
            Err(e) => {
                let (motif, ok) = match (etat, e) {
                    (Attente::Fin(_, motif, ok), _) => (motif, ok),
                    (_, RecvTimeoutError::Disconnected) => ("arret", false),
                    (Attente::LectureDite(n), _) if matches!(suivi(n), Suivi::EnCours { .. }) => ("lecture_en_cours", false),
                    (_, RecvTimeoutError::Timeout) => ("delai", false),
                };
                s.ecrire(&json!({
                    "evt": "fin",
                    "motif": motif,
                    "ok": ok,
                    "constat": constat_final(resultat, motif),
                    "ouverture": constat_ouverture(ouverture),
                    "ms": ms(),
                    "mesures": {
                        "traite_ms": mes.traite,
                        "differee_ms": mes.differee,
                        "demande_ecrite_ms": mes.demande,
                        "reponse_ms": mes.reponse,
                        "lecture_ms": mes.lecture,
                        "lecture_dite_ms": mes.lecture_dite,
                        "voix_demandee_ms": mes.voix_demandee,
                        "voix_debut_ms": mes.voix_debut,
                    },
                }));
                return (motif, ok);
            }
        };
        let ecrite = |ok: bool, attente: u32| if ok { Attente::Reponse { incertaine: attente > 0 } } else { apres("claude_echec", false) };
        // Demande numéro `n` partie à Claude : déjà écrite (ou en échec), ou encore à écrire.
        let vers_claude = |n: u64, demandes: &[(bool, u64, u32)]| match demandes.iter().find(|d| n != 0 && d.1 == n) {
            Some(&(ok, _, attente)) => ecrite(ok, attente),
            None => Attente::Ecriture(n),
        };
        let ligne = match obs {
            Obs::Traite { segment: autre, .. } | Obs::Resultat { segment: autre, .. } | Obs::Ouverture { segment: autre, .. } | Obs::Differee { segment: autre, .. }
                if autre != segment =>
            {
                continue;
            }
            Obs::Resultat { ok, verifie, note, .. } => {
                resultat = Some((ok, verifie));
                json!({ "evt": "resultat", "constat": constat(resultat), "note": note, "ms": ms() })
            }
            Obs::Ouverture { ok, verifie, .. } => {
                ouverture = Some((ok, verifie));
                json!({ "evt": "ouverture", "constat": constat_ouverture(ouverture), "ms": ms() })
            }
            Obs::Traite { resultat: texte, tache, claude, lecture, differe, .. } => {
                mes.traite = Some(ms());
                etat = match claude {
                    Some(n) => {
                        if let Some(d) = demandes.iter().find(|d| n != 0 && d.1 == n) {
                            // Écrite avant le compte rendu : l'instant exact n'est plus connu.
                            mes.demande = d.0.then(ms);
                        }
                        vers_claude(n, &demandes)
                    }
                    None if tache => Attente::Tache,
                    None if differe => Attente::Differe,
                    None if lecture => Attente::Lecture,
                    // Le résultat réel de l'ordre décide ; à défaut (aucun ordre exécuté : mot de
                    // contrôle, demande à Claude refusée…), le texte. Jamais l'ouverture d'avant.
                    None => apres("traite", resultat.map_or_else(|| !echec(&texte), |r| r.0)),
                };
                json!({ "evt": "traite", "resultat": texte, "differe": differe, "ms": ms() })
            }
            Obs::Differee { ok, claude, lecture, .. } => {
                if etat != Attente::Differe {
                    continue;
                }
                mes.differee = Some(ms());
                etat = match claude {
                    Some(n) => vers_claude(n, &demandes),
                    None if ok && lecture => Attente::Lecture,
                    None => apres("traite", ok && resultat.is_none_or(|r| r.0)),
                };
                json!({ "evt": "differee", "ok": ok, "ms": ms() })
            }
            Obs::Bulle { texte, genre } => json!({ "evt": "bulle", "texte": texte, "genre": genre, "ms": ms() }),
            Obs::Voix { texte, numero, lecture } => {
                if let Some(n) = numero {
                    voix.push(n);
                    if mes.voix_demandee.is_none() {
                        mes.voix_demandee = Some(ms());
                    }
                }
                if lecture && matches!(etat, Attente::LectureConfiee(_)) {
                    etat = match numero {
                        Some(n) => Attente::LectureDite(n),
                        None => apres("lecture_non_dite", false),
                    };
                }
                json!({ "evt": "voix", "texte": texte, "voix_active": numero.is_some(), "lecture": lecture, "ms": ms() })
            }
            Obs::Question(q) => json!({ "evt": "question", "texte": q, "ms": ms() }),
            Obs::FinTache { ok, claude } => {
                if etat == Attente::Tache {
                    etat = match claude {
                        Some(n) => vers_claude(n, &demandes),
                        None => apres("tache", ok),
                    };
                }
                continue;
            }
            Obs::Lecture { ok, caracteres, motif, claude } => {
                // Hors de l'attente de cet essai : la lecture d'une demande précédente.
                if etat != Attente::Lecture {
                    continue;
                }
                mes.lecture = Some(ms());
                etat = match claude {
                    Some(n) => vers_claude(n, &demandes),
                    None if ok => Attente::LectureConfiee(Instant::now() + LECTURE_CONFIEE_MAX),
                    None => apres("lecture_echec", false),
                };
                json!({ "evt": "lecture", "ok": ok, "caracteres": caracteres, "motif": motif, "ms": ms() })
            }
            Obs::Demande { ok, seq, attente } => {
                demandes.push((ok, seq, attente));
                let Attente::Ecriture(n) = etat else { continue };
                if n != 0 && n != seq {
                    continue;
                }
                etat = ecrite(ok, attente);
                mes.demande = ok.then(ms);
                json!({ "evt": "demande", "ok": ok, "ms": ms() })
            }
            Obs::Reponse(t) => {
                // Avant l'écriture de la demande de cet essai : la réponse d'une autre demande.
                let Attente::Reponse { incertaine } = etat else { continue };
                mes.reponse = Some(ms());
                etat = if incertaine { apres("reponse_incertaine", false) } else { apres("reponse", true) };
                json!({ "evt": "reponse", "texte": t, "incertaine": incertaine, "ms": ms() })
            }
        };
        if !s.ecrire(&ligne) {
            return ("client_parti", false);
        }
    }
}

// ------------------------------------------------------------------ serveur (tube nommé)

/// SID de l'utilisateur courant (« S-1-5-21-… »).
fn sid_courant() -> Option<String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    // SAFETY : tampon local aligné (u64) assez grand pour un TOKEN_USER et son SID ; la chaîne
    // rendue est copiée puis libérée ; jeton fermé avant de sortir.
    unsafe {
        let mut jeton = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut jeton).ok()?;
        let mut tampon = [0u64; 32];
        let mut n = 0u32;
        let r = GetTokenInformation(jeton, TokenUser, Some(tampon.as_mut_ptr().cast()), size_of_val(&tampon) as u32, &mut n);
        let _ = CloseHandle(jeton);
        r.ok()?;
        let user = &*tampon.as_ptr().cast::<TOKEN_USER>();
        let mut texte = windows::core::PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut texte).ok()?;
        let sid = texte.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(texte.0.cast())));
        sid.filter(|s| s.starts_with("S-1-") && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    }
}

/// Session Windows de ce processus (None : illisible).
fn session_windows() -> Option<u32> {
    let mut session = 0u32;
    // SAFETY : écrit un u32 local.
    unsafe { windows::Win32::System::RemoteDesktop::ProcessIdToSessionId(std::process::id(), &mut session) }.ok().map(|()| session)
}

/// Nom du tube pour cet utilisateur et cette session Windows.
fn nom_pour(qui: &str, session: Option<u32>) -> String {
    match session {
        Some(n) => format!(r"\\.\pipe\sooavoice-pilote-{qui}-s{n}"),
        None => format!(r"\\.\pipe\sooavoice-pilote-{qui}"),
    }
}

/// Nom du tube de l'utilisateur courant, dans sa session Windows : l'instance unique de
/// l'application est par session, son tube aussi (un hook ne parle jamais à l'application d'une
/// autre session). Le serveur et les clients (même programme) passent tous par ici.
pub fn nom_du_tube() -> String {
    let qui = sid_courant().unwrap_or_else(|| {
        let u: String = std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).take(40).collect();
        if u.is_empty() { "inconnu".into() } else { u }
    });
    nom_pour(&qui, session_windows())
}

/// Poignée d'une instance du tube, fermée à la destruction.
struct Instance(windows::Win32::Foundation::HANDLE);

// SAFETY : une poignée de tube s'utilise et se ferme depuis n'importe quel fil.
unsafe impl Send for Instance {}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY : poignée créée par CreateNamedPipeW, fermée une seule fois.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// Crée une instance du tube : accès lecture et écriture pour l'utilisateur courant seul, clients
/// distants refusés. `premiere` : échoue si un autre processus tient déjà ce nom.
fn creer_instance(nom: &str, premiere: bool) -> Result<Instance, String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAGS_AND_ATTRIBUTES, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT};
    use windows::core::PCWSTR;
    let sid = sid_courant().ok_or("utilisateur courant inconnu (SID illisible)")?;
    // Liste d'accès protégée (aucun héritage) : tout pour l'utilisateur courant, rien pour les autres.
    let sddl = crate::win::wide(&format!("D:P(A;;GA;;;{sid})"));
    let nom_w = crate::win::wide(nom);
    let ouverture = if premiere { FILE_FLAGS_AND_ATTRIBUTES(PIPE_ACCESS_DUPLEX.0 | FILE_FLAG_FIRST_PIPE_INSTANCE.0) } else { PIPE_ACCESS_DUPLEX };
    // SAFETY : chaînes terminées par zéro et vivantes pendant les appels ; le descripteur de
    // sécurité alloué par le système est libéré après la création du tube (qui le copie).
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), SDDL_REVISION_1, &mut sd, None)
            .map_err(|e| format!("descripteur de sécurité : {e}"))?;
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: false.into() };
        let h = CreateNamedPipeW(
            PCWSTR(nom_w.as_ptr()),
            ouverture,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            64 * 1024,
            64 * 1024,
            0,
            Some(&sa),
        );
        let err = windows::core::Error::from_thread();
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        if h.is_invalid() { Err(format!("création du tube : {err}")) } else { Ok(Instance(h)) }
    }
}

/// Attend un client sur cette instance (bloquant).
fn attendre_client(i: &Instance) -> bool {
    use windows::Win32::Foundation::ERROR_PIPE_CONNECTED;
    use windows::Win32::System::Pipes::ConnectNamedPipe;
    // SAFETY : poignée valide, appel synchrone sans structure partagée.
    match unsafe { ConnectNamedPipe(i.0, None) } {
        Ok(()) => true,
        // Client arrivé entre la création de l'instance et l'attente.
        Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
    }
}

/// Ce que fait une connexion (vu par la garde).
#[derive(Clone, Copy, PartialEq)]
enum Activite {
    /// Attend une requête du client.
    Lecture,
    /// Sert une requête (accord, essai : aucune limite ici).
    Requete,
    /// Écrit vers le client.
    Ecriture,
}

/// Connexions ouvertes d'un serveur : identifiant → (poignée, activité, depuis quand).
type Veilles = Mutex<HashMap<u64, (usize, Activite, Instant)>>;

/// Garde d'un serveur : annule la lecture d'une connexion sans requête depuis `INACTIF_MAX` et
/// l'écriture bloquée depuis `ECRITURE_MAX` ; le fil de la connexion la ferme alors lui-même.
/// S'arrête avec le serveur.
fn garder(veilles: std::sync::Weak<Veilles>) {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::IO::CancelIoEx;
    loop {
        std::thread::sleep(PAS_GARDE);
        let Some(v) = veilles.upgrade() else { break };
        let g = v.lock().unwrap_or_else(|e| e.into_inner());
        for (h, quoi, depuis) in g.values() {
            let trop = match quoi {
                Activite::Lecture => depuis.elapsed() > INACTIF_MAX,
                Activite::Ecriture => depuis.elapsed() > ECRITURE_MAX,
                Activite::Requete => false,
            };
            if trop {
                debug!(ecriture = *quoi == Activite::Ecriture, "sv-canal : connexion inerte fermée");
                // SAFETY : la poignée est vivante tant qu'elle figure dans la table (retirée sous
                // ce verrou avant sa fermeture) ; annule l'appel bloquant du fil de la connexion.
                let _ = unsafe { CancelIoEx(HANDLE(*h as *mut core::ffi::c_void), None) };
            }
        }
    }
}

/// Connexion d'un client : lecture et écriture de lignes JSON.
struct Lien {
    lecture: BufReader<File>,
    ecriture: File,
    poignee: windows::Win32::Foundation::HANDLE,
    veilles: Arc<Veilles>,
    id: u64,
    /// Lecture ou écriture en échec (client parti, ou connexion fermée par la garde).
    ferme: bool,
}

impl Lien {
    fn new(i: Instance, veilles: &Arc<Veilles>) -> Option<Self> {
        use std::os::windows::io::FromRawHandle;
        static SUIVANT: AtomicU64 = AtomicU64::new(0);
        let poignee = i.0;
        std::mem::forget(i);
        // SAFETY : la poignée appartient désormais à ce `File`, qui la fermera.
        let f = unsafe { File::from_raw_handle(poignee.0) };
        let ecriture = f.try_clone().ok()?;
        let id = SUIVANT.fetch_add(1, Ordering::SeqCst);
        let l = Self { lecture: BufReader::new(f), ecriture, poignee, veilles: veilles.clone(), id, ferme: false };
        l.marquer(Activite::Requete);
        Some(l)
    }

    fn marquer(&self, quoi: Activite) {
        self.veilles.lock().unwrap_or_else(|e| e.into_inner()).insert(self.id, (self.poignee.0 as usize, quoi, Instant::now()));
    }

    /// Requête suivante ; None : client parti (ou inerte trop longtemps). Ligne illisible : `Value::Null`.
    fn lire(&mut self) -> Option<Value> {
        if self.ferme {
            return None;
        }
        self.marquer(Activite::Lecture);
        let r = lire_ligne(&mut self.lecture);
        self.marquer(Activite::Requete);
        r
    }
}

impl Drop for Lien {
    fn drop(&mut self) {
        // Avant la fermeture de la poignée (champs détruits ensuite) : la garde ne la voit plus.
        self.veilles.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.id);
    }
}

/// Ligne JSON suivante ; None à la fin du flux ou sur une ligne trop longue.
fn lire_ligne(r: &mut impl BufRead) -> Option<Value> {
    loop {
        let mut ligne = Vec::new();
        let n = r.take(LIGNE_MAX).read_until(b'\n', &mut ligne).ok()?;
        if n == 0 || (n as u64 == LIGNE_MAX && ligne.last() != Some(&b'\n')) {
            return None;
        }
        if ligne.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        return Some(serde_json::from_slice(&ligne).unwrap_or(Value::Null));
    }
}

fn ecrire_ligne(w: &mut impl Write, v: &Value) -> bool {
    let mut l = v.to_string();
    l.push('\n');
    w.write_all(l.as_bytes()).and_then(|()| w.flush()).is_ok()
}

impl Sortie for Lien {
    fn ecrire(&mut self, v: &Value) -> bool {
        if self.ferme {
            return false;
        }
        self.marquer(Activite::Ecriture);
        let ok = ecrire_ligne(&mut self.ecriture, v);
        self.marquer(Activite::Requete);
        self.ferme = !ok;
        ok
    }

    fn present(&mut self) -> bool {
        if self.ferme {
            return false;
        }
        use windows::Win32::System::Pipes::PeekNamedPipe;
        let mut dispo = 0u32;
        // SAFETY : poignée vivante tant que `self` ; rien n'est lu, seule la taille en attente.
        unsafe { PeekNamedPipe(self.poignee, None, 0, None, Some(&mut dispo), None) }.is_ok()
    }
}

fn panique(e: &(dyn std::any::Any + Send)) -> String {
    e.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| e.downcast_ref::<String>().cloned()).unwrap_or_default()
}

/// Sert le tube `nom` : la première instance est créée ici (erreur rendue), puis le fil
/// `sv-canal` accueille les clients, un fil par connexion.
#[cfg(test)]
pub fn servir(nom: String, etat: Arc<Etat>) -> Result<(), String> {
    servir_jusqu_a(nom, etat, None)
}

/// `servir` ; `fin` est lâché quand le fil `sv-canal` s'arrête (tube perdu, paniques répétées).
fn servir_jusqu_a(nom: String, etat: Arc<Etat>, fin: Option<Sender<()>>) -> Result<(), String> {
    let premiere = creer_instance(&nom, true)?;
    std::thread::Builder::new()
        .name("sv-canal".into())
        .spawn(move || {
            let mut suivante = Some(premiere);
            let mut paniques = 0;
            let ouvertes = Arc::new(AtomicUsize::new(0));
            let veilles: Arc<Veilles> = Arc::default();
            let faible = Arc::downgrade(&veilles);
            if let Err(e) = std::thread::Builder::new().name("sv-canal-garde".into()).spawn(move || garder(faible)) {
                warn!("sv-canal : garde des connexions impossible : {e}");
            }
            loop {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| accueillir(&nom, &etat, &mut suivante, &ouvertes, &veilles)));
                match r {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => {
                        paniques += 1;
                        error!(paniques, "sv-canal : panique rattrapée ({})", panique(&*e));
                        if paniques >= PANIQUES_MAX {
                            break;
                        }
                    }
                }
            }
            error!("sv-canal : canal du pilote arrêté (essais et accords indisponibles tant qu'il n'est pas rouvert)");
            drop(fin);
        })
        .map(|_| ())
        .map_err(|e| format!("fil sv-canal impossible : {e}"))
}

/// Un tour d'accueil : attend un client, confie sa connexion à un fil. Faux : le tube est perdu.
fn accueillir(nom: &str, etat: &Arc<Etat>, suivante: &mut Option<Instance>, ouvertes: &Arc<AtomicUsize>, veilles: &Arc<Veilles>) -> bool {
    let instance = match suivante.take() {
        Some(i) => i,
        None => match creer_instance(nom, false) {
            Ok(i) => i,
            Err(e) => {
                warn!("sv-canal : {e}");
                return false;
            }
        },
    };
    if !attendre_client(&instance) {
        // Client reparti aussitôt : instance jetée, la suivante est créée au tour d'après.
        return true;
    }
    if ouvertes.load(Ordering::SeqCst) >= CONNEXIONS_MAX {
        warn!("sv-canal : trop de connexions ouvertes, connexion refusée");
        return true;
    }
    ouvertes.fetch_add(1, Ordering::SeqCst);
    let (etat, compte, veilles) = (etat.clone(), ouvertes.clone(), veilles.clone());
    let r = std::thread::Builder::new().name("sv-canal-client".into()).spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Some(mut lien) = Lien::new(instance, &veilles) else { return };
            while let Some(req) = lien.lire() {
                etat.traiter(&req, &mut lien);
            }
        }));
        compte.fetch_sub(1, Ordering::SeqCst);
        if let Err(e) = r {
            error!("sv-canal : panique rattrapée dans une connexion ({})", panique(&*e));
        }
    });
    if let Err(e) = r {
        ouvertes.fetch_sub(1, Ordering::SeqCst);
        warn!("sv-canal : fil de connexion impossible : {e}");
    }
    true
}

/// Bulle : le canal n'a pas pu être ouvert (ou a été perdu) malgré les nouveaux essais.
pub const CANAL_INDISPONIBLE: &str = "Canal du pilote indisponible : tout paiement, suppression ou envoi demandé à Claude sera refusé \
                                      (l'accord vocal ne peut pas lui être demandé). Si cela dure, redémarrez Sooavoice.";
/// Bulle : le canal est de nouveau ouvert après un avertissement.
pub const CANAL_RETABLI: &str = "Canal du pilote rétabli : les accords vocaux fonctionnent de nouveau.";

/// Rythme des nouveaux essais d'ouverture du tube.
#[derive(Clone, Copy)]
struct Reprise {
    /// Essais rapprochés avant d'avertir l'utilisateur, et leur écart.
    essais: u32,
    pas: Duration,
    /// Écart des essais suivants, sans fin (le canal revient dès que le nom est libre).
    pas_long: Duration,
}

const REPRISE: Reprise = Reprise { essais: 20, pas: Duration::from_millis(500), pas_long: Duration::from_secs(30) };

/// Garde le tube ouvert : création réessayée (nom encore tenu par un processus qui s'arrête),
/// `avertir` appelé si le canal reste indisponible puis quand il revient, tube rouvert s'il est
/// perdu. Ne rend jamais la main (fil dédié) ; un échec n'est jamais silencieux.
fn tenir_ouvert(nom: &str, etat: &Arc<Etat>, r: Reprise, avertir: &dyn Fn(&'static str, ToastKind)) {
    loop {
        let mut essai = 0u32;
        let rx = loop {
            let (tx, rx) = bounded::<()>(0);
            match servir_jusqu_a(nom.to_string(), etat.clone(), Some(tx)) {
                Ok(()) => break rx,
                Err(e) => {
                    essai += 1;
                    if essai == 1 {
                        warn!("canal du pilote indisponible, nouveaux essais : {e}");
                    }
                    if essai == r.essais {
                        error!("canal du pilote toujours indisponible après {essai} essais : {e}");
                        avertir(CANAL_INDISPONIBLE, ToastKind::Warning);
                    }
                    std::thread::sleep(if essai < r.essais { r.pas } else { r.pas_long });
                }
            }
        };
        info!(essais = essai + 1, "canal du pilote ouvert (tube nommé de l'utilisateur)");
        if essai >= r.essais {
            avertir(CANAL_RETABLI, ToastKind::Info);
        }
        // Rend la main quand le fil `sv-canal` s'arrête : le tube est alors rouvert.
        let _ = rx.recv();
        std::thread::sleep(r.pas);
    }
}

/// Démarre le canal dans l'application (jamais dans une sous-commande) : tube de l'utilisateur,
/// et relais des réponses de la conversation Claude vers les essais en cours. `session` : fichier
/// de l'identifiant de la conversation Claude du pilote ; `sink` : bulles si le canal manque ;
/// `geste` : appelé à chaque requête `geste` (geste injecté d'une sous-commande du pilote ; vrai :
/// fin des gestes).
pub fn demarrer(pilot: PilotHandle, session: Option<PathBuf>, sink: crate::types::EventSink, geste: impl Fn(bool, Option<&str>) -> Result<(), String> + Send + Sync + 'static) {
    let diffusion = pilot.diffusion().clone();
    let (tx, rx) = unbounded();
    claude::abonner(tx);
    let r = std::thread::Builder::new().name("sv-canal-claude".into()).spawn(move || {
        let mut derniere = None;
        for r in rx {
            // Mesure de bout en bout : fin de la parole → demande écrite → réponse de Claude.
            if let Some((etape, segment, origine, depuis_fin_parole_ms)) = mesurer_releve(&diffusion, &mut derniere, &r, Instant::now()) {
                info!(segment, origine, etape, depuis_fin_parole_ms, "pilote : conversation Claude, depuis la fin de la parole");
            }
            diffusion.diffuser(match r {
                claude::Releve::Demande { ok, seq, attente } => Obs::Demande { ok, seq, attente },
                claude::Releve::Reponse(t) => Obs::Reponse(t),
            });
        }
    });
    if let Err(e) = r {
        warn!("canal du pilote : relais des réponses de Claude impossible : {e}");
    }
    let nom = nom_du_tube();
    let etat = Arc::new(Etat::new(pilot, fichier_destinataires()).avec_session(session).avec_geste(geste));
    let bulles = sink.clone();
    let r = std::thread::Builder::new().name("sv-canal-veille".into()).spawn(move || {
        tenir_ouvert(&nom, &etat, REPRISE, &|texte, kind| bulles.send(AppEvent::Notify { text: texte.into(), kind }));
    });
    if let Err(e) = r {
        error!("canal du pilote indisponible : fil de veille impossible : {e}");
        sink.send(AppEvent::Notify { text: CANAL_INDISPONIBLE.into(), kind: ToastKind::Warning });
    }
}

// ------------------------------------------------------------------ client

/// Vrai si l'erreur dit que l'application ne tourne pas (tube absent).
pub fn absent(e: &str) -> bool {
    e == ABSENT
}

fn ouvrir(nom: &str) -> Result<File, String> {
    const ERROR_PIPE_BUSY: i32 = 231;
    for _ in 0..40 {
        match std::fs::OpenOptions::new().read(true).write(true).open(nom) {
            Ok(f) => return Ok(f),
            // Toutes les instances sont prises : la suivante arrive dans un instant.
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(ABSENT.into()),
            Err(e) => return Err(format!("canal du pilote inaccessible : {e}")),
        }
    }
    Err("canal du pilote occupé".into())
}

/// Programme du processus qui sert le tube ouvert (None : inconnu).
fn programme_du_serveur(f: &File) -> Option<PathBuf> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    // SAFETY : poignée du fichier ouvert, vivante le temps de l'appel ; tampon local ; poignée du
    // processus fermée avant de sortir.
    unsafe {
        let mut pid = 0u32;
        GetNamedPipeServerProcessId(HANDLE(f.as_raw_handle()), &mut pid).ok()?;
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let r = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..n as usize])))
    }
}

/// Les deux chemins désignent le même fichier programme.
fn meme_programme(a: &Path, b: &Path) -> bool {
    let net = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().to_lowercase();
    !a.as_os_str().is_empty() && net(a) == net(b)
}

/// Envoie la requête, puis rend les lignes reçues (lues dans un fil : la lecture d'un tube n'a
/// pas de délai). `serveur` : programme qui doit servir le tube ; un autre (n'importe quel
/// processus peut créer ce tube quand l'application ne tourne pas) vaut « application absente »,
/// et rien ne lui est écrit. `derniere` : vrai pour la dernière ligne attendue ; la connexion est
/// fermée aussitôt après (sinon elle resterait ouverte jusqu'à la garde d'inactivité du serveur,
/// 120 s, et quelques requêtes rapprochées, comme les renouvellements du préavis d'un ordre,
/// suffiraient à atteindre `CONNEXIONS_MAX`).
fn lignes(nom: &str, req: &Value, serveur: Option<&Path>, derniere: fn(&Value) -> bool) -> Result<Receiver<Value>, String> {
    let mut f = ouvrir(nom)?;
    if let Some(attendu) = serveur
        && !programme_du_serveur(&f).is_some_and(|p| meme_programme(&p, attendu))
    {
        return Err(ABSENT.into());
    }
    if !ecrire_ligne(&mut f, req) {
        return Err("canal du pilote : requête non envoyée".into());
    }
    let (tx, rx) = unbounded();
    std::thread::Builder::new()
        .name("sv-canal-lecture".into())
        .spawn(move || {
            let mut r = BufReader::new(f);
            while let Some(v) = lire_ligne(&mut r) {
                let fin = derniere(&v);
                if tx.send(v).is_err() || fin {
                    break;
                }
            }
        })
        .map_err(|e| format!("canal du pilote : {e}"))?;
    Ok(rx)
}

fn reponse_ou_erreur(rx: &Receiver<Value>, limite: Instant) -> Result<Value, String> {
    match rx.recv_deadline(limite) {
        Ok(Value::Null) => Err("canal du pilote : réponse illisible".into()),
        Ok(v) => Ok(v),
        Err(RecvTimeoutError::Timeout) => Err("canal du pilote : pas de réponse dans le délai".into()),
        Err(RecvTimeoutError::Disconnected) => Err("canal du pilote : connexion fermée sans réponse".into()),
    }
}

/// Une requête, une réponse, sur le tube de l'utilisateur. La réponse est rendue telle quelle :
/// une requête refusée contient un champ `erreur`. Erreur `ABSENT` (voir `absent`) si
/// l'application ne tourne pas.
pub fn demander(req: &Value, delai: Duration) -> Result<Value, String> {
    demander_sur(&nom_du_tube(), req, delai)
}

pub fn demander_sur(nom: &str, req: &Value, delai: Duration) -> Result<Value, String> {
    let limite = Instant::now() + delai;
    reponse_ou_erreur(&lignes(nom, req, None, |_| true)?, limite)
}

/// `demander`, à l'application et à elle seule : le tube doit être servi par ce même programme
/// (`sooavoice.exe` qui lance le hook est celui de l'application). Pour un accord : un autre
/// processus qui aurait pris le nom du tube ne peut pas répondre « oui ».
pub fn demander_a_l_application(req: &Value, delai: Duration) -> Result<Value, String> {
    let moi = std::env::current_exe().map_err(|_| ABSENT.to_string())?;
    demander_au_programme(&nom_du_tube(), req, delai, &moi)
}

pub fn demander_au_programme(nom: &str, req: &Value, delai: Duration, serveur: &Path) -> Result<Value, String> {
    let limite = Instant::now() + delai;
    reponse_ou_erreur(&lignes(nom, req, Some(serveur), |_| true)?, limite)
}

/// Requête `essai` : `sur` reçoit chaque événement, dans l'ordre ; rend l'événement `fin`.
pub fn suivre(req: &Value, delai: Duration, sur: impl FnMut(&Value)) -> Result<Value, String> {
    suivre_sur(&nom_du_tube(), req, delai, sur)
}

pub fn suivre_sur(nom: &str, req: &Value, delai: Duration, mut sur: impl FnMut(&Value)) -> Result<Value, String> {
    let limite = Instant::now() + delai;
    let rx = lignes(nom, req, None, |v| v.get("erreur").is_some() || v.get("evt").and_then(Value::as_str) == Some("fin"))?;
    loop {
        let v = reponse_ou_erreur(&rx, limite)?;
        if let Some(e) = v.get("erreur").and_then(Value::as_str) {
            return Err(format!("canal du pilote : {e}"));
        }
        sur(&v);
        if v.get("evt").and_then(Value::as_str) == Some("fin") {
            return Ok(v);
        }
    }
}

/// Ligne affichée par `pilote-essai` pour un événement du canal. La fin se termine par UNE ligne
/// lisible par une machine : `[mesures] {…}` (JSON : motif, `ok`, constat, ouverture, durées en ms
/// depuis l'injection, `null` pour une étape non atteinte ; sens des champs en tête de ce fichier).
pub fn ligne_essai(v: &Value) -> String {
    let texte = |c: &str| v.get(c).and_then(Value::as_str).unwrap_or_default();
    let ms = v.get("ms").and_then(Value::as_u64).unwrap_or(0);
    let vrai = |c: &str| v.get(c).and_then(Value::as_bool) == Some(true);
    match texte("evt") {
        "traite" if vrai("differe") => format!("[traité] {} : RIEN N'EST ENCORE FAIT, la suite est attendue ({ms} ms)", texte("resultat")),
        "traite" => format!("[traité] {} ({ms} ms)", texte("resultat")),
        "differee" => {
            if vrai("ok") {
                format!("[différée] demande partie après la fin de la tâche ({ms} ms)")
            } else {
                format!("[différée] demande NON partie après la fin de la tâche ({ms} ms)")
            }
        }
        "ouverture" => {
            let quoi = match texte("constat") {
                "constatee" => "faite et constatée",
                "non_verifiee" => "lancée, effet non vérifié",
                _ => "en échec",
            };
            format!("[ouverture avant Claude] {quoi} ; ne dit rien de la demande elle-même ({ms} ms)")
        }
        "resultat" => {
            let quoi = match texte("constat") {
                "fait_constate" => "fait et constaté",
                "fait_non_verifie" => "fait, effet non vérifié",
                _ => "échec",
            };
            let note = if texte("note").is_empty() { String::new() } else { format!(" : {}", texte("note")) };
            format!("[résultat] {quoi}{note} ({ms} ms)")
        }
        "bulle" => format!("[bulle {}] {} ({ms} ms)", texte("genre"), texte("texte")),
        "voix" => {
            let muette = if v.get("voix_active").and_then(Value::as_bool) == Some(false) {
                " (non dit : voix coupée, réunion, session verrouillée ou accord vocal en cours)"
            } else {
                ""
            };
            format!("[voix] {}{muette} ({ms} ms)", texte("texte"))
        }
        "voix_debut" => format!("[voix] premier son sorti ({ms} ms)"),
        "voix_perdue" => format!("[voix] texte non dit en entier : coupé, abandonné ou en échec ({ms} ms)"),
        "question" => format!("[question] {} ({ms} ms)", texte("texte")),
        "demande" => {
            if vrai("ok") {
                format!("[demande] écrite dans la conversation Claude ({ms} ms)")
            } else {
                format!("[demande] non écrite dans la conversation Claude ({ms} ms)")
            }
        }
        "lecture" => {
            if vrai("ok") {
                format!("[lecture] réponse de ChatGPT relevée, {} caractères à dire ; pas encore dite ({ms} ms)", v.get("caracteres").and_then(Value::as_u64).unwrap_or(0))
            } else {
                format!("[lecture] réponse de ChatGPT non lue : {} ({ms} ms)", texte("motif"))
            }
        }
        "lecture_dite" => {
            if vrai("ok") {
                format!("[lecture] réponse de ChatGPT dite en entier par la voix ({ms} ms)")
            } else {
                format!("[lecture] réponse de ChatGPT coupée ou perdue avant sa fin ({ms} ms)")
            }
        }
        "reponse" => {
            let doute = if vrai("incertaine") {
                "\n[attention] une demande antérieure était encore en cours : cette réponse peut être la sienne (non vérifié)"
            } else {
                ""
            };
            format!("[réponse] {}{doute}\n[durée] réponse de Claude {ms} ms après l'injection", texte("texte"))
        }
        "fin" => {
            let quoi = match texte("motif") {
                "traite" => "phrase traitée sans passer par Claude",
                "tache" => "tâche Freefall terminée",
                "reponse" => "réponse de Claude reçue",
                "reponse_incertaine" => "réponse reçue, peut-être celle d'une demande antérieure",
                "lecture" => "réponse de ChatGPT dite en entier",
                "lecture_echec" => "réponse de ChatGPT non lue",
                "lecture_non_dite" => "réponse de ChatGPT relevée mais NON dite (voix coupée, réunion, session verrouillée ou accord en cours)",
                "lecture_coupee" => "réponse de ChatGPT coupée ou perdue avant sa fin",
                "lecture_en_cours" => "délai écoulé pendant la lecture de la réponse de ChatGPT",
                "claude_echec" => "demande non écrite dans la conversation Claude",
                "delai" => "délai écoulé sans réponse",
                "vide" => "phrase vide",
                autre => autre,
            };
            // « abouti » : le chemin est allé à son terme ; ce qui est FAIT se lit dans le constat.
            let issue = if vrai("ok") { "abouti" } else { "non abouti" };
            let constat = match texte("constat") {
                "fait_constate" => " (fait et constaté)",
                "fait_non_verifie" => " (fait, effet NON vérifié)",
                "echec" => " (ordre en échec)",
                "non_verifiable" => " (ce qui a été fait n'est PAS constaté par Sooavoice)",
                _ => "",
            };
            let ouverture = match texte("ouverture") {
                "constatee" => "\n[ouverture avant Claude] faite et constatée",
                "non_verifiee" => "\n[ouverture avant Claude] lancée, effet NON vérifié",
                "echec" => "\n[ouverture avant Claude] en échec",
                _ => "",
            };
            let mut m = v.get("mesures").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
            m["motif"] = json!(texte("motif"));
            m["ok"] = json!(vrai("ok"));
            m["constat"] = json!(if texte("constat").is_empty() { "aucun" } else { texte("constat") });
            m["ouverture"] = json!(if texte("ouverture").is_empty() { "aucune" } else { texte("ouverture") });
            m["total_ms"] = json!(ms);
            format!("[fin] {quoi} : {issue}{constat}{ouverture}\n[durée] {ms} ms au total\n[mesures] {m}")
        }
        _ => format!("[?] {v}"),
    }
}

/// Code de sortie de `pilote-essai` d'après l'événement `fin` : 0 chemin allé à son terme (`ok`),
/// 3 délai sans réponse, 1 refus ou échec.
pub fn code_essai(fin: &Value) -> i32 {
    if fin.get("ok").and_then(Value::as_bool) == Some(true) {
        0
    } else if fin.get("motif").and_then(Value::as_str) == Some("delai") {
        3
    } else {
        1
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pilot::quick::QuickCommand;
    use crate::pilot::verrou::empreinte;
    use crate::pilot::{Desktop, PilotEnv, fake_command};
    use crate::types::{EventSink, PilotBrain, PilotSettings};

    /// Voix simulée : où en est chaque texte confié (absent : pas encore de son).
    type FausseVoix = Arc<Mutex<HashMap<u64, Suivi>>>;

    fn suivi_de(v: &FausseVoix, n: u64) -> Suivi {
        v.lock().unwrap().get(&n).copied().unwrap_or(Suivi::Attente)
    }

    /// Bureau des tests : n'agit pas ; la conversation Claude accepte tout ; voix simulée. Comme
    /// le vrai, un raccourci est fait sans constat, une ouverture est constatée ; « NAVETTE »
    /// dans la demande : la réponse de ChatGPT n'arrive jamais ; « REFUS » dans une demande à
    /// Claude : la conversation la refuse.
    struct Bureau(FausseVoix, Arc<Mutex<String>>);

    /// Sort de la réponse de ChatGPT confiée à la voix simulée du banc.
    const LECTURE_DITE: u64 = 0;
    const LECTURE_MUETTE: u64 = 1;
    const LECTURE_COUPEE: u64 = 2;

    impl Desktop for Bureau {
        fn voix_suivi(&mut self, n: u64) -> Suivi {
            suivi_de(&self.0, n)
        }
        fn quick(&mut self, cmd: &QuickCommand) -> Result<crate::pilot::quick::Effet, String> {
            let ouverture = matches!(cmd, QuickCommand::Open { .. } | QuickCommand::Url { .. } | QuickCommand::Chrome { .. });
            Ok(crate::pilot::quick::Effet { verifie: ouverture, ..Default::default() })
        }
        fn escape_twice(&mut self) {}
        fn session(&mut self, cmd: &claude::Cmd, _dir: PathBuf, _pc_md: PathBuf) -> Result<Option<String>, String> {
            if matches!(cmd, claude::Cmd::Say(t) if t.contains("REFUS")) { Err("conversation indisponible".into()) } else { Ok(None) }
        }
        fn delegate(&mut self, plan: &crate::pilot::delegate::Plan) -> Result<(), String> {
            *self.1.lock().unwrap() = plan.text.clone();
            Ok(())
        }
        fn chatgpt_reader(&mut self) -> Result<crate::pilot::delegate::Lecteur, String> {
            let demande = self.1.lock().unwrap().clone();
            Ok(Box::new(move |abandon, _| {
                while demande.contains("NAVETTE") && !abandon.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                if demande.contains("NAVETTE") { Err(crate::pilot::chatgpt::ABANDON.into()) } else { Ok("Trois petits chats.".into()) }
            }))
        }
    }

    struct Banc {
        pilot: PilotHandle,
        etat: Arc<Etat>,
        dir: PathBuf,
        /// Sort de la prochaine réponse de ChatGPT à lire (`LECTURE_*`).
        lecture: Arc<AtomicU64>,
        /// Les événements du pilote sont rendus à l'observateur, comme le fait l'App.
        _app: std::thread::JoinHandle<()>,
    }

    impl Banc {
        fn new(tag: &str, cerveau: PilotBrain) -> Self {
            let dir = std::env::temp_dir().join(format!("sooavoice-canal-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let s = PilotSettings { command: fake_command(), check_model: false, warm_up: false, stop_grace_s: 1, cerveau, ..Default::default() };
            let (tx, rx) = unbounded();
            let voix = FausseVoix::default();
            let env = PilotEnv {
                desktop: Box::new(Bureau(voix.clone(), Arc::default())),
                record: None,
                work_dir: dir.clone(),
                status_file: None,
                freefall_config: None,
                log_text: false,
                kb: None,
            };
            let pilot = PilotHandle::spawn(s, env, EventSink::detached(tx)).unwrap();
            pilot.set_active(true);
            pilot.set_voix_possible(true);
            pilot.set_sans_touche(true);
            let (p, v) = (pilot.clone(), voix.clone());
            let lecture: Arc<AtomicU64> = Arc::default();
            let sort = lecture.clone();
            let app = std::thread::spawn(move || {
                // Ce que fait l'App : chaque texte à dire est confié à la voix (simulée : dit
                // aussitôt), sauf pendant un accord, où seule sa question l'est (300 ms de parole).
                let mut n = 0u64;
                let mut accord = false;
                let dire = |texte: &str, n: &mut u64, accord: bool| {
                    for t in crate::pilot::parole::dits(texte) {
                        let numero = (!accord).then(|| {
                            *n += 1;
                            let t = Instant::now();
                            v.lock().unwrap().insert(*n, Suivi::Dit { debut: t, fin: t });
                            *n
                        });
                        voix_observee(&p, &t, numero, false);
                    }
                };
                for ev in rx {
                    observer(&p, &ev);
                    match ev {
                        AppEvent::Pilot(PilotEvent::Dire(t)) | AppEvent::Pilot(PilotEvent::Question(Some(t))) => dire(&t, &mut n, accord),
                        // Réponse de ChatGPT : dite en 200 ms, coupée après 200 ms, ou jamais
                        // confiée à la voix (comme en réunion).
                        AppEvent::Pilot(PilotEvent::Lire(t)) => {
                            let sort = sort.load(Ordering::SeqCst);
                            if sort == LECTURE_MUETTE || accord {
                                voix_observee(&p, &t, None, true);
                                continue;
                            }
                            n += 1;
                            let (v, lu) = (v.clone(), n);
                            voix_observee(&p, &t, Some(lu), true);
                            std::thread::spawn(move || {
                                let debut = Instant::now();
                                v.lock().unwrap().insert(lu, Suivi::EnCours { debut });
                                std::thread::sleep(Duration::from_millis(200));
                                let fin = if sort == LECTURE_COUPEE { Suivi::Perdu } else { Suivi::Dit { debut, fin: Instant::now() } };
                                v.lock().unwrap().insert(lu, fin);
                            });
                        }
                        AppEvent::Pilot(PilotEvent::Question(None)) => accord = false,
                        AppEvent::Pilot(PilotEvent::QuestionAccord { id, texte, consigne }) => {
                            accord = true;
                            n += 2;
                            let (q, c) = (n - 1, n);
                            p.question_confiee(id, q, c);
                            voix_observee(&p, &format!("{texte} {consigne}"), Some(q), false);
                            let v = v.clone();
                            std::thread::spawn(move || {
                                let debut = Instant::now();
                                v.lock().unwrap().insert(q, Suivi::EnCours { debut });
                                std::thread::sleep(Duration::from_millis(300));
                                let fin = Instant::now();
                                v.lock().unwrap().insert(q, Suivi::Dit { debut, fin });
                                v.lock().unwrap().insert(c, Suivi::Dit { debut: fin, fin });
                            });
                        }
                        _ => {}
                    }
                }
            });
            let mut etat = Etat::new(pilot.clone(), Some(dir.join("destinataires.txt")));
            etat.suivi = Box::new(move |n| suivi_de(&voix, n));
            Self { pilot, etat: Arc::new(etat), dir, lecture, _app: app }
        }
    }

    impl Drop for Banc {
        fn drop(&mut self) {
            self.pilot.shutdown();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// Sortie enregistrée ; `parti` : le client a fermé sa connexion.
    #[derive(Default)]
    struct Rec {
        lignes: Vec<Value>,
        parti: bool,
    }

    impl Sortie for Rec {
        fn ecrire(&mut self, v: &Value) -> bool {
            self.lignes.push(v.clone());
            !self.parti
        }
        fn present(&mut self) -> bool {
            !self.parti
        }
    }

    fn une(etat: &Etat, req: Value) -> Value {
        let mut s = Rec::default();
        etat.traiter(&req, &mut s);
        assert_eq!(s.lignes.len(), 1, "{:?}", s.lignes);
        s.lignes.remove(0)
    }

    fn evts(s: &Rec) -> Vec<&str> {
        s.lignes.iter().map(|l| l["evt"].as_str().unwrap_or("?")).collect()
    }

    /// Les empreintes viennent du verrou (qui classe les envois) : le canal doit les accepter
    /// telles quelles, sinon aucun destinataire confirmé ne serait jamais reconnu.
    #[test]
    fn empreintes_du_verrou_acceptees() {
        // Vecteur de référence de SHA-256 (« abc »).
        assert_eq!(empreinte(" ABC\n"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(empreinte_valide(&empreinte("destinataire d'essai")), Some(empreinte("destinataire d'essai")));
        assert_eq!(empreinte_valide(&empreinte("x").to_uppercase()), Some(empreinte("x")));
        assert_eq!(empreinte_valide("abc"), None);
        assert_eq!(empreinte_valide(&"g".repeat(64)), None);
    }

    #[test]
    fn destinataires_retenus_sans_doublon() {
        let dir = std::env::temp_dir().join(format!("sooavoice-canal-dest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let f = dir.join("sous").join("liste.txt");
        assert!(destinataires(&f).is_empty());
        let (a, b) = (empreinte("premier"), empreinte("second"));
        retenir(&f, &[a.clone(), a.to_uppercase(), "pas une empreinte".into()]).unwrap();
        retenir(&f, &[a.clone(), b.clone()]).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), format!("{a}\n{b}\n"));
        assert_eq!(destinataires(&f), HashSet::from([a, b]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn journal_sans_adresse_ni_texte() {
        assert_eq!(resume_pour_journal("envoi à nom@domaine du\ndevis"), "envoi à ‹masqué› du devis");
        assert_eq!(resume_pour_journal("ouvre https://exemple.test/x"), "ouvre ‹masqué›");
        // Nom propre, montant, domaine nu, fichier : masqués ; la ponctuation de fin ne masque rien.
        assert_eq!(resume_pour_journal("Paiement de 120 € à Untel sur exemple.test, facture.pdf."), "Paiement de ‹masqué› ‹masqué› à ‹masqué› sur ‹masqué› ‹masqué›");
        assert_eq!(resume_pour_journal("suppression définitive de fichiers."), "suppression définitive de fichiers.");
        assert!(resume_pour_journal(&"mot ".repeat(100)).chars().count() <= 81);
        assert_eq!(nom_d_outil("mcp__serveur__outil"), "mcp__serveur__outil");
        assert_eq!(nom_d_outil("Bash rm -rf \"x\""), "Bashrm-rfx");
        assert_eq!(nom_d_outil(""), "?");
    }

    #[test]
    fn comptes_rendus_en_echec() {
        for r in [
            "ordre simple refusé : x (y)",
            "demande à la session Claude refusée : z",
            "ignorée : mode pilote quitté",
            "tâche non lancée : m",
            "Eny : rien à confirmer",
            "vide : rien à faire",
            "Eny ignoré : un essai ne peut pas confirmer",
        ] {
            assert!(echec(r), "{r}");
        }
        for r in ["ordre simple : Ctrl+Tab", "demande à la session Claude", "rangement : mosaïque", "accord : oui"] {
            assert!(!echec(r), "{r}");
        }
    }

    #[test]
    fn memoire_en_ram() {
        let b = Banc::new("memoire", PilotBrain::Freefall);
        assert_eq!(une(&b.etat, json!({"type": "memoire_lire", "cle": "contexte"})), json!({"valeur": null}));
        assert_eq!(une(&b.etat, json!({"type": "memoire_ecrire", "cle": "contexte", "valeur": {"n": 1, "l": ["a"]}})), json!({}));
        assert_eq!(une(&b.etat, json!({"type": "memoire_lire", "cle": "contexte"})), json!({"valeur": {"n": 1, "l": ["a"]}}));
        // Valeur nulle : clé supprimée.
        une(&b.etat, json!({"type": "memoire_ecrire", "cle": "contexte", "valeur": null}));
        assert_eq!(une(&b.etat, json!({"type": "memoire_lire", "cle": "contexte"})), json!({"valeur": null}));
        // Limites : clé, valeur, nombre de clés.
        assert!(une(&b.etat, json!({"type": "memoire_ecrire", "cle": "c".repeat(65), "valeur": 1}))["erreur"].is_string());
        assert!(une(&b.etat, json!({"type": "memoire_ecrire", "cle": "gros", "valeur": "x".repeat(VALEUR_MAX)}))["erreur"].is_string());
        for i in 0..CLES_MAX {
            assert_eq!(une(&b.etat, json!({"type": "memoire_ecrire", "cle": format!("c{i}"), "valeur": i})), json!({}));
        }
        assert!(une(&b.etat, json!({"type": "memoire_ecrire", "cle": "de trop", "valeur": 1}))["erreur"].is_string());
        // Une clé existante se remplace encore.
        assert_eq!(une(&b.etat, json!({"type": "memoire_ecrire", "cle": "c0", "valeur": "neuf"})), json!({}));
        assert!(une(&b.etat, json!({"type": "inconnu"}))["erreur"].is_string());
        assert!(une(&b.etat, Value::Null)["erreur"].is_string());
        // Hooks : outil signalé ; réponse refusée sans fil `sv-claude` (le hook garde son fichier).
        assert_eq!(une(&b.etat, json!({"type": "outil", "nom": "Bash"})), json!({}));
        assert!(une(&b.etat, json!({"type": "reponse", "id": "1", "texte": "Fait."}))["erreur"].is_string());
        assert!(une(&b.etat, json!({"type": "reponse"}))["erreur"].is_string());
        assert_eq!(une(&b.etat, json!({"type": "reponse", "texte": "  "})), json!({}));
    }

    /// Contre-relecture (B1) : un geste de `pilote-souris` ou `pilote-ui` prévient l'application
    /// avant de partir ; la réponse n'arrive qu'une fois le tampon invalidé.
    #[test]
    fn geste_annonce_avant_de_partir() {
        let b = Banc::new("geste", PilotBrain::Freefall);
        let n = Arc::new(AtomicU64::new(0));
        let m = n.clone();
        let fins = Arc::new(AtomicU64::new(0));
        let f = fins.clone();
        let etat = Etat::new(b.pilot.clone(), None).avec_geste(move |fin, _| {
            if fin { &f } else { &m }.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
        assert_eq!(une(&etat, json!({"type": "geste"})), json!({}));
        assert_eq!((n.load(Ordering::SeqCst), fins.load(Ordering::SeqCst)), (1, 0));
        // Fin des gestes de la sous-commande (contre-relecture V2).
        assert_eq!(une(&etat, json!({"type": "geste", "fin": true})), json!({}));
        assert_eq!((n.load(Ordering::SeqCst), fins.load(Ordering::SeqCst)), (1, 1));
        // L'application ne peut pas le prendre en compte à temps : erreur, le geste ne part pas.
        let refuse = Etat::new(b.pilot.clone(), None).avec_geste(|_, _| Err("occupé".into()));
        assert_eq!(une(&refuse, json!({"type": "geste"})), json!({"erreur": "occupé"}));
        // Sans réglage, la requête est acquittée sans rien faire.
        assert_eq!(une(&b.etat, json!({"type": "geste"})), json!({}));
    }

    #[test]
    fn destinataires_connus() {
        let b = Banc::new("connu", PilotBrain::Freefall);
        let (a, c) = (empreinte("premier"), empreinte("autre"));
        retenir(&b.dir.join("destinataires.txt"), &[a.clone()]).unwrap();
        assert_eq!(une(&b.etat, json!({"type": "connu", "empreintes": [a, c, "n'importe quoi"]})), json!({"connus": [true, false, false]}));
        assert!(une(&b.etat, json!({"type": "connu"}))["erreur"].is_string());
    }

    #[test]
    fn accord_mal_forme_refuse_sans_question() {
        let b = Banc::new("accordinvalide", PilotBrain::Freefall);
        let base = json!({"type": "accord", "categorie": "envoi", "question": "Envoyer le devis ?", "resume": "envoi", "delai_s": 5});
        let avec = |c: &str, v: Value| {
            let mut r = base.clone();
            r[c] = v;
            une(&b.etat, r)
        };
        for r in [
            avec("categorie", json!("lecture")),
            avec("question", json!("  ")),
            avec("question", json!("x".repeat(QUESTION_MAX + 1))),
            // Rien que la voix ne dirait pas en entier : plusieurs lignes, liste, code, caractère
            // sans nom dit, question trop longue une fois épelée.
            avec("question", json!("Supprimer définitivement :\n- A\n- B\nConfirmer ?")),
            avec("question", json!("Lancer `rm` ?")),
            avec("question", json!("Envoyer le fichier a|b ?")),
            avec("question", json!(format!("Supprimer {} ?", "_".repeat(40)))),
            avec("question", json!("?!…")),
            avec("retenir", Value::Array(vec![json!(empreinte("x")); EMPREINTES_MAX + 1])),
            avec("retenir", json!(["abc"])),
            avec("retenir", json!("abc")),
        ] {
            assert_eq!((r["accorde"].as_bool(), r["motif"].as_str()), (Some(false), Some("invalide")), "{r}");
        }
        let d = lire_accord(&avec_delai(&base, 900), None).unwrap();
        assert_eq!(d.delai, Duration::from_secs(ACCORD_DELAI_MAX_S));
        // Montant, adresse, ponctuation française : dits tels quels.
        let mut r = base.clone();
        r["question"] = json!("Payer 120,50 € à « la boutique » (commande n° 3) sur exemple.test/panier ? C'est d'accord ?");
        assert_eq!(lire_accord(&r, None).unwrap().question, r["question"].as_str().unwrap());
        // Caractère que la voix tairait : épelé dans la question dite et affichée, jamais perdu.
        r["question"] = json!("Supprimer C:\\Temp\\notes_v2 [copie] ?");
        assert_eq!(
            lire_accord(&r, None).unwrap().question,
            "Supprimer C: barre oblique inverse Temp barre oblique inverse notes tiret bas v2 crochet ouvrant copie crochet fermant ?"
        );
    }

    /// Rencontre du verrou et du canal : toute question que le verrou produit doit pouvoir être
    /// posée (sinon l'action serait impossible même avec un oui), dite en entier, et ses empreintes
    /// acceptées quel que soit le nombre de destinataires.
    #[test]
    fn questions_du_verrou_acceptees() {
        use crate::pilot::verrou::{self, Categorie, Contexte, Onglets, Verdict as Avis};
        let (onglets, connus, variables) = (Onglets::default(), HashSet::new(), HashMap::new());
        let courant = PathBuf::from(r"C:\Users\u\Documents");
        let ctx = Contexte {
            onglets: &onglets,
            connus: &connus,
            temporaires: &[],
            proteges: &[],
            secrets: &[],
            exe: Path::new(r"C:\Program Files\Sooavoice\sooavoice.exe"),
            courant: Some(&courant),
            variables: &variables,
            premier_plan: None,
            onglet_inconnu_refuse: false,
            disque: None,
        };
        let nom = |c: Categorie| match c {
            Categorie::Paiement => "paiement",
            Categorie::Suppression => "suppression",
            Categorie::Envoi => "envoi",
        };
        let quarante: Vec<String> = (0..40).map(|i| format!("destinataire_{i}@exemple.test")).collect();
        let appels = [
            ("Bash", json!({"command": "rm rapport_final.pdf"})),
            ("Bash", json!({"command": "rm 'notes #1 [copie]~.txt'"})),
            ("PowerShell", json!({"command": r"Remove-Item C:\Users\u\Documents\a_b*.txt"})),
            ("mcp__claude_ai_Gmail__send_message", json!({"to": "prenom_nom@exemple.test", "subject": "s", "body": "b"})),
            ("mcp__claude_ai_Gmail__send_message", json!({"to": quarante, "subject": "s", "body": "b"})),
        ];
        let mut accords = 0;
        for (outil, entree) in &appels {
            let Avis::Accord { categorie, question, resume, retenir } = verrou::classer(outil, entree, &ctx) else { continue };
            accords += 1;
            // La requête que le hook doit envoyer au canal pour ce verdict.
            let req = json!({"type": "accord", "categorie": nom(categorie), "question": question, "resume": resume, "retenir": retenir});
            let d = lire_accord(&req, None).unwrap_or_else(|r| panic!("{outil} : question du verrou refusée par le canal : {r}"));
            assert_eq!(d.retenir, retenir, "{outil}");
            // Rien de la question n'est tu : ce qui reste est dicible, et épelé une seule fois.
            assert!(d.question.chars().all(dicible), "{}", d.question);
            assert_eq!(epeler(&d.question).as_deref(), Ok(d.question.as_str()));
            assert!(!crate::voix::phrases(&d.question).is_empty());
        }
        assert!(accords >= 4, "le verrou doit demander un accord pour ces appels : {accords}");
        // Quarante destinataires inconnus : refus (ils ne peuvent pas tous être dits), aucun n'est retenu.
        assert!(matches!(verrou::classer(appels[4].0, &appels[4].1, &ctx), Avis::Refus { .. }));
    }

    fn avec_delai(base: &Value, s: u64) -> Value {
        let mut r = base.clone();
        r["delai_s"] = json!(s);
        r
    }

    /// Accord par le canal : la question est posée, un oui d'essai ne l'accorde pas, le délai refuse.
    #[test]
    fn accord_par_le_canal() {
        let b = Banc::new("accord", PilotBrain::Freefall);
        let abo = b.pilot.diffusion().abonner();
        let etat = b.etat.clone();
        let e = empreinte("destinataire");
        let req = json!({"type": "accord", "categorie": "envoi", "question": "Envoyer le devis ?", "resume": "envoi", "retenir": [e], "delai_s": 1});
        let fil = std::thread::spawn(move || une(&etat, req));
        let q = loop {
            match abo.rx.recv_timeout(Duration::from_secs(10)).expect("question attendue") {
                Obs::Question(q) => break q,
                _ => {}
            }
        };
        assert_eq!(q, "Envoyer le devis ? Dites oui ou non.");
        // Dite mot pour mot (jamais abrégée comme une réponse de Claude), et confiée à la voix.
        let dit = abo.rx.recv_timeout(Duration::from_secs(10));
        assert!(matches!(&dit, Ok(Obs::Voix { texte, numero: Some(_), lecture: false }) if *texte == q), "{dit:?}");
        // Un essai qui dit oui : ignoré ; l'accord tombe au délai.
        let mut s = Rec::default();
        b.etat.traiter(&json!({"type": "essai", "texte": "oui", "touche": true, "attendre_s": 10}), &mut s);
        assert!(s.lignes.iter().any(|l| l["evt"] == "bulle" && l["texte"].as_str().unwrap().contains("essai ne peut pas donner")), "{:?}", s.lignes);
        let r = fil.join().unwrap();
        assert_eq!(r, json!({"accorde": false, "motif": "delai", "retenu": false}));
        assert!(destinataires(&b.dir.join("destinataires.txt")).is_empty());
    }

    /// Le demandeur part pendant l'attente : accord abandonné, le pilote redevient libre.
    #[test]
    fn accord_abandonne_si_le_demandeur_part() {
        let b = Banc::new("accordparti", PilotBrain::Freefall);
        let mut s = Rec { parti: true, ..Default::default() };
        let t = Instant::now();
        b.etat.traiter(&json!({"type": "accord", "categorie": "paiement", "question": "Payer ?", "resume": "paiement", "delai_s": 30}), &mut s);
        assert_eq!(s.lignes[0]["motif"], "delai");
        assert!(t.elapsed() < Duration::from_secs(5));
        // Libre : une nouvelle demande n'est pas « occupe » (elle tombe à son propre délai).
        let r = une(&b.etat, json!({"type": "accord", "categorie": "paiement", "question": "Payer ?", "resume": "paiement", "delai_s": 1}));
        assert_eq!(r["motif"], "delai", "{r}");
    }

    /// Essai d'un ordre simple : traité, bulles et voix rendues, fin sans Claude.
    #[test]
    fn essai_d_un_ordre_simple() {
        let b = Banc::new("essai", PilotBrain::Freefall);
        let mut s = Rec::default();
        b.etat.traiter(&json!({"type": "essai", "texte": "Onglet suivant.", "touche": false, "attendre_s": 10}), &mut s);
        // Un raccourci est fait, mais son effet ne se constate pas : l'essai le dit sans lire le texte.
        assert_eq!(evts(&s), ["resultat", "traite", "fin"], "{:?}", s.lignes);
        assert_eq!((s.lignes[0]["constat"].as_str(), s.lignes[0]["note"].as_str()), (Some("fait_non_verifie"), Some("")));
        assert_eq!(s.lignes[1]["resultat"], "ordre simple : touches (non vérifié)");
        let fin = &s.lignes[2];
        assert_eq!((fin["motif"].as_str(), fin["ok"].as_bool(), fin["constat"].as_str()), (Some("traite"), Some(true), Some("fait_non_verifie")), "{fin}");
        assert!(fin["mesures"]["traite_ms"].is_u64() && fin["mesures"]["reponse_ms"].is_null() && fin["mesures"]["voix_debut_ms"].is_null(), "{fin}");
        assert_eq!(code_essai(fin), 0);
        // Une ouverture constatée : « fait et constaté ».
        let mut s = Rec::default();
        b.etat.traiter(&json!({"type": "essai", "texte": "Ouvre la calculatrice.", "attendre_s": 10}), &mut s);
        assert_eq!(evts(&s), ["resultat", "traite", "fin"], "{:?}", s.lignes);
        assert_eq!(s.lignes[1]["resultat"], "ordre simple : ouverture (fenêtre constatée)");
        assert_eq!((s.lignes[2]["ok"].as_bool(), s.lignes[2]["constat"].as_str()), (Some(true), Some("fait_constate")));
        // Phrase trop courte : refus, avec sa bulle.
        let mut s = Rec::default();
        b.etat.traiter(&json!({"type": "essai", "texte": "Kenny.", "attendre_s": 10}), &mut s);
        // (La bulle passe par l'App : elle peut arriver avant ou après le compte rendu.)
        let mut e = evts(&s);
        assert_eq!(e.pop(), Some("fin"), "{:?}", s.lignes);
        e.sort_unstable();
        assert_eq!(e, ["bulle", "traite"], "{:?}", s.lignes);
        assert_eq!(code_essai(s.lignes.last().unwrap()), 1);
        // Hors du mode pilote : sans la touche, ignorée ; avec, exécutée.
        b.pilot.set_active(false);
        let mut s = Rec::default();
        b.etat.traiter(&json!({"type": "essai", "texte": "Onglet suivant.", "attendre_s": 10}), &mut s);
        let fin = s.lignes.last().unwrap();
        assert_eq!((fin["ok"].as_bool(), fin["constat"].as_str()), (Some(false), Some("aucun")), "{:?}", s.lignes);
        // Refus dit à voix haute, et réellement sorti : l'essai en donne l'instant.
        assert!(s.lignes.iter().any(|l| l["evt"] == "voix" && l["voix_active"] == true), "{:?}", s.lignes);
        assert!(s.lignes.iter().any(|l| l["evt"] == "voix_debut") && fin["mesures"]["voix_debut_ms"].is_u64(), "{:?}", s.lignes);
        let mut s = Rec::default();
        b.etat.traiter(&json!({"type": "essai", "texte": "Onglet suivant.", "touche": true, "attendre_s": 10}), &mut s);
        assert_eq!(s.lignes.last().unwrap()["ok"], true, "{:?}", s.lignes);
        let mut s = Rec::default();
        b.etat.traiter(&json!({"type": "essai", "texte": " "}), &mut s);
        assert_eq!(s.lignes[0]["motif"], "vide");
    }

    /// Essai d'une demande à Claude : fin à la réponse relevée, ou au délai (code 3).
    #[test]
    fn essai_avec_reponse_de_claude() {
        let b = Banc::new("essaiclaude", PilotBrain::Claude);
        let d = b.pilot.diffusion().clone();
        let fil = std::thread::spawn(move || {
            // Réponse relevée une fois la demande partie.
            let abo = d.abonner();
            while !matches!(abo.rx.recv_timeout(Duration::from_secs(10)), Ok(Obs::Traite { claude: Some(_), .. })) {}
            d.diffuser(Obs::Demande { ok: true, seq: 1, attente: 0 });
            d.diffuser(Obs::Reponse("C'est fait.".into()));
        });
        // L'abonné du fil doit exister avant l'injection.
        while b.pilot.diffusion().nombre.load(Ordering::SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut s = Rec::default();
        b.etat.traiter(&json!({"type": "essai", "texte": "Regarde où en sont mes colis.", "attendre_s": 10}), &mut s);
        fil.join().unwrap();
        assert_eq!(evts(&s), ["traite", "demande", "reponse", "fin"], "{:?}", s.lignes);
        // Le pilote a noté la phrase d'origine de sa demande : la mesure depuis la fin de la parole.
        assert!(b.pilot.diffusion().demandes.lock().unwrap().iter().any(|d| d.3 == "essai"));
        assert_eq!(s.lignes[2]["texte"], "C'est fait.");
        let fin = &s.lignes[3];
        // Réponse reçue : ce que Claude a fait n'est pas constaté par Sooavoice, et la fin le dit.
        assert_eq!((fin["motif"].as_str(), fin["constat"].as_str(), fin["ouverture"].as_str()), (Some("reponse"), Some("non_verifiable"), Some("aucune")));
        assert!(fin["mesures"]["demande_ecrite_ms"].is_u64() && fin["mesures"]["reponse_ms"].is_u64(), "{fin}");
        // Sans réponse : délai.
        let mut s = Rec::default();
        b.etat.traiter(&json!({"type": "essai", "texte": "Regarde où en sont mes colis.", "attendre_s": 1}), &mut s);
        let fin = s.lignes.last().unwrap();
        assert_eq!((fin["motif"].as_str(), code_essai(fin)), (Some("delai"), 3), "{:?}", s.lignes);
    }

    /// Rencontre des lots par le vrai pilote : « ouvre X et … » dont la demande est refusée par
    /// la conversation, et « … lis-moi la réponse » selon ce que la voix a réellement dit.
    #[test]
    fn essai_ouverture_avant_claude_et_lecture() {
        let b = Banc::new("essairencontre", PilotBrain::Claude);
        let essai = |texte: &str| {
            let mut s = Rec::default();
            b.etat.traiter(&json!({"type": "essai", "texte": texte, "attendre_s": 10}), &mut s);
            s
        };
        // Ouverture constatée, demande refusée : l'essai ne dit jamais « fait et constaté ».
        let s = essai("Ouvre la calculatrice et calcule REFUS");
        let fin = s.lignes.last().unwrap();
        assert_eq!(
            (fin["motif"].as_str(), fin["ok"].as_bool(), fin["constat"].as_str(), fin["ouverture"].as_str(), code_essai(fin)),
            (Some("traite"), Some(false), Some("aucun"), Some("constatee"), 1),
            "{:?}",
            s.lignes
        );
        assert!(s.lignes.iter().any(|l| l["evt"] == "ouverture") && !s.lignes.iter().any(|l| l["evt"] == "resultat"), "{:?}", s.lignes);
        // Réponse de ChatGPT : réussi seulement si la voix l'a dite en entier.
        for (sort, motif, ok) in [(LECTURE_DITE, "lecture", true), (LECTURE_MUETTE, "lecture_non_dite", false), (LECTURE_COUPEE, "lecture_coupee", false)] {
            b.lecture.store(sort, Ordering::SeqCst);
            let s = essai("Demande à ChatGPT une idée de titre et lis-moi la réponse.");
            let fin = s.lignes.last().unwrap();
            assert_eq!((fin["motif"].as_str(), fin["ok"].as_bool(), code_essai(fin)), (Some(motif), Some(ok), if ok { 0 } else { 1 }), "{:?}", s.lignes);
            // L'envoi à ChatGPT, lui, est fait et relu dans tous les cas.
            assert_eq!(fin["constat"], "fait_constate", "{fin}");
            assert_eq!(fin["mesures"]["lecture_dite_ms"].is_u64(), ok, "{fin}");
            assert!(s.lignes.iter().any(|l| l["evt"] == "voix" && l["lecture"] == true && l["texte"] == "Trois petits chats."), "{:?}", s.lignes);
        }
    }

    #[test]
    fn suivi_d_un_essai() {
        let (tx, rx) = unbounded();
        let t0 = Instant::now();
        let d5 = Duration::from_secs(5);
        let traite = |claude, tache, resultat: &str| Obs::Traite { segment: 7, resultat: resultat.into(), tache, claude, lecture: false, differe: false };
        let demande = |ok, seq, attente| Obs::Demande { ok, seq, attente };
        let envoyer = |os: Vec<Obs>| os.into_iter().for_each(|o| tx.send(o).unwrap());
        let muette = |_| Suivi::Perdu;
        // Demande non écrite dans la conversation : échec annoncé, pas un délai.
        envoyer(vec![Obs::Reponse("d'avant".into()), traite(Some(4), false, "demande à la session Claude"), demande(false, 4, 0)]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut s), ("claude_echec", false));
        assert_eq!(evts(&s), ["traite", "demande", "fin"], "une réponse d'avant la demande n'est pas la sienne");
        assert_eq!(s.lignes[1]["ok"], false);
        // Même échec annoncé AVANT le compte rendu de la phrase : retenu, pas un délai.
        envoyer(vec![demande(true, 3, 0), demande(false, 4, 0), traite(Some(4), false, "demande à la session Claude")]);
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut Rec::default()), ("claude_echec", false));
        // Réponse relevée entre le compte rendu et l'écriture de la demande : celle d'une autre
        // demande ; seule la réponse d'après l'écriture est rendue.
        envoyer(vec![
            traite(Some(4), false, "demande à la session Claude"),
            demande(true, 3, 0),
            Obs::Reponse("réponse à une autre demande".into()),
            demande(true, 4, 0),
            Obs::Reponse("la bonne".into()),
        ]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut s), ("reponse", true));
        assert_eq!((evts(&s), s.lignes[2]["texte"].as_str(), s.lignes[2]["incertaine"].as_bool()), (vec!["traite", "demande", "reponse", "fin"], Some("la bonne"), Some(false)));
        // Une demande antérieure était encore sans réponse : la réponse est rendue, mais l'essai
        // n'est pas réussi (elle peut être celle de l'autre demande).
        envoyer(vec![traite(Some(4), false, "demande à la session Claude"), demande(true, 4, 1), Obs::Reponse("laquelle ?".into())]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut s), ("reponse_incertaine", false));
        assert_eq!((s.lignes[2]["incertaine"].as_bool(), code_essai(s.lignes.last().unwrap())), (Some(true), 1));
        assert!(ligne_essai(&s.lignes[2]).contains("peut être la sienne"));
        // Numéro inconnu (0) : la première demande écrite après le compte rendu.
        envoyer(vec![demande(true, 9, 0), traite(Some(0), false, "demande à la session Claude"), Obs::Reponse("trop tôt".into()), demande(true, 10, 0), Obs::Reponse("ok".into())]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut s), ("reponse", true));
        assert_eq!(s.lignes[2]["texte"], "ok");
        // Tâche Freefall reprise par Claude : la fin attend la réponse.
        envoyer(vec![
            Obs::Traite { segment: 3, resultat: "autre phrase".into(), tache: false, claude: None, lecture: false, differe: false },
            traite(None, true, "tâche Freefall lancée"),
            Obs::FinTache { ok: false, claude: Some(5) },
            demande(true, 5, 0),
            Obs::Reponse("Voilà.".into()),
            Obs::Voix { texte: "Voilà.".into(), numero: None, lecture: false },
        ]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut s), ("reponse", true));
        assert_eq!(evts(&s), ["traite", "demande", "reponse", "voix", "fin"]);
        assert_eq!(s.lignes[3]["voix_active"], false);
        // Tâche finie sans Claude ; phrase vide ; client parti.
        envoyer(vec![traite(None, true, "tâche Freefall lancée"), Obs::FinTache { ok: true, claude: None }]);
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut Rec::default()), ("tache", true));
        envoyer(vec![traite(None, false, "vide : rien à faire")]);
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut Rec::default()), ("traite", false));
        envoyer(vec![traite(None, false, "x")]);
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut Rec { parti: true, ..Default::default() }), ("client_parti", false));
        // Résultat réel de l'ordre : il décide, pas le texte ; celui d'une autre phrase est ignoré.
        let res = |segment, ok, verifie| Obs::Resultat { segment, ok, verifie, note: "détail".into() };
        envoyer(vec![res(3, true, true), res(7, false, false), traite(None, false, "ordre simple : site (texte rassurant)")]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut s), ("traite", false));
        assert_eq!((evts(&s), s.lignes[0]["constat"].as_str(), s.lignes[2]["constat"].as_str()), (vec!["resultat", "traite", "fin"], Some("echec"), Some("echec")));
        envoyer(vec![res(7, true, false), traite(None, false, "ordre simple : site (profil refusé par le passé)")]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut s), ("traite", true));
        assert_eq!(s.lignes[2]["constat"], "fait_non_verifie");
        assert!(ligne_essai(&s.lignes[2]).contains("NON vérifié"));
        // Ordre en échec repris par Claude : la réponse finit l'essai, le constat reste « echec ».
        envoyer(vec![res(7, false, false), traite(Some(8), false, "ordre simple refusé : site"), demande(true, 8, 0), Obs::Reponse("Je m'en occupe.".into())]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut s), ("reponse", true));
        assert_eq!(s.lignes.last().unwrap()["constat"], "echec");
        // « … et lis-moi la réponse » : la fin attend que la voix ait DIT la réponse en entier ; la
        // lecture d'une demande précédente, abandonnée avant le compte rendu, n'est pas la sienne.
        let voix: FausseVoix = Arc::default();
        let suivi = |n| suivi_de(&voix, n);
        let confiee = || Obs::Lecture { ok: true, caracteres: 42, motif: "confiee", claude: None };
        let abandon = Obs::Lecture { ok: false, caracteres: 0, motif: "abandon", claude: None };
        let attendue = || Obs::Traite { segment: 7, resultat: "délégation : ChatGPT".into(), tache: false, claude: None, lecture: true, differe: false };
        let dit = |texte: &str, numero, lecture| Obs::Voix { texte: texte.into(), numero, lecture };
        let t = Instant::now();
        voix.lock().unwrap().insert(1, Suivi::Dit { debut: t, fin: t });
        voix.lock().unwrap().insert(2, Suivi::Dit { debut: t, fin: t });
        envoyer(vec![
            abandon.clone(),
            res(7, true, true),
            attendue(),
            Obs::Bulle { texte: "ChatGPT réfléchit…".into(), genre: "info" },
            // L'annonce « ChatGPT répond » n'est pas la réponse.
            dit("ChatGPT répond.", Some(1), false),
            confiee(),
            dit("La réponse.", Some(2), true),
        ]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &suivi, &mut s), ("lecture", true));
        assert_eq!(evts(&s), ["resultat", "traite", "bulle", "voix", "voix_debut", "lecture", "voix", "voix_debut", "lecture_dite", "fin"], "{:?}", s.lignes);
        let fin = s.lignes.last().unwrap();
        assert_eq!((s.lignes[5]["caracteres"].as_u64(), fin["mesures"]["lecture_ms"].is_u64(), fin["mesures"]["lecture_dite_ms"].is_u64()), (Some(42), true, true));
        // Jamais confiée à la voix (voix coupée, réunion, session verrouillée, accord en cours) :
        // la réponse est relevée, mais rien n'est dit ; l'essai n'est PAS réussi.
        envoyer(vec![attendue(), confiee(), dit("La réponse.", None, true)]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &suivi, &mut s), ("lecture_non_dite", false));
        assert_eq!(code_essai(s.lignes.last().unwrap()), 1);
        // L'App ne confie rien à la voix (boucle de messages retenue) : non dite, sans attendre le délai de l'essai.
        envoyer(vec![attendue(), confiee()]);
        let t1 = Instant::now();
        assert_eq!(suivre_essai(&rx, 7, t1, Duration::from_secs(60), &suivi, &mut Rec::default()), ("lecture_non_dite", false));
        assert!(t1.elapsed() >= LECTURE_CONFIEE_MAX && t1.elapsed() < LECTURE_CONFIEE_MAX + Duration::from_secs(3), "{:?}", t1.elapsed());
        // Confiée puis coupée avant sa fin (Ajanony, touche du pilote, sortie perdue).
        voix.lock().unwrap().insert(3, Suivi::Perdu);
        envoyer(vec![attendue(), confiee(), dit("La réponse.", Some(3), true)]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &suivi, &mut s), ("lecture_coupee", false));
        assert!(s.lignes.iter().any(|l| l["evt"] == "lecture_dite" && l["ok"] == false), "{:?}", s.lignes);
        // Encore en train d'être dite au délai de l'essai : ni réussi ni « délai sans réponse ».
        voix.lock().unwrap().insert(4, Suivi::EnCours { debut: Instant::now() });
        envoyer(vec![attendue(), confiee(), dit("La réponse.", Some(4), true)]);
        assert_eq!(suivre_essai(&rx, 7, Instant::now(), Duration::from_millis(400), &suivi, &mut Rec::default()), ("lecture_en_cours", false));
        envoyer(vec![attendue(), abandon]);
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut Rec::default()), ("lecture_echec", false));
        // Lecture en échec reprise par Claude : la fin attend sa réponse.
        envoyer(vec![attendue(), Obs::Lecture { ok: false, caracteres: 0, motif: "aucune réponse", claude: Some(9) }, demande(true, 9, 0), Obs::Reponse("Vu.".into())]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut s), ("reponse", true));
        assert_eq!(evts(&s), ["traite", "lecture", "demande", "reponse", "fin"]);
        // Sans lecture : délai, jamais une fin « traitée » avant la réponse.
        envoyer(vec![attendue()]);
        assert_eq!(suivre_essai(&rx, 7, Instant::now(), Duration::from_millis(300), &muette, &mut Rec::default()), ("delai", false));
        // « Ouvre X et … » : l'ouverture constatée ne dit rien de la demande. Demande refusée par
        // la conversation : non réussi, quel que soit le sort de l'ouverture.
        let ouverte = Obs::Ouverture { segment: 7, ok: true, verifie: true };
        envoyer(vec![
            Obs::Ouverture { segment: 3, ok: false, verifie: false },
            ouverte.clone(),
            traite(None, false, "demande à la session Claude refusée : indisponible (ouverture avant : constatée)"),
        ]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut s), ("traite", false));
        let fin = s.lignes.last().unwrap();
        assert_eq!((evts(&s), s.lignes[0]["constat"].as_str()), (vec!["ouverture", "traite", "fin"], Some("constatee")));
        assert_eq!((fin["ok"].as_bool(), fin["constat"].as_str(), fin["ouverture"].as_str(), code_essai(fin)), (Some(false), Some("aucun"), Some("constatee"), 1), "{fin}");
        // Claude répond : « réponse reçue », jamais « fait et constaté » pour la demande.
        envoyer(vec![ouverte, traite(Some(8), false, "demande à la session Claude (ouverture avant : constatée)"), demande(true, 8, 0), Obs::Reponse("Je n'ai pas pu.".into())]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut s), ("reponse", true));
        let fin = s.lignes.last().unwrap();
        assert_eq!((fin["constat"].as_str(), fin["ouverture"].as_str()), (Some("non_verifiable"), Some("constatee")), "{fin}");
        let l = ligne_essai(fin);
        assert!(l.contains("n'est PAS constaté") && !l.contains("fait et constaté") && l.contains("[ouverture avant Claude] faite et constatée"), "{l}");
        assert!(serde_json::from_str::<Value>(l.lines().last().unwrap().strip_prefix("[mesures] ").unwrap()).unwrap()["ouverture"] == "constatee");
        // Demande différée par une tâche Freefall : rien n'est fait au compte rendu ; l'essai
        // attend le résultat réel de la demande, puis finit sur lui.
        let differee = |resultat: &str| Obs::Traite { segment: 7, resultat: resultat.into(), tache: false, claude: None, lecture: false, differe: true };
        let suite = |ok, claude, lecture| Obs::Differee { segment: 7, ok, claude, lecture };
        envoyer(vec![differee("délégation à ChatGPT différée"), Obs::FinTache { ok: false, claude: None }, res(7, true, true), Obs::Differee { segment: 3, ok: false, claude: None, lecture: false }, suite(true, None, false)]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut s), ("traite", true));
        assert_eq!(evts(&s), ["traite", "resultat", "differee", "fin"], "{:?}", s.lignes);
        let fin = s.lignes.last().unwrap();
        assert_eq!((s.lignes[0]["differe"].as_bool(), fin["constat"].as_str(), fin["mesures"]["differee_ms"].is_u64()), (Some(true), Some("fait_constate"), true));
        assert!(ligne_essai(&s.lignes[0]).contains("RIEN N'EST ENCORE FAIT"));
        // Envoi différé en échec, abandonné (mode pilote quitté), ou jamais fait : non réussi.
        envoyer(vec![differee("x"), res(7, false, false), suite(false, None, false)]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut s), ("traite", false));
        assert_eq!(s.lignes.last().unwrap()["constat"], "echec");
        envoyer(vec![differee("x")]);
        assert_eq!(suivre_essai(&rx, 7, Instant::now(), Duration::from_millis(300), &muette, &mut Rec::default()), ("delai", false));
        // Échec différé repris par Claude, ou réponse de ChatGPT à lire : la fin les attend.
        envoyer(vec![differee("x"), res(7, false, false), suite(false, Some(6), false), demande(true, 6, 0), Obs::Reponse("Vu.".into())]);
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &muette, &mut Rec::default()), ("reponse", true));
        envoyer(vec![differee("x"), res(7, true, true), suite(true, None, true), confiee(), dit("La réponse.", Some(2), true)]);
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &suivi, &mut Rec::default()), ("lecture", true));
        // Voix : la fin attend le premier son d'un texte confié ; un texte perdu est annoncé.
        let voix: FausseVoix = Arc::default();
        let suivi = |n| suivi_de(&voix, n);
        let v = voix.clone();
        let fil = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(600));
            v.lock().unwrap().insert(1, Suivi::EnCours { debut: Instant::now() });
        });
        voix.lock().unwrap().insert(2, Suivi::Perdu);
        let t1 = Instant::now();
        envoyer(vec![
            traite(None, false, "ignorée : mode pilote quitté"),
            Obs::Voix { texte: "Mode pilote quitté.".into(), numero: Some(1), lecture: false },
            Obs::Voix { texte: "Autre.".into(), numero: Some(2), lecture: false },
        ]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t1, d5, &suivi, &mut s), ("traite", false));
        fil.join().unwrap();
        assert_eq!(evts(&s), ["traite", "voix", "voix", "voix_perdue", "voix_debut", "fin"], "{:?}", s.lignes);
        let m = &s.lignes[5]["mesures"];
        assert!(m["voix_debut_ms"].as_u64().is_some_and(|d| (550..2_000).contains(&d)) && m["voix_demandee_ms"].as_u64() < m["voix_debut_ms"].as_u64(), "{m}");
        // Texte jamais dit : la fin ne l'attend pas indéfiniment.
        envoyer(vec![traite(None, false, "x"), Obs::Voix { texte: "Jamais.".into(), numero: Some(3), lecture: false }]);
        let t1 = Instant::now();
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t1, d5, &suivi, &mut s), ("traite", true));
        assert!(t1.elapsed() >= VOIX_ESSAI_MAX && t1.elapsed() < VOIX_ESSAI_MAX + Duration::from_secs(2), "{:?}", t1.elapsed());
        assert!(s.lignes.last().unwrap()["mesures"]["voix_debut_ms"].is_null());
    }

    /// Mesure de bout en bout d'une demande à Claude : de la fin de la parole à l'écriture, puis à
    /// la réponse ; une demande sans phrase connue ne prête sa mesure à personne.
    #[test]
    fn mesure_depuis_la_fin_de_la_parole() {
        use claude::Releve;
        let d = Diffusion::default();
        let t = Instant::now();
        let s = Duration::from_secs;
        d.noter_demande(4, 77, t, "micro");
        let mut derniere = None;
        let ecrite = |seq, ok| Releve::Demande { ok, seq, attente: 0 };
        assert_eq!(mesurer_releve(&d, &mut derniere, &Releve::Reponse("d'avant".into()), t + s(1)), None);
        assert_eq!(mesurer_releve(&d, &mut derniere, &ecrite(4, true), t + s(2)), Some(("demande écrite", 77, "micro", 2_000)));
        assert_eq!(mesurer_releve(&d, &mut derniere, &Releve::Reponse("la sienne".into()), t + s(9)), Some(("réponse", 77, "micro", 9_000)));
        // Une seule réponse par demande.
        assert_eq!(mesurer_releve(&d, &mut derniere, &Releve::Reponse("une autre".into()), t + s(10)), None);
        // Demande non écrite : mesurée comme telle, aucune réponse attendue.
        d.noter_demande(5, 78, t, "essai");
        assert_eq!(mesurer_releve(&d, &mut derniere, &ecrite(5, false), t + s(1)), Some(("demande non écrite", 78, "essai", 1_000)));
        assert_eq!(mesurer_releve(&d, &mut derniere, &Releve::Reponse("?".into()), t + s(2)), None);
        // Demande sans phrase (tâche Freefall reprise) après une demande mesurée : sa réponse n'est
        // pas attribuée à la phrase d'avant.
        d.noter_demande(6, 79, t, "micro");
        mesurer_releve(&d, &mut derniere, &ecrite(6, true), t + s(1));
        assert_eq!(mesurer_releve(&d, &mut derniere, &ecrite(7, true), t + s(2)), None);
        assert_eq!(mesurer_releve(&d, &mut derniere, &Releve::Reponse("laquelle ?".into()), t + s(3)), None);
        // Mémoire bornée.
        for seq in 100..100 + 2 * DEMANDES_NOTEES as u64 {
            d.noter_demande(seq, seq, t, "micro");
        }
        assert_eq!(d.demandes.lock().unwrap().len(), DEMANDES_NOTEES);
        assert!(d.demande_notee(6).is_none() && d.demande_notee(100 + 2 * DEMANDES_NOTEES as u64 - 1).is_some());
    }

    /// Un abonné qui ne lit plus ne retient qu'un nombre borné d'observations, sans bloquer le pilote.
    #[test]
    fn abonnement_borne() {
        let d = Arc::new(Diffusion::default());
        let abo = d.abonner();
        for _ in 0..ABONNE_MAX + 50 {
            d.diffuser(Obs::Question("q".into()));
        }
        assert_eq!(abo.rx.len(), ABONNE_MAX);
        drop(abo);
        assert!(!d.ecoutee());
    }

    #[test]
    fn affichage_de_l_essai() {
        assert_eq!(ligne_essai(&json!({"evt": "traite", "resultat": "ordre simple : x", "ms": 12})), "[traité] ordre simple : x (12 ms)");
        assert_eq!(ligne_essai(&json!({"evt": "bulle", "genre": "info", "texte": "Fait", "ms": 3})), "[bulle info] Fait (3 ms)");
        assert!(ligne_essai(&json!({"evt": "voix", "texte": "Non.", "voix_active": false, "ms": 3})).contains("non dit :"));
        assert_eq!(ligne_essai(&json!({"evt": "voix", "texte": "Non.", "voix_active": true, "ms": 3})), "[voix] Non. (3 ms)");
        let r = ligne_essai(&json!({"evt": "reponse", "texte": "Ligne 1\nLigne 2", "ms": 4200}));
        assert!(r.starts_with("[réponse] Ligne 1\nLigne 2\n[durée]") && r.contains("4200 ms"), "{r}");
        assert!(ligne_essai(&json!({"evt": "fin", "motif": "delai", "ok": false, "ms": 9})).contains("délai écoulé sans réponse : non abouti"));
        // Dernière ligne de la fin : les mesures, lisibles par une machine (JSON sur une ligne).
        let fin = json!({"evt": "fin", "motif": "reponse", "ok": true, "constat": "aucun", "ms": 5300,
            "mesures": {"traite_ms": 12, "demande_ecrite_ms": 80, "reponse_ms": 5000, "lecture_ms": null, "voix_demandee_ms": 5001, "voix_debut_ms": 5290}});
        let l = ligne_essai(&fin);
        let mesures = l.lines().last().unwrap().strip_prefix("[mesures] ").expect("ligne de mesures");
        assert_eq!(
            serde_json::from_str::<Value>(mesures).unwrap(),
            json!({"motif": "reponse", "ok": true, "constat": "aucun", "ouverture": "aucune", "total_ms": 5300, "traite_ms": 12, "demande_ecrite_ms": 80,
                "reponse_ms": 5000, "lecture_ms": null, "voix_demandee_ms": 5001, "voix_debut_ms": 5290})
        );
        assert_eq!(ligne_essai(&json!({"evt": "resultat", "constat": "fait_constate", "note": "", "ms": 7})), "[résultat] fait et constaté (7 ms)");
        assert_eq!(ligne_essai(&json!({"evt": "resultat", "constat": "echec", "note": "rien ne s'est ouvert", "ms": 7})), "[résultat] échec : rien ne s'est ouvert (7 ms)");
        assert!(ligne_essai(&json!({"evt": "lecture", "ok": false, "motif": "abandon", "ms": 7})).contains("non lue : abandon"));
        assert!(ligne_essai(&json!({"evt": "voix_perdue", "ms": 7})).contains("non dit en entier"));
        assert_eq!((constat(Some((true, true))), constat(Some((true, false))), constat(Some((false, true))), constat(None)), ("fait_constate", "fait_non_verifie", "echec", "aucun"));
        // Action laissée à Claude ou à Freefall : jamais « aucun », qui se lirait « rien à constater ».
        assert_eq!((constat_final(None, "reponse"), constat_final(None, "tache"), constat_final(None, "traite"), constat_final(Some((false, false)), "reponse")), ("non_verifiable", "non_verifiable", "aucun", "echec"));
        assert!(ligne_essai(&json!({"evt": "fin", "motif": "lecture_non_dite", "ok": false, "ms": 9})).contains("NON dite"));
        assert!(ligne_essai(&json!({"evt": "lecture", "ok": true, "caracteres": 12, "ms": 9})).contains("pas encore dite"));
        assert_eq!(code_essai(&json!({"evt": "fin", "motif": "traite", "ok": false})), 1);
    }

    #[test]
    fn lignes_json() {
        let mut r = std::io::Cursor::new(b"{\"a\":1}\n\n pas du json \n{\"b\":\"\xc3\xa9\"}".to_vec());
        assert_eq!(lire_ligne(&mut r), Some(json!({"a": 1})));
        assert_eq!(lire_ligne(&mut r), Some(Value::Null));
        assert_eq!(lire_ligne(&mut r), Some(json!({"b": "é"})));
        assert_eq!(lire_ligne(&mut r), None);
        let mut w = Vec::new();
        assert!(ecrire_ligne(&mut w, &json!({"t": "a\nb"})));
        assert_eq!(w, b"{\"t\":\"a\\nb\"}\n");
    }

    /// Nom du tube encore tenu au démarrage : la création est réessayée, sans bulle si elle finit
    /// par réussir ; s'il reste pris, une bulle le dit, puis une autre quand le canal revient.
    #[test]
    fn tube_reessaye_puis_annonce() {
        let b = Banc::new("reprise", PilotBrain::Freefall);
        let d = Duration::from_secs(10);
        let lire = json!({"type": "memoire_lire", "cle": "a"});
        let r = Reprise { essais: 4, pas: Duration::from_millis(50), pas_long: Duration::from_millis(100) };
        let lancer = |nom: &str| {
            let (tx, rx) = unbounded::<&'static str>();
            let (nom, etat) = (nom.to_string(), b.etat.clone());
            std::thread::spawn(move || tenir_ouvert(&nom, &etat, r, &|t, _| { let _ = tx.send(t); }));
            rx
        };
        // Nom libéré avant la fin des essais rapprochés : canal ouvert, aucune bulle.
        let nom = format!(r"\\.\pipe\sooavoice-pilote-test-reprise-a-{}", std::process::id());
        let tenu = creer_instance(&nom, true).unwrap();
        let rx = lancer(&nom);
        std::thread::sleep(Duration::from_millis(80));
        drop(tenu);
        let limite = Instant::now() + d;
        while demander_sur(&nom, &lire, d).is_err() {
            assert!(Instant::now() < limite, "le canal n'a jamais été ouvert");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(rx.try_recv().is_err(), "aucune bulle quand un nouvel essai réussit");
        // Nom tenu plus longtemps : bulle d'avertissement, une seule ; puis le canal revient.
        let nom = format!(r"\\.\pipe\sooavoice-pilote-test-reprise-b-{}", std::process::id());
        let tenu = creer_instance(&nom, true).unwrap();
        let rx = lancer(&nom);
        assert_eq!(rx.recv_timeout(d), Ok(CANAL_INDISPONIBLE));
        std::thread::sleep(Duration::from_millis(350));
        assert!(rx.try_recv().is_err(), "l'avertissement n'est pas répété");
        drop(tenu);
        assert_eq!(rx.recv_timeout(d), Ok(CANAL_RETABLI));
        assert_eq!(demander_sur(&nom, &lire, d).unwrap(), json!({"valeur": null}));
    }

    /// Réponse du hook `Stop` : celle d'une autre conversation que celle du pilote est acquittée
    /// et jetée ; sans champ `session`, ou sans identifiant connu ici, rien n'est filtré.
    #[test]
    fn reponse_d_une_autre_conversation_ignoree() {
        let courante = "11111111-2222-3333-4444-555555555555";
        let autre = "99999999-2222-3333-4444-555555555555";
        assert!(autre_conversation(Some(autre), Some(courante)));
        assert!(!autre_conversation(Some(courante), Some(courante)));
        assert!(!autre_conversation(Some(&courante.to_uppercase()), Some(courante)));
        assert!(!autre_conversation(None, Some(courante)), "champ absent : accepté");
        assert!(!autre_conversation(Some(""), Some(courante)), "champ vide : accepté");
        assert!(!autre_conversation(Some(autre), None), "conversation du pilote inconnue : accepté");
        let b = Banc::new("session", PilotBrain::Claude);
        let fichier = b.dir.join("session.id");
        std::fs::write(&fichier, format!("{courante}\n")).unwrap();
        let etat = Etat::new(b.pilot.clone(), None).avec_session(Some(fichier.clone()));
        let req = |session: Option<&str>| {
            let mut r = json!({"type": "reponse", "id": "1", "texte": "C'est fait."});
            if let Some(s) = session {
                r["session"] = json!(s);
            }
            une(&etat, r)
        };
        // Autre conversation : acquittée sans erreur (le hook ne la garde pas en fichier), jetée.
        assert_eq!(req(Some(autre)), json!({"ignoree": true}));
        // Conversation du pilote, ou champ absent : remise au fil de la conversation (absent dans
        // ce test, d'où l'erreur : la réponse a bien suivi son chemin ordinaire).
        for s in [Some(courante), None] {
            let r = req(s);
            assert!(r.get("ignoree").is_none() && r["erreur"].as_str().is_some_and(|e| e.contains("absente")), "{s:?} : {r}");
        }
        // Identifiant illisible ici (fichier absent ou abîmé) : rien n'est filtré.
        std::fs::write(&fichier, "pas un identifiant").unwrap();
        assert!(req(Some(autre)).get("ignoree").is_none());
        assert_eq!(session_ecrite(&fichier), None);
    }

    /// Relecture I1 : chaque requête `demander` ferme sa connexion une fois la réponse lue. Sans
    /// cela, un ordre qui renouvelle son préavis toutes les 5 s laissait une connexion ouverte
    /// jusqu'à `INACTIF_MAX` (120 s) à chaque fois : au-delà de `CONNEXIONS_MAX` (16), le canal
    /// refusait tout (renouvellements, accord vocal du verrou). Ordre factice : bien plus de 16
    /// renouvellements avant la garde d'inactivité (2 s en test).
    #[test]
    fn renouvellements_d_un_ordre_ne_saturent_pas_le_canal() {
        use crate::pilot::outils::souris::capture;
        let b = Banc::new("sature", PilotBrain::Freefall);
        let nom = format!(r"\\.\pipe\sooavoice-pilote-test-sature-{}", std::process::id());
        servir(nom.clone(), b.etat.clone()).unwrap();
        let d = Duration::from_secs(2);
        for i in 0..(CONNEXIONS_MAX * 2) {
            assert_eq!(demander_sur(&nom, &json!({"type": "memoire_lire", "cle": "a"}), d), Ok(json!({"valeur": null})), "requête {i}");
        }
        let (ok, refus) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let (o, r, n) = (ok.clone(), refus.clone(), nom.clone());
        let prevenir = move || {
            let rep = demander_sur(&n, &json!({"type": "memoire_lire", "cle": "a"}), Duration::from_secs(2));
            if rep.is_ok() { &o } else { &r }.fetch_add(1, Ordering::SeqCst);
            rep.map(|_| ())
        };
        let ms = Duration::from_millis;
        let t = Instant::now();
        let fait = capture::pendant_un_ordre_par(prevenir, || {}, ms(10), ms(10), || {
            while ok.load(Ordering::SeqCst) + refus.load(Ordering::SeqCst) < (CONNEXIONS_MAX * 2) as u64 && t.elapsed() < ms(1500) {
                std::thread::sleep(ms(5));
            }
        });
        assert!(fait.is_ok());
        assert!(ok.load(Ordering::SeqCst) > CONNEXIONS_MAX as u64, "renouvellements acceptés : {}", ok.load(Ordering::SeqCst));
        assert_eq!(refus.load(Ordering::SeqCst), 0, "renouvellements refusés");
        // Le canal sert encore un autre client.
        assert_eq!(demander_sur(&nom, &json!({"type": "memoire_lire", "cle": "a"}), d), Ok(json!({"valeur": null})));
    }

    /// Le vrai tube, sous un nom de test : requêtes simultanées, plusieurs requêtes par connexion,
    /// tube absent signalé clairement, nom déjà pris refusé.
    #[test]
    fn tube_nomme_de_bout_en_bout() {
        let b = Banc::new("tube", PilotBrain::Freefall);
        let nom = format!(r"\\.\pipe\sooavoice-pilote-test-{}", std::process::id());
        let d = Duration::from_secs(10);
        let e = demander_sur(&nom, &json!({"type": "memoire_lire", "cle": "a"}), d).unwrap_err();
        assert!(absent(&e), "{e}");
        servir(nom.clone(), b.etat.clone()).unwrap();
        assert!(servir(nom.clone(), b.etat.clone()).is_err(), "un second serveur ne prend pas le même nom");
        assert_eq!(demander_sur(&nom, &json!({"type": "memoire_ecrire", "cle": "a", "valeur": "é ✓"}), d).unwrap(), json!({}));
        let fils: Vec<_> = (0..8)
            .map(|_| {
                let nom = nom.clone();
                std::thread::spawn(move || demander_sur(&nom, &json!({"type": "memoire_lire", "cle": "a"}), d))
            })
            .collect();
        for f in fils {
            assert_eq!(f.join().unwrap().unwrap(), json!({"valeur": "é ✓"}));
        }
        // Serveur vérifié : le tube est servi par ce programme-ci, pas par un autre. Un tube tenu
        // par un autre programme vaut « application absente », et la requête ne lui est pas écrite.
        let moi = std::env::current_exe().unwrap();
        assert_eq!(programme_du_serveur(&ouvrir(&nom).unwrap()).map(|p| meme_programme(&p, &moi)), Some(true));
        assert_eq!(demander_au_programme(&nom, &json!({"type": "memoire_lire", "cle": "a"}), d, &moi).unwrap(), json!({"valeur": "é ✓"}));
        let autre = moi.with_file_name("un-autre-programme.exe");
        let e = demander_au_programme(&nom, &json!({"type": "memoire_ecrire", "cle": "intrus", "valeur": "x"}), d, &autre).unwrap_err();
        assert!(absent(&e), "{e}");
        assert_eq!(demander_sur(&nom, &json!({"type": "memoire_lire", "cle": "intrus"}), d).unwrap(), json!({"valeur": null}), "rien n'a été écrit au serveur non reconnu");
        assert!(!meme_programme(Path::new(""), Path::new("")) && meme_programme(&moi, &PathBuf::from(moi.to_string_lossy().to_uppercase())));
        // Deux requêtes sur la même connexion, dont une illisible.
        let mut f = ouvrir(&nom).unwrap();
        f.write_all(b"pas du json\n{\"type\":\"memoire_lire\",\"cle\":\"a\"}\n").unwrap();
        let mut r = BufReader::new(f);
        assert!(lire_ligne(&mut r).unwrap()["erreur"].is_string());
        assert_eq!(lire_ligne(&mut r), Some(json!({"valeur": "é ✓"})));
        drop(r);
        // Essai par le tube, événements au fil de l'eau.
        let mut vus = Vec::new();
        let fin = suivre_sur(&nom, &json!({"type": "essai", "texte": "Onglet suivant.", "attendre_s": 10}), d, |v| vus.push(v["evt"].as_str().unwrap().to_string())).unwrap();
        assert_eq!((vus, code_essai(&fin)), (vec!["resultat".to_string(), "traite".to_string(), "fin".to_string()], 0));
        assert!(nom_du_tube().starts_with(r"\\.\pipe\sooavoice-pilote-S-1-"), "tube nommé d'après le SID");
        // … et d'après la session Windows : deux sessions du même utilisateur ne partagent pas le tube.
        assert_eq!(nom_pour("S-1-5-21-1", Some(3)), r"\\.\pipe\sooavoice-pilote-S-1-5-21-1-s3");
        assert_ne!(nom_pour("S-1-5-21-1", Some(1)), nom_pour("S-1-5-21-1", Some(2)));
        assert_eq!(nom_pour("S-1-5-21-1", None), r"\\.\pipe\sooavoice-pilote-S-1-5-21-1");
        let attendu = session_windows().expect("session Windows lisible");
        assert!(nom_du_tube().ends_with(&format!("-s{attendu}")), "serveur et clients prennent le même nom");
        // Client inerte (connecté, sans requête) : sa connexion est fermée par la garde.
        let f = ouvrir(&nom).unwrap();
        let t = Instant::now();
        let mut r = BufReader::new(f);
        assert_eq!(lire_ligne(&mut r), None, "connexion fermée par le serveur");
        assert!(t.elapsed() >= INACTIF_MAX && t.elapsed() < INACTIF_MAX + Duration::from_secs(5), "{:?}", t.elapsed());
        // Le canal sert toujours.
        assert_eq!(demander_sur(&nom, &json!({"type": "memoire_lire", "cle": "a"}), d).unwrap(), json!({"valeur": "é ✓"}));
    }
}

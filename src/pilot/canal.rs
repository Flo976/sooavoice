//! Canal local du pilote : un tube nommé servi par l'application, pour les processus courts du
//! même utilisateur (sous-commande `pilote-essai`, hooks de la conversation Claude).
//!
//! - Tube `\\.\pipe\sooavoice-pilote-<SID>` : clients distants refusés, accès réservé à
//!   l'utilisateur courant. Un fil par connexion ; une ligne JSON (UTF-8) par message.
//! - Requêtes (champ `type`) : `essai` (phrase injectée dans le VRAI pilote, événements renvoyés au
//!   fil de l'eau), `accord` (oui ou non demandé à la voix), `connu` (destinataires déjà confirmés
//!   à la voix), `memoire_ecrire` / `memoire_lire` (petite mémoire en RAM), `outil` (premier outil
//!   appelé par Claude après une demande), `reponse` (réponse de Claude remise par son hook).
//! - Une requête mal formée reçoit `{"erreur": "…"}`. Une panique d'un fil du canal est rattrapée :
//!   l'application ne s'arrête jamais à cause du tube.
//!
//! Journal : jamais le texte d'une phrase, d'une question ni d'une réponse ; longueurs, durées et
//! catégories seulement.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};
use serde_json::{Value, json};
use tracing::{debug, error, info, warn};

use super::{AccordDemande, Origine, PilotHandle, Utterance, Verdict, claude, parole};
use crate::types::{AppEvent, PilotEvent, ToastKind};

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
/// Empreintes par requête.
const EMPREINTES_MAX: usize = 32;
/// Mémoire : longueur d'une clé, nombre de clés, taille d'une valeur (JSON compact).
const CLE_MAX: usize = 64;
const CLES_MAX: usize = 64;
const VALEUR_MAX: usize = 256 * 1024;
/// Après la fin d'un essai : bulles et voix encore en route vers l'App.
const TRAINE_ESSAI: Duration = Duration::from_millis(400);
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
    /// demande est partie à la conversation Claude, avec son numéro d'ordre (0 : inconnu).
    Traite { segment: u64, resultat: String, tache: bool, claude: Option<u64> },
    Bulle { texte: String, genre: &'static str },
    /// Ce qui se dit (après `parole::a_dire` ; la question d'un accord, mot pour mot) ; `active` :
    /// la voix pouvait le dire à cet instant.
    Voix { texte: String, active: bool },
    Question(String),
    /// Tâche Freefall finie ; `claude` : reprise par la conversation Claude (numéro de la demande).
    FinTache { ok: bool, claude: Option<u64> },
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
}

fn genre(k: ToastKind) -> &'static str {
    match k {
        ToastKind::Info => "info",
        ToastKind::Warning => "attention",
        ToastKind::Error => "erreur",
    }
}

/// Appelé par l'App pour chaque événement qu'elle traite : bulles, voix et questions vont aux
/// essais en cours. Sans essai en cours, ne fait rien.
pub fn observer(pilot: &PilotHandle, ev: &AppEvent) {
    let d = pilot.diffusion();
    if !d.ecoutee() {
        return;
    }
    let voix = |t: &str| {
        if let Some(texte) = parole::a_dire(t) {
            d.diffuser(Obs::Voix { texte, active: pilot.voix_possible() });
        }
    };
    match ev {
        AppEvent::Notify { text, kind } => d.diffuser(Obs::Bulle { texte: text.clone(), genre: genre(*kind) }),
        AppEvent::Pilot(PilotEvent::Dire(t)) => voix(t),
        AppEvent::Pilot(PilotEvent::Question(Some(q))) => {
            d.diffuser(Obs::Question(q.clone()));
            voix(q);
        }
        // Question d'un accord : dite mot pour mot.
        AppEvent::Pilot(PilotEvent::QuestionAccord { texte, .. }) => {
            d.diffuser(Obs::Question(texte.clone()));
            d.diffuser(Obs::Voix { texte: texte.clone(), active: pilot.voix_possible() });
        }
        _ => {}
    }
}

// ------------------------------------------------------------------ destinataires confirmés

/// Empreinte d'un destinataire : SHA-256, en hexadécimal, du texte sans espaces autour et en
/// minuscules. Seule l'empreinte est gardée, jamais l'adresse. Pour les demandeurs d'accord (hook
/// de verrou) : le canal lui-même ne reçoit que des empreintes.
#[allow(dead_code)]
pub fn empreinte(texte: &str) -> String {
    use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let net = texte.trim().to_lowercase();
    let mut h = [0u8; 32];
    // SAFETY : tampons locaux, algorithme fourni par le système (poignée constante).
    let st = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, net.as_bytes(), &mut h) };
    assert!(st.is_ok(), "SHA-256 du système indisponible");
    h.iter().map(|b| format!("{b:02x}")).collect()
}

/// Empreinte acceptée : 64 chiffres hexadécimaux, rendus en minuscules.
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
    // Dite mot pour mot, sans réécriture : une seule ligne, et rien que la voix laisserait tomber
    // (le oui porte sur ce que l'utilisateur a entendu).
    if question.chars().any(char::is_control) {
        return Err(refus("invalide", "question sur plusieurs lignes : une seule ligne, dite en entier"));
    }
    if let Some(c) = question.chars().find(|c| !dicible(*c)) {
        return Err(refus("invalide", &format!("question : caractère que la voix ne dit pas (« {c} ») ; écrivez-le en toutes lettres")));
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
        Some(_) => return Err(refus("invalide", "« retenir » : liste d'empreintes attendue")),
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
        Self { pilot, memoire: Mutex::default(), destinataires, essais: AtomicU64::new(0) }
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
            _ => erreur("type de requête inconnu"),
        };
        debug!(requete = %nom_d_outil(genre), ms = t0.elapsed().as_millis() as u64, "canal : requête servie");
        s.ecrire(&rep);
    }

    fn connu(&self, req: &Value) -> Value {
        let Some(liste) = req.get("empreintes").and_then(Value::as_array).filter(|a| a.len() <= EMPREINTES_MAX) else {
            return erreur("« empreintes » : liste attendue (32 au plus)");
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
        let (motif, ok) = suivre_essai(&abo.rx, segment, t0, attendre, s);
        info!(segment, motif, ok, duree_ms = t0.elapsed().as_millis() as u64, "canal : essai terminé");
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Attente {
    Traite,
    Tache,
    /// La demande numéro `n` (0 : inconnu) n'est pas encore écrite dans la conversation Claude.
    Ecriture(u64),
    /// Demande écrite : la prochaine réponse relevée. `incertaine` : une demande antérieure était
    /// encore sans réponse, la prochaine peut être la sienne.
    Reponse { incertaine: bool },
    /// Fin décidée : (instant de la fin, motif, réussi).
    Fin(Instant, &'static str, bool),
}

/// Suit un essai jusqu'à sa fin ; rend (motif, réussi). Motifs : « traite » (sans Claude),
/// « tache » (tâche Freefall finie), « reponse » (réponse de Claude reçue), « reponse_incertaine »
/// (réponse reçue alors qu'une demande antérieure était encore en cours : non réussi, car elle peut
/// être la sienne), « claude_echec » (demande non écrite), « delai », « client_parti », « arret ».
fn suivre_essai(rx: &Receiver<Obs>, segment: u64, t0: Instant, attendre: Duration, s: &mut dyn Sortie) -> (&'static str, bool) {
    let echeance = t0 + attendre;
    let ms = || t0.elapsed().as_millis() as u64;
    let mut etat = Attente::Traite;
    // Demandes écrites depuis l'injection : l'écriture peut être annoncée avant le compte rendu.
    let mut demandes: Vec<(bool, u64, u32)> = Vec::new();
    loop {
        let limite = if let Attente::Fin(at, ..) = etat { at } else { echeance };
        let obs = match rx.recv_deadline(limite) {
            Ok(o) => o,
            Err(e) => {
                let (motif, ok) = match (etat, e) {
                    (Attente::Fin(_, motif, ok), _) => (motif, ok),
                    (_, RecvTimeoutError::Timeout) => ("delai", false),
                    (_, RecvTimeoutError::Disconnected) => ("arret", false),
                };
                s.ecrire(&json!({ "evt": "fin", "motif": motif, "ok": ok, "ms": ms() }));
                return (motif, ok);
            }
        };
        let apres = |motif, ok| Attente::Fin(Instant::now() + TRAINE_ESSAI, motif, ok);
        let ecrite = |ok: bool, attente: u32| if ok { Attente::Reponse { incertaine: attente > 0 } } else { apres("claude_echec", false) };
        // Demande numéro `n` partie à Claude : déjà écrite (ou en échec), ou encore à écrire.
        let vers_claude = |n: u64, demandes: &[(bool, u64, u32)]| match demandes.iter().find(|d| n != 0 && d.1 == n) {
            Some(&(ok, _, attente)) => ecrite(ok, attente),
            None => Attente::Ecriture(n),
        };
        let ligne = match obs {
            Obs::Traite { segment: autre, .. } if autre != segment => continue,
            Obs::Traite { resultat, tache, claude, .. } => {
                etat = match claude {
                    Some(n) => vers_claude(n, &demandes),
                    None if tache => Attente::Tache,
                    None => apres("traite", !echec(&resultat)),
                };
                json!({ "evt": "traite", "resultat": resultat, "ms": ms() })
            }
            Obs::Bulle { texte, genre } => json!({ "evt": "bulle", "texte": texte, "genre": genre, "ms": ms() }),
            Obs::Voix { texte, active } => json!({ "evt": "voix", "texte": texte, "voix_active": active, "ms": ms() }),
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
            Obs::Demande { ok, seq, attente } => {
                demandes.push((ok, seq, attente));
                if let Attente::Ecriture(n) = etat
                    && (n == 0 || n == seq)
                {
                    etat = ecrite(ok, attente);
                }
                continue;
            }
            Obs::Reponse(t) => {
                // Avant l'écriture de la demande de cet essai : la réponse d'une autre demande.
                let Attente::Reponse { incertaine } = etat else { continue };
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

/// Nom du tube de l'utilisateur courant.
pub fn nom_du_tube() -> String {
    let qui = sid_courant().unwrap_or_else(|| {
        let u: String = std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).take(40).collect();
        if u.is_empty() { "inconnu".into() } else { u }
    });
    format!(r"\\.\pipe\sooavoice-pilote-{qui}")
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
pub fn servir(nom: String, etat: Arc<Etat>) -> Result<(), String> {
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
            error!("sv-canal : canal du pilote arrêté (essais et accords indisponibles jusqu'au redémarrage)");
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

/// Démarre le canal dans l'application (jamais dans une sous-commande) : tube de l'utilisateur,
/// et relais des réponses de la conversation Claude vers les essais en cours.
pub fn demarrer(pilot: PilotHandle) {
    let diffusion = pilot.diffusion().clone();
    let (tx, rx) = unbounded();
    claude::abonner(tx);
    let r = std::thread::Builder::new().name("sv-canal-claude".into()).spawn(move || {
        for r in rx {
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
    match servir(nom, Arc::new(Etat::new(pilot, fichier_destinataires()))) {
        Ok(()) => info!("canal du pilote ouvert (tube nommé de l'utilisateur)"),
        Err(e) => warn!("canal du pilote indisponible : {e}"),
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
/// et rien ne lui est écrit.
fn lignes(nom: &str, req: &Value, serveur: Option<&Path>) -> Result<Receiver<Value>, String> {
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
                if tx.send(v).is_err() {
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
    reponse_ou_erreur(&lignes(nom, req, None)?, limite)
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
    reponse_ou_erreur(&lignes(nom, req, Some(serveur))?, limite)
}

/// Requête `essai` : `sur` reçoit chaque événement, dans l'ordre ; rend l'événement `fin`.
pub fn suivre(req: &Value, delai: Duration, sur: impl FnMut(&Value)) -> Result<Value, String> {
    suivre_sur(&nom_du_tube(), req, delai, sur)
}

pub fn suivre_sur(nom: &str, req: &Value, delai: Duration, mut sur: impl FnMut(&Value)) -> Result<Value, String> {
    let limite = Instant::now() + delai;
    let rx = lignes(nom, req, None)?;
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

/// Ligne affichée par `pilote-essai` pour un événement du canal.
pub fn ligne_essai(v: &Value) -> String {
    let texte = |c: &str| v.get(c).and_then(Value::as_str).unwrap_or_default();
    let ms = v.get("ms").and_then(Value::as_u64).unwrap_or(0);
    match texte("evt") {
        "traite" => format!("[traité] {} ({ms} ms)", texte("resultat")),
        "bulle" => format!("[bulle {}] {} ({ms} ms)", texte("genre"), texte("texte")),
        "voix" => {
            let muette = if v.get("voix_active").and_then(Value::as_bool) == Some(false) { " (voix coupée, en réunion ou session verrouillée : non dit)" } else { "" };
            format!("[voix] {}{muette} ({ms} ms)", texte("texte"))
        }
        "question" => format!("[question] {} ({ms} ms)", texte("texte")),
        "reponse" => {
            let doute = if v.get("incertaine").and_then(Value::as_bool) == Some(true) {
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
                "claude_echec" => "demande non écrite dans la conversation Claude",
                "delai" => "délai écoulé sans réponse",
                "vide" => "phrase vide",
                autre => autre,
            };
            let issue = if v.get("ok").and_then(Value::as_bool) == Some(true) { "réussi" } else { "non réussi" };
            format!("[fin] {quoi} : {issue}\n[durée] {ms} ms au total")
        }
        _ => format!("[?] {v}"),
    }
}

/// Code de sortie de `pilote-essai` d'après l'événement `fin` : 0 traité ou répondu, 3 délai sans
/// réponse, 1 refus ou échec.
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
    use crate::pilot::{Desktop, PilotEnv, fake_command};
    use crate::types::{EventSink, PilotBrain, PilotSettings};

    /// Bureau des tests : n'agit pas ; la conversation Claude accepte tout ; voix simulée.
    struct Bureau(Arc<std::sync::atomic::AtomicBool>);

    impl Desktop for Bureau {
        fn voix_parle(&mut self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
        fn quick(&mut self, _cmd: &QuickCommand) -> Result<crate::pilot::quick::Effet, String> {
            Ok(crate::pilot::quick::Effet { verifie: true, ..Default::default() })
        }
        fn escape_twice(&mut self) {}
        fn session(&mut self, _cmd: &claude::Cmd, _dir: PathBuf, _pc_md: PathBuf) -> Result<Option<String>, String> {
            Ok(None)
        }
    }

    struct Banc {
        pilot: PilotHandle,
        etat: Arc<Etat>,
        dir: PathBuf,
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
            let voix = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let env = PilotEnv {
                desktop: Box::new(Bureau(voix.clone())),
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
            let p = pilot.clone();
            let app = std::thread::spawn(move || {
                for ev in rx {
                    observer(&p, &ev);
                    // Ce que fait l'App pour un accord : la voix se tait, puis dit la question
                    // (voix simulée : 600 ms de parole, plusieurs relevés du pilote).
                    match ev {
                        AppEvent::Pilot(PilotEvent::SilenceAccord(id)) => p.voix_tue(id),
                        AppEvent::Pilot(PilotEvent::QuestionAccord { .. }) => {
                            let v = voix.clone();
                            std::thread::spawn(move || {
                                v.store(true, Ordering::SeqCst);
                                std::thread::sleep(Duration::from_millis(600));
                                v.store(false, Ordering::SeqCst);
                            });
                        }
                        _ => {}
                    }
                }
            });
            let etat = Arc::new(Etat::new(pilot.clone(), Some(dir.join("destinataires.txt"))));
            Self { pilot, etat, dir, _app: app }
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

    #[test]
    fn empreinte_sha256() {
        // Vecteur de référence de SHA-256 (« abc »).
        assert_eq!(empreinte(" ABC\n"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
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
            // Rien que la voix ne dirait pas en entier : plusieurs lignes, liste, chemin, code.
            avec("question", json!("Supprimer définitivement :\n- A\n- B\nConfirmer ?")),
            avec("question", json!("Supprimer C:\\Temp\\notes ?")),
            avec("question", json!("Lancer `rm` ?")),
            avec("question", json!("Envoyer le fichier a_b ?")),
            avec("question", json!("?!…")),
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
        // Dite mot pour mot (jamais abrégée comme une réponse de Claude).
        assert_eq!(abo.rx.recv_timeout(Duration::from_secs(10)), Ok(Obs::Voix { texte: q, active: true }));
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
        assert_eq!(evts(&s), ["traite", "fin"], "{:?}", s.lignes);
        assert!(s.lignes[0]["resultat"].as_str().is_some_and(|r| r.starts_with("ordre simple : ")), "{:?}", s.lignes);
        assert_eq!((s.lignes[1]["motif"].as_str(), s.lignes[1]["ok"].as_bool()), (Some("traite"), Some(true)));
        assert_eq!(code_essai(&s.lignes[1]), 0);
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
        assert_eq!(s.lignes.last().unwrap()["ok"], false, "{:?}", s.lignes);
        assert!(s.lignes.iter().any(|l| l["evt"] == "voix"), "refus dit à voix haute : {:?}", s.lignes);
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
        assert_eq!(evts(&s), ["traite", "reponse", "fin"], "{:?}", s.lignes);
        assert_eq!(s.lignes[1]["texte"], "C'est fait.");
        assert_eq!(s.lignes[2]["motif"], "reponse");
        // Sans réponse : délai.
        let mut s = Rec::default();
        b.etat.traiter(&json!({"type": "essai", "texte": "Regarde où en sont mes colis.", "attendre_s": 1}), &mut s);
        let fin = s.lignes.last().unwrap();
        assert_eq!((fin["motif"].as_str(), code_essai(fin)), (Some("delai"), 3), "{:?}", s.lignes);
    }

    #[test]
    fn suivi_d_un_essai() {
        let (tx, rx) = unbounded();
        let t0 = Instant::now();
        let d5 = Duration::from_secs(5);
        let traite = |claude, tache, resultat: &str| Obs::Traite { segment: 7, resultat: resultat.into(), tache, claude };
        let demande = |ok, seq, attente| Obs::Demande { ok, seq, attente };
        let envoyer = |os: Vec<Obs>| os.into_iter().for_each(|o| tx.send(o).unwrap());
        // Demande non écrite dans la conversation : échec annoncé, pas un délai.
        envoyer(vec![Obs::Reponse("d'avant".into()), traite(Some(4), false, "demande à la session Claude"), demande(false, 4, 0)]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &mut s), ("claude_echec", false));
        assert_eq!(evts(&s), ["traite", "fin"], "une réponse d'avant la demande n'est pas la sienne");
        // Même échec annoncé AVANT le compte rendu de la phrase : retenu, pas un délai.
        envoyer(vec![demande(true, 3, 0), demande(false, 4, 0), traite(Some(4), false, "demande à la session Claude")]);
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &mut Rec::default()), ("claude_echec", false));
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
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &mut s), ("reponse", true));
        assert_eq!((evts(&s), s.lignes[1]["texte"].as_str(), s.lignes[1]["incertaine"].as_bool()), (vec!["traite", "reponse", "fin"], Some("la bonne"), Some(false)));
        // Une demande antérieure était encore sans réponse : la réponse est rendue, mais l'essai
        // n'est pas réussi (elle peut être celle de l'autre demande).
        envoyer(vec![traite(Some(4), false, "demande à la session Claude"), demande(true, 4, 1), Obs::Reponse("laquelle ?".into())]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &mut s), ("reponse_incertaine", false));
        assert_eq!((s.lignes[1]["incertaine"].as_bool(), code_essai(s.lignes.last().unwrap())), (Some(true), 1));
        assert!(ligne_essai(&s.lignes[1]).contains("peut être la sienne"));
        // Numéro inconnu (0) : la première demande écrite après le compte rendu.
        envoyer(vec![demande(true, 9, 0), traite(Some(0), false, "demande à la session Claude"), Obs::Reponse("trop tôt".into()), demande(true, 10, 0), Obs::Reponse("ok".into())]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &mut s), ("reponse", true));
        assert_eq!(s.lignes[1]["texte"], "ok");
        // Tâche Freefall reprise par Claude : la fin attend la réponse.
        envoyer(vec![
            Obs::Traite { segment: 3, resultat: "autre phrase".into(), tache: false, claude: None },
            traite(None, true, "tâche Freefall lancée"),
            Obs::FinTache { ok: false, claude: Some(5) },
            demande(true, 5, 0),
            Obs::Reponse("Voilà.".into()),
            Obs::Voix { texte: "Voilà.".into(), active: false },
        ]);
        let mut s = Rec::default();
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &mut s), ("reponse", true));
        assert_eq!(evts(&s), ["traite", "reponse", "voix", "fin"]);
        // Tâche finie sans Claude ; phrase vide ; client parti.
        envoyer(vec![traite(None, true, "tâche Freefall lancée"), Obs::FinTache { ok: true, claude: None }]);
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &mut Rec::default()), ("tache", true));
        envoyer(vec![traite(None, false, "vide : rien à faire")]);
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &mut Rec::default()), ("traite", false));
        envoyer(vec![traite(None, false, "x")]);
        assert_eq!(suivre_essai(&rx, 7, t0, d5, &mut Rec { parti: true, ..Default::default() }), ("client_parti", false));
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
        assert!(ligne_essai(&json!({"evt": "voix", "texte": "Non.", "voix_active": false, "ms": 3})).contains("non dit"));
        assert_eq!(ligne_essai(&json!({"evt": "voix", "texte": "Non.", "voix_active": true, "ms": 3})), "[voix] Non. (3 ms)");
        let r = ligne_essai(&json!({"evt": "reponse", "texte": "Ligne 1\nLigne 2", "ms": 4200}));
        assert!(r.starts_with("[réponse] Ligne 1\nLigne 2\n[durée]") && r.contains("4200 ms"), "{r}");
        assert!(ligne_essai(&json!({"evt": "fin", "motif": "delai", "ok": false, "ms": 9})).contains("délai écoulé sans réponse : non réussi"));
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
        assert_eq!((vus, code_essai(&fin)), (vec!["traite".to_string(), "fin".to_string()], 0));
        assert!(nom_du_tube().starts_with(r"\\.\pipe\sooavoice-pilote-S-1-"), "tube nommé d'après le SID");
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

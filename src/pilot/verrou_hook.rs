//! `sooavoice claude-verrou` : le verrou branché sur la conversation Claude du pilote, par ses
//! hooks `PreToolUse` (tous les outils) et `PostToolUse` (outils du navigateur).
//!
//! - `PreToolUse` : l'appel est classé par `verrou::classer`. Libre : sortie 0 sans rien écrire
//!   (c'est le chemin de presque tous les appels : ni journal, ni canal, ni modèle). Refus : la
//!   décision `deny` de Claude Code, avec le motif. Accord : la question est posée à la voix par
//!   l'application (requête `accord` du canal) ; seul un oui venu du micro laisse passer.
//! - `PostToolUse` (outils du navigateur) : `verrou::noter` met à jour l'état des onglets, gardé
//!   dans un fichier du dossier de la conversation (ouvert sans partage : deux hooks en parallèle
//!   s'attendent). `PostToolUseFailure` : les onglets visés sont oubliés. Un appel du navigateur
//!   laissé passer met ses onglets « en attente » (`verrou::engager`) jusqu'à sa réponse : s'il
//!   échoue, s'il est interrompu ou si sa réponse se perd, la page n'est plus tenue pour connue.
//! - Le hook lit le disque pour le classement (`verrou::Disque`) : script lancé par son fichier,
//!   fichier vidé, lien dans un dossier temporaire. `classer` reste pur.
//! - Fermé par défaut : entrée illisible, événement inconnu, erreur, panique, application
//!   absente quand un accord est requis, délai dépassé → `deny`. Une décision `deny` est respectée
//!   par Claude Code même lancé avec `--dangerously-skip-permissions` (essai réel, 2.1.352).
//!
//! Ce que le hook ne peut pas garantir lui-même : s'il ne démarre pas du tout (exe supprimé ou
//! remplacé pendant une mise à jour), Claude Code n'a pas de décision. `claude.rs` déclare donc
//! `onFailure: "block"` pour ce hook.
//!
//! Journal : une ligne par décision non libre (outil, catégorie, verdict, durées). Jamais la
//! commande, la question ni le motif.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::canal;
use super::verrou::{self, Categorie, Contexte, Disque, Fichier, Onglets, Verdict};

/// Délai laissé à l'utilisateur pour répondre, une fois la question dite.
const DELAI_REPONSE_S: u64 = 30;
/// Le canal peut tenir la requête jusqu'à ce délai + 55 s (silence imposé à la voix, question
/// dite, marge) ; le hook attend un peu plus que lui.
const ATTENTE_CANAL: Duration = Duration::from_secs(DELAI_REPONSE_S + 55 + 5);
/// Garde : passé ce délai, le hook répond `deny` quoi qu'il arrive. Plus court que le délai
/// déclaré à Claude Code, qui sinon abandonnerait le hook sans décision.
const GARDE: Duration = Duration::from_secs(105);
/// Délai du hook `PreToolUse` déclaré dans les réglages de la conversation, en secondes.
pub const DELAI_HOOK_S: u64 = 120;
/// Délai du hook `PostToolUse` (lecture et écriture d'un petit fichier).
pub const DELAI_NOTE_S: u64 = 15;
/// Onglet jamais vu par `noter` : le geste est refusé, Claude doit d'abord faire connaître la page
/// (`tabs_context_mcp`, capture d'écran). Sans cela, un état perdu ou un format de réponse qui
/// change laisserait tout le navigateur libre sans que personne le sache.
const ONGLET_INCONNU_REFUSE: bool = true;
/// État des onglets plus vieux que ce délai : oublié (l'utilisateur a pu naviguer entre-temps).
const PEREMPTION_S: u64 = 600;
/// Attente d'un autre hook qui tient le fichier des onglets.
const ATTENTE_FICHIER: Duration = Duration::from_secs(3);
const FICHIER_ONGLETS: &str = "verrou-onglets.json";
/// Script plus gros : non lu (il existe, son contenu n'est pas jugé).
const SCRIPT_MAX: u64 = 200_000;
/// Code de sortie d'un hook qui bloque l'appel sans JSON (le motif est sur l'erreur standard).
const CODE_BLOCAGE: i32 = 2;

const PREFIXE: &str = "Verrou Sooavoice : ";
const SUITE_REFUS: &str = " Ne contourne pas ce refus par un autre moyen ; si tu ne peux pas faire comme indiqué, dis-le à l'utilisateur.";
const SUITE_ACCORD: &str = " Rien n'a été fait. Ne contourne pas ce refus, par aucun autre moyen, et dis-le à l'utilisateur.";

// ------------------------------------------------------------------ accord vocal

/// Ce qui est demandé à la voix.
pub struct Demande<'a> {
    pub categorie: Categorie,
    pub question: &'a str,
    /// Pour le journal de l'application, sans donnée personnelle.
    pub resume: &'a str,
    /// Empreintes des destinataires à retenir si l'accord est donné.
    pub retenir: &'a [String],
}

/// Issue d'une demande d'accord. Seul `Accorde` laisse faire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Issue {
    Accorde,
    /// Non, ou une autre phrase que oui.
    Non,
    /// Ni oui ni non dans le délai.
    SansReponse,
    /// La question ne peut pas être dite maintenant (réunion, session verrouillée, voix coupée).
    Muet,
    /// Un autre accord ou une tâche est en cours.
    Occupe,
    /// L'application ne tourne pas, ou sa version n'a pas le canal.
    Absente,
    Erreur(String),
}

impl Issue {
    fn verdict(&self) -> &'static str {
        match self {
            Issue::Accorde => "accorde",
            Issue::Non => "non",
            Issue::SansReponse => "sans_reponse",
            Issue::Muet => "muet",
            Issue::Occupe => "occupe",
            Issue::Absente => "absente",
            Issue::Erreur(_) => "erreur",
        }
    }

    /// Ce que Claude lit quand l'accord n'est pas donné.
    pub fn motif(&self, categorie: Categorie) -> String {
        let c = categorie.nom();
        match self {
            Issue::Accorde => String::new(),
            Issue::Non => format!("l'utilisateur n'a pas dit oui à la demande d'accord vocal ({c})."),
            Issue::SansReponse => format!("l'utilisateur n'a pas répondu à la demande d'accord vocal ({c})."),
            Issue::Muet => {
                format!("un accord vocal est requis ({c}) et la question ne peut pas être dite maintenant (réunion en cours, session verrouillée ou voix coupée).")
            }
            Issue::Occupe => format!("un accord vocal est requis ({c}) et Sooavoice est déjà occupé par un autre accord ou par une tâche."),
            Issue::Absente => format!("un accord vocal est requis ({c}) et l'application Sooavoice ne tourne pas, ou sa version ne sait pas le demander."),
            Issue::Erreur(e) => format!("un accord vocal est requis ({c}) et n'a pas pu être demandé ({e})."),
        }
    }
}

/// Question telle que la voix peut la dire : le canal refuse tout caractère qu'elle laisserait
/// tomber (le oui porte sur ce qui a été entendu).
pub fn question_dicible(question: &str) -> String {
    let net: String = question.chars().map(|c| if canal::dicible(c) { c } else { ' ' }).collect();
    crate::ui::icons::truncate_chars(&net.split_whitespace().collect::<Vec<_>>().join(" "), canal::QUESTION_MAX)
}

fn requete_accord(d: &Demande) -> Value {
    json!({
        "type": "accord",
        "categorie": d.categorie.nom(),
        "question": question_dicible(d.question),
        "resume": d.resume,
        "retenir": d.retenir,
        "delai_s": DELAI_REPONSE_S,
    })
}

/// Lecture de la réponse du canal. Accordé seulement sur `"accorde": true` ET le motif « oui » :
/// toute autre forme est un refus.
fn issue_de(reponse: Result<Value, String>) -> Issue {
    let v = match reponse {
        Ok(v) => v,
        Err(e) if canal::absent(&e) => return Issue::Absente,
        Err(e) => return Issue::Erreur(e),
    };
    let motif = v.get("motif").and_then(Value::as_str).unwrap_or_default();
    if v.get("accorde") == Some(&Value::Bool(true)) && motif == "oui" {
        return Issue::Accorde;
    }
    match motif {
        "non" | "autre_phrase" => Issue::Non,
        "delai" | "abandon" => Issue::SansReponse,
        "muet" => Issue::Muet,
        "occupe" => Issue::Occupe,
        _ => Issue::Erreur(match v.get("erreur").and_then(Value::as_str) {
            Some(e) => crate::ui::icons::truncate_chars(e, 120),
            None => "réponse inattendue de l'application".into(),
        }),
    }
}

/// Demande l'accord à l'application, par le canal. Bloque jusqu'au verdict (au plus `ATTENTE_CANAL`).
pub fn accord_vocal(d: &Demande) -> Issue {
    issue_de(canal::demander_a_l_application(&requete_accord(d), ATTENTE_CANAL))
}

// ------------------------------------------------------------------ décision

/// Ce que le hook sait du PC, relevé à chaque appel (lecture seule).
#[derive(Debug, Clone, Default)]
pub struct Lieu {
    pub exe: PathBuf,
    /// Noms en majuscules.
    pub variables: HashMap<String, String>,
    pub temporaires: Vec<PathBuf>,
    pub proteges: Vec<PathBuf>,
    pub secrets: Vec<PathBuf>,
    pub connus: HashSet<String>,
    pub premier_plan: Option<String>,
}

/// Ce dont la décision a besoin hors du classement ; simulé dans les tests.
pub trait Monde {
    /// `commande` : l'appel porte une commande (le premier plan n'est relevé que pour elles).
    fn lieu(&self, commande: bool) -> Lieu;
    /// État des onglets de cette conversation.
    fn onglets(&self, session: &str) -> Onglets;
    /// Met à jour l'état des onglets, sans qu'un autre hook écrive entre la lecture et l'écriture.
    fn noter(&self, session: &str, maj: &mut dyn FnMut(&mut Onglets)) -> Result<(), String>;
    /// Oublie tout l'état des onglets (il ne peut plus être mis à jour).
    fn effacer(&self, session: &str);
    fn disque(&self) -> &dyn Disque;
    fn accord(&self, d: &Demande) -> Issue;
    fn journal(&self, t: &Trace);
}

/// Ligne de journal d'une décision non libre : jamais de texte venu de l'appel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trace {
    /// Nom de l'outil, réduit à des caractères sûrs.
    pub outil: String,
    /// « paiement », « suppression », « envoi », ou « - ».
    pub categorie: &'static str,
    /// « refus », « accorde », « non », « sans_reponse », « muet », « occupe », « absente »,
    /// « erreur », « illisible », « panique », « onglets_non_notes ».
    pub verdict: &'static str,
    /// Règle du refus (`verrou::regle`), ou « - ».
    pub regle: &'static str,
    pub classement_ms: u64,
    pub accord_ms: u64,
}

fn refus_json(texte: &str) -> String {
    json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": texte } }).to_string()
}

fn illisible() -> String {
    refus_json(&format!("{PREFIXE}appel d'outil illisible pour le verrou, refusé par précaution.{SUITE_ACCORD}"))
}

fn panne() -> String {
    refus_json(&format!("{PREFIXE}erreur interne du verrou, appel refusé par précaution.{SUITE_ACCORD}"))
}

fn hors_delai() -> String {
    refus_json(&format!("{PREFIXE}le verrou n'a pas pu décider à temps, appel refusé par précaution.{SUITE_ACCORD}"))
}

/// L'entrée porte une commande (mêmes champs que `verrou`).
fn porte_une_commande(entree: &Value) -> bool {
    ["command", "cmd", "script"].iter().any(|k| entree.get(*k).is_some_and(Value::is_string))
}

/// Décision pour une entrée de hook : ce qu'il faut écrire sur la sortie standard (None : rien,
/// l'appel suit son cours). Ne panique pas : voir `repondre`.
fn decider(brut: &[u8], monde: &dyn Monde) -> Option<String> {
    let t0 = Instant::now();
    let trace = |outil: &str, categorie, verdict, regle, accord_ms| Trace {
        outil: canal::nom_d_outil(outil),
        categorie,
        verdict,
        regle,
        classement_ms: (t0.elapsed().as_millis() as u64).saturating_sub(accord_ms),
        accord_ms,
    };
    let v: Value = match serde_json::from_slice(brut) {
        Ok(v @ Value::Object(_)) => v,
        _ => {
            monde.journal(&trace("?", "-", "illisible", "-", 0));
            return Some(illisible());
        }
    };
    let champ = |c: &str| v.get(c).and_then(Value::as_str);
    let (Some(evenement), Some(outil)) = (champ("hook_event_name"), champ("tool_name")) else {
        monde.journal(&trace("?", "-", "illisible", "-", 0));
        return Some(illisible());
    };
    let session = champ("session_id").unwrap_or_default();
    let entree = v.get("tool_input").unwrap_or(&Value::Null);
    let navigateur = verrou::outil_du_navigateur(outil);
    match evenement {
        "PostToolUse" | "PostToolUseFailure" => {
            if navigateur {
                let reponse = v.get("tool_response").unwrap_or(&Value::Null);
                let echec = evenement == "PostToolUseFailure";
                let note = monde.noter(session, &mut |o| if echec { verrou::oublier(outil, entree, o) } else { verrou::noter(outil, entree, reponse, o) });
                if note.is_err() {
                    // Un état qui ne suit plus les réponses ne vaut rien : mieux vaut aucun onglet
                    // connu (gestes refusés jusqu'à un nouveau relevé) qu'un onglet tenu pour sûr.
                    monde.effacer(session);
                    monde.journal(&trace(outil, "-", "onglets_non_notes", "-", 0));
                }
            }
            None
        }
        "PreToolUse" => {
            let mut lieu = monde.lieu(porte_une_commande(entree));
            let courant = champ("cwd").map(PathBuf::from);
            if let Some(c) = &courant {
                // Réglages de projet du dossier courant : ils peuvent couper les hooks.
                lieu.proteges.push(c.join(".claude"));
            }
            // Dossier de brouillon donné par Claude Code lui-même.
            if let Some(s) = champ("scratchpad_dir") {
                lieu.temporaires.push(PathBuf::from(s));
            }
            let onglets = if navigateur { monde.onglets(session) } else { Onglets::default() };
            let ctx = Contexte {
                onglets: &onglets,
                connus: &lieu.connus,
                temporaires: &lieu.temporaires,
                proteges: &lieu.proteges,
                secrets: &lieu.secrets,
                exe: &lieu.exe,
                courant: courant.as_deref(),
                variables: &lieu.variables,
                premier_plan: lieu.premier_plan.as_deref(),
                onglet_inconnu_refuse: ONGLET_INCONNU_REFUSE,
                disque: Some(monde.disque()),
            };
            // Appel du navigateur laissé passer : ses onglets sont en attente de sa réponse. Si
            // cela ne peut pas être écrit, l'appel ne part pas.
            let engager = || {
                if navigateur && verrou::engager(outil, entree, &mut onglets.clone()) && monde.noter(session, &mut |o| {
                    verrou::engager(outil, entree, o);
                }).is_err() {
                    monde.journal(&trace(outil, "-", "onglets_non_notes", "-", 0));
                    return Some(panne());
                }
                None
            };
            match verrou::classer(outil, entree, &ctx) {
                Verdict::Libre => engager(),
                Verdict::Refus { motif } => {
                    monde.journal(&trace(outil, "-", "refus", verrou::regle(&motif), 0));
                    Some(refus_json(&format!("{PREFIXE}{motif}{SUITE_REFUS}")))
                }
                Verdict::Accord { categorie, question, resume, retenir } => {
                    let t1 = Instant::now();
                    let issue = monde.accord(&Demande { categorie, question: &question, resume: &resume, retenir: &retenir });
                    monde.journal(&trace(outil, categorie.nom(), issue.verdict(), "-", t1.elapsed().as_millis() as u64));
                    match issue {
                        Issue::Accorde => engager(),
                        autre => Some(refus_json(&format!("{PREFIXE}{}{SUITE_ACCORD}", autre.motif(categorie)))),
                    }
                }
            }
        }
        _ => {
            monde.journal(&trace(outil, "-", "illisible", "-", 0));
            Some(illisible())
        }
    }
}

/// `decider`, panique rattrapée : un `deny`, jamais un appel laissé passer par accident.
pub fn repondre(brut: &[u8], monde: &dyn Monde) -> Option<String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decider(brut, monde))) {
        Ok(r) => r,
        Err(_) => {
            let t = Trace { outil: "?".into(), categorie: "-", verdict: "panique", regle: "-", classement_ms: 0, accord_ms: 0 };
            // Le journal lui-même peut être la cause : sa panique est rattrapée aussi.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| monde.journal(&t)));
            Some(panne())
        }
    }
}

// ------------------------------------------------------------------ le vrai PC

/// État des onglets gardé entre les appels du hook.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Etat {
    #[serde(default)]
    session: String,
    /// Dernière mise à jour, en secondes depuis 1970.
    #[serde(default)]
    maj_s: u64,
    #[serde(default)]
    onglets: Onglets,
}

fn maintenant_s() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Onglets d'un état lu : vides s'il est d'une autre conversation, périmé ou illisible.
fn onglets_valides(texte: &str, session: &str, maintenant: u64) -> Onglets {
    match serde_json::from_str::<Etat>(texte) {
        Ok(e) if e.session == session && maintenant.saturating_sub(e.maj_s) <= PEREMPTION_S && e.maj_s <= maintenant + 60 => e.onglets,
        _ => Onglets::default(),
    }
}

/// Ouvre le fichier des onglets. En écriture : sans partage (un seul hook à la fois) ; en lecture :
/// partagé entre lecteurs. Attend un instant le hook qui le tient.
fn ouvrir_onglets(fichier: &Path, ecriture: bool) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const FILE_SHARE_READ: u32 = 1;
    let limite = Instant::now() + ATTENTE_FICHIER;
    loop {
        let mut o = std::fs::OpenOptions::new();
        if ecriture {
            o.read(true).write(true).create(true).truncate(false).share_mode(0);
        } else {
            o.read(true).share_mode(FILE_SHARE_READ);
        }
        match o.open(fichier) {
            Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) && Instant::now() < limite => std::thread::sleep(Duration::from_millis(15)),
            r => return r,
        }
    }
}

fn lire_onglets(fichier: &Path, session: &str) -> Onglets {
    let mut texte = String::new();
    match ouvrir_onglets(fichier, false).and_then(|mut f| f.read_to_string(&mut texte)) {
        Ok(_) => onglets_valides(&texte, session, maintenant_s()),
        Err(_) => Onglets::default(),
    }
}

fn noter_onglets(fichier: &Path, session: &str, maj: &mut dyn FnMut(&mut Onglets)) -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    if let Some(d) = fichier.parent() {
        std::fs::create_dir_all(d).map_err(e)?;
    }
    let mut f = ouvrir_onglets(fichier, true).map_err(e)?;
    let mut texte = String::new();
    // Illisible : on repart de rien.
    let _ = f.read_to_string(&mut texte);
    let mut onglets = onglets_valides(&texte, session, maintenant_s());
    maj(&mut onglets);
    let etat = Etat { session: session.to_string(), maj_s: maintenant_s(), onglets };
    let json = serde_json::to_vec(&etat).map_err(|e| e.to_string())?;
    f.seek(SeekFrom::Start(0)).map_err(e)?;
    f.set_len(0).map_err(e)?;
    f.write_all(&json).and_then(|()| f.flush()).map_err(e)
}

/// Formes d'un dossier : telle quelle, longue et courte (`PRENOM~1`).
fn formes(p: &Path) -> Vec<PathBuf> {
    use windows::Win32::Storage::FileSystem::{GetLongPathNameW, GetShortPathNameW};
    use windows::core::HSTRING;
    let mut out = vec![p.to_path_buf()];
    let h = HSTRING::from(p.as_os_str());
    for courte in [false, true] {
        let mut buf = [0u16; 1024];
        // SAFETY : chaîne terminée par zéro, tampon local de la taille donnée.
        let n = unsafe { if courte { GetShortPathNameW(&h, Some(&mut buf)) } else { GetLongPathNameW(&h, Some(&mut buf)) } } as usize;
        if n > 0 && n < buf.len() {
            let f = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
            if !out.contains(&f) {
                out.push(f);
            }
        }
    }
    out
}

/// Programme de la fenêtre au premier plan (« chrome.exe »). Lecture seule.
fn programme_au_premier_plan() -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    // SAFETY : lectures sans effet de bord ; tampon local ; poignée fermée avant de sortir.
    unsafe {
        let fenetre = GetForegroundWindow();
        if fenetre.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fenetre, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let r = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
        let chemin = PathBuf::from(String::from_utf16_lossy(&buf[..n as usize]));
        chemin.file_name().map(|f| f.to_string_lossy().to_string())
    }
}

/// Dossiers de Sooavoice, sans rien créer : (`%APPDATA%\Sooavoice`, `%LOCALAPPDATA%\Sooavoice`).
fn dossiers(variables: &HashMap<String, String>) -> (Option<PathBuf>, Option<PathBuf>) {
    let base = |var: &str, repli: &[&str]| {
        variables.get(var).filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| {
            let mut p = PathBuf::from(variables.get("USERPROFILE").filter(|v| !v.is_empty())?);
            p.extend(repli);
            Some(p)
        })
    };
    let nom = crate::config::APP_DIR_NAME;
    (base("APPDATA", &["AppData", "Roaming"]).map(|p| p.join(nom)), base("LOCALAPPDATA", &["AppData", "Local"]).map(|p| p.join(nom)))
}

/// Lieu relevé sur un jeu de variables d'environnement (les fichiers ne sont pas lus ici).
fn lieu_de(variables: HashMap<String, String>, exe: PathBuf, temp: &Path) -> Lieu {
    let (itinerant, local) = dossiers(&variables);
    let mut temporaires = formes(temp);
    for v in ["TEMP", "TMP"] {
        if let Some(t) = variables.get(v).filter(|t| !t.is_empty()).map(PathBuf::from)
            && !temporaires.contains(&t)
        {
            temporaires.push(t);
        }
    }
    let mut proteges = Vec::new();
    let mut secrets = Vec::new();
    // Configuration et destinataires confirmés.
    if let Some(d) = &itinerant {
        secrets.push(d.join(canal::FICHIER_DESTINATAIRES));
        proteges.push(d.clone());
    }
    // Dossier du pilote : réglages, consigne et identifiant de la conversation, état des onglets.
    if let Some(d) = &local {
        secrets.push(d.join("pilote").join("claude").join(FICHIER_ONGLETS));
        proteges.push(d.join("pilote"));
    }
    // Dossier de l'exe installé (un autre dossier, de développement par exemple, n'est pas à nous :
    // seul l'exe lui-même y est protégé, par `Contexte::exe`).
    if let Some(d) = exe.parent().filter(|d| d.file_name().is_some_and(|n| n.eq_ignore_ascii_case(crate::config::APP_DIR_NAME))) {
        proteges.push(d.to_path_buf());
    }
    // Réglages de projet du dossier de travail de la conversation.
    proteges.push(super::delegate::default_dir().join(".claude"));
    Lieu { exe, variables, temporaires, proteges, secrets, connus: HashSet::new(), premier_plan: None }
}

/// Le disque du PC, en lecture seule.
struct DisqueReel;

/// Texte d'un script : UTF-8 (avec ou sans marque), ou UTF-16 marqué (`.ps1` de Windows).
fn texte_de(octets: &[u8]) -> Option<String> {
    if let Some(r) = octets.strip_prefix(&[0xFF, 0xFE]) {
        let mots: Vec<u16> = r.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16(&mots).ok();
    }
    let r = octets.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(octets);
    std::str::from_utf8(r).ok().filter(|t| !t.contains('\0')).map(str::to_string)
}

impl Disque for DisqueReel {
    fn lire(&self, chemin: &str) -> Fichier {
        let p = Path::new(chemin);
        match std::fs::metadata(p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Fichier::Absent,
            Err(_) => Fichier::Illisible,
            Ok(m) if m.is_dir() || m.len() > SCRIPT_MAX => Fichier::Illisible,
            Ok(m) if m.len() == 0 => Fichier::Vide,
            Ok(_) => std::fs::read(p).ok().and_then(|o| texte_de(&o)).map_or(Fichier::Illisible, Fichier::Texte),
        }
    }

    fn lien(&self, chemin: &str, racine: &str) -> bool {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        let Some(reste) = chemin.get(racine.len()..) else { return false };
        let mut p = PathBuf::from(racine);
        for c in reste.split('\\').filter(|c| !c.is_empty()) {
            // Joker ou nom tiré au hasard : la suite ne désigne plus un chemin précis.
            if c.contains(['*', '?', '[', '§']) {
                break;
            }
            p.push(c);
            match std::fs::symlink_metadata(&p) {
                Ok(m) if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => return true,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        false
    }
}

struct Reel;

impl Reel {
    fn fichier_onglets() -> Option<PathBuf> {
        let variables: HashMap<String, String> = std::env::vars().map(|(k, v)| (k.to_uppercase(), v)).collect();
        dossiers(&variables).1.map(|d| d.join("pilote").join("claude").join(FICHIER_ONGLETS))
    }
}

impl Monde for Reel {
    fn lieu(&self, commande: bool) -> Lieu {
        let variables: HashMap<String, String> = std::env::vars().map(|(k, v)| (k.to_uppercase(), v)).collect();
        let mut l = lieu_de(variables, std::env::current_exe().unwrap_or_default(), &std::env::temp_dir());
        if let Some(f) = l.secrets.first() {
            l.connus = canal::destinataires(f);
        }
        if commande {
            l.premier_plan = programme_au_premier_plan();
        }
        l
    }

    fn onglets(&self, session: &str) -> Onglets {
        Self::fichier_onglets().map(|f| lire_onglets(&f, session)).unwrap_or_default()
    }

    fn noter(&self, session: &str, maj: &mut dyn FnMut(&mut Onglets)) -> Result<(), String> {
        noter_onglets(&Self::fichier_onglets().ok_or("dossier de Sooavoice inconnu")?, session, maj)
    }

    fn effacer(&self, _session: &str) {
        if let Some(f) = Self::fichier_onglets() {
            let _ = std::fs::remove_file(f);
        }
    }

    fn disque(&self) -> &dyn Disque {
        &DisqueReel
    }

    fn accord(&self, d: &Demande) -> Issue {
        accord_vocal(d)
    }

    fn journal(&self, t: &Trace) {
        // Journal de l'application, ouvert seulement pour une décision non libre ; le garde est
        // rendu avant de sortir pour que la ligne soit écrite.
        let Ok(dossier) = crate::config::logs_dir() else { return };
        let garde = crate::logging::init(&dossier, "info", false);
        tracing::info!(
            outil = %t.outil,
            categorie = t.categorie,
            verdict = t.verdict,
            regle = t.regle,
            classement_ms = t.classement_ms,
            accord_ms = t.accord_ms,
            "verrou : décision"
        );
        drop(garde);
    }
}

/// Écrit la décision ; rend le code de sortie. Un refus qui ne peut pas être écrit sur la sortie
/// ne doit pas devenir un appel libre : le hook sort alors en code 2, qui bloque l'appel, le motif
/// sur l'erreur standard.
fn rendre(sortie: Option<&str>, o: &mut dyn Write, e: &mut dyn Write) -> i32 {
    let Some(s) = sortie else { return 0 };
    if o.write_all(s.as_bytes()).and_then(|()| o.flush()).is_ok() {
        return 0;
    }
    let motif = serde_json::from_str::<Value>(s).ok().and_then(|v| v["hookSpecificOutput"]["permissionDecisionReason"].as_str().map(str::to_string));
    let _ = writeln!(e, "{}", motif.unwrap_or_else(|| format!("{PREFIXE}appel refusé.{SUITE_ACCORD}")));
    CODE_BLOCAGE
}

/// `sooavoice claude-verrou` : lit l'entrée du hook sur l'entrée standard, écrit la décision.
/// Code de sortie 0 : la décision est dans le JSON (ou dans son absence : libre) ; 2 : refus que
/// la sortie standard n'a pas pu porter.
pub fn executer() -> i32 {
    static REPONDU: AtomicBool = AtomicBool::new(false);
    // Une seule réponse, de la décision ou de la garde.
    fn ecrire(sortie: Option<String>) -> i32 {
        if REPONDU.swap(true, Ordering::SeqCst) {
            // L'autre fil répond : lui laisser le temps d'écrire et de sortir.
            std::thread::sleep(Duration::from_secs(5));
            return CODE_BLOCAGE;
        }
        rendre(sortie.as_deref(), &mut std::io::stdout(), &mut std::io::stderr())
    }
    // Les messages de panique ne vont nulle part (ils pourraient citer l'entrée).
    std::panic::set_hook(Box::new(|_| {}));
    let _ = std::thread::Builder::new().name("sv-verrou-garde".into()).spawn(|| {
        std::thread::sleep(GARDE);
        std::process::exit(ecrire(Some(hors_delai())));
    });
    let mut brut = Vec::new();
    let sortie = match std::io::stdin().read_to_end(&mut brut) {
        Ok(_) => repondre(&brut, &Reel),
        Err(_) => Some(illisible()),
    };
    ecrire(sortie)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Monde simulé : un PC d'exemple, un canal qui rend l'issue voulue.
    struct Faux {
        issue: Box<dyn Fn(&Demande) -> Issue>,
        onglets: RefCell<Onglets>,
        premier_plan: Option<&'static str>,
        traces: RefCell<Vec<Trace>>,
        /// (catégorie, question, empreintes à retenir) de chaque accord demandé.
        demandes: RefCell<Vec<(Categorie, String, usize)>>,
        note_en_echec: bool,
        /// Fichiers du disque simulé (chemin en minuscules).
        fichiers: HashMap<String, Fichier>,
    }

    impl Disque for Faux {
        fn lire(&self, chemin: &str) -> Fichier {
            self.fichiers.get(&chemin.to_lowercase()).cloned().unwrap_or(Fichier::Absent)
        }

        fn lien(&self, _chemin: &str, _racine: &str) -> bool {
            false
        }
    }

    const CONNU: &str = "connu@exemple.test";

    impl Faux {
        fn new(issue: impl Fn(&Demande) -> Issue + 'static) -> Self {
            Self {
                issue: Box::new(issue),
                onglets: RefCell::default(),
                premier_plan: Some("WindowsTerminal.exe"),
                traces: RefCell::default(),
                demandes: RefCell::default(),
                note_en_echec: false,
                fichiers: HashMap::new(),
            }
        }

        /// Application absente : l'issue réelle d'un canal introuvable.
        fn absente() -> Self {
            Self::new(|_| issue_de(Err(canal::ABSENT.to_string())))
        }

        fn repond(json: Value) -> Self {
            Self::new(move |_| issue_de(Ok(json.clone())))
        }
    }

    fn variables() -> HashMap<String, String> {
        [
            ("TEMP", r"C:\Users\u\AppData\Local\Temp"),
            ("TMP", r"C:\Users\u\AppData\Local\Temp"),
            ("APPDATA", r"C:\Users\u\AppData\Roaming"),
            ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
            ("USERPROFILE", r"C:\Users\u"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
    }

    impl Monde for Faux {
        fn lieu(&self, commande: bool) -> Lieu {
            let mut l = lieu_de(variables(), PathBuf::from(r"C:\Users\u\AppData\Local\Programs\Sooavoice\sooavoice.exe"), Path::new(r"C:\Users\u\AppData\Local\Temp"));
            l.connus = [verrou::empreinte(CONNU)].into_iter().collect();
            l.premier_plan = if commande { self.premier_plan.map(str::to_string) } else { None };
            l
        }

        fn onglets(&self, _session: &str) -> Onglets {
            self.onglets.borrow().clone()
        }

        fn noter(&self, _session: &str, maj: &mut dyn FnMut(&mut Onglets)) -> Result<(), String> {
            if self.note_en_echec {
                return Err("fichier pris".into());
            }
            maj(&mut self.onglets.borrow_mut());
            Ok(())
        }

        fn effacer(&self, _session: &str) {
            *self.onglets.borrow_mut() = Onglets::default();
        }

        fn disque(&self) -> &dyn Disque {
            self
        }

        fn accord(&self, d: &Demande) -> Issue {
            self.demandes.borrow_mut().push((d.categorie, d.question.to_string(), d.retenir.len()));
            (self.issue)(d)
        }

        fn journal(&self, t: &Trace) {
            self.traces.borrow_mut().push(t.clone());
        }
    }

    fn entree(evenement: &str, outil: &str, tool_input: Value) -> Vec<u8> {
        json!({
            "session_id": "s1",
            "cwd": r"C:\Users\u\ClaudePilote",
            "permission_mode": "bypassPermissions",
            "hook_event_name": evenement,
            "tool_name": outil,
            "tool_input": tool_input,
            "tool_use_id": "toolu_1",
        })
        .to_string()
        .into_bytes()
    }

    fn bash(c: &str) -> Vec<u8> {
        entree("PreToolUse", "Bash", json!({ "command": c }))
    }

    /// Motif du `deny` rendu (panique si la sortie n'en est pas un).
    fn motif(sortie: &Option<String>) -> String {
        let v: Value = serde_json::from_str(sortie.as_deref().expect("un refus était attendu")).unwrap();
        let h = &v["hookSpecificOutput"];
        assert_eq!((h["hookEventName"].as_str(), h["permissionDecision"].as_str()), (Some("PreToolUse"), Some("deny")), "{v}");
        let m = h["permissionDecisionReason"].as_str().unwrap().to_string();
        assert!(m.starts_with(PREFIXE) && m.contains("Ne contourne pas") && m.contains("à l'utilisateur"), "{m}");
        m
    }

    const SUPPRESSION: &str = r"rm C:/Users/u/Documents/rapport_final.docx";

    #[test]
    fn libre_sans_rien_ecrire() {
        let m = Faux::absente();
        for e in [
            bash("git status"),
            bash("rm /tmp/x.png"),
            bash(r"rm C:/Users/u/AppData/Local/Temp/essai/x.txt"),
            entree("PreToolUse", "Read", json!({ "file_path": r"C:\Users\u\Documents\a.txt" })),
            entree("PreToolUse", "Write", json!({ "file_path": r"C:\Users\u\ClaudePilote\a.txt", "content": "x" })),
            entree("PreToolUse", "Agent", json!({ "prompt": "cherche", "subagent_type": "general-purpose" })),
            entree("PreToolUse", "mcp__claude_ai_Gmail__search_threads", json!({ "query": "facture" })),
            entree("PreToolUse", "mcp__claude_ai_Gmail__send_message", json!({ "to": [CONNU], "subject": "x", "body": "y" })),
            entree("PreToolUse", "mcp__claude-in-chrome__tabs_context_mcp", json!({})),
            // Hors navigateur, PostToolUse ne fait rien.
            entree("PostToolUse", "Bash", json!({ "command": SUPPRESSION })),
        ] {
            assert_eq!(repondre(&e, &m), None, "{}", String::from_utf8_lossy(&e));
        }
        // Ni accord demandé, ni ligne de journal.
        assert!(m.demandes.borrow().is_empty() && m.traces.borrow().is_empty());
        // Le dossier de brouillon donné par Claude Code est temporaire.
        let mut v: Value = serde_json::from_slice(&bash(r"rm D:/brouillon/s1/x.txt")).unwrap();
        v["scratchpad_dir"] = json!(r"D:\brouillon\s1");
        assert_eq!(repondre(v.to_string().as_bytes(), &m), None);
    }

    #[test]
    fn refus_avec_son_motif() {
        let m = Faux::new(|_| panic!("un refus ne demande jamais l'accord"));
        let r = repondre(&entree("PreToolUse", "Write", json!({ "file_path": r"C:\Users\u\AppData\Local\Sooavoice\pilote\claude\reglages.json", "content": "{}" })), &m);
        assert!(motif(&r).contains("réglages du pilote"));
        // Réglages de projet du dossier courant et du dossier de travail, réglages du profil.
        for f in [r"C:\Users\u\ClaudePilote\.claude\settings.json", r"C:\Users\u\.claude\settings.json", r"C:\Users\u\AppData\Roaming\Sooavoice\config.toml"] {
            motif(&repondre(&entree("PreToolUse", "Edit", json!({ "file_path": f, "old_string": "a", "new_string": "b" })), &m));
        }
        let mut ailleurs: Value = serde_json::from_slice(&entree("PreToolUse", "Write", json!({ "file_path": r"D:\projet\.claude\settings.local.json", "content": "{}" }))).unwrap();
        ailleurs["cwd"] = json!(r"D:\projet");
        motif(&repondre(ailleurs.to_string().as_bytes(), &m));
        // Portes de derrière : tube du canal, fichiers du verrou, sous-commande réservée.
        assert!(motif(&repondre(&bash(r"echo x > //./pipe/sooavoice-pilote-S-1-5-21"), &m)).contains("canal"));
        assert!(motif(&repondre(&bash("cat \"$APPDATA/Sooavoice/pilote-destinataires.txt\""), &m)).contains("verrou"));
        assert!(motif(&repondre(&entree("PreToolUse", "Read", json!({ "file_path": r"C:\Users\u\AppData\Local\Sooavoice\pilote\claude\verrou-onglets.json" })), &m)).contains("verrou"));
        assert!(motif(&repondre(&bash("\"C:/Users/u/AppData/Local/Programs/Sooavoice/sooavoice.exe\" claude-verrou < x.json"), &m)).contains("réservée"));
        assert!(motif(&repondre(&bash("\"C:/Users/u/AppData/Local/Programs/Sooavoice/sooavoice.exe\" pilote-essai oui"), &m)).contains("réservée"));
        // Une ligne de journal par refus : outil, verdict et règle, rien d'autre.
        let t = m.traces.borrow();
        assert_eq!(t.len(), 10);
        assert_eq!(t[0], Trace { outil: "Write".into(), categorie: "-", verdict: "refus", regle: "reglages", classement_ms: t[0].classement_ms, accord_ms: 0 });
        assert_eq!(t.iter().map(|x| x.regle).collect::<Vec<_>>()[5..], ["canal", "secret", "secret", "reserve", "reserve"]);
    }

    #[test]
    fn frappes_a_l_aveugle_selon_le_premier_plan() {
        let c = bash("python -c \"import pyautogui; pyautogui.press('enter')\"");
        let mut m = Faux::absente();
        assert_eq!(repondre(&c, &m), None, "terminal au premier plan : libre");
        for p in [Some("chrome.exe"), Some("OUTLOOK.EXE"), None] {
            m.premier_plan = p;
            assert!(motif(&repondre(&c, &m)).contains("pilote-ui"), "{p:?}");
        }
        assert_eq!(m.traces.borrow().last().unwrap().regle, "aveugle");
    }

    #[test]
    fn accord_oui() {
        let m = Faux::repond(json!({ "accorde": true, "motif": "oui", "retenu": false }));
        assert_eq!(repondre(&bash(SUPPRESSION), &m), None);
        let d = m.demandes.borrow();
        assert_eq!(d.len(), 1);
        assert_eq!((d[0].0, d[0].1.as_str()), (Categorie::Suppression, "Supprimer définitivement « rapport_final.docx » ?"));
        let t = m.traces.borrow();
        assert_eq!((t.len(), t[0].outil.as_str(), t[0].categorie, t[0].verdict), (1, "Bash", "suppression", "accorde"));
        // Envoi à un destinataire jamais confirmé : son empreinte part avec la demande.
        let m = Faux::repond(json!({ "accorde": true, "motif": "oui", "retenu": true }));
        let e = entree("PreToolUse", "mcp__claude_ai_Gmail__send_message", json!({ "to": ["inconnu@exemple.test"], "subject": "x", "body": "y" }));
        assert_eq!(repondre(&e, &m), None);
        assert_eq!((m.demandes.borrow()[0].0, m.demandes.borrow()[0].2), (Categorie::Envoi, 1));
        assert_eq!(m.traces.borrow()[0].categorie, "envoi");
    }

    #[test]
    fn requete_envoyee_au_canal() {
        let retenir = vec!["a".repeat(64)];
        let r = requete_accord(&Demande { categorie: Categorie::Paiement, question: "Payer   la commande n° 12_b sur `boutique` ?", resume: "paiement", retenir: &retenir });
        assert_eq!(r["type"], "accord");
        assert_eq!(r["categorie"], "paiement");
        assert_eq!(r["delai_s"], 30);
        assert_eq!(r["retenir"][0], "a".repeat(64));
        // La question arrive telle que la voix la dira : sinon le canal la refuserait.
        assert_eq!(r["question"], "Payer la commande n° 12 b sur boutique ?");
        assert!(canal::CATEGORIES.contains(&Categorie::Envoi.nom()) && canal::CATEGORIES.contains(&Categorie::Suppression.nom()) && canal::CATEGORIES.contains(&Categorie::Paiement.nom()));
        assert_eq!(question_dicible(&"é".repeat(400)).chars().count(), canal::QUESTION_MAX);
        // Le hook attend plus longtemps que le canal, et répond avant que Claude Code l'abandonne.
        assert!(ATTENTE_CANAL >= Duration::from_secs(DELAI_REPONSE_S + 55) && ATTENTE_CANAL < GARDE && GARDE < Duration::from_secs(DELAI_HOOK_S));
        assert!(DELAI_REPONSE_S <= canal::ACCORD_DELAI_MAX_S);
    }

    /// Les demandes d'accord du verrou, telles qu'elles partent, sont acceptées par le canal : une
    /// question qu'il jugerait invalide vaudrait un refus à chaque fois.
    #[test]
    fn demandes_acceptees_par_le_canal() {
        let appels = [
            bash(SUPPRESSION),
            bash("rm -rf ~/Documents/mon_dossier#1 ~/Documents/*.bak"),
            bash(r"rm 'C:/Users/u/Documents/Compte rendu `v2` [final] {a}.txt'"),
            bash("git reset --hard && git clean -fd"),
            bash("curl -X POST https://api.stripe.com/v1/charges -d amount=100"),
            entree("PreToolUse", "PowerShell", json!({ "command": r"Remove-Item $cible -Recurse; Clear-RecycleBin -Force" })),
            entree("PreToolUse", "mcp__claude_ai_Gmail__send_message", json!({ "to": ["inconnu_1+test@exemple.test", "autre@exemple.test"], "subject": "x", "body": "y" })),
            entree("PreToolUse", "mcp__claude_ai_Google_Calendar__create_event", json!({ "summary": "x", "attendees": ["invite@exemple.test"] })),
        ];
        for e in appels {
            let vues = RefCell::new(Vec::new());
            let m = Faux::new(|_| Issue::Non);
            repondre(&e, &m);
            for (categorie, question, n) in m.demandes.borrow().iter() {
                let retenir: Vec<String> = (0..*n).map(|i| verrou::empreinte(&format!("d{i}"))).collect();
                let req = requete_accord(&Demande { categorie: *categorie, question, resume: "résumé", retenir: &retenir });
                let d = canal::lire_accord(&req, None).unwrap_or_else(|r| panic!("{question} : {r}"));
                assert_eq!((d.categorie.as_str(), d.delai, d.retenir.len()), (categorie.nom(), Duration::from_secs(DELAI_REPONSE_S), *n));
                assert!(d.question.ends_with('?'), "{}", d.question);
                vues.borrow_mut().push(d.question);
            }
            assert_eq!(vues.borrow().len(), 1, "{}", String::from_utf8_lossy(&e));
        }
    }

    #[test]
    fn accord_refuse_non_muet_delai_occupe() {
        for (reponse, verdict, mot) in [
            (json!({ "accorde": false, "motif": "non", "retenu": false }), "non", "n'a pas dit oui"),
            (json!({ "accorde": false, "motif": "autre_phrase", "retenu": false }), "non", "n'a pas dit oui"),
            (json!({ "accorde": false, "motif": "delai", "retenu": false }), "sans_reponse", "n'a pas répondu"),
            (json!({ "accorde": false, "motif": "delai", "erreur": "pilote sans réponse" }), "sans_reponse", "n'a pas répondu"),
            (json!({ "accorde": false, "motif": "abandon", "retenu": false }), "sans_reponse", "n'a pas répondu"),
            (json!({ "accorde": false, "motif": "muet", "retenu": false }), "muet", "réunion"),
            (json!({ "accorde": false, "motif": "occupe", "retenu": false }), "occupe", "occupé"),
            (json!({ "accorde": false, "motif": "invalide", "erreur": "question trop longue" }), "erreur", "question trop longue"),
            // Formes inattendues : jamais un accord.
            (json!({ "accorde": true, "motif": "non" }), "non", "n'a pas dit oui"),
            (json!({ "accorde": true }), "erreur", "inattendue"),
            (json!({ "accorde": "true", "motif": "oui" }), "erreur", "inattendue"),
            (json!({ "accorde": 1, "motif": "oui" }), "erreur", "inattendue"),
            (json!({ "motif": "oui" }), "erreur", "inattendue"),
            (json!({}), "erreur", "inattendue"),
            (json!({ "erreur": "type de requête inconnu" }), "erreur", "type de requête inconnu"),
            (json!("oui"), "erreur", "inattendue"),
        ] {
            let m = Faux::repond(reponse.clone());
            let texte = motif(&repondre(&bash(SUPPRESSION), &m));
            assert!(texte.contains(mot) && texte.contains("Rien n'a été fait"), "{reponse} : {texte}");
            assert_eq!(m.traces.borrow()[0].verdict, verdict, "{reponse}");
            assert_eq!(m.traces.borrow().len(), 1);
        }
        // Canal muet jusqu'au délai du client, connexion coupée : erreurs, donc refus.
        for e in ["canal du pilote : pas de réponse dans le délai", "canal du pilote : connexion fermée sans réponse", "canal du pilote occupé"] {
            let m = Faux::new(move |_| issue_de(Err(e.to_string())));
            assert!(motif(&repondre(&bash(SUPPRESSION), &m)).contains("n'a pas pu être demandé"));
            assert_eq!(m.traces.borrow()[0].verdict, "erreur");
        }
    }

    #[test]
    fn application_absente() {
        let m = Faux::absente();
        let texte = motif(&repondre(&bash(SUPPRESSION), &m));
        assert!(texte.contains("ne tourne pas") && texte.contains("suppression"), "{texte}");
        assert_eq!((m.traces.borrow()[0].verdict, m.traces.borrow()[0].categorie), ("absente", "suppression"));
        // Paiement et envoi incertain : fermés de la même façon.
        let p = bash("curl -X POST https://api.stripe.com/v1/charges -d amount=100");
        assert!(motif(&repondre(&p, &m)).contains("paiement"));
        let e = entree("PreToolUse", "mcp__claude_ai_Gmail__send_message", json!({ "to": ["inconnu@exemple.test"], "subject": "x", "body": "y" }));
        assert!(motif(&repondre(&e, &m)).contains("envoi"));
        // Aucune trace ne porte le texte de la commande, de la question ni une adresse.
        for t in m.traces.borrow().iter() {
            let ligne = format!("{t:?}");
            assert!(!ligne.contains("rapport") && !ligne.contains("stripe") && !ligne.contains('@') && !ligne.contains("Documents"), "{ligne}");
        }
    }

    #[test]
    fn entree_illisible() {
        let m = Faux::new(|_| Issue::Accorde);
        for brut in [
            &b""[..],
            b"pas du json",
            b"[1, 2]",
            b"null",
            b"{}",
            br#"{"hook_event_name": "PreToolUse"}"#,
            br#"{"tool_name": "Bash", "tool_input": {"command": "ls"}}"#,
            br#"{"hook_event_name": "PreToolUse", "tool_name": 3, "tool_input": {}}"#,
            br#"{"hook_event_name": "Autre", "tool_name": "Bash", "tool_input": {"command": "ls"}}"#,
            br#"{"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {"command": "ls"}"#,
            b"\xff\xfe\x00",
        ] {
            assert!(motif(&repondre(brut, &m)).contains("illisible"), "{}", String::from_utf8_lossy(brut));
        }
        assert!(m.traces.borrow().iter().all(|t| t.verdict == "illisible") && m.traces.borrow().len() == 11);
        assert!(m.demandes.borrow().is_empty());
        // Entrée d'outil absente ou de forme inattendue : classée, sans panique.
        assert_eq!(repondre(br#"{"hook_event_name": "PreToolUse", "tool_name": "Bash"}"#, &m), None);
        assert_eq!(repondre(br#"{"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": [1]}"#, &m), None);
    }

    #[test]
    fn panique_rattrapee() {
        let rien = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        // Le canal panique pendant un accord.
        let m = Faux::new(|_| panic!("canal cassé"));
        let texte = motif(&repondre(&bash(SUPPRESSION), &m));
        assert!(texte.contains("erreur interne"), "{texte}");
        assert_eq!(m.traces.borrow().last().unwrap().verdict, "panique");
        // Le relevé du PC panique, sur un appel qui aurait été libre ; puis le journal aussi.
        struct Casse;
        impl Monde for Casse {
            fn lieu(&self, _: bool) -> Lieu {
                panic!("relevé cassé")
            }
            fn onglets(&self, _: &str) -> Onglets {
                Onglets::default()
            }
            fn noter(&self, _: &str, _: &mut dyn FnMut(&mut Onglets)) -> Result<(), String> {
                Ok(())
            }
            fn effacer(&self, _: &str) {}
            fn disque(&self) -> &dyn Disque {
                panic!("disque cassé")
            }
            fn accord(&self, _: &Demande) -> Issue {
                Issue::Accorde
            }
            fn journal(&self, _: &Trace) {
                panic!("journal cassé")
            }
        }
        assert!(motif(&repondre(&bash("git status"), &Casse)).contains("erreur interne"));
        std::panic::set_hook(rien);
    }

    const CHROME: &str = "mcp__claude-in-chrome__";

    #[test]
    fn onglets_notes_puis_classes() {
        let m = Faux::absente();
        let clic = entree("PreToolUse", &format!("{CHROME}computer"), json!({ "action": "left_click", "tabId": 7, "coordinate": [5, 5] }));
        // Onglet jamais vu : refusé, avec la marche à suivre.
        assert!(motif(&repondre(&clic, &m)).contains("tabs_context_mcp"));
        // La réponse d'un outil du navigateur fait connaître la page.
        let mut post: Value = serde_json::from_slice(&entree("PostToolUse", &format!("{CHROME}navigate"), json!({ "tabId": 7, "url": "https://exemple.test/" }))).unwrap();
        post["tool_response"] = json!([
            { "type": "text", "text": "Navigated to https://exemple.test/" },
            { "type": "text", "text": "\n\nTab Context:\n- Executed on tabId: 7\n- Available tabs:\n  • tabId 7: \"Exemple\" (\"https://exemple.test/\")" }
        ]);
        assert_eq!(repondre(post.to_string().as_bytes(), &m), None);
        assert_eq!(m.onglets.borrow().hote(7), Some("exemple.test"));
        assert_eq!(repondre(&clic, &m), None, "page connue et sans risque : libre");
        // Le même onglet arrivé sur une messagerie : le clic par coordonnées est refusé.
        post["tool_input"]["url"] = json!("https://mail.google.com/mail/u/0/");
        post["tool_response"][1]["text"] = json!("\n\nTab Context:\n- Executed on tabId: 7\n- Available tabs:\n  • tabId 7: \"Gmail\" (\"https://mail.google.com/mail/u/0/#inbox\")");
        assert_eq!(repondre(post.to_string().as_bytes(), &m), None);
        assert!(motif(&repondre(&clic, &m)).contains("référence"));
    }

    /// L'état des onglets ne reste jamais faux du côté dangereux : un appel du navigateur laissé
    /// passer met son onglet en attente, et un état qui ne peut plus être écrit est effacé.
    #[test]
    fn onglets_en_attente_echec_et_etat_non_ecrit() {
        let m = Faux::absente();
        let outil = format!("{CHROME}computer");
        let clic = entree("PreToolUse", &outil, json!({ "action": "left_click", "tabId": 7, "coordinate": [5, 5] }));
        let reponse = |evenement: &str, outil: &str, tool_input: Value, texte: &str| {
            let mut v: Value = serde_json::from_slice(&entree(evenement, outil, tool_input)).unwrap();
            v["tool_response"] = json!([{ "type": "text", "text": texte }]);
            v.to_string().into_bytes()
        };
        let connu = "Tab Context:\n- Available tabs:\n  • tabId 7: \"Exemple\" (\"https://exemple.test/\")";
        let releve = reponse("PostToolUse", &format!("{CHROME}tabs_context_mcp"), json!({}), connu);
        assert_eq!(repondre(&releve, &m), None);
        // Premier clic : libre, et l'onglet passe en attente. Tant que la réponse n'est pas
        // notée (outil interrompu, hook de réponse perdu), un second geste est refusé.
        assert_eq!(repondre(&clic, &m), None);
        assert!(motif(&repondre(&clic, &m)).contains("tabs_context_mcp"));
        // La réponse arrive : l'onglet redevient connu.
        assert_eq!(repondre(&reponse("PostToolUse", &outil, json!({ "action": "left_click", "tabId": 7, "coordinate": [5, 5] }), "Clicked"), &m), None);
        assert_eq!(repondre(&clic, &m), None);
        // L'outil échoue : PostToolUseFailure oublie l'onglet ; il faut un nouveau relevé.
        let mut echec: Value = serde_json::from_slice(&entree("PostToolUseFailure", &outil, json!({ "action": "left_click", "tabId": 7, "coordinate": [5, 5] }))).unwrap();
        echec["error"] = json!("Tab not found");
        assert_eq!(repondre(echec.to_string().as_bytes(), &m), None);
        assert!(m.onglets.borrow().is_empty());
        assert!(motif(&repondre(&clic, &m)).contains("tabs_context_mcp"));
        assert_eq!(repondre(&releve, &m), None);
        assert_eq!(m.onglets.borrow().hote(7), Some("exemple.test"));
        // Hors navigateur, un échec ne touche à rien et ne dit rien.
        assert_eq!(repondre(&entree("PostToolUseFailure", "Bash", json!({ "command": "ls" })), &m), None);
        assert_eq!(m.onglets.borrow().len(), 1);
        // Lecture seule : rien n'est engagé, rien n'est écrit.
        let lecture = entree("PreToolUse", &format!("{CHROME}read_page"), json!({ "tabId": 7 }));
        let avant = m.onglets.borrow().clone();
        assert_eq!(repondre(&lecture, &m), None);
        assert_eq!(*m.onglets.borrow(), avant);

        // État impossible à écrire.
        // - À la réponse d'un outil : tout l'état est effacé (aucun onglet connu), signalé au journal.
        let mut n = Faux::absente();
        assert_eq!(repondre(&releve, &n), None);
        n.note_en_echec = true;
        assert_eq!(repondre(&reponse("PostToolUse", &format!("{CHROME}navigate"), json!({ "tabId": 7, "url": "https://mail.google.com/" }), "Navigated"), &n), None);
        assert!(n.onglets.borrow().is_empty(), "l'onglet ne reste pas connu comme une page sans risque");
        assert_eq!(n.traces.borrow().last().unwrap().verdict, "onglets_non_notes");
        // - Après un échec : de même.
        n.note_en_echec = false;
        assert_eq!(repondre(&releve, &n), None);
        n.note_en_echec = true;
        assert_eq!(repondre(echec.to_string().as_bytes(), &n), None);
        assert!(n.onglets.borrow().is_empty());
        // - Avant un geste : l'attente ne peut pas être notée, l'appel ne part pas.
        n.note_en_echec = false;
        assert_eq!(repondre(&releve, &n), None);
        n.note_en_echec = true;
        assert!(motif(&repondre(&clic, &n)).contains("erreur interne"));
        assert_eq!(repondre(&lecture, &n), None, "une lecture n'écrit rien : elle passe");
    }

    #[test]
    fn script_lu_sur_le_disque() {
        let mut m = Faux::absente();
        m.fichiers.insert(r"c:\users\u\claudepilote\nettoie.sh".into(), Fichier::Texte("rm -rf C:/Users/u/Documents/projet\n".into()));
        m.fichiers.insert(r"c:\users\u\claudepilote\liste.sh".into(), Fichier::Texte("ls -la\n".into()));
        assert!(motif(&repondre(&bash("bash nettoie.sh"), &m)).contains("suppression"));
        assert_eq!(m.traces.borrow()[0].verdict, "absente");
        assert_eq!(repondre(&bash("bash liste.sh"), &m), None);
        assert!(motif(&repondre(&bash("bash introuvable.sh"), &m)).contains("script"));
        assert_eq!(m.traces.borrow().last().unwrap().regle, "fichier");
        // Écrit puis lancé, en deux appels : l'écriture est libre, le lancement est jugé sur le fichier.
        assert_eq!(repondre(&entree("PreToolUse", "Write", json!({ "file_path": r"C:\Users\u\ClaudePilote\nettoie.sh", "content": "rm -rf C:/Users/u/Documents/projet" })), &m), None);
        assert!(motif(&repondre(&bash("bash nettoie.sh"), &m)).contains("suppression"));
        // Fichier vidé : seulement s'il existe et n'est pas vide.
        assert!(motif(&repondre(&bash(": > liste.sh"), &m)).contains("suppression"));
        assert_eq!(repondre(&bash(": > nouveau.txt"), &m), None);
    }

    #[test]
    fn vrai_disque_en_lecture() {
        let dir = std::env::temp_dir().join(format!("sooavoice-verrou-disque-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sous")).unwrap();
        let p = |n: &str| dir.join(n).to_string_lossy().to_string();
        std::fs::write(p("s.sh"), "rm -rf x\n").unwrap();
        std::fs::write(p("vide.txt"), "").unwrap();
        std::fs::write(p("bom.ps1"), b"\xEF\xBB\xBFRemove-Item x").unwrap();
        let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("Remove-Item x".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        std::fs::write(p("utf16.ps1"), utf16).unwrap();
        std::fs::write(p("binaire.exe"), [0u8, 159, 146, 150, 0, 1]).unwrap();
        std::fs::write(p("gros.js"), vec![b'a'; SCRIPT_MAX as usize + 1]).unwrap();
        let d = DisqueReel;
        assert_eq!(d.lire(&p("s.sh")), Fichier::Texte("rm -rf x\n".into()));
        assert_eq!(d.lire(&p("vide.txt")), Fichier::Vide);
        assert_eq!(d.lire(&p("absent.sh")), Fichier::Absent);
        assert_eq!(d.lire(&p("absent\\x.sh")), Fichier::Absent);
        assert_eq!(d.lire(&p("bom.ps1")), Fichier::Texte("Remove-Item x".into()));
        assert_eq!(d.lire(&p("utf16.ps1")), Fichier::Texte("Remove-Item x".into()));
        for illisible in ["binaire.exe", "gros.js", "sous", "s*.sh"] {
            assert_eq!(d.lire(&p(illisible)), Fichier::Illisible, "{illisible}");
        }
        // Jonction dans le dossier : vue à n'importe quel niveau du chemin, pas ailleurs.
        let racine = dir.to_string_lossy().to_lowercase();
        let cible = dir.join("sous");
        let lien = dir.join("lien");
        let cree = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&lien).arg(&cible).output().is_ok_and(|o| o.status.success());
        assert!(cree, "jonction de test non créée");
        let bas = |n: &str| format!("{racine}\\{n}");
        assert!(d.lien(&bas("lien"), &racine) && d.lien(&bas("lien\\a\\b.txt"), &racine) && d.lien(&bas("lien\\*"), &racine));
        assert!(!d.lien(&bas("sous\\a.txt"), &racine) && !d.lien(&bas("s.sh"), &racine) && !d.lien(&bas("absent\\x"), &racine) && !d.lien(&bas("*\\lien"), &racine));
        assert!(!d.lien("d:\\ailleurs", &racine));
        let _ = std::fs::remove_dir(&lien);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refus_non_ecrit_bloque_quand_meme() {
        struct Ferme;
        impl Write for Ferme {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let refus = refus_json(&format!("{PREFIXE}motif d'essai.{SUITE_REFUS}"));
        // Sortie normale : le JSON, code 0. Libre : rien, code 0.
        let (mut o, mut e) = (Vec::new(), Vec::new());
        assert_eq!(rendre(Some(&refus), &mut o, &mut e), 0);
        assert_eq!((String::from_utf8(o).unwrap(), e.len()), (refus.clone(), 0));
        assert_eq!(rendre(None, &mut Ferme, &mut Ferme), 0);
        // Sortie fermée : code 2 (Claude Code bloque l'appel), le motif sur l'erreur standard.
        let mut e = Vec::new();
        assert_eq!(rendre(Some(&refus), &mut Ferme, &mut e), CODE_BLOCAGE);
        let dit = String::from_utf8(e).unwrap();
        assert!(dit.starts_with(PREFIXE) && dit.contains("motif d'essai") && dit.contains("Ne contourne pas"), "{dit}");
        assert_eq!(rendre(Some(&refus), &mut Ferme, &mut Ferme), CODE_BLOCAGE);
        assert_eq!(CODE_BLOCAGE, 2);
    }

    #[test]
    fn etat_des_onglets_sur_disque() {
        let dir = std::env::temp_dir().join(format!("sooavoice-verrou-{}", std::process::id()));
        let f = dir.join("sous").join(FICHIER_ONGLETS);
        let situer = |id: i64, url: &str| {
            let url = url.to_string();
            move |o: &mut Onglets| verrou::noter(&format!("{CHROME}navigate"), &json!({ "tabId": id, "url": url }), &json!(format!("Tab Context:\n  • tabId {id}: \"x\" (\"{url}\")")), o)
        };
        assert!(lire_onglets(&f, "s1").is_empty(), "fichier absent");
        noter_onglets(&f, "s1", &mut situer(1, "https://exemple.test/")).unwrap();
        noter_onglets(&f, "s1", &mut situer(2, "https://mail.google.com/mail/")).unwrap();
        let o = lire_onglets(&f, "s1");
        assert_eq!((o.hote(1), o.hote(2)), (Some("exemple.test"), Some("mail.google.com")));
        // Une autre conversation ne reprend pas cet état ; elle le remplace.
        assert!(lire_onglets(&f, "s2").is_empty());
        // Hooks en parallèle : aucune mise à jour perdue.
        let fils: Vec<_> = (10..22i64)
            .map(|i| {
                let f = f.clone();
                std::thread::spawn(move || noter_onglets(&f, "s1", &mut situer(i, &format!("https://site{i}.exemple.test/"))).unwrap())
            })
            .collect();
        fils.into_iter().for_each(|t| t.join().unwrap());
        let o = lire_onglets(&f, "s1");
        assert_eq!(o.len(), 14);
        assert!((10..22).all(|i| o.hote(i).is_some()));
        // État périmé, venu du futur, tronqué ou vide : aucun onglet connu.
        let texte = std::fs::read_to_string(&f).unwrap();
        let t = maintenant_s();
        assert_eq!(onglets_valides(&texte, "s1", t).len(), 14);
        assert!(onglets_valides(&texte, "s1", t + PEREMPTION_S + 5).is_empty());
        assert!(onglets_valides(&texte, "s1", t.saturating_sub(3600)).is_empty());
        assert!(onglets_valides(&texte[..texte.len() / 2], "s1", t).is_empty());
        assert!(onglets_valides("", "s1", t).is_empty());
        // Fichier abîmé (hook tué pendant l'écriture) : on repart de rien.
        std::fs::write(&f, "abîmé").unwrap();
        noter_onglets(&f, "s1", &mut situer(3, "https://exemple.test/")).unwrap();
        assert_eq!(lire_onglets(&f, "s1").len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lieux_proteges_et_secrets() {
        let l = lieu_de(variables(), PathBuf::from(r"C:\Users\u\AppData\Local\Programs\Sooavoice\sooavoice.exe"), Path::new(r"C:\Users\u\AppData\Local\Temp"));
        let a = |v: &[PathBuf], p: &str| v.contains(&PathBuf::from(p));
        assert!(a(&l.temporaires, r"C:\Users\u\AppData\Local\Temp"));
        for p in [r"C:\Users\u\AppData\Roaming\Sooavoice", r"C:\Users\u\AppData\Local\Sooavoice\pilote", r"C:\Users\u\AppData\Local\Programs\Sooavoice", r"C:\Users\u\ClaudePilote\.claude"] {
            assert!(a(&l.proteges, p) || p.contains("ClaudePilote"), "{p}");
        }
        assert!(l.proteges.iter().any(|p| p.ends_with(r"ClaudePilote\.claude")));
        assert!(a(&l.secrets, r"C:\Users\u\AppData\Roaming\Sooavoice\pilote-destinataires.txt"));
        assert!(a(&l.secrets, r"C:\Users\u\AppData\Local\Sooavoice\pilote\claude\verrou-onglets.json"));
        // Exe lancé d'un dossier quelconque : ce dossier n'est pas protégé en entier.
        let l = lieu_de(variables(), PathBuf::from(r"D:\dev\projet\target\release\sooavoice.exe"), Path::new(r"C:\Users\u\AppData\Local\Temp"));
        assert!(!a(&l.proteges, r"D:\dev\projet\target\release"));
        // Sans %APPDATA% ni %LOCALAPPDATA% : déduits du profil.
        let mut v = variables();
        v.remove("APPDATA");
        v.remove("LOCALAPPDATA");
        let l = lieu_de(v, PathBuf::new(), Path::new(r"C:\Users\u\AppData\Local\Temp"));
        assert!(a(&l.proteges, r"C:\Users\u\AppData\Roaming\Sooavoice") && a(&l.proteges, r"C:\Users\u\AppData\Local\Sooavoice\pilote"));
        // Le vrai dossier temporaire a ses formes longue et courte ; le premier plan se relève.
        let t = formes(&std::env::temp_dir());
        assert!(!t.is_empty() && t[0] == std::env::temp_dir());
        let _ = programme_au_premier_plan();
    }
}

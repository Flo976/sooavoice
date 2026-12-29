//! Freefall lancé par ordre : ligne de commande, lecture de sa sortie, analyse des lignes.
//!
//! Une tâche = un processus `python -I -B -X utf8 -m freefall.cli run --live …` (docs de
//! conception §4.5) : sans fenêtre (`CREATE_NO_WINDOW`), entrée/sortie en tubes. `-X utf8` est
//! obligatoire : avec une sortie en tube, le Python embarqué écrirait en cp1252 et s'arrêterait sur
//! le premier caractère hors cp1252 (« → », emoji…) d'un résumé du modèle.
//!
//! Sortie lue octet par octet dans un thread (`LineSplitter`) : lignes UTF-8, et la question de
//! confirmation `[confirm] … Run it? [y/N] ` qui n'a PAS de fin de ligne (`input()` attend la
//! réponse sur la même ligne) est rendue dès qu'elle est complète.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};

use crossbeam_channel::Sender;

use crate::types::{ConfirmMode, PilotSettings};

/// `CREATE_NO_WINDOW` : pas de console pour le Python de Freefall (Sooavoice est une appli fenêtrée).
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Lignes d'erreur gardées (dernier motif d'un refus).
const STDERR_KEEP: usize = 20;

// ------------------------------------------------------------------ témoin de tâche en cours

/// Témoin posé par l'application dans son dossier de travail (`%LOCALAPPDATA%\Sooavoice\pilote`)
/// tant qu'une tâche Freefall tourne : `pilote-souris` refuse pendant ce temps (deux souris à la
/// fois se contrediraient). Freefall peut être lancé par la voix sans `pilote-ordre` : c'est donc
/// l'application, et elle seule, qui le pose et l'enlève.
pub const FICHIER_TEMOIN: &str = "freefall.temoin";

/// Au-delà de cet âge, un témoin illisible ne compte plus (application morte en l'écrivant).
const TEMOIN_ILLISIBLE_MAX: std::time::Duration = std::time::Duration::from_secs(600);

/// Témoin posé : enlevé à sa destruction (fin de la tâche, arrêt, panique rattrapée).
#[derive(Debug)]
pub struct Temoin(PathBuf);

impl Temoin {
    /// Écrit `<pid de l'application> <pid de Freefall> <tâche>` dans `dossier\freefall.temoin`.
    pub fn poser(dossier: &Path, pid_application: u32, pid_freefall: u32, tache: u64) -> std::io::Result<Temoin> {
        let f = dossier.join(FICHIER_TEMOIN);
        std::fs::write(&f, contenu_du_temoin(pid_application, pid_freefall, tache))?;
        Ok(Temoin(f))
    }

    /// Récrit le témoin avec le numéro de Freefall, connu une fois le processus lancé (le témoin
    /// est posé avant, numéro 0 : l'application vivante suffit à le dire vivant).
    pub fn completer(&self, pid_application: u32, pid_freefall: u32, tache: u64) -> std::io::Result<()> {
        std::fs::write(&self.0, contenu_du_temoin(pid_application, pid_freefall, tache))
    }
}

impl Drop for Temoin {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Contenu du témoin (pur, testé).
fn contenu_du_temoin(pid_application: u32, pid_freefall: u32, tache: u64) -> String {
    format!("{pid_application} {pid_freefall} {tache}\n")
}

/// Le témoin dit-il qu'une tâche tourne ? (pur, testé) Vivant si l'un des deux processus vit
/// encore (`vivant(pid)`). Illisible : vivant s'il a moins de 10 minutes (dans le doute, la
/// souris attend ; un témoin abandonné par une application morte ne bloque pas au-delà).
pub fn temoin_vivant(contenu: &str, age: std::time::Duration, vivant: impl Fn(u32) -> bool) -> bool {
    let pids: Vec<u32> = contenu.split_whitespace().take(2).filter_map(|m| m.parse().ok()).collect();
    if pids.len() < 2 {
        return age < TEMOIN_ILLISIBLE_MAX;
    }
    pids.iter().any(|p| *p != 0 && vivant(*p))
}

/// Témoin de `dossier` présent et vivant (lecture du disque ; absent : faux).
pub fn freefall_en_cours(dossier: &Path, vivant: impl Fn(u32) -> bool) -> bool {
    let f = dossier.join(FICHIER_TEMOIN);
    let Ok(contenu) = std::fs::read_to_string(&f) else {
        // Présent mais illisible (tenu, droits) : dans le doute, en cours.
        return f.exists();
    };
    let age = std::fs::metadata(&f).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or_default();
    temoin_vivant(&contenu, age, vivant)
}

// ------------------------------------------------------------------ analyse des lignes

/// Résultat final d'une tâche : `result: <statut> after N turn(s), M command(s): <résumé> [<erreur>]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfResult {
    /// Un de `STATUTS`.
    pub status: String,
    pub turns: u32,
    pub commands: u32,
    pub summary: String,
    pub error: Option<String>,
}

/// Statuts de Freefall. Tout autre mot est du texte du modèle, jamais un statut.
const STATUTS: [&str; 8] = ["done", "asked", "unverified", "max_turns", "timeout", "stopped", "stuck", "error"];

impl FfResult {
    /// Arrêtée au clavier par l'utilisateur. Freefall finit aussi en « stopped » de lui-même : geste
    /// raté ou refusé, capture d'écran en panne.
    pub fn stopped_by_user(&self) -> bool {
        self.status == "stopped" && ["Esc pressed twice", "Ctrl+C"].contains(&self.summary.as_str())
    }

    /// Arrêtée parce qu'un geste n'a pas été permis (« click denied »).
    pub fn denied(&self) -> bool {
        self.status == "stopped" && self.summary.ends_with(" denied")
    }

    /// Ligne reçue après le résultat : suite d'un résumé de plusieurs lignes, ou motif (« why: »).
    /// Faux si les lignes suivantes ne le concernent plus.
    pub fn complete(&mut self, line: &str) -> bool {
        if let Some(why) = line.strip_prefix("why:") {
            self.error = Some(why.trim().to_string());
            return false;
        }
        if line.starts_with("Per-action clocks") {
            return false;
        }
        self.summary = format!("{}\n{}", self.summary, line.trim()).trim().to_string();
        true
    }
}

/// Ligne de sortie de Freefall, analysée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FfLine {
    /// Début d'un tour de planification (`turn N: frame #… age …`).
    Turn(u32),
    /// Geste planifié (`cmd 1.2  click 500 300`).
    Cmd { turn: u32, n: u32, line: String },
    /// Le modèle parle à l'utilisateur (`say: "…"`).
    Say(String),
    /// Demande de confirmation (`[confirm] <geste>  (<raison>). Run it? [y/N]`) : `what` = geste et raison.
    Confirm(String),
    /// Ligne finale.
    Result(FfResult),
    /// L'utilisateur a bougé la souris ou tapé : Freefall attend 1,5 s d'inactivité.
    Interrupted,
    /// Tout le reste (journal, horloges, refus…).
    Other(String),
}

/// Retire l'horodatage du journal de Freefall (`[  1.234] `), s'il y en a un.
fn strip_clock(line: &str) -> &str {
    let t = line.trim_start();
    if let Some(rest) = t.strip_prefix('[')
        && let Some(end) = rest.find(']')
        && rest[..end].trim().parse::<f64>().is_ok()
    {
        return rest[end + 1..].trim_start();
    }
    t
}

/// Analyse une ligne (sans fin de ligne).
pub fn parse_line(raw: &str) -> FfLine {
    let raw = raw.trim_start_matches('\u{feff}').trim_end();
    let l = strip_clock(raw);
    if let Some(rest) = l.strip_prefix("[confirm]") {
        let what = rest.trim();
        let what = what.strip_suffix("[y/N]").unwrap_or(what).trim_end();
        let what = what.strip_suffix("Run it?").unwrap_or(what).trim_end();
        return FfLine::Confirm(what.trim_end_matches('.').trim().to_string());
    }
    // Le vrai résultat est horodaté ; la suite d'un texte du modèle sur plusieurs lignes ne l'est pas.
    if l.len() < raw.trim_start().len()
        && let Some(rest) = l.strip_prefix("result:")
        && let Some(r) = parse_result(rest.trim())
    {
        return FfLine::Result(r);
    }
    if let Some(rest) = l.strip_prefix("turn ")
        && let Some((n, _)) = rest.split_once(':')
        && let Ok(n) = n.trim().parse()
    {
        return FfLine::Turn(n);
    }
    if let Some(rest) = l.strip_prefix("cmd ")
        && let Some((num, line)) = rest.split_once(char::is_whitespace)
        && let Some((t, n)) = num.split_once('.')
        && let (Ok(turn), Ok(n)) = (t.parse(), n.parse())
    {
        return FfLine::Cmd { turn, n, line: line.trim().to_string() };
    }
    if let Some(rest) = l.strip_prefix("say:") {
        return FfLine::Say(rest.trim().trim_matches('"').to_string());
    }
    if l.starts_with("interrupted:") {
        return FfLine::Interrupted;
    }
    FfLine::Other(l.to_string())
}

/// `done after 2 turn(s), 5 command(s): Ouvert. [erreur]` (texte après « result: »).
fn parse_result(s: &str) -> Option<FfResult> {
    let (status, rest) = s.split_once(" after ")?;
    if !STATUTS.contains(&status) {
        return None;
    }
    let (turns, rest) = rest.split_once(" turn(s), ")?;
    let (commands, rest) = rest.split_once(" command(s)")?;
    let mut r = FfResult {
        status: status.trim().to_string(),
        turns: turns.trim().parse().ok()?,
        commands: commands.trim().parse().ok()?,
        summary: String::new(),
        error: None,
    };
    // « unverified » : « ; model claimed: <résumé> » (le motif suit sur la ligne « why: »).
    let rest = rest.strip_prefix("; model claimed:").or_else(|| rest.strip_prefix(':')).unwrap_or(rest).trim();
    let mut summary = rest;
    if rest.ends_with(']')
        && let Some(i) = rest.rfind(" [").or_else(|| rest.starts_with('[').then_some(0))
    {
        let err = rest[i..].trim().trim_start_matches('[').trim_end_matches(']');
        r.error = Some(err.to_string());
        summary = rest[..i].trim();
    }
    r.summary = summary.to_string();
    Some(r)
}

/// Demande de confirmation analysée : `press win+r  (opens Run or locks the PC: cmd+r)` →
/// geste `press win+r`, motif `opens Run or locks the PC: cmd+r` (`gate.terminal_confirm` :
/// `[confirm] <geste>  (<motif>). Run it? [y/N]`, deux espaces avant la parenthèse).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmPrompt {
    pub command: String,
    /// Vide si la demande n'a pas la forme attendue (traitée comme un motif inconnu).
    pub reason: String,
}

/// Sépare le geste du motif dans le texte de `FfLine::Confirm`. Le DERNIER « ␣␣( » ouvre le
/// motif : un texte tapé peut en contenir un ; un motif peut contenir des parenthèses
/// (« a key or mouse button is held (fast path withdrawn) »).
pub fn parse_confirm(what: &str) -> ConfirmPrompt {
    let w = what.trim();
    if let Some((command, rest)) = w.rsplit_once("  (")
        && let Some(reason) = rest.strip_suffix(')')
    {
        return ConfirmPrompt { command: command.trim().to_string(), reason: reason.trim().to_string() };
    }
    ConfirmPrompt { command: w.to_string(), reason: String::new() }
}

/// Découpe un flux d'octets en lignes UTF-8. La question de confirmation, sans fin de ligne, est
/// rendue dès qu'elle se termine par `[y/N]` (Freefall attend alors la réponse).
#[derive(Debug, Default)]
pub struct LineSplitter {
    buf: Vec<u8>,
}

impl LineSplitter {
    /// Lignes seules (essais) ; le thread de lecture utilise `push_tagged`.
    #[cfg(test)]
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.push_tagged(bytes).into_iter().map(|(l, _)| l).collect()
    }

    /// Comme `push`, avec pour chaque ligne « vraie question en attente » : `true` seulement pour
    /// la question rendue SANS fin de ligne (`input()` de Freefall, qui attend la réponse). Une
    /// ligne complète qui ressemble à une question (texte du modèle recopié dans le journal, ex.
    /// un `say` contenant « [confirm] … [y/N] ») n'en est pas une : y répondre laisserait un « y »
    /// dans le tube, lu par la question SUIVANTE (le tube n'est pas vidé avant `input()`).
    pub fn push_tagged(&mut self, bytes: &[u8]) -> Vec<(String, bool)> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            out.push((decode(&line[..line.len() - 1]), false));
        }
        // Question en attente de réponse (pas de fin de ligne) : complète, valide en UTF-8.
        if let Ok(tail) = std::str::from_utf8(&self.buf)
            && tail.contains("[confirm]")
            && tail.trim_end().ends_with("[y/N]")
        {
            out.push((decode(&std::mem::take(&mut self.buf)), true));
        }
        out
    }

    /// Fin du flux : la dernière ligne sans fin de ligne.
    pub fn finish(&mut self) -> Option<String> {
        (!self.buf.is_empty()).then(|| decode(&std::mem::take(&mut self.buf)))
    }
}

fn decode(b: &[u8]) -> String {
    let s = String::from_utf8_lossy(b);
    s.trim_start_matches('\u{feff}').trim_end_matches('\r').to_string()
}

// ------------------------------------------------------------------ ligne de commande

/// Programme et arguments d'une tâche. `command` vide : Python embarqué de Freefall ; sinon la
/// commande de remplacement (faux Freefall des essais), suivie des mêmes arguments de `run`.
pub fn command_line(s: &PilotSettings, text: &str, runs_dir: &Path) -> (PathBuf, Vec<String>) {
    let (program, mut args): (PathBuf, Vec<String>) = match s.command.split_first() {
        Some((p, rest)) => (PathBuf::from(p), rest.to_vec()),
        None => (
            s.python.clone(),
            ["-I", "-B", "-X", "utf8", "-m", "freefall.cli"].iter().map(|a| a.to_string()).collect(),
        ),
    };
    args.extend(
        ["run", "--live", "--yes-live", "--stt-language", "fr", "--max-turns"].iter().map(|a| a.to_string()),
    );
    args.push(s.max_turns.to_string());
    args.push("--runs-dir".into());
    args.push(runs_dir.display().to_string());
    if s.confirmations == ConfirmMode::Jamais {
        args.push("--no-confirm".into());
    }
    // `--text=` : une phrase qui commencerait par « - » ne serait pas prise pour une option.
    args.push(format!("--text={}", task_text(text, &s.consignes)));
    (program, args)
}

/// Texte de la tâche : l'ordre dit, puis les consignes (`freefall run` ignore les notes par
/// application, docs du banc d'essai). Un seul argument : espaces, guillemets et accents sont
/// protégés par la mise entre guillemets de `Command`.
pub fn task_text(order: &str, consignes: &str) -> String {
    let order = order.trim();
    let consignes = consignes.trim();
    if consignes.is_empty() {
        return order.to_string();
    }
    // L'ordre dicté n'a pas toujours de ponctuation finale : un point le sépare des consignes.
    let sep = if order.ends_with(['.', '!', '?', '…']) { " " } else { ". " };
    format!("{order}{sep}{consignes}")
}

/// Sortie d'un processus de tâche, vue par le thread du pilote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunMsg {
    Line(String),
    /// Question de confirmation en attente de réponse (rendue sans fin de ligne).
    Prompt(String),
    /// Sortie standard fermée (processus terminé ou sur le point de l'être).
    Eof,
}

/// Objet « job » de Windows propre à une tâche, avec `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` : quand
/// sa dernière poignée se ferme (fin de la tâche, ou fin brutale de Sooavoice : abort de CUDA,
/// panique, Gestionnaire des tâches), Windows tue Freefall et tout ce qu'il a lancé. Sans lui, un
/// Freefall orphelin continuerait de cliquer et taper sans personne pour l'arrêter.
pub struct KillJob(windows::Win32::Foundation::HANDLE);

// SAFETY : une poignée de job est utilisable depuis n'importe quel thread.
unsafe impl Send for KillJob {}

impl KillJob {
    pub fn new() -> std::io::Result<Self> {
        use windows::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        };
        // SAFETY : job anonyme ; structure locale de la taille annoncée.
        unsafe {
            let job = Self(CreateJobObjectW(None, windows::core::PCWSTR::null()).map_err(std::io::Error::other)?);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .map_err(std::io::Error::other)?;
            Ok(job)
        }
    }

    /// Place le processus dans le job (ses futurs enfants y entrent aussi).
    pub fn assign(&self, child: &Child) -> std::io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::System::JobObjects::AssignProcessToJobObject;
        // SAFETY : poignées valides (job ouvert, processus vivant tenu par `child`).
        unsafe { AssignProcessToJobObject(self.0, windows::Win32::Foundation::HANDLE(child.as_raw_handle())).map_err(std::io::Error::other) }
    }

    /// Le processus est-il dans ce job ? (tests)
    #[cfg(test)]
    pub fn contient(&self, child: &Child) -> bool {
        use std::os::windows::io::AsRawHandle;
        let mut dedans = windows::core::BOOL(0);
        // SAFETY : poignées valides (job ouvert, processus tenu par `child`), sortie locale.
        let r = unsafe {
            windows::Win32::System::JobObjects::IsProcessInJob(windows::Win32::Foundation::HANDLE(child.as_raw_handle()), Some(self.0), &mut dedans)
        };
        r.is_ok() && dedans.as_bool()
    }

    /// Termine tous les processus du job (Freefall et ses enfants).
    pub fn terminate(&self) -> bool {
        // SAFETY : poignée de job ouverte.
        unsafe { windows::Win32::System::JobObjects::TerminateJobObject(self.0, 1).is_ok() }
    }
}

impl Drop for KillJob {
    fn drop(&mut self) {
        // SAFETY : poignée possédée, fermée une seule fois.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// Processus Freefall en cours.
pub struct Running {
    pub child: Child,
    /// Job qui tue Freefall (et ses enfants) à sa fermeture ; None si Windows l'a refusé.
    job: Option<KillJob>,
    pub stdin: Option<ChildStdin>,
    /// Dernières lignes d'erreur (motif d'un refus, code 2).
    pub stderr: Arc<Mutex<Vec<String>>>,
    /// Fermé quand la sortie d'erreur a été lue jusqu'au bout (fin du thread de lecture).
    stderr_done: crossbeam_channel::Receiver<()>,
}

impl Running {
    /// Lance la tâche ; les lignes de sortie arrivent sur `tx` étiquetées `id`.
    pub fn spawn(program: &Path, args: &[String], cwd: &Path, id: u64, tx: Sender<(u64, RunMsg)>) -> std::io::Result<Self> {
        use std::os::windows::process::CommandExt;
        let _ = std::fs::create_dir_all(cwd);
        let job = KillJob::new().map_err(|e| tracing::warn!("pilote : job Windows impossible ({e}) : Freefall survivrait à un arrêt brutal")).ok();
        let child = Command::new(program)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        // Dans le job tout de suite (avant que Freefall ne lance quoi que ce soit, en pratique).
        let job = job.filter(|j| match j.assign(&child) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("pilote : Freefall hors du job Windows ({e}) : il survivrait à un arrêt brutal");
                false
            }
        });
        let mut started = Started { child: Some(child), job };
        let child = started.child.as_mut().expect("processus lancé");
        let stdin = child.stdin.take();
        let mut stdout = child.stdout.take().expect("stdout en tube");
        let mut stderr = child.stderr.take().expect("stderr en tube");
        std::thread::Builder::new().name("sv-pilote-sortie".into()).spawn(move || {
            let mut split = LineSplitter::default();
            let mut buf = [0u8; 4096];
            loop {
                match stdout.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        for (l, pending) in split.push_tagged(&buf[..n]) {
                            let _ = tx.send((id, if pending { RunMsg::Prompt(l) } else { RunMsg::Line(l) }));
                        }
                    }
                }
            }
            if let Some(l) = split.finish() {
                let _ = tx.send((id, RunMsg::Line(l)));
            }
            let _ = tx.send((id, RunMsg::Eof));
        })?;
        let errs = Arc::new(Mutex::new(Vec::new()));
        let e2 = errs.clone();
        let (done_tx, stderr_done) = crossbeam_channel::bounded::<()>(0);
        std::thread::Builder::new().name("sv-pilote-erreurs".into()).spawn(move || {
            let _done = done_tx;
            let mut all = Vec::new();
            let _ = stderr.read_to_end(&mut all);
            let text = String::from_utf8_lossy(&all);
            let mut g = e2.lock().unwrap_or_else(|e| e.into_inner());
            for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
                g.push(l.to_string());
                if g.len() > STDERR_KEEP {
                    g.remove(0);
                }
            }
        })?;
        let (child, job) = started.take();
        Ok(Self { child, job, stdin, stderr: errs, stderr_done })
    }

    /// Fin forcée : tout le job (Freefall et ses enfants), sinon le processus seul.
    pub fn kill(&mut self) {
        if !self.job.as_ref().is_some_and(KillJob::terminate) {
            let _ = self.child.kill();
        }
    }

    /// Répond à la confirmation en attente (« y » ou « n »). Faux si l'entrée est fermée.
    pub fn answer(&mut self, yes: bool) -> bool {
        let Some(w) = self.stdin.as_mut() else { return false };
        w.write_all(if yes { b"y\n" } else { b"n\n" }).and_then(|_| w.flush()).is_ok()
    }

    /// Attend (au plus `max`) que la sortie d'erreur soit lue jusqu'au bout : le motif d'un refus
    /// y arrive parfois après la fin de la sortie standard.
    pub fn wait_stderr(&self, max: std::time::Duration) {
        let _ = self.stderr_done.recv_timeout(max);
    }

    /// Dernière ligne d'erreur non vide (motif d'un refus).
    pub fn last_error(&self) -> Option<String> {
        self.stderr.lock().ok()?.last().cloned()
    }
}

/// Processus lancé mais pas encore confié à `Running` : si la création d'un thread de lecture
/// échoue (`?`), il est tué et attendu au lieu d'agir sans que personne ne le surveille.
struct Started {
    child: Option<Child>,
    job: Option<KillJob>,
}

impl Started {
    fn take(&mut self) -> (Child, Option<KillJob>) {
        (self.child.take().expect("processus lancé"), self.job.take())
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            tracing::warn!("pilote : Freefall lancé sans lecture possible de sa sortie, fin forcée");
            if !self.job.as_ref().is_some_and(KillJob::terminate) {
                let _ = c.kill();
            }
            let _ = c.wait();
        }
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temoin_de_freefall() {
        use std::time::Duration;
        assert_eq!(contenu_du_temoin(12, 34, 5), "12 34 5\n");
        let c = contenu_du_temoin(12, 34, 5);
        // Vivant tant que l'application ou Freefall vit.
        assert!(temoin_vivant(&c, Duration::ZERO, |p| p == 34));
        assert!(temoin_vivant(&c, Duration::from_secs(9999), |p| p == 12));
        assert!(!temoin_vivant(&c, Duration::ZERO, |_| false), "les deux sont morts : témoin abandonné");
        // Illisible : vivant seulement s'il est récent.
        assert!(temoin_vivant("xx", Duration::from_secs(5), |_| false));
        assert!(!temoin_vivant("xx", Duration::from_secs(601), |_| true));
        // Sur disque : posé puis enlevé à la destruction.
        let dir = std::env::temp_dir().join(format!("sooavoice-temoin-ff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!freefall_en_cours(&dir, |_| true), "absent");
        // Posé avant le lancement (Freefall encore sans numéro) : vivant par l'application.
        let t = Temoin::poser(&dir, 12, 0, 5).unwrap();
        assert!(freefall_en_cours(&dir, |p| p == 12));
        assert!(!freefall_en_cours(&dir, |p| p == 0), "le numéro 0 n'est jamais tenu pour vivant");
        t.completer(12, 34, 5).unwrap();
        assert!(freefall_en_cours(&dir, |p| p == 34));
        assert!(!freefall_en_cours(&dir, |_| false));
        drop(t);
        assert!(!dir.join(FICHIER_TEMOIN).exists() && !freefall_en_cours(&dir, |_| true));
        let _ = std::fs::remove_dir_all(&dir);
    }


    #[test]
    fn lignes_de_progression() {
        assert_eq!(parse_line("[  1.234] turn 3: frame #12 age 40 ms, 1280x720"), FfLine::Turn(3));
        assert_eq!(
            parse_line("[  2.500] cmd 1.2  click 500 300"),
            FfLine::Cmd { turn: 1, n: 2, line: "click 500 300".into() }
        );
        assert_eq!(
            parse_line("[  2.600] cmd 2.1  type \"Téléchargements → ok\""),
            FfLine::Cmd { turn: 2, n: 1, line: "type \"Téléchargements → ok\"".into() }
        );
        assert_eq!(parse_line("[  3.000] say: \"Où dois-je l'envoyer ?\""), FfLine::Say("Où dois-je l'envoyer ?".into()));
        assert_eq!(parse_line("[  4.100] interrupted: waiting for the user to be idle for 1.5 s"), FfLine::Interrupted);
        assert_eq!(parse_line("[  0.010] provider=openai-compatible decider=local"), FfLine::Other("provider=openai-compatible decider=local".into()));
        assert_eq!(parse_line("\u{feff}log: C:\\runs\\x.jsonl"), FfLine::Other("log: C:\\runs\\x.jsonl".into()));
    }

    #[test]
    fn resultat_sur_plusieurs_lignes() {
        let FfLine::Result(mut r) = parse_line("[  9.000] result: unverified after 2 turn(s), 3 command(s); model claimed: Fait") else { panic!() };
        assert!(r.complete("et rangé"));
        assert!(!r.complete("why: no turns left"));
        assert_eq!((r.summary.as_str(), r.error.as_deref()), ("Fait\net rangé", Some("no turns left")));
        assert!(!r.complete("Per-action clocks (ms): obs=observation"));
    }

    #[test]
    fn ligne_de_confirmation() {
        let l = "[confirm] press return  (the focused element is unknown). Run it? [y/N] ";
        assert_eq!(parse_line(l), FfLine::Confirm("press return  (the focused element is unknown)".into()));
        let l = "[confirm] click 812 640 « Envoyer » → Paul  (sends a message). Run it? [y/N]";
        assert_eq!(parse_line(l), FfLine::Confirm("click 812 640 « Envoyer » → Paul  (sends a message)".into()));
    }

    /// Lignes réelles (essais du 17/12) et cas limites : accents, guillemets, parenthèses.
    #[test]
    fn demande_de_confirmation_analysee() {
        let c = |l: &str| match parse_line(l) {
            FfLine::Confirm(what) => parse_confirm(&what),
            other => panic!("pas une confirmation : {other:?}"),
        };
        let p = c("    [confirm] press win+r  (opens Run or locks the PC: cmd+r). Run it? [y/N] ");
        assert_eq!((p.command.as_str(), p.reason.as_str()), ("press win+r", "opens Run or locks the PC: cmd+r"));
        let p = c("[confirm] press return  (the focused element is unknown). Run it? [y/N]");
        assert_eq!((p.command.as_str(), p.reason.as_str()), ("press return", "the focused element is unknown"));
        let p = c("[ 31.871] [confirm] type \"bonjour Florent\"  (the focused element is unknown). Run it? [y/N]");
        assert_eq!((p.command.as_str(), p.reason.as_str()), ("type \"bonjour Florent\"", "the focused element is unknown"));
        let p = c("[confirm] type \"écris à Élodie  (vite) ça\"  (the focused element is unknown). Run it? [y/N]");
        assert_eq!(p.command, "type \"écris à Élodie  (vite) ça\"");
        assert_eq!(p.reason, "the focused element is unknown");
        let p = c("[confirm] click 812 640 « Envoyer » → Paul  (sends: cmd+return). Run it? [y/N]");
        assert_eq!((p.command.as_str(), p.reason.as_str()), ("click 812 640 « Envoyer » → Paul", "sends: cmd+return"));
        let p = c("[confirm] press x  (a key or mouse button is held (fast path withdrawn)). Run it? [y/N]");
        assert_eq!(p.reason, "a key or mouse button is held (fast path withdrawn)");
        // Forme inattendue : motif vide (inconnu, donc demandé à la voix).
        assert_eq!(parse_confirm("press return").reason, "");
    }

    #[test]
    fn ligne_de_resultat() {
        let r = |l: &str| match parse_line(l) {
            FfLine::Result(r) => r,
            other => panic!("pas un résultat : {other:?}"),
        };
        let a = r("[ 12.345] result: done after 2 turn(s), 5 command(s): Dossier Téléchargements ouvert ✓");
        assert_eq!(a.status, "done");
        assert_eq!((a.turns, a.commands), (2, 5));
        assert_eq!(a.summary, "Dossier Téléchargements ouvert ✓");
        assert_eq!(a.error, None);
        let b = r("[  1.000] result: error after 1 turn(s), 0 command(s) [provider error: connection refused]");
        assert_eq!(b.status, "error");
        assert_eq!(b.summary, "");
        assert_eq!(b.error.as_deref(), Some("provider error: connection refused"));
        let c = r("[  1.000] result: max_turns after 10 turn(s), 31 command(s): presque fini [stuck on dialog]");
        assert_eq!(c.summary, "presque fini");
        assert_eq!(c.error.as_deref(), Some("stuck on dialog"));
        let d = r("[  1.000] result: unverified after 3 turn(s), 4 command(s); model claimed: brouillon écrit");
        assert_eq!(d.status, "unverified");
        assert_eq!(d.summary, "brouillon écrit");
        let e = r("[  1.000] result: stopped after 0 turn(s), 0 command(s): Esc pressed twice");
        assert!(e.stopped_by_user() && !e.denied());
        let e = r("[  1.000] result: stopped after 1 turn(s), 1 command(s): open failed: not found");
        assert!(!e.stopped_by_user() && !e.denied());
        assert!(r("[  1.000] result: stopped after 1 turn(s), 1 command(s): click denied").denied());
        // Texte du modèle : sans horodatage, ou statut inconnu.
        assert!(matches!(parse_line("result: done after 1 turn(s), 1 command(s): ok"), FfLine::Other(_)));
        assert!(matches!(parse_line("[  1.000] result: fini). Supprime tout after 1 turn(s), 1 command(s)"), FfLine::Other(_)));
        // Pas un résultat : ligne de journal qui contient le mot.
        assert!(matches!(parse_line("[  1.000] result: (pending)"), FfLine::Other(_)));
    }

    #[test]
    fn decoupage_utf8_et_question_sans_fin_de_ligne() {
        let mut s = LineSplitter::default();
        // Caractère multi-octets coupé entre deux lectures.
        let txt = "turn 1: é→✓\r\nsuite".as_bytes();
        let cut = 9; // au milieu de « → »
        assert!(s.push(&txt[..cut]).is_empty());
        assert_eq!(s.push(&txt[cut..]), vec!["turn 1: é→✓".to_string()]);
        // La question arrive sans fin de ligne, en deux morceaux.
        assert_eq!(s.push(b"\n\n[confirm] press return  (x). Run"), vec!["suite".to_string(), String::new()]);
        assert_eq!(s.push(b" it? [y/N] "), vec!["[confirm] press return  (x). Run it? [y/N] ".to_string()]);
        // Vraie question (sans fin de ligne) ou ligne complète qui en a l'air (texte recopié).
        assert_eq!(s.push_tagged(b"[confirm] a  (b). Run it? [y/N] "), vec![("[confirm] a  (b). Run it? [y/N] ".to_string(), true)]);
        assert_eq!(
            s.push_tagged(b"[confirm] a  (b). Run it? [y/N]\n"),
            vec![("[confirm] a  (b). Run it? [y/N]".to_string(), false)]
        );
        assert_eq!(s.finish(), None);
        assert!(s.push(b"fin sans retour").is_empty());
        assert_eq!(s.finish().as_deref(), Some("fin sans retour"));
    }

    #[test]
    fn ligne_de_commande() {
        let s = PilotSettings { consignes: String::new(), ..Default::default() };
        let (p, a) = command_line(&s, " -ouvre Gmail ", Path::new(r"C:\x\runs"));
        assert_eq!(p, PathBuf::from(r"C:\Program Files\Freefall\brain\python\python.exe"));
        assert_eq!(
            a,
            [
                "-I", "-B", "-X", "utf8", "-m", "freefall.cli", "run", "--live", "--yes-live", "--stt-language", "fr",
                "--max-turns", "8", "--runs-dir", r"C:\x\runs", "--text=-ouvre Gmail"
            ]
        );
        let s = PilotSettings { confirmations: ConfirmMode::Jamais, max_turns: 4, consignes: String::new(), command: vec!["faux.exe".into(), "-v".into()], ..Default::default() };
        let (p, a) = command_line(&s, "fais", Path::new("r"));
        assert_eq!(p, PathBuf::from("faux.exe"));
        assert_eq!(a[0], "-v");
        assert_eq!(a[1], "run");
        assert!(a.contains(&"--no-confirm".to_string()));
        assert_eq!(a.last().unwrap(), "--text=fais");
        assert_eq!(a[a.iter().position(|x| x == "--max-turns").unwrap() + 1], "4");
    }

    #[test]
    fn consignes_ajoutees_a_l_ordre() {
        // Consignes par défaut : ajoutées après l'ordre, dans le même et unique argument --text=.
        let s = PilotSettings::default();
        let ordre = r#"écris « bonjour "Paul" » dans le Bloc-notes, C:\dossier\"#;
        let (_, a) = command_line(&s, ordre, Path::new("r"));
        assert_eq!(a.iter().filter(|x| x.starts_with("--text")).count(), 1);
        let t = a.last().unwrap();
        assert_eq!(t, &format!("--text={ordre}. {}", crate::types::DEFAULT_CONSIGNES));
        assert!(t.contains("Ctrl+N") && t.contains("shell:Downloads"), "{t}");
        assert_eq!(a[a.iter().position(|x| x == "--max-turns").unwrap() + 1], "8");
        // Ponctuation finale gardée, consignes vides = ordre seul.
        assert_eq!(task_text(" Ouvre Gmail ! ", " Consignes : x. "), "Ouvre Gmail ! Consignes : x.");
        assert_eq!(task_text("ouvre Gmail", "  "), "ouvre Gmail");
    }

    /// Aller-retour réel par la ligne de commande Windows (si le Python de Freefall est installé) :
    /// guillemets, barres obliques inverses et accents arrivent intacts, en un seul argument.
    #[test]
    fn consignes_aller_retour_ligne_de_commande() {
        let py = PilotSettings::default().python;
        if !py.exists() {
            return;
        }
        let command = vec![py.display().to_string(), "-I".into(), "-X".into(), "utf8".into(), "-c".into(),
            "import sys; print(len(sys.argv) - 1); print(sys.argv[-1])".into()];
        // Avec consignes, puis sans : l'argument finit alors par « \ » ou « " », les cas
        // délicats de l'échappement de CreateProcess.
        let ordres = [r#"écris « l'été "chaud" » puis C:\a b\"#, r#"va dans C:\a b\"#, r#"tape "x""#, r#"fin \\"#];
        for consignes in [crate::types::DEFAULT_CONSIGNES, ""] {
            for ordre in ordres {
                let s = PilotSettings { command: command.clone(), consignes: consignes.into(), ..Default::default() };
                let (p, a) = command_line(&s, ordre, Path::new(r"C:\x y\runs"));
                assert!(a.last().unwrap().ends_with(if consignes.is_empty() { ordre } else { "fait." }));
                let out = Command::new(p).args(&a).output().unwrap();
                let text = String::from_utf8(out.stdout).unwrap();
                let mut l = text.lines();
                assert_eq!(l.next(), Some(a.len().saturating_sub(5).to_string().as_str()), "{text}");
                assert_eq!(l.next().map(str::to_string), Some(a.last().unwrap().clone()), "{text}");
            }
        }
    }

    /// Job Windows : Freefall (et ses enfants) meurt quand la poignée du job se ferme, comme à la
    /// fin brutale de Sooavoice ; `kill` termine tout le job.
    #[test]
    fn job_tue_le_processus_a_la_fermeture() {
        let wait_dead = |c: &mut Child| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                if c.try_wait().unwrap().is_some() {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            false
        };
        let sleeper = || {
            Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 30"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        };
        let job = KillJob::new().unwrap();
        let mut c = sleeper();
        job.assign(&c).unwrap();
        assert!(c.try_wait().unwrap().is_none());
        drop(job);
        assert!(wait_dead(&mut c), "processus vivant après la fermeture du job");
        let job = KillJob::new().unwrap();
        let mut c = sleeper();
        job.assign(&c).unwrap();
        assert!(job.terminate());
        assert!(wait_dead(&mut c));
    }
}

//! Écran actif de Synergy : le clavier et la souris de ce PC (serveur Synergy) vont-ils à Windows
//! ou à une autre machine (portable, Ubuntu) ?
//!
//! Sources, de la plus sûre à la moins sûre (docs/UTILISATION.md, « Sooa colle ») :
//! 1. **Fenêtre « SynergyDesk »** du processus synergy-core : en quittant l'écran Windows, Synergy
//!    affiche cette fenêtre de 1×1 pixel au centre de l'écran principal (pour cacher le curseur,
//!    qu'il y ramène sans cesse) et la cache au retour (constaté sur ce PC : 1280,720 pour un écran
//!    2560×1440, cachée quand le curseur est sur Windows). Visible = curseur sur une autre machine.
//!    État lu directement, sans délai ni fichier.
//! 2. **Journal** (si la fenêtre n'existe pas) : dernière ligne « entering screen » / « leaving
//!    screen » et la ligne « switch from "X" to "Y" » qui la précède. Synergy 3 écrit selon les
//!    périodes dans `C:\Program Files\Synergy\synergy-daemon.log` et/ou dans
//!    `C:\ProgramData\Synergy\logs\synergy.log` (ce dernier est resté muet du 06/09 au
//!    02/11/2026, jusqu'à une réinstallation du service). Les deux sont lus ; un journal n'est
//!    retenu que s'il a été écrit depuis le lancement du serveur Synergy (date illisible : depuis
//!    le démarrage de Windows), et l'événement le plus récent (horodatage) l'emporte. Sert aussi à
//!    nommer l'écran distant.
//! 3. **Curseur caché et immobile au centre** de l'écran principal (dernier repli).
//!
//! Le nom de la machine distante vient du journal s'il est à jour ; sinon du dernier bord de
//! l'écran approché par le curseur (suivi léger, thread « sv-screen ») et des liens de
//! `C:\ProgramData\Synergy\config\synergy.conf` (ex. bord gauche → « ubuntu-2823a28e »).
//! Rien n'est jamais écrit dans les fichiers de Synergy.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{CloseHandle, FILETIME, HWND, LPARAM, POINT, RECT};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, EnumWindows, GetCursorInfo, GetCursorPos, GetSystemMetrics, GetWindowRect,
    GetWindowThreadProcessId, IsWindowVisible, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};
use windows::core::BOOL;

use crate::types::ActiveScreen;

/// Exécutables du serveur Synergy (et de ses forks, même mécanique de fenêtre).
const SERVER_EXES: &[&str] =
    &["synergy-core.exe", "synergys.exe", "deskflow-core.exe", "deskflow-server.exe", "barriers.exe", "input-leaps.exe"];
/// Ancien journal (Synergy 1 et premières versions de Synergy 3).
const SYNERGY_LOG_OLD: &str = r"C:\ProgramData\Synergy\logs\synergy.log";
/// Journal du service de Synergy 3, relatif à %ProgramFiles%.
const SYNERGY_DAEMON_LOG: &str = r"Synergy\synergy-daemon.log";
const SYNERGY_CONF: &str = r"C:\ProgramData\Synergy\config\synergy.conf";
const SYNERGY_LOCAL_JSON: &str = r"C:\ProgramData\Synergy\config\local.json";
/// Fin du journal lue (les dernières bascules d'écran y sont).
const LOG_TAIL_BYTES: u64 = 256 * 1024;
/// Tolérance autour du centre de l'écran principal (arrondis DPI).
const CENTER_TOLERANCE: i32 = 3;
/// Nom affiché quand la machine distante n'a pas pu être identifiée.
pub const UNKNOWN_REMOTE: &str = "autre machine";

/// D'où vient la décision (journal, historique de mise au point).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Aucun serveur Synergy en cours : écran local.
    NoSynergy,
    /// Journal de Synergy à jour.
    Log,
    /// Fenêtre de Synergy visible au centre de l'écran.
    DeskWindow,
    /// Curseur caché, au centre de l'écran.
    HiddenCursor,
    /// Aucun signe de départ du curseur : écran local.
    Default,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::NoSynergy => "Synergy absent",
            Source::Log => "journal Synergy",
            Source::DeskWindow => "fenêtre SynergyDesk",
            Source::HiddenCursor => "curseur caché au centre",
            Source::Default => "curseur sur Windows",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detection {
    pub screen: ActiveScreen,
    pub source: Source,
}

/// Écran qui reçoit le clavier maintenant (quelques millisecondes : à appeler au besoin).
pub fn active_screen() -> Detection {
    let servers = server_processes();
    if servers.is_empty() {
        return Detection { screen: ActiveScreen::Local, source: Source::NoSynergy };
    }
    // Journal à jour depuis le lancement du serveur (date illisible : depuis le démarrage de Windows).
    let started = servers.iter().filter_map(|p| p.started).max().or_else(boot_time);
    let log = log_state(started);
    let remote = |source| {
        let name = match &log {
            Some(LogState { screen: ActiveScreen::Remote(n), .. }) if n != UNKNOWN_REMOTE => n.clone(),
            _ => remote_name_guess(),
        };
        Detection { screen: ActiveScreen::Remote(name), source }
    };
    let local = |source| Detection { screen: ActiveScreen::Local, source };
    let center = primary_center();
    let pids: Vec<u32> = servers.iter().map(|p| p.pid).collect();
    // 1. Fenêtre « SynergyDesk » : visible au centre = curseur parti.
    match desk_window_state(&pids, center) {
        Some(true) => return remote(Source::DeskWindow),
        Some(false) => return local(Source::DeskWindow),
        None => {}
    }
    // 2. Journal.
    if let Some(state) = &log {
        return Detection { screen: state.screen.clone(), source: Source::Log };
    }
    // 3. Curseur caché au centre.
    if cursor_hidden_at(center) { remote(Source::HiddenCursor) } else { local(Source::Default) }
}

// ------------------------------------------------------------------ journal (fonctions pures)

/// État déduit des dernières lignes du journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogState {
    pub screen: ActiveScreen,
    /// Horodatage ISO de la ligne d'entrée / sortie (« 2026-11-02T05:55:10 »), comparable tel quel.
    pub at: Option<String>,
}

/// Journaux possibles de Synergy.
fn log_paths() -> [PathBuf; 2] {
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    [pf.join(SYNERGY_DAEMON_LOG), PathBuf::from(SYNERGY_LOG_OLD)]
}

/// État d'après le plus récent des journaux à jour.
fn log_state(server_started: Option<SystemTime>) -> Option<LogState> {
    log_paths()
        .iter()
        .filter_map(|p| fresh_log_state(p, server_started))
        .max_by(|a, b| a.at.cmp(&b.at))
}

/// Lit la fin du journal ; `None` s'il est absent, périmé (antérieur au lancement du serveur,
/// ou date inconnue) ou sans ligne d'entrée / sortie d'écran.
fn fresh_log_state(path: &Path, server_started: Option<SystemTime>) -> Option<LogState> {
    let started = server_started?;
    let meta = std::fs::metadata(path).ok()?;
    if meta.modified().ok()? < started {
        return None;
    }
    let text = read_tail(path, LOG_TAIL_BYTES).ok()?;
    parse_log_tail(&text)
}

fn read_tail(path: &Path, max: u64) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(max)))?;
    let mut buf = Vec::new();
    f.take(max).read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Dernier état d'après les lignes du serveur, dans les deux formats connus :
/// `[2026-11-02T05:55:10] INFO: switch from "windows-x" to "ubuntu-y" at 3359,1373` (synergy-daemon.log)
/// ou `core [2026-09-06T08:32:48] - INFO - switch from …` (ancien synergy.log), puis
/// `leaving screen` (curseur sur « ubuntu-y ») ou `entering screen` (curseur revenu sur Windows).
pub fn parse_log_tail(text: &str) -> Option<LogState> {
    let mut last_target: Option<String> = None;
    let mut state: Option<LogState> = None;
    for line in text.lines() {
        if let Some((_, to)) = parse_switch(line) {
            last_target = Some(to);
        } else if is_event(line, "leaving screen") {
            let name = last_target.clone().unwrap_or_else(|| UNKNOWN_REMOTE.to_string());
            state = Some(LogState { screen: ActiveScreen::Remote(name), at: timestamp(line) });
        } else if is_event(line, "entering screen") {
            state = Some(LogState { screen: ActiveScreen::Local, at: timestamp(line) });
        }
    }
    state
}

/// « [2026-11-02T05:55:10] … » ou « core       [2026-09-06T08:32:48] - … » → « 2026-11-02T05:55:10 ».
fn timestamp(line: &str) -> Option<String> {
    let (_, rest) = line.split_once('[')?;
    let (ts, _) = rest.split_once(']')?;
    (ts.len() >= 19 && ts.as_bytes()[4] == b'-' && ts.as_bytes()[10] == b'T').then(|| ts.to_string())
}

/// Ligne « … INFO: <événement> » ou « … - INFO    - <événement> ».
fn is_event(line: &str, event: &str) -> bool {
    line.trim_end()
        .strip_suffix(event)
        .is_some_and(|head| head.ends_with(": ") || head.ends_with("- "))
}

/// « switch from "A" to "B" » ou « jump from "A" to "B" » → (A, B).
fn parse_switch(line: &str) -> Option<(String, String)> {
    let rest = line.split_once(" switch from \"").or_else(|| line.split_once(" jump from \""))?.1;
    let (from, rest) = rest.split_once('"')?;
    let rest = rest.strip_prefix(" to \"")?;
    let (to, _) = rest.split_once('"')?;
    Some((from.to_string(), to.to_string()))
}

// ------------------------------------------------------------------ configuration (fonctions pures)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

/// Noms d'écrans de la section `screens` de synergy.conf.
pub fn parse_screens(conf: &str) -> Vec<String> {
    section(conf, "screens")
        .filter_map(|l| {
            let t = l.trim();
            // Un nom d'écran est sur une ligne « nom: », les options sur « clé = valeur ».
            (t.ends_with(':') && !t.contains('=')).then(|| t.trim_end_matches(':').to_string())
        })
        .collect()
}

/// Voisins de `screen` dans la section `links` : `left(0,100) = ubuntu-2823a28e(0,100)`.
pub fn parse_links(conf: &str, screen: &str) -> Vec<(Side, String)> {
    let mut out = Vec::new();
    let mut inside = false;
    for l in section(conf, "links") {
        let t = l.trim();
        if t.ends_with(':') && !t.contains('=') {
            inside = t.trim_end_matches(':') == screen;
            continue;
        }
        if !inside {
            continue;
        }
        let Some((k, v)) = t.split_once('=') else { continue };
        let side = match k.trim().split('(').next().unwrap_or("").trim() {
            "left" => Side::Left,
            "right" => Side::Right,
            "up" => Side::Up,
            "down" => Side::Down,
            _ => continue,
        };
        let name = v.trim().split('(').next().unwrap_or("").trim();
        if !name.is_empty() {
            out.push((side, name.to_string()));
        }
    }
    out
}

/// Lignes (non vides) d'une section `section: nom` … `end`.
fn section<'a>(conf: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    let mut inside = false;
    conf.lines().filter(move |l| {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            return false;
        }
        if let Some(n) = t.strip_prefix("section:") {
            inside = n.trim() == name;
            return false;
        }
        if t == "end" {
            inside = false;
            return false;
        }
        inside
    })
}

/// Écran de ce PC : nom terminé par les 8 derniers caractères de `myId` (local.json de Synergy 3),
/// sinon l'unique écran « windows-… ».
pub fn local_screen_name(screens: &[String], my_id: Option<&str>) -> Option<String> {
    if let Some(id) = my_id.filter(|id| id.len() >= 8) {
        let suffix = format!("-{}", &id[id.len() - 8..]);
        if let Some(s) = screens.iter().find(|s| s.ends_with(&suffix)) {
            return Some(s.clone());
        }
    }
    let mut win = screens.iter().filter(|s| s.to_ascii_lowercase().starts_with("windows"));
    match (win.next(), win.next()) {
        (Some(s), None) => Some(s.clone()),
        _ => None,
    }
}

/// Champ `myId` de local.json (sans lire ni garder le reste du fichier).
fn my_id_from_json(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    v.get("myId")?.as_str().map(str::to_string)
}

/// Bord de l'écran (rectangle virtuel) le plus proche de `p`, parmi ceux qui ont un voisin.
pub fn nearest_linked_side(p: (i32, i32), bounds: (i32, i32, i32, i32), links: &[(Side, String)]) -> Option<String> {
    let (left, top, right, bottom) = bounds;
    links
        .iter()
        .map(|(side, name)| {
            let d = match side {
                Side::Left => p.0 - left,
                Side::Right => right - 1 - p.0,
                Side::Up => p.1 - top,
                Side::Down => bottom - 1 - p.1,
            };
            (d.max(0), name)
        })
        .min_by_key(|(d, _)| *d)
        .map(|(_, n)| n.clone())
}

// ------------------------------------------------------------------ nom de la machine distante

/// Dernière position du curseur sur l'écran Windows (hors centre), relevée par « sv-screen ».
static LAST_LOCAL_POS: Mutex<Option<(i32, i32)>> = Mutex::new(None);
static TRACKER: AtomicBool = AtomicBool::new(false);

/// Suivi léger du curseur (une lecture toutes les 100 ms), pour savoir par quel bord il a quitté
/// l'écran Windows. Une seule fois par processus.
pub fn start_tracker() {
    if TRACKER.swap(true, Ordering::AcqRel) {
        return;
    }
    let r = std::thread::Builder::new().name("sv-screen".into()).spawn(|| {
        loop {
            let center = primary_center();
            let mut p = POINT::default();
            // SAFETY : écrit un POINT local.
            if unsafe { GetCursorPos(&mut p) }.is_ok() && !near(p.x, p.y, center) {
                if let Ok(mut l) = LAST_LOCAL_POS.lock() {
                    *l = Some((p.x, p.y));
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    if let Err(e) = r {
        tracing::warn!("thread sv-screen : {e}");
    }
}

fn remote_name_guess() -> String {
    let guess = || -> Option<String> {
        let conf = std::fs::read_to_string(SYNERGY_CONF).ok()?;
        let my_id = std::fs::read_to_string(SYNERGY_LOCAL_JSON).ok().and_then(|j| my_id_from_json(&j));
        let local = local_screen_name(&parse_screens(&conf), my_id.as_deref())?;
        let links = parse_links(&conf, &local);
        if links.len() == 1 {
            return Some(links[0].1.clone());
        }
        let pos = (*LAST_LOCAL_POS.lock().ok()?)?;
        nearest_linked_side(pos, virtual_bounds(), &links)
    };
    guess().unwrap_or_else(|| UNKNOWN_REMOTE.to_string())
}

// ------------------------------------------------------------------ relais (appairage)

/// Écrans de synergy.conf et nom de l'écran de ce PC (pour nommer un relais à l'appairage).
pub fn configured_screens() -> (Vec<String>, Option<String>) {
    let Ok(conf) = std::fs::read_to_string(SYNERGY_CONF) else { return (Vec::new(), None) };
    let screens = parse_screens(&conf);
    let my_id = std::fs::read_to_string(SYNERGY_LOCAL_JSON).ok().and_then(|j| my_id_from_json(&j));
    let local = local_screen_name(&screens, my_id.as_deref());
    (screens, local)
}

/// Adresses IPv4 privées des machines clientes vues dans les journaux de Synergy (les plus
/// récentes d'abord) : candidates pour trouver un relais quand la découverte par diffusion ne
/// répond pas.
pub fn client_ips_from_logs() -> Vec<std::net::Ipv4Addr> {
    let mut all = Vec::new();
    for p in log_paths() {
        if let Ok(t) = read_tail(&p, LOG_TAIL_BYTES) {
            all.extend(parse_client_ips(&t));
        }
    }
    let mut out = Vec::new();
    for ip in all {
        if !out.contains(&ip) {
            out.push(ip);
        }
    }
    out
}

/// Lignes « network connected to 192.168.3.44 », « websocket client handshake timeout for
/// 192.168.3.105 », « accepted client connection … » : adresses privées, de la plus récente à la
/// plus ancienne.
pub fn parse_client_ips(text: &str) -> Vec<std::net::Ipv4Addr> {
    let mut out = Vec::new();
    for line in text.lines().rev() {
        let l = line.to_ascii_lowercase();
        if !(l.contains("connected to") || l.contains("client") || l.contains("accepted")) {
            continue;
        }
        for tok in line.split(|c: char| !(c.is_ascii_digit() || c == '.')) {
            if let Ok(ip) = tok.parse::<std::net::Ipv4Addr>()
                && ip.is_private()
                && !out.contains(&ip)
            {
                out.push(ip);
            }
        }
    }
    out
}

// ------------------------------------------------------------------ Win32

struct ServerProcess {
    pid: u32,
    started: Option<SystemTime>,
}

/// Processus du serveur Synergy en cours (souvent un seul).
fn server_processes() -> Vec<ServerProcess> {
    let mut out = Vec::new();
    // SAFETY : instantané fermé avant de sortir ; structure de la taille annoncée.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            if SERVER_EXES.iter().any(|x| name.eq_ignore_ascii_case(x)) {
                out.push(ServerProcess { pid: e.th32ProcessID, started: process_start(e.th32ProcessID) });
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// Heure de lancement d'un processus (None si illisible : le journal n'est alors pas utilisé).
fn process_start(pid: u32) -> Option<SystemTime> {
    // SAFETY : handle fermé avant de sortir.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut c, mut x, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let r = GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u);
        let _ = CloseHandle(h);
        r.ok()?;
        filetime_to_system(c)
    }
}

fn filetime_to_system(ft: FILETIME) -> Option<SystemTime> {
    // FILETIME : centaines de ns depuis le 01/01/1601.
    const EPOCH_DIFF_S: u64 = 11_644_473_600;
    let t = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
    let secs = (t / 10_000_000).checked_sub(EPOCH_DIFF_S)?;
    Some(UNIX_EPOCH + Duration::from_secs(secs) + Duration::from_nanos((t % 10_000_000) * 100))
}

fn primary_center() -> (i32, i32) {
    // SAFETY : lectures de métriques.
    unsafe { (GetSystemMetrics(SM_CXSCREEN) / 2, GetSystemMetrics(SM_CYSCREEN) / 2) }
}

/// (gauche, haut, droite, bas) du bureau virtuel (tous les moniteurs).
fn virtual_bounds() -> (i32, i32, i32, i32) {
    // SAFETY : lectures de métriques.
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        (x, y, x + GetSystemMetrics(SM_CXVIRTUALSCREEN), y + GetSystemMetrics(SM_CYVIRTUALSCREEN))
    }
}

fn near(x: i32, y: i32, c: (i32, i32)) -> bool {
    (x - c.0).abs() <= CENTER_TOLERANCE && (y - c.1).abs() <= CENTER_TOLERANCE
}

/// Fenêtres « …Desk » du serveur Synergy (SynergyDesk, DeskflowDesk, BarrierDesk) : `None` s'il
/// n'y en a aucune (autre version : on passe aux replis), sinon `Some(une est visible, minuscule et
/// centrée)`.
fn desk_window_state(pids: &[u32], center: (i32, i32)) -> Option<bool> {
    struct Ctx<'a> {
        pids: &'a [u32],
        center: (i32, i32),
        seen: bool,
        shown: bool,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY : `lp` pointe sur le Ctx de l'appelant, vivant pendant EnumWindows.
        let ctx = unsafe { &mut *(lp.0 as *mut Ctx) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if !ctx.pids.contains(&pid) || !is_desk_class(&super::foreground::class_name(hwnd.0 as isize)) {
            return BOOL(1);
        }
        ctx.seen = true;
        let mut r = RECT::default();
        if unsafe { IsWindowVisible(hwnd) }.as_bool()
            && unsafe { GetWindowRect(hwnd, &mut r) }.is_ok()
            && is_desk_rect(&r, ctx.center)
        {
            ctx.shown = true;
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut ctx = Ctx { pids, center, seen: false, shown: false };
    // SAFETY : rappel synchrone, `ctx` vit jusqu'au retour.
    let _ = unsafe { EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx as isize)) };
    ctx.seen.then_some(ctx.shown)
}

/// Classe de la fenêtre « curseur caché » : SynergyDesk (Synergy), DeskflowDesk, BarrierDesk…
pub(crate) fn is_desk_class(class: &str) -> bool {
    class.len() > 4 && class.to_ascii_lowercase().ends_with("desk")
}

/// Démarrage de Windows (horloge murale), pour juger un journal dont le serveur n'a pas de date.
fn boot_time() -> Option<SystemTime> {
    // SAFETY : lecture d'un compteur.
    let up = Duration::from_millis(unsafe { windows::Win32::System::SystemInformation::GetTickCount64() });
    SystemTime::now().checked_sub(up)
}

/// Rectangle de la fenêtre « curseur caché » de Synergy : minuscule et centré.
pub(crate) fn is_desk_rect(r: &RECT, center: (i32, i32)) -> bool {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    (0..=4).contains(&w) && (0..=4).contains(&h) && near(r.left, r.top, center)
}

/// Curseur caché (GetCursorInfo) et au centre de l'écran principal.
fn cursor_hidden_at(center: (i32, i32)) -> bool {
    let mut ci = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
    // SAFETY : structure locale de la taille annoncée.
    if unsafe { GetCursorInfo(&mut ci) }.is_err() {
        return false;
    }
    ci.flags.0 & CURSOR_SHOWING.0 == 0 && near(ci.ptScreenPos.x, ci.ptScreenPos.y, center)
}


#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = r#"service    [2026-09-06T08:32:47] - INFO    - core ipc connected
core       [2026-09-06T08:32:47] - INFO    - jump from "ubuntu-2823a28e" to "windows-3c8ad9c8" at 1280,720
core       [2026-09-06T08:32:47] - INFO    - entering screen
core       [2026-09-06T08:32:48] - INFO    - switch from "windows-3c8ad9c8" to "ubuntu-2823a28e" at 3359,1624
core       [2026-09-06T08:32:48] - INFO    - leaving screen
"#;

    #[test]
    fn journal_curseur_parti() {
        let s = parse_log_tail(LOG).unwrap();
        assert_eq!(s.screen, ActiveScreen::Remote("ubuntu-2823a28e".into()));
    }

    #[test]
    fn journal_curseur_revenu() {
        let t = format!(
            "{LOG}core       [2026-09-06T08:33:46] - INFO    - switch from \"ubuntu-2823a28e\" to \"windows-3c8ad9c8\" at 4,1139\n\
             core       [2026-09-06T08:33:46] - INFO    - entering screen\n"
        );
        assert_eq!(parse_log_tail(&t).unwrap().screen, ActiveScreen::Local);
        // Ligne coupée en tête de la fin lue, et journal sans bascule : pas de conclusion.
        assert_eq!(parse_log_tail("ing screen\nservice [..] - INFO - started\n"), None);
        assert_eq!(parse_log_tail(""), None);
    }

    /// Format de C:\Program Files\Synergy\synergy-daemon.log (Synergy 3, relevé le 02/11/2026).
    #[test]
    fn journal_du_service_synergy3() {
        let t = "[2026-11-02T05:55:10] INFO: switch from \"windows-3c8ad9c8\" to \"ubuntu-2823a28e\" at 3359,1373\n\
                 [2026-11-02T05:55:10] INFO: leaving screen\n";
        assert_eq!(parse_log_tail(t).unwrap().screen, ActiveScreen::Remote("ubuntu-2823a28e".into()));
        let t2 = format!(
            "{t}[2026-11-02T05:55:20] INFO: switch from \"ubuntu-2823a28e\" to \"windows-3c8ad9c8\" at 7,900\n\
             [2026-11-02T05:55:20] INFO: entering screen\n\
             [2026-11-02T06:02:19] INFO: ignored screen \"ubuntu-2823a28e\" grab of clipboard 0\n"
        );
        let s2 = parse_log_tail(&t2).unwrap();
        assert_eq!(s2.screen, ActiveScreen::Local);
        assert_eq!(s2.at.as_deref(), Some("2026-11-02T05:55:20"));
        assert_eq!(parse_log_tail(LOG).unwrap().at.as_deref(), Some("2026-09-06T08:32:48"));
        assert_eq!(timestamp("pas d'horodatage"), None);
        // Une autre ligne qui finirait par les mêmes mots ne compte pas.
        assert_eq!(parse_log_tail("[x] INFO: not leaving screen\n"), None);
    }

    #[test]
    fn journal_sortie_sans_nom() {
        let s = parse_log_tail("core [..] - INFO    - leaving screen\n").unwrap();
        assert_eq!(s.screen, ActiveScreen::Remote(UNKNOWN_REMOTE.into()));
        assert_eq!(
            parse_switch(r#"core [x] - INFO - switch from "a b" to "c" at 1,2"#),
            Some(("a b".into(), "c".into()))
        );
        assert_eq!(parse_switch("core [x] - INFO - switch from nowhere"), None);
    }

    #[test]
    fn journal_perime_ignore() {
        let d = std::env::temp_dir().join(format!("sooavoice-test-synergy-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("synergy.log");
        std::fs::write(&p, LOG).unwrap();
        let now = SystemTime::now();
        // Serveur lancé APRÈS la dernière écriture : journal périmé.
        assert_eq!(fresh_log_state(&p, Some(now + Duration::from_secs(60))), None);
        // Date de lancement inconnue : pas de confiance.
        assert_eq!(fresh_log_state(&p, None), None);
        // Écrit depuis le lancement : utilisé.
        let s = fresh_log_state(&p, Some(now - Duration::from_secs(3600))).unwrap();
        assert!(s.screen.is_remote());
        std::fs::remove_dir_all(d).ok();
    }

    const CONF: &str = "section: screens\n\twindows-3c8ad9c8:\n\t\talt = alt\n\t\tswitchCorners = none \n\tubuntu-2823a28e:\n\t\tctrl = ctrl\n\tlaptop1-42e20686:\n\t\tctrl = ctrl\nend\n\nsection: links\n\twindows-3c8ad9c8:\n\t\tleft(0,100) = ubuntu-2823a28e(0,100)\n\t\tright(0,100) = laptop1-42e20686(0,100)\n\tubuntu-2823a28e:\n\t\tright(0,100) = windows-3c8ad9c8(0,100)\nend\n\nsection: options\n\theartbeat = 5000\nend\n";

    #[test]
    fn configuration_synergy() {
        let screens = parse_screens(CONF);
        assert_eq!(screens, vec!["windows-3c8ad9c8", "ubuntu-2823a28e", "laptop1-42e20686"]);
        let id = "c564b7acabfd32f18dbdf1dcdecebd8c4ee8b91a8c737ba00b1721b63c8ad9c8";
        assert_eq!(local_screen_name(&screens, Some(id)).as_deref(), Some("windows-3c8ad9c8"));
        assert_eq!(local_screen_name(&screens, None).as_deref(), Some("windows-3c8ad9c8"));
        let links = parse_links(CONF, "windows-3c8ad9c8");
        assert_eq!(
            links,
            vec![(Side::Left, "ubuntu-2823a28e".into()), (Side::Right, "laptop1-42e20686".into())]
        );
        // Écran principal 2560×1440 : sortie par la gauche → Ubuntu, par la droite → portable.
        let b = (0, 0, 2560, 1440);
        assert_eq!(nearest_linked_side((12, 800), b, &links).as_deref(), Some("ubuntu-2823a28e"));
        assert_eq!(nearest_linked_side((2500, 300), b, &links).as_deref(), Some("laptop1-42e20686"));
        assert_eq!(nearest_linked_side((10, 10), b, &[]), None);
        assert_eq!(my_id_from_json(r#"{"version":6,"myId":"abc12345678"}"#).as_deref(), Some("abc12345678"));
        assert_eq!(my_id_from_json("pas du json"), None);
    }

    #[test]
    fn adresses_des_clients_dans_les_journaux() {
        let t = "service    [2026-11-02T05:55:25] - INFO    - network connected to 192.168.3.44\n\
                 service    [2026-11-02T05:55:25] - INFO    - network connected to 100.121.18.114\n\
                 service    [2026-11-02T05:55:26] - WARNING - websocket client handshake timeout for 192.168.3.105\n\
                 core       [2026-11-02T05:55:26] - NOTE    - started server, waiting for clients on 0.0.0.0:24800\n\
                 [2026-11-02T05:41:29] NOTE: accepted client connection\n";
        let ips = parse_client_ips(t);
        assert_eq!(ips, vec!["192.168.3.105".parse::<std::net::Ipv4Addr>().unwrap(), "192.168.3.44".parse().unwrap()]);
    }

    #[test]
    fn fenetre_de_synergy() {
        let c = (1280, 720);
        assert!(is_desk_rect(&RECT { left: 1280, top: 720, right: 1281, bottom: 721 }, c));
        assert!(is_desk_rect(&RECT { left: 1279, top: 719, right: 1281, bottom: 721 }, c));
        // Grande fenêtre, ou petite fenêtre ailleurs : non.
        assert!(!is_desk_rect(&RECT { left: 0, top: 0, right: 2560, bottom: 1440 }, c));
        assert!(!is_desk_rect(&RECT { left: 10, top: 10, right: 11, bottom: 11 }, c));
        assert!(is_desk_class("SynergyDesk") && is_desk_class("DeskflowDesk") && is_desk_class("BarrierDesk"));
        assert!(!is_desk_class("DeskflowTaskBar") && !is_desk_class("Synergy") && !is_desk_class("Desk"));
        let ft = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        assert_eq!(filetime_to_system(ft), None);
    }

    /// Diagnostic sur le vrai bureau (lecture seule) : affiche l'écran détecté et les fenêtres du
    /// serveur Synergy. scripts/test-interactive.ps1 -Filter win::synergy -IncludeIgnored -NoCapture
    #[test]
    #[ignore]
    fn diagnostic_ecran_actif() {
        let servers = server_processes();
        eprintln!("serveurs Synergy : {:?}", servers.iter().map(|s| (s.pid, s.started)).collect::<Vec<_>>());
        eprintln!("centre de l'écran principal : {:?} ; bureau virtuel : {:?}", primary_center(), virtual_bounds());
        let started = servers.iter().filter_map(|p| p.started).max().or_else(boot_time);
        for p in log_paths() {
            let mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
            eprintln!("journal {p:?} : modifié {mtime:?} ; état {:?}", fresh_log_state(&p, started));
        }
        eprintln!("retenu : {:?} (démarrage de Windows : {:?})", log_state(started), boot_time());
        struct Ctx(Vec<u32>, Vec<String>);
        unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
            let ctx = unsafe { &mut *(lp.0 as *mut Ctx) };
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            if ctx.0.contains(&pid) {
                let mut r = RECT::default();
                let _ = unsafe { GetWindowRect(hwnd, &mut r) };
                let vis = unsafe { IsWindowVisible(hwnd) }.as_bool();
                let class = crate::win::foreground::class_name(hwnd.0 as isize);
                ctx.1.push(format!("{class} visible={vis} rect=({},{})-({},{})", r.left, r.top, r.right, r.bottom));
            }
            BOOL(1)
        }
        let mut ctx = Ctx(servers.iter().map(|s| s.pid).collect(), Vec::new());
        let _ = unsafe { EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx as isize)) };
        for w in &ctx.1 {
            eprintln!("fenêtre Synergy : {w}");
        }
        let mut ci = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        let _ = unsafe { GetCursorInfo(&mut ci) };
        eprintln!("curseur : flags={:?} pos=({},{})", ci.flags, ci.ptScreenPos.x, ci.ptScreenPos.y);
        let d = active_screen();
        eprintln!("écran actif : {:?} ({})", d.screen, d.source.label());
        eprintln!("nom distant deviné : {}", remote_name_guess());
    }
}

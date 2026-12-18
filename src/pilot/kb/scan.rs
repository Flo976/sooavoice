//! Scanners de la base : ce que contient CE PC.
//!
//! - menu Démarrer : raccourcis `.lnk` (utilisateur + commun), cible = le raccourci lui-même
//!   (`ShellExecute` le suit comme un double-clic) ;
//! - applis du Store / UWP et dossiers de l'Explorateur : un PowerShell sans fenêtre
//!   (`CREATE_NO_WINDOW`) : `Get-StartApps` (nom → AppUserModelID, ouvert par
//!   `shell:AppsFolder\<id>`), accès rapide (`shell:::{679f85cb-…}`), récents Windows ;
//! - `App Paths` du registre ;
//! - projets `%USERPROFILE%\dev\*` ;
//! - historique Chrome (tous les profils) et Edge, copié avant lecture (`chrome::read_history`),
//!   réduit aux domaines visités souvent (`privacy::aggregate`).
//!
//! Chaque source est remplacée seule dans la base, et seulement si son scan a réussi.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::privacy::{self, Browser};
use super::store::Store;
use super::{Entry, Kind, Profile, chrome};

/// Réglages d'un scan (tirés de `[pilot]`).
#[derive(Debug, Clone)]
pub struct ScanSettings {
    pub blacklist: Vec<String>,
    pub min_visits: u32,
    pub days: u32,
    /// Dossier des copies temporaires de l'historique.
    pub tmp: PathBuf,
}

/// Compte rendu d'un scan : nombre d'éléments par source (jamais leurs noms).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub counts: Vec<(String, usize)>,
    pub errors: Vec<String>,
}

impl ScanReport {
    pub fn summary(&self) -> String {
        let mut s: Vec<String> = self.counts.iter().map(|(k, n)| format!("{k} {n}")).collect();
        if !self.errors.is_empty() {
            s.push(format!("{} erreur(s)", self.errors.len()));
        }
        s.join(", ")
    }
}

/// Mots d'un raccourci qui n'est pas une application à lancer (désinstalleur, aide, site web…).
const NOISE_WORDS: &[&str] = &[
    "uninstall", "uninstaller", "desinstaller", "desinstallation", "readme", "lisezmoi", "help", "aide", "documentation",
    "manual", "manuel", "license", "licence", "website", "faq", "changelog",
];
/// Suites de mots (normalisés) idem.
const NOISE_PHRASES: &[&str] = &["release notes", "site web", "lisez moi", "notes de version", "read me"];

/// Vrai si le nom d'un raccourci désigne autre chose qu'une application (désinstaller, aide…).
pub fn is_noise_name(name: &str) -> bool {
    let n = crate::voicecmd::normalize(name);
    if n.is_empty() {
        return true;
    }
    let padded = format!(" {n} ");
    n.split(' ').any(|w| NOISE_WORDS.contains(&w)) || NOISE_PHRASES.iter().any(|p| padded.contains(&format!(" {p} ")))
}

/// Dossiers du menu Démarrer (utilisateur, commun) qui existent.
pub fn start_menu_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(a) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(p) = std::env::var_os("ProgramData").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    dirs.into_iter().filter(|d| d.is_dir()).collect()
}

/// Raccourcis d'applications de `dirs` (sous-dossiers compris, 4 niveaux au plus).
pub fn scan_start_menu(dirs: &[PathBuf]) -> Vec<Entry> {
    fn walk(dir: &Path, depth: u32, out: &mut Vec<Entry>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if depth < 4 {
                    walk(&p, depth + 1, out);
                }
                continue;
            }
            let ext = p.extension().map(|x| x.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if ext != "lnk" && ext != "appref-ms" {
                continue;
            }
            let Some(name) = p.file_stem().map(|s| s.to_string_lossy().trim().to_string()) else { continue };
            if is_noise_name(&name) {
                continue;
            }
            out.push(Entry { kind: Kind::App, name, target: p.display().to_string(), source: "demarrer".into(), visits: 0, profile: None });
        }
    }
    let mut out = Vec::new();
    for d in dirs {
        walk(d, 0, &mut out);
    }
    out
}

/// `App Paths` (HKCU puis HKLM) : nom de l'exécutable → chemin.
pub fn scan_app_paths() -> Vec<Entry> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let mut out: Vec<Entry> = Vec::new();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let Ok(k) = RegKey::predef(root).open_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths") else { continue };
        for sub in k.enum_keys().flatten() {
            let lower = sub.to_ascii_lowercase();
            let Some(stem) = lower.strip_suffix(".exe") else { continue };
            if stem.is_empty() || is_noise_name(stem) {
                continue;
            }
            let path = k.open_subkey(&sub).ok().and_then(|s| s.get_value::<String, _>("").ok()).map(|p| p.trim().trim_matches('"').to_string());
            let target = match path {
                Some(p) if Path::new(&p).is_file() => p,
                _ => continue,
            };
            if out.iter().any(|e| e.target.eq_ignore_ascii_case(&target)) {
                continue;
            }
            let name = sub[..sub.len() - 4].to_string();
            out.push(Entry { kind: Kind::App, name, target, source: "apppaths".into(), visits: 0, profile: None });
        }
    }
    out
}

/// Projets : sous-dossiers de `%USERPROFILE%\dev` (hors dossiers cachés « .x »).
pub fn scan_projects(dev: &Path) -> Vec<Entry> {
    let Ok(rd) = std::fs::read_dir(dev) else { return Vec::new() };
    let mut out: Vec<Entry> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            (!name.starts_with('.')).then(|| Entry { kind: Kind::Folder, name, target: e.path().display().to_string(), source: "projets".into(), visits: 0, profile: None })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Résultat du PowerShell : applis du menu Démarrer (Store compris), accès rapide, récents.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShellScan {
    pub apps: Vec<Entry>,
    pub quick: Vec<Entry>,
    pub recent: Vec<Entry>,
}

/// Script PowerShell (sortie JSON UTF-8 sur une ligne).
const SHELL_SCRIPT: &str = r#"$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$apps = @(Get-StartApps | ForEach-Object { @{ n = $_.Name; id = $_.AppID } })
$sh = New-Object -ComObject Shell.Application
$quick = @()
$ns = $sh.Namespace('shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}')
if ($ns) { $quick = @($ns.Items() | Where-Object { $_.IsFolder } | ForEach-Object { $_.Path }) }
$ws = New-Object -ComObject WScript.Shell
$recent = @(Get-ChildItem -LiteralPath ([Environment]::GetFolderPath('Recent')) -Filter *.lnk | Sort-Object LastWriteTime -Descending | Select-Object -First 80 | ForEach-Object {
  $t = $ws.CreateShortcut($_.FullName).TargetPath
  if ($t) { @{ p = $t; d = [bool](Test-Path -LiteralPath $t -PathType Container) } }
})
@{ apps = $apps; quick = $quick; recent = $recent } | ConvertTo-Json -Depth 4 -Compress"#;

/// Extensions de fichiers qui lancent un programme (PATHEXT, scripts, installeurs, raccourcis) :
/// jamais ouvertes par « ouvre X » depuis les récents (une pièce jointe « facture.js » ouverte une
/// fois serait relancée par la voix).
const RISKY_EXTENSIONS: &[&str] = &[
    "com", "exe", "bat", "cmd", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msc", "hta", "scr", "pif", "msi", "msp", "ps1",
    "psm1", "psd1", "reg", "lnk", "url", "appref-ms", "application", "cpl", "jar", "inf", "scf", "settingcontent-ms",
    "library-ms", "search-ms", "appx", "msix", "appxbundle", "msixbundle", "gadget", "chm", "ws", "sct", "xll", "dll", "sys",
];

/// Vrai si le fichier `path` lance un programme (extension de `RISKY_EXTENSIONS`, sans casse ;
/// fichier sans extension compris : on ne sait pas ce qu'il est).
pub fn risky_file(path: &str) -> bool {
    let name = last_component(path);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => {
            let ext = ext.trim().to_ascii_lowercase();
            ext.is_empty() || RISKY_EXTENSIONS.contains(&ext.as_str())
        }
        _ => true,
    }
}

/// Nombre maximal de fichiers récents gardés.
const MAX_RECENT_FILES: usize = 40;

/// Tableau JSON (un objet seul est accepté comme tableau d'un élément).
fn as_list(v: Option<&serde_json::Value>) -> Vec<&serde_json::Value> {
    match v {
        Some(serde_json::Value::Array(a)) => a.iter().collect(),
        Some(serde_json::Value::Null) | None => Vec::new(),
        Some(x) => vec![x],
    }
}

/// Dernier composant d'un chemin Windows (« C:\a\Factures\ » → « Factures »).
fn last_component(path: &str) -> String {
    path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or("").to_string()
}

/// Analyse la sortie JSON du script (pure).
pub fn parse_shell_json(json: &str) -> Result<ShellScan, String> {
    let v: serde_json::Value = serde_json::from_str(json.trim().trim_start_matches('\u{feff}')).map_err(|e| format!("JSON du scan : {e}"))?;
    let mut out = ShellScan::default();
    for a in as_list(v.get("apps")) {
        let (Some(n), Some(id)) = (a.get("n").and_then(|x| x.as_str()), a.get("id").and_then(|x| x.as_str())) else { continue };
        let (n, id) = (n.trim(), id.trim());
        if n.is_empty() || id.is_empty() || is_noise_name(n) || id.starts_with("http") {
            continue;
        }
        // Jeu ou appli lancé par une adresse de protocole (« steam://rungameid/… ») : l'adresse
        // elle-même ; sinon l'AppUserModelID dans `shell:AppsFolder`.
        let target = if id.contains("://") { id.to_string() } else { format!(r"shell:AppsFolder\{id}") };
        out.apps.push(Entry { kind: Kind::App, name: n.to_string(), target, source: "store".into(), visits: 0, profile: None });
    }
    for q in as_list(v.get("quick")) {
        let Some(p) = q.as_str().map(str::trim) else { continue };
        if p.is_empty() || p.starts_with("::") {
            continue;
        }
        let name = last_component(p);
        if !name.is_empty() && !out.quick.iter().any(|e: &Entry| e.target.eq_ignore_ascii_case(p)) {
            out.quick.push(Entry { kind: Kind::Folder, name, target: p.to_string(), source: "acces-rapide".into(), visits: 0, profile: None });
        }
    }
    let mut files = 0;
    for r in as_list(v.get("recent")) {
        let Some(p) = r.get("p").and_then(|x| x.as_str()).map(str::trim) else { continue };
        let is_dir = r.get("d").and_then(|x| x.as_bool()).unwrap_or(false);
        if p.is_empty() || p.starts_with("::") || out.recent.iter().any(|e: &Entry| e.target.eq_ignore_ascii_case(p)) {
            continue;
        }
        let name = if is_dir {
            last_component(p)
        } else {
            let f = last_component(p);
            match f.rsplit_once('.') {
                Some((stem, _)) if !stem.is_empty() => stem.to_string(),
                _ => f,
            }
        };
        if name.is_empty() || (!is_dir && (files >= MAX_RECENT_FILES || risky_file(p))) {
            continue;
        }
        files += usize::from(!is_dir);
        let kind = if is_dir { Kind::Folder } else { Kind::File };
        out.recent.push(Entry { kind, name, target: p.to_string(), source: "recents".into(), visits: 0, profile: None });
    }
    Ok(out)
}

/// Lance un programme sans fenêtre (`CREATE_NO_WINDOW`), sortie standard lue, tué après `timeout`.
pub fn run_hidden(program: &str, args: &[String], timeout: Duration) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("{program} : {e}"))?;
    let mut stdout = child.stdout.take().ok_or("sortie standard absente")?;
    let reader = std::thread::Builder::new()
        .name("sv-connaissance-lecture".into())
        .spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout.read_to_end(&mut buf);
            buf
        })
        .map_err(|e| format!("fil de lecture : {e}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program} : délai dépassé"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(format!("{program} : {e}")),
        }
    }
    let buf = reader.join().map_err(|_| "fil de lecture arrêté".to_string())?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Applis du Store, accès rapide et récents par PowerShell (quelques secondes, sans fenêtre).
pub fn scan_shell() -> Result<ShellScan, String> {
    let utf16: Vec<u8> = SHELL_SCRIPT.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let encoded = base64(&utf16);
    let args: Vec<String> =
        ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &encoded].iter().map(|s| s.to_string()).collect();
    let out = run_hidden("powershell.exe", &args, Duration::from_secs(60))?;
    parse_shell_json(&out)
}

/// Base64 standard (pour `-EncodedCommand`).
fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

/// Sites fréquents (Chrome tous profils + Edge) et profils Chrome avec leurs visites.
/// Erreur si un historique existant n'a pas pu être lu (base gardée en entier).
pub fn scan_history(cfg: &ScanSettings) -> Result<(Vec<Entry>, Vec<Profile>), String> {
    remove_copies(&cfg.tmp, Duration::from_secs(600));
    let (chrome_dir, edge_dir) = chrome::user_data_dirs();
    let mut visits = Vec::new();
    let mut profiles: Vec<Profile> = Vec::new();
    let (mut tried, mut read, mut last_err) = (0, 0, String::new());
    let mut read_one = |history: PathBuf, browser: Browser, visits: &mut Vec<privacy::RawVisit>| {
        if !history.is_file() {
            return;
        }
        tried += 1;
        // Copie faite pendant une écriture du navigateur (base incohérente) : un second essai.
        let r = chrome::read_history(&history, &cfg.tmp, cfg.days, browser.clone()).or_else(|_| {
            std::thread::sleep(Duration::from_millis(500));
            chrome::read_history(&history, &cfg.tmp, cfg.days, browser)
        });
        match r {
            Ok(v) => {
                read += 1;
                visits.extend(v);
            }
            Err(e) => last_err = e,
        }
    };
    if let Some(ud) = &chrome_dir {
        profiles = chrome::profiles_of(ud);
        for p in &profiles {
            read_one(ud.join(&p.dir).join("History"), Browser::Chrome(p.dir.clone()), &mut visits);
        }
    }
    if let Some(ud) = &edge_dir {
        for p in chrome::profiles_of(ud) {
            read_one(ud.join(&p.dir).join("History"), Browser::Edge, &mut visits);
        }
    }
    // Un seul historique illisible : rien n'est remplacé (une source en échec garde ses anciennes
    // données ; sinon les sites vus surtout dans ce profil disparaîtraient jusqu'au scan suivant).
    if read < tried {
        return Err(format!("{} historique(s) sur {tried} illisible(s), base gardée : {last_err}", tried - read));
    }
    let sites = privacy::aggregate(&visits, cfg.min_visits, &cfg.blacklist);
    drop(visits);
    for p in &mut profiles {
        p.visits = sites.iter().flat_map(|s| s.per_profile.iter()).filter(|(d, _)| *d == p.dir).map(|(_, n)| *n).sum();
    }
    let entries = sites
        .into_iter()
        .map(|s| Entry { kind: Kind::Site, name: s.title.unwrap_or_else(|| s.host.clone()), target: s.host, source: "historique".into(), visits: s.visits, profile: s.profile })
        .collect();
    Ok((entries, profiles))
}

/// Copies d'historique laissées par un scan interrompu (arrêt brutal du PC) : supprimées si
/// elles ont plus de `min_age` (avant un scan : 10 minutes, une copie en cours de lecture est plus
/// récente ; au démarrage du fil ou base désactivée : toutes, aucun scan ne tourne).
pub fn remove_copies(tmp: &Path, min_age: Duration) {
    let Ok(rd) = std::fs::read_dir(tmp) else { return };
    for e in rd.flatten() {
        let old = min_age.is_zero()
            || e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d > min_age);
        if old && e.file_name().to_string_lossy().starts_with("historique-") {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Scan du menu Démarrer seul (surveillance des dossiers) : enregistré dans la base.
pub fn scan_start_menu_into(store: &mut Store, report: &mut ScanReport) {
    let entries = scan_start_menu(&start_menu_dirs());
    match store.replace_source("demarrer", &entries) {
        Ok(()) => report.counts.push(("menu Démarrer".into(), entries.len())),
        Err(e) => report.errors.push(format!("menu Démarrer : {e}")),
    }
}

/// Scan complet, source par source ; une source en échec garde ses anciennes données.
pub fn full_scan(store: &mut Store, cfg: &ScanSettings) -> ScanReport {
    let mut report = ScanReport::default();
    // Liste noire (motif ajouté depuis) : succès et alias de site retirés de la base.
    if let Err(e) = store.purge_blacklisted(&cfg.blacklist) {
        report.errors.push(format!("liste noire : {e}"));
    }
    scan_start_menu_into(store, &mut report);
    let put = |store: &mut Store, report: &mut ScanReport, source: &str, label: &str, entries: &[Entry]| match store.replace_source(source, entries) {
        Ok(()) => report.counts.push((label.into(), entries.len())),
        Err(e) => report.errors.push(format!("{label} : {e}")),
    };
    match scan_shell() {
        Ok(s) => {
            put(store, &mut report, "store", "applis (Store compris)", &s.apps);
            put(store, &mut report, "acces-rapide", "accès rapide", &s.quick);
            // Récents : un nom ou un chemin d'un motif de la liste noire (« banque »…) n'entre pas.
            let recent: Vec<Entry> = s.recent.into_iter().filter(|e| !privacy::blacklisted(&e.target, &cfg.blacklist)).collect();
            put(store, &mut report, "recents", "récents", &recent);
        }
        Err(e) => report.errors.push(format!("PowerShell : {e}")),
    }
    let app_paths = scan_app_paths();
    put(store, &mut report, "apppaths", "App Paths", &app_paths);
    if let Some(home) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        let projects = scan_projects(&PathBuf::from(home).join("dev"));
        put(store, &mut report, "projets", "projets", &projects);
    }
    match scan_history(cfg) {
        Ok((sites, profiles)) => {
            put(store, &mut report, "historique", "sites", &sites);
            match store.replace_profiles(&profiles) {
                Ok(()) => report.counts.push(("profils Chrome".into(), profiles.len())),
                Err(e) => report.errors.push(format!("profils : {e}")),
            }
        }
        Err(e) => report.errors.push(format!("historique : {e}")),
    }
    let chrome = chrome::find_chrome_exe();
    let r = match &chrome {
        Some(p) => store.set_meta("chrome_exe", &p.display().to_string()),
        None => store.delete_meta("chrome_exe"),
    };
    if let Err(e) = r {
        report.errors.push(format!("chrome.exe : {e}"));
    }
    let _ = store.set_meta("dernier_scan", &chrono::Local::now().to_rfc3339());
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raccourcis_parasites() {
        for n in ["Uninstall Zoom", "Désinstaller Exemple", "Aide de Exemple", "Exemple Website", "Release Notes", "Lisez-moi", ""] {
            assert!(is_noise_name(n), "{n}");
        }
        for n in ["Zoom", "Affinity Photo 2", "Visual Studio Code", "Helper Tool Pro", "Aidez-moi"] {
            assert!(!is_noise_name(n), "{n}");
        }
    }

    #[test]
    fn sortie_powershell() {
        let json = "\u{feff}{\"apps\":[{\"n\":\"Calculatrice\",\"id\":\"Microsoft.WindowsCalculator_8wekyb3d8bbwe!App\"},{\"n\":\"Uninstall X\",\"id\":\"x\"},{\"n\":\"Site\",\"id\":\"https://exemple.fr/\"},{\"n\":\"Jeu Exemple\",\"id\":\"jeux://lance/42\"}],\
            \"quick\":[\"C:\\\\Users\\\\x\\\\Documents\",\"::{GUID}\",\"D:\\\\Compta\\\\Factures\\\\\"],\
            \"recent\":[{\"p\":\"D:\\\\Compta\\\\Factures\",\"d\":true},{\"p\":\"C:\\\\Docs\\\\rapport annuel.docx\",\"d\":false},{\"p\":\"\",\"d\":false}]}";
        let s = parse_shell_json(json).unwrap();
        assert_eq!(s.apps.len(), 2);
        assert_eq!(s.apps[0].target, r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App");
        assert_eq!(s.apps[1].target, "jeux://lance/42");
        assert_eq!(s.quick.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["Documents", "Factures"]);
        assert_eq!(s.recent.len(), 2);
        // Récents exécutables (script, installeur, raccourci) : jamais gardés.
        let risky = parse_shell_json(
            r#"{"apps":[],"quick":[],"recent":[{"p":"C:\\Dl\\facture.js","d":false},{"p":"C:\\Dl\\setup.MSI","d":false},{"p":"C:\\Dl\\x.hta","d":false},{"p":"C:\\Dl\\sans-extension","d":false},{"p":"C:\\Docs\\rapport.docx","d":false},{"p":"C:\\Dl\\app.exe","d":true}]}"#,
        )
        .unwrap();
        assert_eq!(risky.recent.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["rapport", "app.exe"]);
        assert_eq!((s.recent[0].kind, s.recent[0].name.as_str()), (Kind::Folder, "Factures"));
        assert_eq!((s.recent[1].kind, s.recent[1].name.as_str()), (Kind::File, "rapport annuel"));
        // Un seul élément : objet au lieu d'un tableau (ConvertTo-Json).
        let one = parse_shell_json(r#"{"apps":{"n":"Paint","id":"Microsoft.Paint!App"},"quick":null,"recent":[]}"#).unwrap();
        assert_eq!(one.apps.len(), 1);
        assert!(parse_shell_json("pas du json").is_err());
    }

    #[test]
    fn fichiers_executables() {
        for p in [r"C:\a\x.js", r"C:\a\x.EXE", r"C:\a\x.ps1", r"C:\a\x.lnk", r"C:\a\x.url", r"C:\a\x", r"C:\a\.bashrc", r"C:\a\x.appref-ms"] {
            assert!(risky_file(p), "{p}");
        }
        for p in [r"C:\a\rapport.docx", r"C:\a\photo.JPG", r"C:\a\devis 2026.pdf", r"C:\a\notes.txt"] {
            assert!(!risky_file(p), "{p}");
        }
    }

    /// Copies orphelines supprimées (toutes au démarrage, les anciennes avant un scan).
    #[test]
    fn copies_orphelines() {
        let dir = std::env::temp_dir().join(format!("sooavoice-kb-copies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("historique-1-2")).unwrap();
        std::fs::write(dir.join("historique-1-2").join("History"), "x").unwrap();
        std::fs::create_dir_all(dir.join("autre")).unwrap();
        remove_copies(&dir, Duration::from_secs(600));
        assert!(dir.join("historique-1-2").exists(), "copie récente gardée avant un scan");
        remove_copies(&dir, Duration::ZERO);
        assert!(!dir.join("historique-1-2").exists());
        assert!(dir.join("autre").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn base64_encodage() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn projets_fictifs() {
        let dir = std::env::temp_dir().join(format!("sooavoice-kb-projets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("alpha")).unwrap();
        std::fs::create_dir_all(dir.join(".cache")).unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        let p = scan_projects(&dir);
        assert_eq!(p.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["alpha"]);
        assert_eq!(p[0].kind, Kind::Folder);
        assert!(scan_projects(&dir.join("absent")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn menu_demarrer_fictif() {
        let dir = std::env::temp_dir().join(format!("sooavoice-kb-menu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Exemple")).unwrap();
        std::fs::write(dir.join("Exemple").join("Exemple Pro.lnk"), "").unwrap();
        std::fs::write(dir.join("Exemple").join("Uninstall Exemple.lnk"), "").unwrap();
        std::fs::write(dir.join("Notes.url"), "").unwrap();
        let e = scan_start_menu(std::slice::from_ref(&dir));
        assert_eq!(e.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["Exemple Pro"]);
        assert!(e[0].target.ends_with("Exemple Pro.lnk"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Scan réel de CE PC (PowerShell, registre, historique copié) : seulement à la demande.
    #[test]
    #[ignore]
    fn scan_reel() {
        let dir = std::env::temp_dir().join(format!("sooavoice-kb-reel-{}", std::process::id()));
        let mut store = Store::open(&dir.join("pc.sqlite")).unwrap();
        let cfg = ScanSettings {
            blacklist: privacy::DEFAULT_SITES_LISTE_NOIRE.iter().map(|s| s.to_string()).collect(),
            min_visits: 5,
            days: 90,
            tmp: dir.join("tmp"),
        };
        let r = full_scan(&mut store, &cfg);
        // Nombres seulement : aucun nom, aucune adresse dans la sortie.
        println!("{}", r.summary());
        let index = store.load_index(&cfg.blacklist).unwrap();
        for k in [Kind::App, Kind::Folder, Kind::File, Kind::Site] {
            println!("{} : {}", k.as_str(), index.entries().filter(|e| e.kind == k).count());
        }
        println!("profils : {}, chrome.exe : {}", index.profiles.len(), index.chrome_exe.is_some());
        // Vie privée : des hôtes seulement, visités assez souvent, hors liste noire.
        for e in index.entries().filter(|e| e.kind == Kind::Site) {
            assert!(!e.target.contains(['/', '?', '#', '@', ':']), "adresse complète dans la base");
            assert!(e.visits >= cfg.min_visits);
            assert!(!privacy::blacklisted(&e.target, &cfg.blacklist));
        }
        let md = super::super::export::render(&index);
        assert!(!md.contains("http://") && !md.contains("https://"), "adresse complète dans PC.md");
        // Rapidité de la résolution sur la vraie base.
        let r = crate::pilot::quick::Resolver { kb: Some(&index), ..Default::default() };
        let t0 = Instant::now();
        for t in ["Ouvre Bloc-notes", "Ouvre Truc inconnu", "Ouvre Paramètres", "Ouvre le dossier Documents"] {
            let _ = crate::pilot::quick::match_quick_with(t, &r);
        }
        println!("résolution : {:?} par ordre", t0.elapsed() / 4);
        // Cohérence (nombres seulement) : chaque application dite par son nom complet s'ouvre
        // elle-même ; son premier mot seul n'ouvre jamais une application d'un autre nom.
        let (mut own, mut other, mut first_other) = (0, 0, 0);
        for e in index.entries().filter(|e| e.kind == Kind::App) {
            match index.resolve(&e.name, &[], super::super::DEFAULT_THRESHOLD) {
                Some(x) if x.target == e.target || x.name == e.name => own += 1,
                Some(_) => other += 1,
                None => {}
            }
            let first = crate::voicecmd::normalize(&e.name);
            let first = first.split(' ').next().unwrap_or("");
            if let Some(x) = index.resolve(first, &[Kind::App], super::super::DEFAULT_THRESHOLD)
                && !crate::voicecmd::normalize(&x.name).starts_with(first)
            {
                first_other += 1;
            }
        }
        println!("applications : {own} retrouvées par leur nom, {other} confondues, premier mot vers un autre nom : {first_other}");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

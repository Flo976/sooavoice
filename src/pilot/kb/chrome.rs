//! Profils Chrome (`Local State`), lecture d'une COPIE de l'historique (Chrome, Edge) et ligne de
//! commande d'ouverture dans un profil (`chrome.exe --profile-directory="Profile 5" https://…`).

use std::path::{Path, PathBuf};

use super::Profile;
use super::privacy::{Browser, RawVisit};

/// Domaines de messagerie publique : n'identifient pas un profil (« florent@gmail.com »).
const GENERIC_MAIL_DOMAINS: &[&str] = &[
    "gmail", "googlemail", "outlook", "hotmail", "live", "msn", "yahoo", "icloud", "me", "orange", "free", "sfr",
    "laposte", "wanadoo", "proton", "protonmail", "gmx", "aol",
];

/// Nom tiré du domaine d'un compte (« x@dexyu.com » → « dexyu ») ; None pour une messagerie publique.
pub fn email_domain_name(email: &str) -> Option<String> {
    let (_, domain) = email.trim().rsplit_once('@')?;
    let labels: Vec<&str> = domain.split('.').filter(|l| !l.is_empty()).collect();
    if labels.len() < 2 {
        return None;
    }
    let mut i = labels.len() - 2;
    // « exemple.co.uk », « exemple.gouv.fr ».
    if i > 0 && matches!(labels[i], "co" | "com" | "gouv" | "org" | "ac") && labels[labels.len() - 1].len() == 2 {
        i -= 1;
    }
    let name = labels[i].to_ascii_lowercase();
    if name.is_empty() || GENERIC_MAIL_DOMAINS.contains(&name.as_str()) {
        return None;
    }
    Some(name)
}

/// Profils déclarés dans `Local State` (JSON de Chrome) : `profile.info_cache`, avec les noms
/// reconnus à la voix (`name`, `shortcut_name`, `gaia_name`, `gaia_given_name`, domaine du compte).
pub fn parse_local_state(json: &str) -> Vec<Profile> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let Some(cache) = v.pointer("/profile/info_cache").and_then(|c| c.as_object()) else { return Vec::new() };
    let mut out: Vec<Profile> = Vec::new();
    for (dir, info) in cache {
        if !valid_profile_dir(dir) {
            continue;
        }
        let mut names: Vec<String> = Vec::new();
        let mut push = |n: &str| {
            let n = n.trim();
            if !n.is_empty() && !names.iter().any(|x| x.eq_ignore_ascii_case(n)) {
                names.push(n.to_string());
            }
        };
        for key in ["name", "shortcut_name", "gaia_name", "gaia_given_name"] {
            if let Some(s) = info.get(key).and_then(|x| x.as_str()) {
                push(s);
            }
        }
        if let Some(d) = info.get("user_name").and_then(|x| x.as_str()).and_then(email_domain_name) {
            push(&d);
        }
        out.push(Profile { dir: dir.clone(), names, visits: 0 });
    }
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    out
}

/// Dossier de profil plausible (« Default », « Profile 5 », « Guest Profile »…) : lettres,
/// chiffres, espaces, « _ » et « - » seulement (passé en argument à chrome.exe).
pub fn valid_profile_dir(dir: &str) -> bool {
    !dir.is_empty() && dir.len() <= 64 && dir.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-'))
}

/// Arguments de chrome.exe pour ouvrir `url` (http ou https, ou rien : page de démarrage) dans le
/// profil `profile_dir`. Chaque valeur est UN argument (aucun shell : `Command` met les guillemets).
pub fn chrome_args(profile_dir: &str, url: Option<&str>) -> Result<Vec<String>, String> {
    if !valid_profile_dir(profile_dir) {
        return Err(format!("dossier de profil Chrome invalide : {profile_dir}"));
    }
    let mut args = vec![format!("--profile-directory={profile_dir}")];
    if let Some(u) = url {
        let u = u.trim();
        if !(u.starts_with("https://") || u.starts_with("http://")) || u.chars().any(|c| c.is_whitespace() || c == '"') {
            return Err("adresse refusée (http ou https sans espace seulement)".into());
        }
        args.push(u.to_string());
    }
    Ok(args)
}

/// Ligne de paramètres pour `ShellExecute` : chaque argument (validé par `chrome_args`, sans
/// guillemet) entre guillemets s'il contient un espace.
pub fn command_params(args: &[String]) -> String {
    args.iter().map(|a| if a.is_empty() || a.contains(' ') { format!("\"{a}\"") } else { a.clone() }).collect::<Vec<_>>().join(" ")
}

/// Dossier « User Data » de Chrome et d'Edge.
pub fn user_data_dirs() -> (Option<PathBuf>, Option<PathBuf>) {
    let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from);
    let chrome = local.as_ref().map(|l| l.join("Google").join("Chrome").join("User Data"));
    let edge = local.as_ref().map(|l| l.join("Microsoft").join("Edge").join("User Data"));
    (chrome.filter(|p| p.is_dir()), edge.filter(|p| p.is_dir()))
}

/// Profils d'un dossier « User Data » : ceux de `Local State`, sinon les dossiers qui ont un
/// historique (« Default », « Profile N »).
pub fn profiles_of(user_data: &Path) -> Vec<Profile> {
    let mut profiles = std::fs::read_to_string(user_data.join("Local State")).map(|j| parse_local_state(&j)).unwrap_or_default();
    if profiles.is_empty()
        && let Ok(rd) = std::fs::read_dir(user_data)
    {
        for e in rd.flatten() {
            let dir = e.file_name().to_string_lossy().to_string();
            if (dir == "Default" || dir.starts_with("Profile ")) && e.path().join("History").is_file() {
                profiles.push(Profile { dir, names: Vec::new(), visits: 0 });
            }
        }
    }
    profiles
}

/// chrome.exe : « App Paths » du registre, sinon les emplacements d'installation habituels.
pub fn find_chrome_exe() -> Option<PathBuf> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if let Ok(k) = RegKey::predef(root).open_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\chrome.exe")
            && let Ok(p) = k.get_value::<String, _>("")
        {
            let p = PathBuf::from(p.trim().trim_matches('"'));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let mut candidates = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            candidates.push(PathBuf::from(base).join("Google").join("Chrome").join("Application").join("chrome.exe"));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Heure de Chrome (microsecondes depuis le 1er janvier 1601) d'il y a `days` jours.
pub fn chrome_time_days_ago(days: u32) -> i64 {
    let unix_us = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_micros() as i64).unwrap_or(0);
    chrome_time(unix_us, days)
}

/// Heure de Chrome de `days` jours avant l'instant Unix `unix_us` (microsecondes).
pub fn chrome_time(unix_us: i64, days: u32) -> i64 {
    unix_us + 11_644_473_600_000_000 - days as i64 * 86_400_000_000
}

/// Visites des `days` derniers jours, lues dans une COPIE du fichier `History` (verrouillé par le
/// navigateur ouvert) faite dans `tmp`, supprimée ensuite. Les adresses ne servent qu'à
/// l'agrégation par domaine (`privacy::aggregate`) et ne sont jamais écrites.
pub fn read_history(history: &Path, tmp: &Path, days: u32, browser: Browser) -> Result<Vec<RawVisit>, String> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = tmp.join(format!("historique-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("dossier temporaire : {e}"))?;
    let result = (|| {
        let copy = dir.join("History");
        std::fs::copy(history, &copy).map_err(|e| format!("copie de l'historique : {e}"))?;
        for ext in ["-wal", "-journal"] {
            let side = PathBuf::from(format!("{}{ext}", history.display()));
            if side.is_file() {
                let _ = std::fs::copy(&side, dir.join(format!("History{ext}")));
            }
        }
        let since = chrome_time_days_ago(days);
        read_copy(&copy, since, &browser).or_else(|first| {
            // Copie prise au milieu d'une écriture du navigateur (journal à annuler) : impossible en
            // lecture seule. Seule la COPIE est remise en état (jamais l'original), puis relue en
            // lecture seule.
            if let Ok(c) = rusqlite::Connection::open(&copy) {
                let _ = c.query_row("PRAGMA schema_version", [], |r| r.get::<_, i64>(0));
            }
            read_copy(&copy, since, &browser).map_err(|_| first)
        })
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// Lecture de la copie, ouverte en LECTURE SEULE.
fn read_copy(copy: &Path, since: i64, browser: &Browser) -> Result<Vec<RawVisit>, String> {
    use rusqlite::OpenFlags;
    let conn = rusqlite::Connection::open_with_flags(copy, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|e| format!("ouverture de la copie : {e}"))?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(2));
    let mut st = conn
        .prepare(
            "SELECT u.url, COALESCE(u.title, ''), COUNT(*) FROM visits v JOIN urls u ON u.id = v.url \
             WHERE v.visit_time >= ?1 GROUP BY v.url",
        )
        .map_err(|e| format!("lecture de l'historique : {e}"))?;
    let rows = st
        .query_map([since], |r| {
            Ok(RawVisit { url: r.get(0)?, title: r.get(1)?, count: r.get::<_, i64>(2)?.clamp(0, u32::MAX as i64) as u32, browser: browser.clone() })
        })
        .map_err(|e| format!("lecture de l'historique : {e}"))?;
    Ok(rows.flatten().collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Local State` fictif : noms, raccourci, compte, domaine du compte, dossier refusé.
    #[test]
    fn local_state_fictif() {
        let json = r#"{
          "profile": {
            "info_cache": {
              "Default": { "name": "Personne 1", "gaia_name": "Jean Exemple", "gaia_given_name": "Jean", "user_name": "jean@gmail.com" },
              "Profile 5": { "name": "Travail", "shortcut_name": "Travail", "user_name": "jean@dexyu.com" },
              "Profile 7": { "name": "Client", "user_name": "j@client.co.uk" },
              "Bad\"Dir": { "name": "x" }
            }
          }
        }"#;
        let p = parse_local_state(json);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].dir, "Default");
        assert_eq!(p[0].names, vec!["Personne 1", "Jean Exemple", "Jean"]);
        assert_eq!(p[1].dir, "Profile 5");
        assert_eq!(p[1].names, vec!["Travail", "dexyu"]);
        // « client » (domaine du compte) déjà là sous la forme « Client ».
        assert_eq!(p[2].names, vec!["Client"]);
        assert!(parse_local_state("pas du json").is_empty());
        assert!(parse_local_state("{}").is_empty());
    }

    #[test]
    fn domaine_du_compte() {
        assert_eq!(email_domain_name("x@dexyu.com").as_deref(), Some("dexyu"));
        assert_eq!(email_domain_name("x@mail.sooatek.com").as_deref(), Some("sooatek"));
        assert_eq!(email_domain_name("x@exemple.gouv.fr").as_deref(), Some("exemple"));
        assert_eq!(email_domain_name("x@gmail.com"), None);
        assert_eq!(email_domain_name("x@hotmail.fr"), None);
        assert_eq!(email_domain_name("pas un courriel"), None);
        assert_eq!(email_domain_name("x@local"), None);
    }

    #[test]
    fn ligne_de_commande_chrome() {
        assert_eq!(
            chrome_args("Profile 5", Some("https://app.exemple.fr/")).unwrap(),
            vec!["--profile-directory=Profile 5".to_string(), "https://app.exemple.fr/".into()]
        );
        assert_eq!(chrome_args("Default", None).unwrap(), vec!["--profile-directory=Default".to_string()]);
        assert!(chrome_args("Profile 5\" --x", None).is_err());
        assert!(chrome_args("", None).is_err());
        assert!(chrome_args("Default", Some("file:///C:/x")).is_err());
        assert!(chrome_args("Default", Some("https://a.fr/ --disable-web-security")).is_err());
        assert!(chrome_args("Default", Some("javascript:alert(1)")).is_err());
        let args = chrome_args("Profile 5", Some("https://app.exemple.fr/")).unwrap();
        assert_eq!(command_params(&args), "\"--profile-directory=Profile 5\" https://app.exemple.fr/");
        assert_eq!(command_params(&chrome_args("Default", None).unwrap()), "--profile-directory=Default");
    }

    /// Historique fictif (schéma de Chrome réduit), en mode WAL avec des données encore dans le
    /// `-wal` : copie lue en lecture seule, original intact, copie supprimée.
    #[test]
    fn historique_fictif_en_lecture_seule() {
        let dir = std::env::temp_dir().join(format!("sooavoice-kb-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let history = dir.join("History");
        let conn = rusqlite::Connection::open(&history).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        conn.execute_batch(
            "CREATE TABLE urls(id INTEGER PRIMARY KEY, url TEXT, title TEXT);
             CREATE TABLE visits(id INTEGER PRIMARY KEY, url INTEGER, visit_time INTEGER);",
        )
        .unwrap();
        let now = chrome_time_days_ago(0);
        conn.execute("INSERT INTO urls VALUES(1, 'https://exemple.fr/a', 'Exemple'), (2, 'https://autre.fr/', NULL)", []).unwrap();
        for (i, (u, t)) in [(1, now), (1, now - 1), (2, now), (2, chrome_time_days_ago(200))].iter().enumerate() {
            conn.execute("INSERT INTO visits VALUES(?1, ?2, ?3)", rusqlite::params![i as i64 + 1, u, t]).unwrap();
        }
        // Connexion encore ouverte (navigateur lancé) : les données sont dans le -wal.
        assert!(dir.join("History-wal").is_file());
        let tmp = dir.join("tmp");
        let mut v = read_history(&history, &tmp, 90, Browser::Chrome("Default".into())).unwrap();
        v.sort_by(|a, b| a.url.cmp(&b.url));
        assert_eq!(v.iter().map(|x| (x.url.as_str(), x.count)).collect::<Vec<_>>(), vec![("https://autre.fr/", 1), ("https://exemple.fr/a", 2)]);
        assert_eq!(v[1].title, "Exemple");
        // Copie supprimée, original toujours lisible.
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM visits", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 4);
        drop(conn);
        // Fichier qui n'est pas une base : erreur, pas de panique.
        std::fs::write(dir.join("Faux"), "pas une base").unwrap();
        assert!(read_history(&dir.join("Faux"), &tmp, 90, Browser::Edge).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn heure_chrome() {
        assert_eq!(chrome_time(0, 0), 11_644_473_600_000_000);
        assert_eq!(chrome_time(1_000, 0) - chrome_time(1_000, 90), 90 * 86_400_000_000);
        let now = chrome_time_days_ago(0);
        // Après 2020 (1er janvier 2020 ≈ 13 222 368 000 s depuis 1601).
        assert!(now > 13_222_368_000_000_000);
    }
}

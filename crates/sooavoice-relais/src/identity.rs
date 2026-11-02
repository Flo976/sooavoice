//! Identité annoncée au PC fixe : nom d'hôte, nom d'écran Synergy, identifiant Synergy.
//!
//! Le nom d'écran vient de `screen` dans relais.json (ou `appairer --ecran`) ; sinon il est cherché
//! dans la configuration de Synergy de cet utilisateur (clé « screenName » d'un fichier .conf / .ini,
//! ou « myId » d'un local.json dont les 8 derniers caractères terminent le nom d'écran chez
//! Synergy 3). Le PC fixe recoupe avec sa propre synergy.conf.

use std::path::{Path, PathBuf};

use sooavoice_proto::PeerInfo;

use crate::store::Config;

pub fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

pub fn peer_info(cfg: &Config) -> PeerInfo {
    let (found_screen, sid) = synergy_identity();
    PeerInfo {
        screen: if cfg.screen.trim().is_empty() { found_screen.unwrap_or_default() } else { cfg.screen.trim().to_string() },
        host: hostname(),
        sid: sid.unwrap_or_default(),
        port: cfg.port,
        os: "linux".into(),
    }
}

fn candidates() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| home.as_ref().map(|h| h.join(".config")));
    if let Some(x) = xdg {
        for d in ["Synergy", "synergy", "Symless", "symless", "Deskflow", "deskflow"] {
            dirs.push(x.join(d));
        }
    }
    if let Some(h) = &home {
        dirs.push(h.join(".synergy"));
        dirs.push(h.join(".local/share/Synergy"));
    }
    dirs.push(PathBuf::from("/etc/Synergy"));
    dirs.push(PathBuf::from("/etc/synergy"));
    let mut files = Vec::new();
    for d in dirs {
        collect(&d, 0, &mut files);
    }
    files
}

fn collect(d: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() && depth < 2 {
            collect(&p, depth + 1, out);
        } else if p.extension().is_some_and(|x| x == "json" || x == "conf" || x == "ini" || x == "cfg") {
            if e.metadata().is_ok_and(|m| m.len() < 512 * 1024) {
                out.push(p);
            }
        }
    }
}

/// (nom d'écran, 8 derniers caractères de myId) trouvés dans les fichiers de Synergy.
pub fn synergy_identity() -> (Option<String>, Option<String>) {
    let mut screen = None;
    let mut sid = None;
    for f in candidates() {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        if screen.is_none() {
            screen = screen_name_in(&text);
        }
        if sid.is_none() {
            sid = my_id_in(&text).map(|id| id[id.len() - 8..].to_string());
        }
    }
    (screen, sid)
}

/// `screenName=ubuntu-2823a28e` (ini Qt) ou `"screenName": "…"` (JSON).
pub fn screen_name_in(text: &str) -> Option<String> {
    for line in text.lines() {
        let t = line.trim();
        let lower = t.to_ascii_lowercase();
        for key in ["screenname", "screen_name", "\"screenname\"", "\"screen_name\""] {
            if let Some(rest) = lower.strip_prefix(key) {
                let rest_orig = &t[t.len() - rest.len()..];
                let v = rest_orig.trim_start().trim_start_matches(['=', ':']).trim();
                let v = v.trim_end_matches(',').trim().trim_matches('"').trim();
                if !v.is_empty() && v.len() <= 64 && !v.contains(char::is_whitespace) {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

/// Champ myId d'un JSON (au moins 8 caractères).
pub fn my_id_in(text: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let id = v.get("myId")?.as_str()?;
    (id.len() >= 8 && id.is_ascii()).then(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lecture_de_la_configuration_synergy() {
        assert_eq!(screen_name_in("[General]\nscreenName=ubuntu-2823a28e\nport=24800\n").as_deref(), Some("ubuntu-2823a28e"));
        assert_eq!(screen_name_in("{\n  \"screenName\": \"ubuntu-2823a28e\",\n}").as_deref(), Some("ubuntu-2823a28e"));
        assert_eq!(screen_name_in("autre=1\n"), None);
        assert_eq!(my_id_in(r#"{"version":6,"myId":"abcdef0123456789aa2823a28e"}"#).as_deref(), Some("abcdef0123456789aa2823a28e"));
        assert_eq!(my_id_in("pas du json"), None);
    }
}

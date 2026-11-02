//! Configuration et secrets : ~/.config/sooavoice-relais/relais.json, dossier 0700, fichier 0600.
//! (`SOOAVOICE_RELAIS_DIR` remplace le dossier : essais.)

use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pairing {
    /// Secret en hexadécimal (128 bits).
    pub hex: String,
    #[serde(default)]
    pub paired_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub secrets: Vec<Pairing>,
    /// Nom d'écran Synergy annoncé au PC fixe (vide = deviné).
    pub screen: String,
    pub port: u16,
    /// Adresses d'écoute imposées (vide = adresse du réseau local, choisie automatiquement).
    pub bind: Vec<String>,
    /// Taper aussi dans les terminaux (sinon : presse-papiers + notification).
    pub allow_terminals: bool,
    /// Taper aussi dans une fenêtre de bureau à distance (NoMachine, Remmina…).
    pub allow_remote_desktop: bool,
    /// "type" (frappe xdotool) ou "clipboard" (presse-papiers + Ctrl+V).
    pub mode: String,
    /// Délai entre deux caractères pour xdotool (ms ; 8 au moins, imposé).
    pub type_delay_ms: u32,
    /// Collage d'une phrase (caractère hors disposition, phrase longue) : délai avant de remettre
    /// l'ancien contenu du presse-papiers, le temps que l'application ait lu la phrase (ms).
    pub paste_restore_delay_ms: u32,
    /// Au-delà de ce nombre de caractères, collage plutôt que frappe (0 = jamais).
    pub paste_threshold_chars: u32,
    /// Notifications de bureau (notify-send).
    pub notifications: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            secrets: Vec::new(),
            screen: String::new(),
            port: sooavoice_proto::DEFAULT_PORT,
            bind: Vec::new(),
            allow_terminals: false,
            allow_remote_desktop: false,
            mode: "type".into(),
            type_delay_ms: 8,
            paste_restore_delay_ms: 500,
            paste_threshold_chars: 400,
            notifications: true,
        }
    }
}

pub fn config_dir() -> Result<PathBuf, String> {
    if let Some(d) = std::env::var_os("SOOAVOICE_RELAIS_DIR").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(d));
    }
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(x).join("sooavoice-relais"));
    }
    let home = std::env::var_os("HOME").ok_or("HOME non défini")?;
    Ok(PathBuf::from(home).join(".config").join("sooavoice-relais"))
}

pub fn config_path() -> Result<PathBuf, String> {
    Ok(config_dir()?.join("relais.json"))
}

pub fn load() -> Result<Config, String> {
    let p = config_path()?;
    match std::fs::read(&p) {
        Ok(b) => {
            // Droits trop larges (copie manuelle) : resserrés.
            if let Ok(m) = std::fs::metadata(&p) {
                if m.permissions().mode() & 0o077 != 0 {
                    let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
                }
            }
            serde_json::from_slice(&b).map_err(|e| format!("{} illisible : {e}", p.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(format!("{} : {e}", p.display())),
    }
}

/// Écriture atomique, fichier créé directement en 0600 (jamais lisible par d'autres, même un instant).
pub fn save(cfg: &Config) -> Result<(), String> {
    let dir = config_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{} : {e}", dir.display()))?;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    let p = dir.join("relais.json");
    let tmp = dir.join("relais.json.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("{} : {e}", tmp.display()))?;
    let body = serde_json::to_vec_pretty(cfg).map_err(|e| e.to_string())?;
    f.write_all(&body).and_then(|_| f.sync_all()).map_err(|e| format!("{} : {e}", tmp.display()))?;
    std::fs::rename(&tmp, &p).map_err(|e| format!("{} : {e}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enregistrement_en_0600() {
        let d = std::env::temp_dir().join(format!("sooavoice-relais-test-{}", std::process::id()));
        std::env::set_var("SOOAVOICE_RELAIS_DIR", &d);
        let mut c = load().unwrap();
        assert_eq!(c, Config::default());
        c.secrets.push(Pairing { hex: "00".repeat(16), paired_at: "x".into() });
        save(&c).unwrap();
        let m = std::fs::metadata(d.join("relais.json")).unwrap().permissions().mode();
        assert_eq!(m & 0o777, 0o600);
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(load().unwrap(), c);
        // Champs absents : valeurs par défaut.
        std::fs::write(d.join("relais.json"), r#"{"screen":"ubuntu-2823a28e"}"#).unwrap();
        let c2 = load().unwrap();
        assert_eq!(c2.screen, "ubuntu-2823a28e");
        assert_eq!(c2.port, 47310);
        assert!(!c2.allow_terminals);
        std::fs::remove_dir_all(d).ok();
    }
}

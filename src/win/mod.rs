//! Intégration au système : fenêtre au premier plan, injection de texte (SendInput Unicode),
//! presse-papiers (sauvegarde / restauration), capture de la sélection, raccourcis globaux,
//! démarrage avec Windows et instance unique.
//!
//! Le code Windows est à la racine du dossier, celui de Linux et du Mac dans `linux/` et `mac/`, avec les
//! mêmes signatures ; `commun` ne dépend d'aucun système. Le reste de l'appli ne voit que `crate::types`.

#![allow(dead_code)] // API publique consommée par app.rs (intégrateur), pas encore branchée

pub mod commun;
pub mod hotkeys;
/// Propre au pilote.
#[cfg(windows)]
pub mod souris;

#[cfg(windows)]
pub mod admin;
#[cfg(target_os = "linux")]
#[path = "linux/admin.rs"]
pub mod admin;
#[cfg(target_os = "macos")]
#[path = "mac/admin.rs"]
pub mod admin;

#[cfg(windows)]
pub mod autostart;
#[cfg(target_os = "linux")]
#[path = "linux/autostart.rs"]
pub mod autostart;
#[cfg(target_os = "macos")]
#[path = "mac/autostart.rs"]
pub mod autostart;

#[cfg(windows)]
pub mod clipboard;
#[cfg(target_os = "linux")]
#[path = "linux/clipboard.rs"]
pub mod clipboard;
#[cfg(target_os = "macos")]
#[path = "mac/clipboard.rs"]
pub mod clipboard;

#[cfg(windows)]
pub mod foreground;
#[cfg(target_os = "linux")]
#[path = "linux/foreground.rs"]
pub mod foreground;
#[cfg(target_os = "macos")]
#[path = "mac/foreground.rs"]
pub mod foreground;

#[cfg(windows)]
pub mod inject;
#[cfg(target_os = "linux")]
#[path = "linux/inject.rs"]
pub mod inject;
#[cfg(target_os = "macos")]
#[path = "mac/inject.rs"]
pub mod inject;

#[cfg(windows)]
pub mod instance;
#[cfg(target_os = "linux")]
#[path = "linux/instance.rs"]
pub mod instance;
#[cfg(target_os = "macos")]
#[path = "mac/instance.rs"]
pub mod instance;

#[cfg(windows)]
pub mod orthographe;
#[cfg(target_os = "linux")]
#[path = "linux/orthographe.rs"]
pub mod orthographe;
#[cfg(target_os = "macos")]
#[path = "mac/orthographe.rs"]
pub mod orthographe;

#[cfg(windows)]
pub mod ptt;
#[cfg(target_os = "linux")]
#[path = "linux/ptt.rs"]
pub mod ptt;
#[cfg(target_os = "macos")]
#[path = "mac/ptt.rs"]
pub mod ptt;

#[cfg(windows)]
pub mod selection;
#[cfg(target_os = "linux")]
#[path = "linux/selection.rs"]
pub mod selection;
#[cfg(target_os = "macos")]
#[path = "mac/selection.rs"]
pub mod selection;

#[cfg(windows)]
pub mod session;
#[cfg(target_os = "linux")]
#[path = "linux/session.rs"]
pub mod session;
#[cfg(target_os = "macos")]
#[path = "mac/session.rs"]
pub mod session;

#[cfg(windows)]
pub mod synergy;
#[cfg(target_os = "linux")]
#[path = "linux/synergy.rs"]
pub mod synergy;
#[cfg(target_os = "macos")]
#[path = "mac/synergy.rs"]
pub mod synergy;

#[cfg(windows)]
pub mod userinput;
#[cfg(target_os = "linux")]
#[path = "linux/userinput.rs"]
pub mod userinput;
#[cfg(target_os = "macos")]
#[path = "mac/userinput.rs"]
pub mod userinput;

pub use commun::{Capacites, effacement_permis};

/// Alias : le découpage de la commande initiale appelait ce module `single_instance`.
#[allow(unused_imports)]
pub use instance as single_instance;

/// Ce que ce système permet.
#[cfg(windows)]
pub fn capacites() -> Capacites {
    Capacites { fenetre_lisible: true, saisies_suivies: true, raccourcis_globaux: true, champ_lisible: true, icone_notification: true }
}

#[cfg(target_os = "linux")]
#[path = "linux/capacites.rs"]
mod systeme;
#[cfg(target_os = "macos")]
#[path = "mac/capacites.rs"]
mod systeme;
#[cfg(not(windows))]
pub use systeme::capacites;

/// Chaîne UTF-16 terminée par un zéro, pour les API `...W`.
#[cfg(windows)]
pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Vrai si le processus tourne en session 0 (services, ou lancé depuis WSL) : pas de bureau
/// interactif, donc ni raccourcis globaux, ni fenêtre au premier plan, ni frappe simulée, et un
/// presse-papiers distinct de celui de l'utilisateur.
#[cfg(windows)]
pub fn in_service_session() -> bool {
    let mut session = 0u32;
    // SAFETY : écrit un u32 local.
    let ok = unsafe {
        windows::Win32::System::RemoteDesktop::ProcessIdToSessionId(std::process::id(), &mut session)
    };
    ok.is_ok() && session == 0
}

/// La session 0 n'existe que sous Windows.
#[cfg(not(windows))]
pub fn in_service_session() -> bool {
    false
}

/// Chemin à passer à whisper.cpp (fopen / ifstream, page de code ANSI sous MSVC) : tel quel s'il
/// est en ASCII, sinon son nom court 8.3 (GetShortPathNameW). Erreur si aucun des deux n'est en
/// ASCII (noms courts désactivés sur le volume et dossier avec accents).
#[cfg(windows)]
pub fn ansi_safe_path(path: &std::path::Path) -> anyhow::Result<String> {
    let s = path.to_str().ok_or_else(|| anyhow::anyhow!("chemin non Unicode : {}", path.display()))?;
    if s.is_ascii() {
        return Ok(s.to_string());
    }
    let w = wide(s);
    let mut buf = vec![0u16; 1024];
    // SAFETY : chaîne terminée par zéro ; tampon de taille connue.
    let n = unsafe {
        windows::Win32::Storage::FileSystem::GetShortPathNameW(
            windows::core::PCWSTR(w.as_ptr()),
            Some(&mut buf),
        )
    } as usize;
    if n > 0 && n < buf.len() {
        let short = String::from_utf16_lossy(&buf[..n]);
        if short.is_ascii() {
            return Ok(short);
        }
    }
    anyhow::bail!(
        "chemin avec caractères accentués non pris en charge par whisper.cpp et sans nom court : {s} \
         (déplacer les modèles dans un dossier sans accent)"
    )
}

/// Chemin à passer à whisper.cpp : ailleurs que sous Windows, `fopen` prend l'UTF-8 tel quel.
#[cfg(not(windows))]
pub fn ansi_safe_path(path: &std::path::Path) -> anyhow::Result<String> {
    path.to_str().map(str::to_string).ok_or_else(|| anyhow::anyhow!("chemin non Unicode : {}", path.display()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn chemin_ascii_inchange() {
        let p = std::path::Path::new(r"C:\Users\Florent Didelot\AppData\Local\Sooavoice\models\x.bin");
        assert_eq!(super::ansi_safe_path(p).unwrap(), p.to_str().unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn wide_termine_par_zero() {
        assert_eq!(super::wide("é"), vec![0x00E9, 0]);
    }
}

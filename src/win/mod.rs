//! Intégration Windows : fenêtre au premier plan, injection de texte (SendInput Unicode),
//! presse-papiers (sauvegarde / restauration), capture de la sélection, raccourcis globaux,
//! démarrage avec Windows et instance unique.
//!
//! Tout ce qui touche à l'API Win32 est ici ; le reste de l'appli ne voit que `crate::types`.

#![allow(dead_code)] // API publique consommée par app.rs (intégrateur), pas encore branchée

pub mod autostart;
pub mod clipboard;
pub mod admin;
pub mod foreground;
pub mod hotkeys;
pub mod inject;
pub mod instance;
pub mod orthographe;
pub mod selection;
pub mod ptt;
pub mod session;
pub mod souris;
pub mod synergy;
pub mod userinput;

/// Alias : le découpage de la commande initiale appelait ce module `single_instance`.
#[allow(unused_imports)]
pub use instance as single_instance;

/// Chaîne UTF-16 terminée par un zéro, pour les API `...W`.
pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Vrai si le processus tourne en session 0 (services, ou lancé depuis WSL) : pas de bureau
/// interactif, donc ni raccourcis globaux, ni fenêtre au premier plan, ni frappe simulée, et un
/// presse-papiers distinct de celui de l'utilisateur.
pub fn in_service_session() -> bool {
    let mut session = 0u32;
    // SAFETY : écrit un u32 local.
    let ok = unsafe {
        windows::Win32::System::RemoteDesktop::ProcessIdToSessionId(std::process::id(), &mut session)
    };
    ok.is_ok() && session == 0
}

/// Chemin à passer à whisper.cpp (fopen / ifstream, page de code ANSI sous MSVC) : tel quel s'il
/// est en ASCII, sinon son nom court 8.3 (GetShortPathNameW). Erreur si aucun des deux n'est en
/// ASCII (noms courts désactivés sur le volume et dossier avec accents).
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

#[cfg(test)]
mod tests {
    #[test]
    fn chemin_ascii_inchange() {
        let p = std::path::Path::new(r"C:\Users\Florent Didelot\AppData\Local\Sooavoice\models\x.bin");
        assert_eq!(super::ansi_safe_path(p).unwrap(), p.to_str().unwrap());
    }

    #[test]
    fn wide_termine_par_zero() {
        assert_eq!(super::wide("é"), vec![0x00E9, 0]);
    }
}

//! Intégration Windows : fenêtre au premier plan, injection de texte (SendInput Unicode),
//! presse-papiers (sauvegarde / restauration), capture de la sélection, raccourcis globaux,
//! démarrage avec Windows et instance unique.
//!
//! Tout ce qui touche à l'API Win32 est ici ; le reste de l'appli ne voit que `crate::types`.

#![allow(dead_code)] // API publique consommée par app.rs (intégrateur), pas encore branchée

pub mod autostart;
pub mod clipboard;
pub mod foreground;
pub mod hotkeys;
pub mod inject;
pub mod instance;
pub mod selection;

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

#[cfg(test)]
mod tests {
    #[test]
    fn wide_termine_par_zero() {
        assert_eq!(super::wide("é"), vec![0x00E9, 0]);
    }
}

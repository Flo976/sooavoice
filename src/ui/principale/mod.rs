//! Grande fenêtre « Sooavoice » : une page embarquée dans l'exécutable, affichée par WebView2.
//!
//! - `fenetre` : la fenêtre Win32 (classe `SooavoiceMain`) ; `webview` : le navigateur, la page
//!   servie en mémoire, ses verrous ; `pont` : les messages, validés ; `etat` : ce qui est affiché ;
//!   `donnees` : les listes, envoyées à part.
//! - La page demande une valeur, l'App l'applique et répond par l'état réel. Les rappels du
//!   navigateur ne touchent jamais l'App : ils envoient un [`Evenement`].
//! - La même page sert à la petite fenêtre de fin de réunion ([`Genre::Fin`]).
//! - Fermer détruit la fenêtre et le navigateur (rien ne reste en mémoire).
//! - Sans WebView2, l'App le dit et ses dialogues habituels sont sous « Réglages » dans le menu de l'icône.

pub mod donnees;
pub mod etat;
mod fenetre;
pub mod pont;
pub mod resume;
mod webview;

pub use fenetre::{CLASSE, Fenetre, Genre, Place, prevenir_du_theme};
pub use webview::version_installee;

/// Ce que la fenêtre envoie à l'App.
#[derive(Debug, Clone, PartialEq)]
pub enum Evenement {
    /// La page est chargée et attend l'état.
    Prete,
    Demande { id: u64, quoi: pont::Demande },
    /// La page montre une autre rubrique.
    Vue(pont::Vue),
    /// Réponse d'un travail fait sur un autre fil (copie, lecture d'un compte rendu).
    Reponse { id: u64, ok: bool, texte: String },
    /// Liste lue sur un autre fil, prête pour la page (`pont::donnees`).
    Donnees(String),
    /// Réunions où il reste des mots à vérifier, relues sur un autre fil.
    Restes(Vec<crate::meeting::mots::Reste>),
    /// Remplacement contrôlé sur un autre fil : ce qui le rend risqué, s'il l'est. Sans `id`, il vient
    /// du dialogue « Remplacements ».
    Controle { id: Option<u64>, mot: Option<String>, regle: crate::types::Replacement, risque: Option<String> },
    /// Dossier choisi pour les réunions (None : annulé).
    DossierChoisi { id: u64, dossier: Option<std::path::PathBuf> },
    /// Windows a pu changer de thème.
    ThemeWindows,
    /// L'utilisateur ferme la fenêtre.
    Fermee,
    /// Le navigateur n'a pas pu s'ouvrir, ou s'est arrêté.
    Panne(String),
}

/// Fenêtre de Windows « Sélectionner un dossier ». Bloque son fil, qui ne doit pas être celui de
/// l'App. None : annulé, ou impossible.
pub fn choisir_dossier(proprietaire: isize, depart: &std::path::Path) -> Option<std::path::PathBuf> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::*;
    use windows::core::HSTRING;
    // SAFETY : objets COM créés, utilisés et relâchés sur ce fil.
    let r = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let r = (|| -> windows::core::Result<std::path::PathBuf> {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            d.SetOptions(d.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
            d.SetTitle(&HSTRING::from("Dossier des réunions"))?;
            if let Ok(i) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(depart), None) {
                let _ = d.SetFolder(&i);
            }
            d.Show(Some(HWND(proprietaire as *mut _)))?;
            let nom = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let chemin = nom.to_string();
            CoTaskMemFree(Some(nom.0 as *const _));
            Ok(chemin?.into())
        })();
        CoUninitialize();
        r
    };
    r.ok()
}

#[cfg(test)]
mod essais;

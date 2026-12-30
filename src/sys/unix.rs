//! Services communs à Linux et macOS. Ce qui rend « pas encore porté » attend le lot S.

pub mod fichiers {
    use anyhow::{Context, Result};
    use sha2::{Digest, Sha256};
    use std::io::Read;
    use std::path::Path;

    /// Fichier resté dans un service de stockage en ligne : pas reconnu ici.
    pub fn en_ligne(_: &std::fs::Metadata) -> bool {
        false
    }

    pub fn sha256(path: &Path) -> Result<[u8; 32]> {
        let mut f = std::fs::File::open(path).with_context(|| format!("ouverture de {}", path.display()))?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf).with_context(|| format!("lecture de {}", path.display()))?;
            if n == 0 {
                return Ok(h.finalize().into());
            }
            h.update(&buf[..n]);
        }
    }
}

pub mod secret {
    use super::super::{pas_encore, secret::Usage};
    use anyhow::{Result, bail};

    // Jamais de repli en clair : sans trousseau, rien n'est gardé.
    pub fn proteger(_: Usage, _: &[u8]) -> Result<Vec<u8>> {
        bail!(pas_encore("trousseau"))
    }

    pub fn ouvrir(_: Usage, _: &[u8]) -> Result<Vec<u8>> {
        bail!(pas_encore("trousseau"))
    }
}

pub mod processus {
    use super::super::pas_encore;
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    /// Vrai si un processus de ce PID existe encore, même à un autre utilisateur.
    pub fn vivant(pid: u32) -> bool {
        let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
        // SAFETY : signal 0, rien n'est envoyé. PID 0 (notre groupe) exclu.
        pid > 0 && (unsafe { libc::kill(pid, 0) } == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
    }

    /// Sans objet : un processus lancé ici n'ouvre pas de console.
    pub fn sans_fenetre(cmd: &mut Command) -> &mut Command {
        cmd
    }

    /// Dans son propre groupe : les signaux du terminal ne l'atteignent pas.
    pub fn detache(cmd: &mut Command) -> &mut Command {
        cmd.process_group(0)
    }

    pub fn nom_exe(base: &str) -> String {
        base.into()
    }

    /// Charge une bibliothèque (nom ou chemin complet), pour la durée du processus.
    pub fn charger_bibliotheque(nom: &str) -> io::Result<()> {
        // Un nom vide désignerait ce programme lui-même, toujours chargé.
        if nom.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "nom de bibliothèque vide"));
        }
        let c = std::ffi::CString::new(nom)?;
        // SAFETY : nom terminé par zéro ; la bibliothèque n'est jamais déchargée. `dlerror` rend le
        // message de ce fil, copié aussitôt.
        unsafe {
            if !libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL).is_null() {
                return Ok(());
            }
            let e = libc::dlerror();
            Err(io::Error::other(if e.is_null() {
                format!("{nom} : chargement impossible")
            } else {
                std::ffi::CStr::from_ptr(e).to_string_lossy().into_owned()
            }))
        }
    }

    pub fn bibliotheque_chargeable(nom: &str) -> bool {
        charger_bibliotheque(nom).is_ok()
    }

    /// Premier argument d'une copie de ce programme lancée en gardien : elle arrête les processus enfants
    /// quand l'application disparaît.
    pub const GARDIEN: &str = "gardien";

    /// Tout le travail du gardien. Rend son code de sortie.
    pub fn gardien(_args: &[String]) -> i32 {
        eprintln!("{}", pas_encore("arrêt des processus enfants"));
        1
    }

    /// Processus arrêtés avec l'application.
    pub struct LienEnfants(());

    impl LienEnfants {
        pub fn new() -> io::Result<Self> {
            Err(io::Error::other(pas_encore("arrêt des processus enfants")))
        }

        pub fn assign(&self, _: &Child) -> io::Result<()> {
            Err(io::Error::other(pas_encore("arrêt des processus enfants")))
        }

        #[cfg(test)]
        pub fn contient(&self, _: &Child) -> bool {
            false
        }

        #[allow(dead_code)] // employé par le pilote, absent ici
        pub fn terminate(&self) -> bool {
            false
        }
    }
}

pub mod son {
    use super::super::pas_encore;

    pub fn jouer_wav(_: Vec<u8>) -> anyhow::Result<()> {
        anyhow::bail!(pas_encore("écoute"))
    }

    pub fn arreter() {}
}

pub mod bureau {
    use super::super::pas_encore;
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    pub fn ouvrir(_: &OsStr) -> std::io::Result<()> {
        Err(std::io::Error::other(pas_encore("ouverture d'un dossier ou d'une page")))
    }

    pub fn erreur_fatale(message: &str) {
        eprintln!("{message}");
    }

    /// Question impossible à afficher : refus.
    pub fn confirmer(texte: &str) -> bool {
        tracing::warn!("{} ({texte})", pas_encore("question"));
        false
    }

    pub fn choisir_dossier(_proprietaire: isize, _depart: &Path) -> Option<PathBuf> {
        tracing::warn!("{}", pas_encore("choix d'un dossier"));
        None
    }

    pub fn delai_double_clic() -> Duration {
        Duration::from_millis(500)
    }

    pub fn prefere_sombre() -> bool {
        false
    }

    /// Sans objet : la console est celle du terminal.
    pub fn preparer_console(_interactive: bool) -> bool {
        false
    }

    pub fn identite_application() {}

    /// Nom de cette machine sur le réseau.
    pub fn nom_machine() -> Option<String> {
        let mut t = [0u8; 256];
        // SAFETY : tampon local, longueur exacte ; son dernier octet reste nul.
        if unsafe { libc::gethostname(t.as_mut_ptr().cast(), t.len() - 1) } != 0 {
            return None;
        }
        let nom = t.split(|o| *o == 0).next().and_then(|n| std::str::from_utf8(n).ok())?;
        (!nom.is_empty()).then(|| nom.to_string())
    }

    pub fn preparer_fil_principal() -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::processus::{bibliotheque_chargeable, charger_bibliotheque};

    #[test]
    fn bibliotheque_vraiment_chargee() {
        let presente = if cfg!(target_os = "macos") { "/usr/lib/libSystem.B.dylib" } else { "libc.so.6" };
        charger_bibliotheque(presente).unwrap();
        for absente in ["", "libsooavoice-absente.so", "/nulle/part/libc.so.6", "libc.so.6\0"] {
            assert!(!bibliotheque_chargeable(absente), "{absente:?}");
        }
        assert!(charger_bibliotheque("libsooavoice-absente.so").unwrap_err().to_string().contains("libsooavoice-absente"));
        // Un fichier présent, mais qui n'est pas une bibliothèque.
        let f = std::env::temp_dir().join(format!("sooavoice-fausse-{}.so", std::process::id()));
        std::fs::write(&f, "texte").unwrap();
        let r = bibliotheque_chargeable(f.to_str().unwrap());
        std::fs::remove_file(&f).unwrap();
        assert!(!r);
    }
}

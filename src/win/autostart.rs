//! Démarrage avec Windows : valeur `Sooavoice` sous `HKCU\…\CurrentVersion\Run`.
//!
//! « Activé » = valeur présente ET non désactivée dans `…\Explorer\StartupApproved\Run`
//! (c'est là que le Gestionnaire des tâches note une désactivation, sans toucher à `Run`).

use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result};
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const VALUE_NAME: &str = "Sooavoice";

/// Emplacements dans le registre (paramétrables pour les tests).
struct Keys<'a> {
    run: &'a str,
    approved: &'a str,
    name: &'a str,
}

const REAL: Keys<'static> = Keys { run: RUN_KEY, approved: APPROVED_KEY, name: VALUE_NAME };

pub fn is_enabled() -> Result<bool> {
    is_enabled_at(&REAL)
}

/// Écrit/supprime HKCU\…\Run\Sooavoice = "\"<exe>\" --autostart".
pub fn set_enabled(on: bool) -> Result<()> {
    let exe = std::env::current_exe().context("chemin de l'exécutable")?;
    set_enabled_at(&REAL, &run_command(&exe), on)
}

/// Commande actuellement inscrite (pour détecter un exécutable déplacé), `None` si absente.
pub fn registered_command() -> Result<Option<String>> {
    read_command(&REAL)
}

/// Exécutable d'une commande `"C:\…\sooavoice.exe" --autostart` (guillemets facultatifs).
pub(crate) fn command_exe(cmd: &str) -> Option<std::path::PathBuf> {
    let c = cmd.trim();
    let exe = if let Some(rest) = c.strip_prefix('"') {
        rest.split('"').next()?
    } else {
        c.split_whitespace().next()?
    };
    (!exe.is_empty()).then(|| std::path::PathBuf::from(exe))
}

/// Que faire de la clé Run au lancement, l'option étant active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunKeyCheck {
    /// Elle désigne l'exe en cours : rien à faire.
    Current,
    /// Elle désigne un autre exe qui existe (installation de référence) : on n'y touche pas.
    OtherExisting(std::path::PathBuf),
    /// Elle désigne un exe disparu (déplacé, `cargo clean`) : on la réécrit avec l'exe en cours.
    Missing(std::path::PathBuf),
}

/// Décision pure (testée) à partir de la commande inscrite et de l'exe courant.
pub(crate) fn check_run_command(registered: &str, current: &Path, exists: impl Fn(&Path) -> bool) -> RunKeyCheck {
    match command_exe(registered) {
        Some(p) if p.as_os_str().eq_ignore_ascii_case(current.as_os_str()) => RunKeyCheck::Current,
        Some(p) if exists(&p) => RunKeyCheck::OtherExisting(p),
        Some(p) => RunKeyCheck::Missing(p),
        None => RunKeyCheck::Missing(std::path::PathBuf::new()),
    }
}

/// Vérifie la clé Run au lancement : ne la réécrit QUE si l'exe inscrit n'existe plus.
/// Renvoie la décision prise (pour le journal).
pub fn refresh_if_missing() -> Result<Option<RunKeyCheck>> {
    let Some(cmd) = registered_command()? else {
        return Ok(None);
    };
    let exe = std::env::current_exe().context("chemin de l'exécutable")?;
    let check = check_run_command(&cmd, &exe, |p| p.is_file());
    if matches!(check, RunKeyCheck::Missing(_)) {
        set_enabled(true)?;
    }
    Ok(Some(check))
}

/// Commande inscrite dans `Run`.
pub(crate) fn run_command(exe: &Path) -> String {
    format!("\"{}\" --autostart", exe.display())
}

/// Lecture de la valeur binaire de StartupApproved : 1er octet pair (02, 06) = autorisé,
/// impair (03, 07) = désactivé par l'utilisateur. Absente = autorisé.
pub(crate) fn startup_approved_allows(bytes: Option<&[u8]>) -> bool {
    match bytes.and_then(|b| b.first()) {
        Some(b) => b & 1 == 0,
        None => true,
    }
}

fn hkcu() -> RegKey {
    RegKey::predef(HKEY_CURRENT_USER)
}

fn read_command(k: &Keys) -> Result<Option<String>> {
    let run = match hkcu().open_subkey_with_flags(k.run, KEY_READ) {
        Ok(r) => r,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).context("ouverture de la clé Run"),
    };
    match run.get_value::<String, _>(k.name) {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).context("lecture de la valeur Run"),
    }
}

fn approved_bytes(k: &Keys) -> Option<Vec<u8>> {
    let key = hkcu().open_subkey_with_flags(k.approved, KEY_READ).ok()?;
    key.get_raw_value(k.name).ok().map(|v| v.bytes.into_owned())
}

fn is_enabled_at(k: &Keys) -> Result<bool> {
    if read_command(k)?.is_none() {
        return Ok(false);
    }
    Ok(startup_approved_allows(approved_bytes(k).as_deref()))
}

fn set_enabled_at(k: &Keys, command: &str, on: bool) -> Result<()> {
    if on {
        let (run, _) = hkcu().create_subkey(k.run).context("création de la clé Run")?;
        run.set_value(k.name, &command.to_string()).context("écriture de la valeur Run")?;
        // Désactivé auparavant depuis le Gestionnaire des tâches : on lève ce blocage,
        // puisque l'utilisateur vient de demander explicitement le démarrage automatique.
        if !startup_approved_allows(approved_bytes(k).as_deref()) {
            if let Ok(a) = hkcu().open_subkey_with_flags(k.approved, KEY_SET_VALUE) {
                let _ = a.delete_value(k.name);
            }
        }
    } else {
        match hkcu().open_subkey_with_flags(k.run, KEY_SET_VALUE) {
            Ok(run) => match run.delete_value(k.name) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e).context("suppression de la valeur Run"),
            },
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("ouverture de la clé Run"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_de_la_commande() {
        assert_eq!(
            command_exe(r#""C:\Program Files\Sooavoice\sooavoice.exe" --autostart"#),
            Some(std::path::PathBuf::from(r"C:\Program Files\Sooavoice\sooavoice.exe"))
        );
        assert_eq!(command_exe(r"C:\x\s.exe --autostart"), Some(std::path::PathBuf::from(r"C:\x\s.exe")));
        assert_eq!(command_exe("  "), None);
        let cur = Path::new(r"C:\a\sooavoice.exe");
        assert_eq!(check_run_command(r#""C:\A\SOOAVOICE.EXE" --autostart"#, cur, |_| true), RunKeyCheck::Current);
        assert_eq!(
            check_run_command(r#""C:\b\sooavoice.exe" --autostart"#, cur, |_| true),
            RunKeyCheck::OtherExisting(r"C:\b\sooavoice.exe".into())
        );
        assert_eq!(
            check_run_command(r#""C:\b\sooavoice.exe" --autostart"#, cur, |_| false),
            RunKeyCheck::Missing(r"C:\b\sooavoice.exe".into())
        );
    }
    use winreg::RegValue;
    use winreg::enums::RegType;

    #[test]
    fn commande() {
        assert_eq!(
            run_command(Path::new(r"C:\Users\Florent Didelot\dev\sooavoice\target\release\sooavoice.exe")),
            r#""C:\Users\Florent Didelot\dev\sooavoice\target\release\sooavoice.exe" --autostart"#
        );
    }

    #[test]
    fn startup_approved() {
        assert!(startup_approved_allows(None));
        assert!(startup_approved_allows(Some(&[])));
        assert!(startup_approved_allows(Some(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])));
        assert!(startup_approved_allows(Some(&[6, 0])));
        assert!(!startup_approved_allows(Some(&[3, 0, 0, 0, 0x10, 0x20])));
        assert!(!startup_approved_allows(Some(&[7])));
    }

    /// Clés de test sous HKCU\Software\Sooavoice-tests\<pid>, supprimées à la fin :
    /// la vraie clé Run n'est jamais touchée par les tests.
    #[test]
    fn cycle_dans_une_cle_de_test() {
        let base = format!(r"Software\Sooavoice-tests\{}", std::process::id());
        let run = format!(r"{base}\Run");
        let approved = format!(r"{base}\Approved");
        let k = Keys { run: &run, approved: &approved, name: "Sooavoice" };

        let r = (|| -> Result<()> {
            assert!(!is_enabled_at(&k)?);
            set_enabled_at(&k, r#""C:\x\sooavoice.exe" --autostart"#, true)?;
            assert!(is_enabled_at(&k)?);
            assert_eq!(read_command(&k)?.as_deref(), Some(r#""C:\x\sooavoice.exe" --autostart"#));

            // Désactivation par le Gestionnaire des tâches.
            let (a, _) = hkcu().create_subkey(&approved)?;
            a.set_raw_value("Sooavoice", &RegValue { bytes: vec![3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8].into(), vtype: RegType::REG_BINARY })?;
            assert!(!is_enabled_at(&k)?);
            // Réactivation explicite : le blocage est levé.
            set_enabled_at(&k, r#""C:\x\sooavoice.exe" --autostart"#, true)?;
            assert!(is_enabled_at(&k)?);

            set_enabled_at(&k, "", false)?;
            assert!(!is_enabled_at(&k)?);
            set_enabled_at(&k, "", false)?; // idempotent
            Ok(())
        })();
        let _ = hkcu().delete_subkey_all(&base);
        if let Ok(parent) = hkcu().open_subkey_with_flags(r"Software\Sooavoice-tests", KEY_READ) {
            if parent.enum_keys().next().is_none() {
                drop(parent);
                let _ = hkcu().delete_subkey(r"Software\Sooavoice-tests");
            }
        }
        r.unwrap();
    }
}

//! Lancement en administrateur (choix de l'utilisateur, `scripts\admin.ps1`) : Windows jette les
//! frappes d'un programme normal vers une fenêtre administrateur. Une tâche planifiée « privilèges
//! les plus élevés » démarre Sooavoice sans invite ; tout lancement normal lui passe la main.

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

pub const TACHE: &str = "Sooavoice (administrateur)";

/// Ce lancement est-il à confier à la tâche ? La tâche lance `sooavoice.exe run`, jamais relayé
/// (pas de boucle si elle n'obtient pas les droits). Seulement l'application installée.
fn a_relayer(args: &[String], exe: &std::path::Path, installe: &std::path::Path, eleve: bool) -> bool {
    let meme = exe.as_os_str().eq_ignore_ascii_case(installe.as_os_str());
    !eleve && meme && args.iter().all(|a| a == "--autostart")
}

/// Vrai si l'application élevée tourne déjà ou vient d'être lancée : ce processus doit finir.
/// Faux : pas de tâche installée, ou refusée ; démarrage normal.
pub fn relayer(args: &[String]) -> bool {
    let (Ok(exe), Some(local)) = (std::env::current_exe(), std::env::var_os("LOCALAPPDATA")) else { return false };
    let installe = std::path::Path::new(&local).join(r"Programs\Sooavoice\sooavoice.exe");
    if !a_relayer(args, &exe, &installe, super::foreground::current_process_elevated()) {
        return false;
    }
    if super::instance::is_running() {
        // Le mutex d'un processus élevé nous est refusé : la 1re instance est prévenue directement.
        super::instance::prevenir_la_premiere();
        return true;
    }
    Command::new("schtasks.exe")
        .args(["/Run", "/TN", TACHE])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn seul_un_lancement_normal_de_l_application_installee_est_relaye() {
        let (i, autre) = (Path::new(r"C:\P\sooavoice.exe"), Path::new(r"C:\dev\sooavoice.exe"));
        let a = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(a_relayer(&a(&[]), Path::new(r"c:\p\Sooavoice.exe"), i, false));
        assert!(a_relayer(&a(&["--autostart"]), i, i, false));
        assert!(!a_relayer(&a(&["run"]), i, i, false), "lancé par la tâche");
        assert!(!a_relayer(&a(&["quitter"]), i, i, false));
        assert!(!a_relayer(&a(&[]), i, i, true), "déjà administrateur");
        assert!(!a_relayer(&a(&[]), autre, i, false), "version de développement");
    }
}

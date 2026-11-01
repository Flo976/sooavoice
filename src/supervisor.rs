//! Surveillance légère du processus de l'application.
//!
//! Dans ggml-cuda, toute erreur CUDA pendant une transcription (VRAM reprise par un jeu pendant
//! que le pool grandit, pilote réinitialisé par Windows, « TDR ») appelle `abort()` : le processus
//! disparaît sans message et le repli « erreur GPU → CPU » du moteur ne peut pas jouer.
//!
//! En mode application, `sooavoice.exe` lance donc une copie de lui-même (variable
//! `SOOAVOICE_SUPERVISED=1`) et attend sa fin, sans rien charger d'autre (ni modèle, ni CUDA). Si
//! la copie se termine anormalement (abort, exception, panique), elle est relancée avec
//! `--apres-plantage=<code>` : le marqueur d'inférence GPU laissé par le processus mort force alors
//! le CPU de secours (engine.rs), et une bulle prévient Florent. Au plus 3 relances en 10 minutes.
//! Une sortie normale (Quitter, `sooavoice.exe quitter`, fin de tâche) arrête aussi la surveillance.

use std::process::Command;
use std::time::{Duration, Instant};

/// Variable d'environnement posée pour le processus surveillé.
pub const ENV_SUPERVISED: &str = "SOOAVOICE_SUPERVISED";
const MAX_RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(600);

/// Vrai si ce code de sortie traduit un arrêt brutal : `abort()` (3), panique Rust non rattrapée
/// (101) ou exception Windows / fail-fast (NTSTATUS 0xC0000000 et plus, ex. 0xC0000409).
pub fn is_abnormal_exit(code: i32) -> bool {
    let u = code as u32;
    u == 3 || u == 101 || u >= 0xC000_0000
}

/// Vrai si ce processus doit jouer le rôle de surveillant (mode application, pas déjà surveillé).
pub fn should_supervise() -> bool {
    std::env::var_os(ENV_SUPERVISED).is_none() && std::env::var_os("SOOAVOICE_SANS_SURVEILLANCE").is_none()
}

/// Lance l'application surveillée et la relance après un arrêt brutal. Renvoie son code de sortie.
pub fn run(args: &[String]) -> i32 {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(_) => return 1,
    };
    let mut restarts: Vec<Instant> = Vec::new();
    let mut extra: Vec<String> = Vec::new();
    loop {
        let status = Command::new(&exe).args(args).args(&extra).env(ENV_SUPERVISED, "1").status();
        let code = match status {
            Ok(s) => s.code().unwrap_or(1),
            Err(_) => return 1,
        };
        if !is_abnormal_exit(code) {
            return code;
        }
        restarts.retain(|t| t.elapsed() < RESTART_WINDOW);
        if restarts.len() >= MAX_RESTARTS {
            return code;
        }
        restarts.push(Instant::now());
        extra = vec![format!("--apres-plantage={}", code as u32)];
        // Laisse le pilote se remettre (réinitialisation TDR) avant de relancer.
        std::thread::sleep(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn codes_anormaux() {
        assert!(super::is_abnormal_exit(3));
        assert!(super::is_abnormal_exit(101));
        assert!(super::is_abnormal_exit(0xC000_0409u32 as i32));
        assert!(super::is_abnormal_exit(0xC000_0005u32 as i32));
        assert!(!super::is_abnormal_exit(0));
        assert!(!super::is_abnormal_exit(1)); // fin de tâche (Gestionnaire des tâches)
        assert!(!super::is_abnormal_exit(2));
    }
}

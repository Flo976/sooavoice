//! Windows, processeur, mémoire et cartes graphiques. Ni nom de machine, ni nom d'utilisateur, ni numéro de
//! série.

use winreg::RegKey;
use winreg::enums::HKEY_LOCAL_MACHINE;

pub fn lire() -> Vec<String> {
    let mut l = vec![windows(), processeur()];
    l.extend(memoire());
    l.extend(cartes());
    l
}

fn cle(chemin: &str) -> Option<RegKey> {
    RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(chemin).ok()
}

fn texte(k: &RegKey, nom: &str) -> Option<String> {
    k.get_value::<String, _>(nom).ok().map(|s| s.trim().to_string()).filter(|s| propre(s))
}

/// Nom de matériel ou numéro de version : court, sans rien qui ressemble à un chemin ou à une adresse.
fn propre(s: &str) -> bool {
    !s.is_empty() && s.chars().count() <= 80 && s.chars().all(|c| c.is_ascii_alphanumeric() || " .,-_()+®™/".contains(c) || (c == '@' && s.contains("GHz")))
}

fn windows() -> String {
    let Some(k) = cle(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion") else { return "Windows : version inconnue".into() };
    let build = texte(&k, "CurrentBuild").unwrap_or_default();
    // Windows 11 s'appelle encore « Windows 10 » dans le registre.
    let nom = if build.parse::<u32>().is_ok_and(|b| b >= 22000) { "Windows 11" } else { "Windows 10" };
    let edition = texte(&k, "EditionID").map(|e| format!(" {e}")).unwrap_or_default();
    let version = texte(&k, "DisplayVersion").map(|v| format!(" {v}")).unwrap_or_default();
    let correctif = k.get_value::<u32, _>("UBR").map(|u| format!(".{u}")).unwrap_or_default();
    format!("Windows : {nom}{edition}{version}, {build}{correctif}")
}

fn processeur() -> String {
    let nom = cle(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0").and_then(|k| texte(&k, "ProcessorNameString"));
    let fils = std::thread::available_parallelism().map_or(0, |n| n.get());
    format!("Processeur : {}, {fils} fils", nom.unwrap_or_else(|| "inconnu".into()))
}

fn memoire() -> Option<String> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY : structure locale, taille renseignée.
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    let go = |o: u64| o as f64 / (1u64 << 30) as f64;
    Some(format!("Mémoire : {:.0} Go, dont {:.1} Go libres", go(m.ullTotalPhys), go(m.ullAvailPhys)))
}

/// Cartes et pilotes, dans le registre : ni le moteur ni le pilote ne sont sollicités.
fn cartes() -> Vec<String> {
    const CLASSE: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
    let Some(k) = cle(CLASSE) else { return Vec::new() };
    let (mut l, mut vus) = (Vec::new(), Vec::new());
    for n in k.enum_keys().flatten().filter(|n| n.len() == 4 && n.bytes().all(|b| b.is_ascii_digit())) {
        let Ok(c) = k.open_subkey(&n) else { continue };
        let Some(nom) = texte(&c, "DriverDesc") else { continue };
        // Une même carte peut y rester plusieurs fois, avec d'anciens pilotes.
        if vus.contains(&nom) {
            continue;
        }
        let pilote = texte(&c, "DriverVersion").unwrap_or_else(|| "inconnu".into());
        let date = texte(&c, "DriverDate").map(|d| format!(" du {d} (mois-jour-année)")).unwrap_or_default();
        let memoire = c.get_value::<u64, _>("HardwareInformation.qwMemorySize").ok().filter(|m| *m > 0);
        let memoire = memoire.map(|m| format!(", {:.0} Go", m as f64 / (1u64 << 30) as f64)).unwrap_or_default();
        l.push(format!("Carte graphique : {nom}{memoire}, pilote {pilote}{date}"));
        vus.push(nom);
    }
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn systeme_sans_nom_personnel() {
        let l = lire();
        let t = l.join("\n");
        assert!(l.len() >= 3 && t.contains("Windows 1") && t.contains("Mémoire : "), "{t}");
        for v in ["COMPUTERNAME", "USERNAME"] {
            let nom = std::env::var(v).unwrap_or_default().to_lowercase();
            assert!(nom.len() < 4 || !t.to_lowercase().contains(&nom), "{v}");
        }
    }

    #[test]
    fn noms_de_materiel() {
        assert!(propre("NVIDIA GeForce RTX 5090") && propre("Intel(R) Core(TM) i7 CPU @ 3.60GHz") && propre("32.0.15.9176"));
        for s in ["", r"C:\Users\x", "x@y.fr", "a: b", &"a".repeat(81)] {
            assert!(!propre(s), "{s}");
        }
    }
}

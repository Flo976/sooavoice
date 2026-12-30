//! Système, processeur, mémoire et cartes graphiques sous Linux et Mac. Ni nom de machine, ni nom
//! d'utilisateur, ni numéro de série.

use super::propre;

pub fn lire() -> Vec<String> {
    let mut l = systeme::lire();
    let fils = std::thread::available_parallelism().map_or(0, |n| n.get());
    l.push(format!("Processeur : {}, {fils} fils", ou_inconnu(systeme::processeur())));
    if let Some(total) = systeme::memoire() {
        // En Mio ; 0 : illisible.
        let libre = match crate::sys::processus::ram_libre() {
            0 => String::new(),
            m => format!(", dont {:.1} Go libres", m as f64 / 1024.0),
        };
        l.push(format!("Mémoire : {:.0} Go{libre}", total as f64 / (1u64 << 30) as f64));
    }
    l.extend(systeme::cartes());
    l
}

fn ou_inconnu(s: Option<String>) -> String {
    // « Ryzen 7 w/ Radeon », mais pas un chemin.
    let chemin = |s: &str| s.split('/').skip(1).any(|suite| !suite.is_empty() && !suite.starts_with(' '));
    s.map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| propre(s) && !chemin(s)).unwrap_or_else(|| "inconnu".into())
}

/// Nombres du début : « 6.8.0-45-generic » → « 6.8.0 ». La suite peut porter le nom de qui l'a compilé.
fn numero(s: &str) -> String {
    let n = s.trim().split(|c: char| !c.is_ascii_digit() && c != '.').next().unwrap_or("").trim_matches('.');
    if n.is_empty() { "inconnu".into() } else { n.into() }
}

#[cfg(target_os = "linux")]
mod systeme {
    use super::*;
    use std::path::Path;

    fn texte(p: impl AsRef<Path>) -> String {
        std::fs::read_to_string(p).unwrap_or_default()
    }

    pub fn lire() -> Vec<String> {
        let brut = |v: &str| std::env::var(v).unwrap_or_default();
        vec![
            format!("Système : {}, noyau {}, {}", ou_inconnu(distribution(&texte("/etc/os-release"))), numero(&texte("/proc/sys/kernel/osrelease")), std::env::consts::ARCH),
            session(&brut("XDG_SESSION_TYPE"), &brut("XDG_CURRENT_DESKTOP"), !brut("WAYLAND_DISPLAY").is_empty(), !brut("DISPLAY").is_empty()),
        ]
    }

    /// `PRETTY_NAME="Ubuntu 24.04.1 LTS"`.
    pub(super) fn distribution(os_release: &str) -> Option<String> {
        os_release.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|n| n.trim_matches(['"', '\'']).to_string())
    }

    /// Le type de session et le bureau décident de ce que Sooavoice peut faire.
    pub(super) fn session(genre: &str, bureau: &str, wayland: bool, x11: bool) -> String {
        const BUREAUX: [&str; 13] = ["GNOME", "KDE", "XFCE", "X-Cinnamon", "Cinnamon", "MATE", "LXQt", "LXDE", "Budgie", "Pantheon", "Unity", "sway", "Hyprland"];
        let genre = ["x11", "wayland", "tty"].into_iter().find(|g| *g == genre).unwrap_or("inconnue");
        let connus: Vec<&str> = bureau.split(':').filter_map(|b| BUREAUX.into_iter().find(|c| c.eq_ignore_ascii_case(b))).collect();
        let bureau = if connus.is_empty() { "inconnu".into() } else { connus.join(", ") };
        let ecrans = match (wayland, x11) {
            (true, true) => "Wayland et X11",
            (true, false) => "Wayland seul",
            (false, true) => "X11 seul",
            _ => "aucun",
        };
        format!("Session : {genre}, bureau {bureau}, affichage {ecrans}")
    }

    pub fn processeur() -> Option<String> {
        champ(&texte("/proc/cpuinfo"), "model name")
    }

    pub fn memoire() -> Option<u64> {
        champ(&texte("/proc/meminfo"), "MemTotal")?.strip_suffix("kB")?.trim().parse::<u64>().ok().map(|k| k * 1024)
    }

    pub(super) fn champ(t: &str, nom: &str) -> Option<String> {
        t.lines().filter_map(|l| l.split_once(':')).find(|(n, _)| n.trim() == nom).map(|(_, v)| v.trim().to_string())
    }

    pub fn cartes() -> Vec<String> {
        cartes_dans(Path::new("/sys"))
    }

    /// Lues dans `/sys` : ni le moteur ni le pilote ne sont sollicités. Le modèle est un numéro, qui se
    /// cherche dans la liste publique des matériels PCI.
    pub(super) fn cartes_dans(sys: &Path) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(sys.join("class/drm")) else { return Vec::new() };
        // « card0 », pas « card0-HDMI-A-1 », qui est une prise.
        let est_carte = |n: &str| n.strip_prefix("card").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        let mut noms: Vec<String> = rd.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| est_carte(n)).collect();
        noms.sort();
        noms.iter()
            .map(|n| {
                let d = sys.join("class/drm").join(n).join("device");
                let hexa = |f: &str| {
                    let t = texte(d.join(f)).trim().to_lowercase();
                    let ok = t.strip_prefix("0x").is_some_and(|h| (1..=8).contains(&h.len()) && h.bytes().all(|b| b.is_ascii_hexdigit()));
                    ok.then_some(t)
                };
                let marque = match hexa("vendor").as_deref() {
                    Some("0x10de") => "NVIDIA",
                    Some("0x1002") => "AMD",
                    Some("0x8086") => "Intel",
                    _ => "autre marque",
                };
                let modele = hexa("device").unwrap_or_else(|| "inconnu".into());
                let pilote = std::fs::read_link(d.join("driver")).ok().and_then(|p| Some(p.file_name()?.to_str()?.to_string()));
                let version = pilote.as_ref().map(|p| numero(&texte(sys.join("module").join(p).join("version")))).filter(|v| v != "inconnu");
                let version = version.map(|v| format!(" {v}")).unwrap_or_default();
                format!("Carte graphique : {marque}, modèle {modele}, pilote {}{version}", ou_inconnu(pilote))
            })
            .collect()
    }
}

#[cfg(target_os = "macos")]
mod systeme {
    use super::*;

    /// Valeur de `sysctl`, en octets.
    fn valeur(nom: &std::ffi::CStr) -> Option<Vec<u8>> {
        let mut b = vec![0u8; 256];
        let mut n = b.len();
        // SAFETY : tampon local de `n` octets, taille écrite par l'appel ; aucune valeur n'est changée.
        let r = unsafe { libc::sysctlbyname(nom.as_ptr(), b.as_mut_ptr().cast(), &mut n, std::ptr::null_mut(), 0) };
        (r == 0).then(|| {
            b.truncate(n);
            b
        })
    }
    fn texte(nom: &std::ffi::CStr) -> Option<String> {
        String::from_utf8(valeur(nom)?).ok().map(|t| t.trim_end_matches('\0').to_string())
    }

    pub fn lire() -> Vec<String> {
        vec![format!("Système : macOS {}, {}", numero(&texte(c"kern.osproductversion").unwrap_or_default()), std::env::consts::ARCH)]
    }
    pub fn processeur() -> Option<String> {
        texte(c"machdep.cpu.brand_string")
    }
    pub fn memoire() -> Option<u64> {
        valeur(c"hw.memsize")?.try_into().ok().map(u64::from_ne_bytes)
    }
    /// Apple Silicon : la carte est dans la puce, déjà nommée.
    pub fn cartes() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn systeme_sans_nom_personnel() {
        let l = lire();
        let t = l.join("\n");
        assert!(l.len() >= 3 && t.contains("Système : ") && t.contains("Mémoire : ") && !t.contains("Système : inconnu"), "{t}");
        let hote = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
        for nom in [std::env::var("USER").unwrap_or_default(), hote.trim().to_string()] {
            assert!(nom.len() < 4 || !t.to_lowercase().contains(&nom.to_lowercase()), "{t}");
        }
    }

    #[test]
    fn numeros_de_version() {
        for (t, v) in [("6.8.0-45-generic\n", "6.8.0"), ("6.6.87.2-microsoft-standard-WSL2", "6.6.87.2"), ("5.15.0-secret", "5.15.0"), ("14.6", "14.6"), ("secret", "inconnu"), ("", "inconnu")] {
            assert_eq!(numero(t), v);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn description_de_linux() {
        assert_eq!(ou_inconnu(systeme::distribution("NAME=x\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n")), "Ubuntu 24.04.1 LTS");
        assert_eq!(ou_inconnu(systeme::distribution("PRETTY_NAME='/home/secret'")), "inconnu");
        assert_eq!(ou_inconnu(Some("AMD Ryzen 7 PRO w/  Radeon Graphics".into())), "AMD Ryzen 7 PRO w/ Radeon Graphics");
        assert_eq!(systeme::session("wayland", "ubuntu:GNOME", true, true), "Session : wayland, bureau GNOME, affichage Wayland et X11");
        assert_eq!(systeme::session("secret", "secret", false, false), "Session : inconnue, bureau inconnu, affichage aucun");
        assert_eq!(systeme::champ("model name\t: Intel(R) Core(TM) i7 CPU @ 3.60GHz\nmodel name\t: b\n", "model name").as_deref(), Some("Intel(R) Core(TM) i7 CPU @ 3.60GHz"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cartes_de_linux() {
        let d = std::env::temp_dir().join(format!("sooavoice-rapport-cartes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let carte = |n: &str, marque: &str, modele: &str, pilote: &str| {
            let c = d.join("class/drm").join(n).join("device");
            std::fs::create_dir_all(&c).unwrap();
            std::fs::write(c.join("vendor"), marque).unwrap();
            std::fs::write(c.join("device"), modele).unwrap();
            std::os::unix::fs::symlink(format!("../../bus/pci/drivers/{pilote}"), c.join("driver")).unwrap();
        };
        carte("card0", "0x10de\n", "0x2c05\n", "nvidia");
        carte("card1", "secret", "secret", "secret : x");
        carte("card0-HDMI-A-1", "0x10de", "0x1", "nvidia");
        std::fs::create_dir_all(d.join("module/nvidia")).unwrap();
        std::fs::write(d.join("module/nvidia/version"), "570.86.10\n").unwrap();
        let l = systeme::cartes_dans(&d);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(l, ["Carte graphique : NVIDIA, modèle 0x2c05, pilote nvidia 570.86.10", "Carte graphique : autre marque, modèle inconnu, pilote inconnu"]);
        assert!(systeme::cartes_dans(&d).is_empty());
    }
}

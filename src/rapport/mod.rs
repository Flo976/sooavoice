//! Rapport de problème : un texte lisible, montré en entier avant d'être mis dans un seul fichier .zip.
//! Rien n'est envoyé.
//!
//! Vie privée : rien n'est recopié. Chaque partie réécrit ce qu'elle connaît (journal : [`journal`], réglages :
//! [`reglages`], plantages : [`plantages`]) et masque le reste. Jamais de texte dicté, de son, de réunion,
//! de vocabulaire, de nom, d'adresse ni de chemin. Seul texte libre : ce que la personne écrit elle-même
//! dans « Que faisiez-vous ? ».

mod journal;
mod modeles;
mod plantages;
mod reglages;
#[cfg(windows)]
mod systeme;
#[cfg(not(windows))]
#[path = "systeme_portable.rs"]
mod systeme;
mod zip;

use crate::types::BackendState;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// Plus long, le texte de « Que faisiez-vous ? » dépasserait la taille d'un message de la page.
pub const COMMENTAIRE_MAX: usize = 600;

/// Où lire. Un dossier inconnu reste vide : sa partie du rapport le dit.
pub struct Sources {
    pub config: PathBuf,
    pub journaux: PathBuf,
    pub modeles: PathBuf,
    pub plantages: PathBuf,
}

impl Sources {
    pub fn de_ce_pc() -> Self {
        use crate::config;
        // Ailleurs, aucun fichier de plantage n'est lu.
        #[cfg(windows)]
        let plantages = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default().join("CrashDumps");
        #[cfg(not(windows))]
        let plantages = PathBuf::new();
        Self {
            config: config::config_path().unwrap_or_default(),
            journaux: config::logs_dir().unwrap_or_default(),
            modeles: config::models_dir().unwrap_or_default(),
            plantages,
        }
    }
}

fn variante() -> &'static str {
    if cfg!(feature = "cuda") {
        "NVIDIA (CUDA)"
    } else if cfg!(feature = "vulkan") {
        "Vulkan"
    } else if cfg!(feature = "metal") {
        "Metal"
    } else {
        "processeur seul"
    }
}

/// Nom de matériel ou numéro de version : court, sans rien qui ressemble à un chemin ou à une adresse.
fn propre(s: &str) -> bool {
    !s.is_empty() && s.chars().count() <= 80 && s.chars().all(|c| c.is_ascii_alphanumeric() || " .,-_()+®™/".contains(c) || (c == '@' && s.contains("GHz")))
}

/// État du moteur, sans nom de matériel ni d'ordinateur.
pub fn etat_du_moteur(b: &BackendState) -> String {
    match b {
        BackendState::Loading => "chargement en cours".into(),
        BackendState::Gpu { .. } => "sur la carte graphique".into(),
        BackendState::CpuFallback { reason } => format!("sur le processeur : {}", journal::motif(reason)),
        BackendState::Distant { .. } => "par un autre ordinateur".into(),
        BackendState::Unavailable { .. } => "en panne : aucun modèle de transcription n'a pu être chargé".into(),
    }
}

/// Le rapport entier, tel qu'il est montré et mis dans le .zip. `moteur` : None hors de l'application.
pub fn composer(s: &Sources, moteur: Option<&str>) -> String {
    let mut t = format!(
        "RAPPORT DE PROBLÈME SOOAVOICE\nFait le {}\n\nCe rapport ne contient ni texte dicté, ni son, ni réunion, ni vocabulaire, ni nom, ni adresse.\nCe qui n'est pas connu comme sûr est masqué.\n",
        chrono::Local::now().format("%d/%m/%Y à %H:%M")
    );
    let mut partie = |titre: &str, lignes: Vec<String>| {
        t.push_str(&format!("\n== {titre} ==\n"));
        for l in lignes {
            t.push_str(&l);
            t.push('\n');
        }
    };
    partie("Sooavoice", vec![
        format!("Version : {}", env!("CARGO_PKG_VERSION")),
        format!("Variante : {}", variante()),
        format!("Transcription : {}", moteur.unwrap_or("inconnue (rapport fait sans l'application)")),
    ]);
    partie("Ordinateur", systeme::lire());
    partie("Plantages récents", plantages::recents(&s.plantages));
    partie("Modèles", modeles::lire(&s.modeles));
    partie("Réglages", reglages::lire(&s.config));
    partie("Journal récent", journal::recent(&s.journaux));
    t
}

/// `Documents\Sooavoice\Rapports`.
pub fn dossier() -> PathBuf {
    crate::sys::dossiers::documents().join("Sooavoice").join("Rapports")
}

/// Écrit le .zip dans `dossier` et rend son chemin. Il n'a son nom qu'une fois complet.
pub fn creer(dossier: &Path, texte: &str, commentaire: &str) -> Result<PathBuf> {
    let date = chrono::Local::now().naive_local();
    let mut fichiers = vec![("rapport.txt", texte.as_bytes())];
    let commentaire = commentaire.trim();
    if !commentaire.is_empty() {
        fichiers.push(("que-faisiez-vous.txt", commentaire.as_bytes()));
    }
    let z = zip::ecrire(&fichiers, date).context("compression")?;
    std::fs::create_dir_all(dossier).context("création du dossier")?;
    let base = format!("Sooavoice rapport {}", date.format("%Y-%m-%d %Hh%Mm%S"));
    let chemin = (1..)
        .map(|n| dossier.join(if n == 1 { format!("{base}.zip") } else { format!("{base} ({n}).zip") }))
        .find(|p| !p.exists())
        .context("nom du fichier")?;
    crate::config::write_atomic(&chemin, &z).context("écriture du fichier")?;
    Ok(chemin)
}

/// Montre le fichier dans l'Explorateur.
#[cfg(windows)]
pub fn montrer(fichier: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    // L'Explorateur ne lit « /select » qu'avec des guillemets autour du seul chemin.
    std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", fichier.display())).spawn().map(|_| ())
}

/// Ouvre le dossier du fichier.
#[cfg(not(windows))]
pub fn montrer(fichier: &Path) -> std::io::Result<()> {
    crate::sys::bureau::ouvrir(fichier.parent().unwrap_or(fichier).as_os_str())
}

/// Entre la page et les fils qui lisent ou écrivent : le fichier contient le texte qui a été montré.
#[derive(Default)]
pub struct Atelier {
    texte: Mutex<Option<String>>,
    occupe: AtomicBool,
}

impl Atelier {
    /// Prend la place, ou rien si une demande est déjà en cours.
    pub fn commencer(self: &std::sync::Arc<Self>) -> Option<Travail> {
        (!self.occupe.swap(true, Ordering::AcqRel)).then(|| Travail(self.clone()))
    }
}

/// Une demande en cours. Rend la place en disparaissant, même après une panique.
pub struct Travail(std::sync::Arc<Atelier>);

impl Drop for Travail {
    fn drop(&mut self) {
        self.0.occupe.store(false, Ordering::Release);
    }
}

impl Travail {
    pub fn preparer(&self, s: &Sources, moteur: &str) -> Result<String> {
        // Un fichier étrange ne doit pas laisser la page attendre pour toujours.
        let t = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| composer(s, Some(moteur))));
        let t = t.map_err(|_| anyhow::anyhow!("lecture interrompue"))?;
        *self.0.texte.lock().unwrap_or_else(|e| e.into_inner()) = Some(t.clone());
        Ok(t)
    }

    /// Le texte montré en dernier, et rien d'autre.
    pub fn creer(&self, dossier: &Path, commentaire: &str) -> Result<PathBuf> {
        let t = self.0.texte.lock().unwrap_or_else(|e| e.into_inner()).clone().context("rapport pas encore montré")?;
        creer(dossier, &t, commentaire)
    }
}

/// `sooavoice rapport` : pour le cas où l'application ne démarre plus.
pub fn commande(sortie: Option<PathBuf>) -> Result<i32> {
    let f = creer(&sortie.unwrap_or_else(dossier), &composer(&Sources::de_ce_pc(), None), "")?;
    println!("Rapport créé : {}", f.display());
    println!("Rien n'est envoyé. Ouvrez-le pour lire ce qu'il contient, puis envoyez-le à la personne qui vous aide.");
    Ok(0)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::Arc;

    /// Faux PC dont chaque fichier est plein de secrets.
    fn pc_plein_de_secrets(nom: &str) -> (PathBuf, Sources) {
        let d = std::env::temp_dir().join(format!("sooavoice-rapport-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let s = Sources { config: d.join("config.toml"), journaux: d.join("logs"), modeles: d.join("models"), plantages: d.join("CrashDumps") };
        for x in [&s.journaux, &s.modeles, &s.plantages] {
            std::fs::create_dir_all(x).unwrap();
        }
        std::fs::write(s.plantages.join("sooavoice.exe.7.dmp"), plantages::tests::faux(true)).unwrap();
        std::fs::write(s.plantages.join("sooavoice.exe.zyxsecret.dmp"), b"MDMP zyxsecret").unwrap();
        std::fs::write(s.modeles.join("modele-zyxsecret.bin"), b"zyxsecret").unwrap();
        // Tous les textes et toutes les listes des réglages, remplacés par un secret.
        let mut t = toml::Table::try_from(crate::config::Config::default()).unwrap();
        fn salir(v: &mut toml::Value) {
            match v {
                toml::Value::String(s) => *s = format!("zyxsecret {s}"),
                toml::Value::Array(a) => a.push("zyxsecret".into()),
                toml::Value::Table(t) => t.iter_mut().for_each(|(_, v)| salir(v)),
                _ => {}
            }
        }
        t.iter_mut().for_each(|(_, v)| salir(v));
        for (section, cle) in [("audio", "device"), ("meeting", "output_dir"), ("pilot", "zyxsecret"), ("engine", "cle_inconnue")] {
            t[section].as_table_mut().unwrap().insert(cle.into(), "zyxsecret".into());
        }
        let relais = ["screen", "host", "key", "hostname", "paired_at"].map(|c| (c.to_string(), toml::Value::from("dpapi:zyxsecret 10.11.12.13")));
        t.insert("relays".into(), toml::Value::Array(vec![toml::Value::Table(relais.into_iter().collect())]));
        std::fs::write(&s.config, toml::to_string(&t).unwrap()).unwrap();
        std::fs::write(s.journaux.join("sooavoice.2026-12-29.log"), journal_plein_de_secrets()).unwrap();
        (d, s)
    }

    /// Chaque message du code, avec un secret dans chaque trou et dans chaque champ, plus des lignes jamais
    /// vues.
    fn journal_plein_de_secrets() -> String {
        const SECRET: &str = r"zyxsecret C:\Users\zyxsecret 10.11.12.13";
        let mut t = String::new();
        let mut ligne = |m: &str| t.push_str(&format!("2026-12-29 18:00:00.123  INFO       sv-output {m}\n"));
        for l in include_str!("messages.txt").lines().filter(|l| !l.starts_with("# ") && !l.is_empty()) {
            let (m, champs) = l.split_once(" | ").unwrap_or((l, ""));
            let m = m.replace("*motif", "*").replace('#', "7").replace('*', SECRET);
            for v in [SECRET.to_string(), format!("{:?}", format!("a\" {SECRET}")), format!("Some({SECRET:?})"), format!("ms=0612345678901 {SECRET}"), "0612345678".into()] {
                let c: String = champs.split_whitespace().map(|c| format!(" {}={v}", c.trim_start_matches('-'))).collect();
                ligne(&format!("{m}{c}"));
            }
            ligne(&format!("{m} {SECRET}"));
        }
        for m in ["texte : zyxsecret", "pilote, phrase : zyxsecret segment=4", "zyxsecret", "écoute activée\nzyxsecret sur la ligne suivante", "2026-12-29 18:00:00.123  INFO zyxsecret"] {
            ligne(m);
        }
        t.push_str("2026-12-29 18:00:00.123 zyxsecret\nzyxsecret\n");
        t
    }

    pub fn sans_secret(t: &str, ou: &str) {
        let bas = t.to_lowercase();
        for s in ["zyxsecret", "secret", "10.11.12.13", "0612345678", "dpapi", "\\users", "c:\\", "phrase dictée"] {
            assert!(!bas.contains(s), "« {s} » dans {ou} : {:?}", bas.lines().find(|l| l.contains(s)));
        }
        for v in ["USERNAME", "COMPUTERNAME", "USER", "HOSTNAME"] {
            let nom = std::env::var(v).unwrap_or_default().to_lowercase();
            assert!(nom.len() < 5 || !bas.contains(&nom), "{v} dans {ou}");
        }
    }

    /// Des secrets partout ; aucun à l'écran, ni dans aucun fichier du .zip, ni dans son nom.
    #[test]
    fn aucun_secret_ne_sort() {
        let (d, s) = pc_plein_de_secrets("secrets");
        let moteur = etat_du_moteur(&BackendState::CpuFallback { reason: "zyxsecret ne répond pas".into() });
        let atelier = Arc::new(Atelier::default());
        let travail = atelier.commencer().unwrap();
        assert!(travail.creer(&d.join("sortie"), "").is_err(), "rien n'a encore été montré");
        let montre = travail.preparer(&s, &moteur).unwrap();
        let f = travail.creer(&d.join("sortie"), " Je lançais une réunion. ").unwrap();
        // La marque « (ligne masquée) » et les 400 lignes gardées ne doivent pas cacher une fuite plus haut.
        let journal = journal::nettoyer_texte(&journal_plein_de_secrets()).join("\n");
        let brut = std::fs::read(&f).unwrap();
        let contenu = zip::tests::relire(&brut);
        let _ = std::fs::remove_dir_all(&d);

        sans_secret(&montre, "l'écran");
        sans_secret(&journal, "le journal");
        sans_secret(&String::from_utf8_lossy(&brut), "le zip brut");
        sans_secret(f.file_name().unwrap().to_str().unwrap(), "le nom du zip");
        for (nom, c) in &contenu {
            sans_secret(nom, "un nom de fichier");
            sans_secret(std::str::from_utf8(c).unwrap(), nom);
        }
        // Exactement ce qui a été montré, et ce que la personne a écrit.
        assert_eq!(contenu, [("rapport.txt".into(), montre.clone().into_bytes()), ("que-faisiez-vous.txt".into(), "Je lançais une réunion.".into())]);
        // Le rapport sert quand même : chaque partie est là.
        for attendu in [
            "Version : ", "Windows : ", "l'autre ordinateur ne répond pas", "0xC0000005", "sooavoice.exe+0x1234", "Un plantage dont le fichier est illisible",
            "ggml-large-v3-turbo.bin", "vad.min_silence_ms = 500", "ordinateurs Linux associés : 1", "(ligne masquée)",
        ] {
            assert!(montre.contains(attendu), "{attendu} :\n{montre}");
        }
        assert!(journal.contains("historique : (détail masqué)") && journal.contains("(suite masquée)"));
    }

    #[test]
    fn moteur_sans_nom() {
        for b in [
            BackendState::Loading,
            BackendState::Gpu { device_name: "secret".into() },
            BackendState::CpuFallback { reason: "secret".into() },
            BackendState::Distant { nom: "secret".into() },
            BackendState::Unavailable { reason: "secret".into() },
        ] {
            sans_secret(&etat_du_moteur(&b), "l'état du moteur");
        }
    }

    /// Rapport d'un faux PC plein de secrets, pour les essais de la page.
    pub fn exemple() -> String {
        let (d, s) = pc_plein_de_secrets("page");
        let t = composer(&s, Some("sur la carte graphique"));
        let _ = std::fs::remove_dir_all(&d);
        t
    }

    /// Rien d'installé, dossiers absents : un rapport quand même.
    #[test]
    fn dossiers_absents() {
        let rien = PathBuf::from(if cfg!(windows) { r"Q:\n-existe-pas" } else { "/proc/n-existe-pas" });
        let s = Sources { config: rien.clone(), journaux: rien.clone(), modeles: rien.clone(), plantages: rien.clone() };
        let t = composer(&s, None);
        assert!(t.contains("Aucun journal.") && t.contains("Aucun plantage") && t.contains("rapport fait sans l'application"), "{t}");
        let e = creer(&rien, &t, "").unwrap_err();
        assert_eq!(e.to_string(), "création du dossier");
    }

    #[test]
    fn deux_rapports_dans_la_meme_seconde() {
        let d = std::env::temp_dir().join(format!("sooavoice-rapport-deux-{}", std::process::id()));
        let l: Vec<_> = (0..3).map(|_| creer(&d, "a", "").unwrap()).collect();
        assert!(l[0] != l[1] && l[1] != l[2] && l.iter().all(|p| p.is_file()));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 3, "aucun fichier provisoire ne reste");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn une_demande_a_la_fois() {
        let a = Arc::new(Atelier::default());
        let t = a.commencer().unwrap();
        assert!(a.commencer().is_none());
        drop(t);
        assert!(a.commencer().is_some());
    }

    /// Vrai rapport de ce PC, avec un journal et des réglages inventés : affiché pour être relu.
    #[test]
    #[ignore = "lit le matériel et les minidumps de ce PC"]
    fn rapport_de_ce_pc() {
        let (d, s) = pc_plein_de_secrets("pc");
        let pc = Sources::de_ce_pc();
        println!("{}", composer(&Sources { modeles: pc.modeles, plantages: pc.plantages, ..s }, None));
        let _ = std::fs::remove_dir_all(&d);
    }
}

//! Historique local des dictées : texte seul (jamais d'audio), un fichier JSON Lines par jour,
//! `%LOCALAPPDATA%\Sooavoice\historique\AAAA-MM-JJ.jsonl`, purge des jours trop anciens.
//! Dossier LOCAL (et non itinérant, `%APPDATA%`) : le texte dicté ne suit pas un profil itinérant
//! ni une synchronisation du profil. Non chiffré (limite documentée).
//!
//! Règle de rétention : avec `retention_days = 30`, on garde le jour courant et les 29 précédents ;
//! un fichier daté de J-30 ou plus ancien est supprimé (aucune entrée n'a donc plus de 30 jours,
//! à la granularité de la purge près : au démarrage puis à chaque tick d'entretien).

use crate::types::HistoryEntry;
use anyhow::{Context, Result};
use chrono::NaiveDate;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Sous-dossier de `data_dir` contenant les fichiers du jour.
pub const HISTORY_DIR_NAME: &str = "historique";

/// Send + Sync (verrou interne) : append depuis "sv-output", lecture depuis le thread principal.
pub struct History {
    dir: PathBuf,
    /// `[history] enabled` : éteint, plus rien n'est ajouté ; ce qui existe reste lisible et purgé.
    actif: AtomicBool,
    retention_days: AtomicU32,
    /// Sérialise les écritures et lectures pour ne jamais lire une ligne à moitié écrite.
    lock: Mutex<()>,
    /// Appelé après chaque ajout, sur le fil qui l'a fait.
    apres_ajout: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl History {
    pub fn open(data_dir: &Path, retention_days: u32) -> Result<Self> {
        let dir = data_dir.join(HISTORY_DIR_NAME);
        std::fs::create_dir_all(&dir).with_context(|| format!("création de {}", dir.display()))?;
        Ok(Self { dir, actif: AtomicBool::new(true), retention_days: AtomicU32::new(retention_days.max(1)), lock: Mutex::new(()), apres_ajout: OnceLock::new() })
    }

    /// `f` doit rendre la main tout de suite. Un seul abonné : l'App, pour tenir sa fenêtre à jour
    /// quelle que soit l'origine de la phrase (ce PC, relais, commande, pilote).
    pub fn prevenir(&self, f: impl Fn() + Send + Sync + 'static) {
        let _ = self.apres_ajout.set(Box::new(f));
    }

    pub fn set_actif(&self, on: bool) {
        self.actif.store(on, Ordering::Relaxed);
    }

    /// Dossier des fichiers d'historique (pour « Ouvrir le dossier »).
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Change la durée de rétention (prise en compte à la prochaine purge).
    pub fn set_retention_days(&self, days: u32) {
        self.retention_days.store(days.max(1), Ordering::Relaxed);
    }

    pub fn retention_days(&self) -> u32 {
        self.retention_days.load(Ordering::Relaxed)
    }

    /// Ajoute une ligne au fichier du jour (le jour de `entry.at`, heure locale), si l'historique
    /// est actif.
    pub fn append(&self, entry: &HistoryEntry) -> Result<()> {
        if !self.actif.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut line = serde_json::to_string(entry).context("sérialisation de l'entrée d'historique")?;
        line.push('\n');
        let path = self.file_for(entry.at.date_naive());
        let g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("ouverture de {}", path.display()))?;
        // Une seule écriture par ligne : pas d'entrelacement même si un autre processus écrivait.
        f.write_all(line.as_bytes()).with_context(|| format!("écriture dans {}", path.display()))?;
        drop(g);
        if let Some(f) = self.apres_ajout.get() {
            f();
        }
        Ok(())
    }

    /// Supprime les fichiers de plus de `retention_days` ; renvoie le nombre supprimé.
    pub fn purge(&self) -> Result<usize> {
        self.purge_relative_to(chrono::Local::now().date_naive())
    }

    /// Purge relative à une date « aujourd'hui » donnée (testable sans horloge).
    pub fn purge_relative_to(&self, today: NaiveDate) -> Result<usize> {
        let keep_after = today - chrono::Days::new(self.retention_days() as u64);
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut removed = 0;
        for (date, path) in self.day_files()? {
            if date <= keep_after {
                match std::fs::remove_file(&path) {
                    Ok(()) => removed += 1,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e).with_context(|| format!("suppression de {}", path.display())),
                }
            }
        }
        Ok(removed)
    }

    /// Les `max` entrées les plus récentes, de la plus récente à la plus ancienne.
    /// Les lignes illisibles (fichier tronqué, édition à la main) sont ignorées.
    pub fn recent(&self, max: usize) -> Result<Vec<HistoryEntry>> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut files = self.day_files()?;
        files.sort_by(|a, b| b.0.cmp(&a.0)); // plus récent d'abord
        let mut out: Vec<HistoryEntry> = Vec::new();
        for (_, path) in files {
            if out.len() >= max {
                break;
            }
            let mut day = read_entries(&path)?;
            day.sort_by(|a, b| b.at.cmp(&a.at));
            out.extend(day);
        }
        // Fichiers datés selon l'heure locale : un changement de fuseau peut mélanger deux jours.
        out.sort_by(|a, b| b.at.cmp(&a.at));
        out.truncate(max);
        Ok(out)
    }

    fn file_for(&self, date: NaiveDate) -> PathBuf {
        self.dir.join(format!("{}.jsonl", date.format("%Y-%m-%d")))
    }

    /// Fichiers `AAAA-MM-JJ.jsonl` du dossier ; les autres fichiers sont ignorés (jamais supprimés).
    fn day_files(&self) -> Result<Vec<(NaiveDate, PathBuf)>> {
        let mut v = Vec::new();
        let rd = match std::fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(v),
            Err(e) => return Err(e).with_context(|| format!("lecture de {}", self.dir.display())),
        };
        for ent in rd.flatten() {
            let name = ent.file_name();
            if let Some(date) = parse_day_file_name(&name.to_string_lossy())
                && ent.file_type().map(|t| t.is_file()).unwrap_or(false)
            {
                v.push((date, ent.path()));
            }
        }
        Ok(v)
    }
}

/// « 2026-11-01.jsonl » → 2026-11-01.
fn parse_day_file_name(name: &str) -> Option<NaiveDate> {
    let stem = name.strip_suffix(".jsonl")?;
    if stem.len() != 10 {
        return None;
    }
    NaiveDate::parse_from_str(stem, "%Y-%m-%d").ok()
}

fn read_entries(path: &Path) -> Result<Vec<HistoryEntry>> {
    let f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("ouverture de {}", path.display())),
    };
    let mut v = Vec::new();
    for line in std::io::BufReader::new(f).split(b'\n') {
        let Ok(line) = line else { break };
        // Lignes non UTF-8 ou JSON invalide : ignorées.
        let Ok(s) = std::str::from_utf8(&line) else { continue };
        let s = s.trim();
        if s.is_empty() {
            continue;
        }
        if let Ok(e) = serde_json::from_str::<HistoryEntry>(s) {
            v.push(e);
        }
    }
    Ok(v)
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::BackendKind;
    use chrono::{Local, TimeZone};

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "sooavoice-test-history-{tag}-{}-{}",
            std::process::id(),
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn entry(y: i32, m: u32, d: u32, h: u32, text: &str) -> HistoryEntry {
        HistoryEntry {
            at: Local.with_ymd_and_hms(y, m, d, h, 15, 0).single().unwrap(),
            app: "notepad.exe".into(),
            text: text.into(),
            delivered: true,
            in_clipboard: false,
            latency_ms: 420,
            backend: BackendKind::Gpu,
            dest: None,
        }
    }

    /// Éteint à chaud : plus rien n'est écrit, ce qui existe reste lisible.
    #[test]
    fn eteint_puis_rallume() {
        let d = temp_dir("actif");
        let h = History::open(&d, 30).unwrap();
        h.append(&entry(2026, 11, 1, 9, "avant")).unwrap();
        let n = std::sync::Arc::new(AtomicU32::new(0));
        let n2 = n.clone();
        h.prevenir(move || {
            n2.fetch_add(1, Ordering::Relaxed);
        });
        h.set_actif(false);
        h.append(&entry(2026, 11, 1, 10, "pendant")).unwrap();
        assert_eq!(h.recent(10).unwrap().len(), 1);
        h.set_actif(true);
        h.append(&entry(2026, 11, 1, 11, "après")).unwrap();
        assert_eq!(h.recent(10).unwrap()[0].text, "après");
        assert_eq!(n.load(Ordering::Relaxed), 1, "prévenu des ajouts réels seulement");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn append_and_recent_order() {
        let d = temp_dir("order");
        let h = History::open(&d, 30).unwrap();
        h.append(&entry(2026, 10, 30, 9, "premier")).unwrap();
        h.append(&entry(2026, 11, 1, 8, "troisième")).unwrap();
        h.append(&entry(2026, 11, 1, 10, "quatrième « l’apostrophe » é")).unwrap();
        h.append(&entry(2026, 10, 31, 23, "deuxième")).unwrap();
        let r = h.recent(10).unwrap();
        let texts: Vec<_> = r.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["quatrième « l’apostrophe » é", "troisième", "deuxième", "premier"]);
        assert_eq!(r[0], entry(2026, 11, 1, 10, "quatrième « l’apostrophe » é"));
        let r2 = h.recent(2).unwrap();
        assert_eq!(r2.len(), 2);
        assert_eq!(r2[1].text, "troisième");
        assert!(d.join(HISTORY_DIR_NAME).join("2026-10-31.jsonl").exists());
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn purge_on_simulated_dates() {
        let d = temp_dir("purge");
        let h = History::open(&d, 30).unwrap();
        h.append(&entry(2026, 9, 1, 12, "très vieux")).unwrap();
        h.append(&entry(2026, 10, 2, 12, "J-30")).unwrap();
        h.append(&entry(2026, 10, 3, 12, "J-29")).unwrap();
        h.append(&entry(2026, 11, 1, 12, "aujourd'hui")).unwrap();
        // Fichier étranger : jamais supprimé.
        std::fs::write(d.join(HISTORY_DIR_NAME).join("notes.txt"), "x").unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        assert_eq!(h.purge_relative_to(today).unwrap(), 2);
        let texts: Vec<_> = h.recent(100).unwrap().into_iter().map(|e| e.text).collect();
        assert_eq!(texts, ["aujourd'hui", "J-29"]);
        assert!(d.join(HISTORY_DIR_NAME).join("notes.txt").exists());
        // Deuxième passage : rien à supprimer.
        assert_eq!(h.purge_relative_to(today).unwrap(), 0);
        // Rétention réduite à 1 jour : seul aujourd'hui reste.
        h.set_retention_days(1);
        assert_eq!(h.purge_relative_to(today).unwrap(), 1);
        assert_eq!(h.recent(100).unwrap().len(), 1);
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn corrupt_lines_are_ignored() {
        let d = temp_dir("corrupt");
        let h = History::open(&d, 30).unwrap();
        h.append(&entry(2026, 11, 1, 9, "bonne ligne 1")).unwrap();
        let p = d.join(HISTORY_DIR_NAME).join("2026-11-01.jsonl");
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(b"{\"at\": \"pas une date\"}\n\n   \n{tronqu").unwrap();
        f.write_all(b"\n\xff\xfe invalide\n").unwrap();
        drop(f);
        h.append(&entry(2026, 11, 1, 11, "bonne ligne 2")).unwrap();
        let texts: Vec<_> = h.recent(10).unwrap().into_iter().map(|e| e.text).collect();
        assert_eq!(texts, ["bonne ligne 2", "bonne ligne 1"]);
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn file_name_parsing() {
        assert_eq!(parse_day_file_name("2026-11-01.jsonl"), NaiveDate::from_ymd_opt(2026, 11, 1));
        assert_eq!(parse_day_file_name("2026-11-01.json"), None);
        assert_eq!(parse_day_file_name("2026-13-01.jsonl"), None);
        assert_eq!(parse_day_file_name("2026-1-1.jsonl"), None);
        assert_eq!(parse_day_file_name("notes.jsonl"), None);
    }

    #[test]
    fn history_is_send_sync_and_concurrent_appends_are_whole_lines() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<History>();
        let d = temp_dir("threads");
        let h = std::sync::Arc::new(History::open(&d, 30).unwrap());
        let mut handles = Vec::new();
        for t in 0..4 {
            let h = h.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..25 {
                    h.append(&entry(2026, 11, 1, 10, &format!("t{t} n{i} {}", "x".repeat(200)))).unwrap();
                }
            }));
        }
        for th in handles {
            th.join().unwrap();
        }
        assert_eq!(h.recent(1000).unwrap().len(), 100);
        std::fs::remove_dir_all(d).ok();
    }
}

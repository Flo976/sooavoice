//! Stockage SQLite de la base (`pc.sqlite`). Utilisé seulement par le fil `sv-connaissance`
//! (et les essais) : le pilote lit l'`Index` en mémoire.
//!
//! Schéma (version 1) :
//! - `entries(kind, target, name, source, visits, profile, seen)` : applications, dossiers,
//!   fichiers, sites (cible = hôte, jamais une adresse complète) ; remplacées source par source ;
//! - `profiles(dir, names, visits, seen)` : profils Chrome (`names` : JSON) ;
//! - `aliases(key, name, kind, value, label, created)` : alias appris ;
//! - `success(target, count, last)` : ouvertures réussies par un ordre rapide ;
//! - `meta(key, value)` : version du schéma, chrome.exe, date du dernier scan.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, params};

use super::{Alias, AliasTarget, Entry, Index, Kind, Profile};

const SCHEMA_VERSION: &str = "1";

pub struct Store {
    conn: Connection,
}

fn now_s() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl Store {
    /// Ouvre (crée au besoin) la base.
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        Self::init(Connection::open(path)?)
    }

    /// Base en mémoire (tests).
    #[cfg(test)]
    pub fn in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS entries(
                 kind TEXT NOT NULL, target TEXT NOT NULL, name TEXT NOT NULL, source TEXT NOT NULL,
                 visits INTEGER NOT NULL DEFAULT 0, profile TEXT, seen INTEGER NOT NULL,
                 PRIMARY KEY(kind, target, source));
             CREATE TABLE IF NOT EXISTS profiles(dir TEXT PRIMARY KEY, names TEXT NOT NULL, visits INTEGER NOT NULL DEFAULT 0, seen INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS aliases(key TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL, value TEXT NOT NULL, label TEXT NOT NULL, created INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS success(target TEXT PRIMARY KEY, count INTEGER NOT NULL, last INTEGER NOT NULL);",
        )?;
        conn.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('schema', ?1)", [SCHEMA_VERSION])?;
        Ok(Self { conn })
    }

    /// Remplace tous les éléments d'une source (scan réussi de cette source).
    pub fn replace_source(&mut self, source: &str, entries: &[Entry]) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM entries WHERE source = ?1", [source])?;
        {
            let mut st = tx.prepare(
                "INSERT OR REPLACE INTO entries(kind, target, name, source, visits, profile, seen) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            let now = now_s();
            for e in entries {
                st.execute(params![e.kind.as_str(), e.target, e.name, source, e.visits, e.profile, now])?;
            }
        }
        tx.commit()
    }

    /// Remplace les profils Chrome.
    pub fn replace_profiles(&mut self, profiles: &[Profile]) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM profiles", [])?;
        {
            let mut st = tx.prepare("INSERT OR REPLACE INTO profiles(dir, names, visits, seen) VALUES(?1, ?2, ?3, ?4)")?;
            let now = now_s();
            for p in profiles {
                let names = serde_json::to_string(&p.names).unwrap_or_else(|_| "[]".into());
                st.execute(params![p.dir, names, p.visits, now])?;
            }
        }
        tx.commit()
    }

    pub fn set_meta(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        self.conn.execute("INSERT OR REPLACE INTO meta(key, value) VALUES(?1, ?2)", [key, value]).map(|_| ())
    }

    pub fn delete_meta(&self, key: &str) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM meta WHERE key = ?1", [key]).map(|_| ())
    }

    pub fn meta(&self, key: &str) -> Option<String> {
        self.conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).ok()
    }

    pub fn put_alias(&self, a: &Alias) -> rusqlite::Result<()> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO aliases(key, name, kind, value, label, created) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                params![a.key, a.name, a.target.kind_str(), a.target.value(), a.label, now_s()],
            )
            .map(|_| ())
    }

    pub fn delete_alias(&self, key: &str) -> rusqlite::Result<bool> {
        Ok(self.conn.execute("DELETE FROM aliases WHERE key = ?1", [key])? > 0)
    }

    pub fn add_success(&self, target: &str) -> rusqlite::Result<()> {
        self.conn
            .execute(
                "INSERT INTO success(target, count, last) VALUES(?1, 1, ?2)
                 ON CONFLICT(target) DO UPDATE SET count = count + 1, last = excluded.last",
                params![target, now_s()],
            )
            .map(|_| ())
    }

    /// Supprime les succès et les alias de site d'un motif de la liste noire (motif ajouté après
    /// coup, base d'une version précédente) : aucune trace de banque ou de santé ne reste.
    pub fn purge_blacklisted(&self, blacklist: &[String]) -> rusqlite::Result<usize> {
        let mut gone = 0;
        let targets: Vec<String> = {
            let mut st = self.conn.prepare("SELECT target FROM success")?;
            st.query_map([], |r| r.get::<_, String>(0))?.flatten().filter(|t| super::privacy::blacklisted(t, blacklist)).collect()
        };
        for t in targets {
            gone += self.conn.execute("DELETE FROM success WHERE target = ?1", [&t])?;
        }
        let aliases: Vec<(String, String)> = {
            let mut st = self.conn.prepare("SELECT key, value FROM aliases WHERE kind = 'site'")?;
            st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.flatten().collect()
        };
        for (k, v) in aliases {
            if super::privacy::host_of(&v).is_some_and(|h| super::privacy::blacklisted(&h, blacklist)) {
                gone += self.conn.execute("DELETE FROM aliases WHERE key = ?1", [&k])?;
            }
        }
        Ok(gone)
    }

    /// Index en mémoire à partir de la base ; les sites d'un motif de la liste noire (ajouté
    /// depuis le dernier scan) sont écartés.
    pub fn load_index(&self, blacklist: &[String]) -> rusqlite::Result<Index> {
        let mut entries = Vec::new();
        {
            let mut st = self.conn.prepare("SELECT kind, target, name, source, visits, profile FROM entries")?;
            let rows = st.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)?, r.get::<_, Option<String>>(5)?))
            })?;
            for (kind, target, name, source, visits, profile) in rows.flatten() {
                let Some(kind) = Kind::parse(&kind) else { continue };
                if kind == Kind::Site && super::privacy::blacklisted(&target, blacklist) {
                    continue;
                }
                // Fichier récent exécutable (base d'une version précédente) : jamais ouvert à la voix.
                if kind == Kind::File && super::scan::risky_file(&target) {
                    continue;
                }
                entries.push(Entry { kind, target, name, source, visits: visits.clamp(0, u32::MAX as i64) as u32, profile });
            }
        }
        let mut profiles = Vec::new();
        {
            let mut st = self.conn.prepare("SELECT dir, names, visits FROM profiles ORDER BY dir")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?;
            for (dir, names, visits) in rows.flatten() {
                let names: Vec<String> = serde_json::from_str(&names).unwrap_or_default();
                profiles.push(Profile { dir, names, visits: visits.clamp(0, u32::MAX as i64) as u32 });
            }
        }
        let mut aliases = Vec::new();
        {
            let mut st = self.conn.prepare("SELECT key, name, kind, value, label FROM aliases ORDER BY created")?;
            let rows = st.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?))
            })?;
            for (key, name, kind, value, label) in rows.flatten() {
                if let Some(target) = AliasTarget::from_parts(&kind, value) {
                    aliases.push(Alias { key, name, target, label });
                }
            }
        }
        let mut success = HashMap::new();
        {
            let mut st = self.conn.prepare("SELECT target, count FROM success")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for (t, n) in rows.flatten() {
                if super::privacy::blacklisted(&t, blacklist) {
                    continue;
                }
                success.insert(t, n.clamp(0, u32::MAX as i64) as u32);
            }
        }
        Ok(Index::new(entries, profiles, aliases, success, self.meta("chrome_exe")))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{app, profile, site};
    use super::*;

    #[test]
    fn aller_retour_sqlite() {
        let mut s = Store::in_memory().unwrap();
        s.replace_source("demarrer", &[app("Bloc-notes", r"C:\Menu\Bloc-notes.lnk")]).unwrap();
        s.replace_source("historique", &[site("www.exemple.fr", Some("Exemple"), 9, Some("Profile 5")), site("www.mabanque.fr", None, 50, None)])
            .unwrap();
        s.replace_profiles(&[profile("Profile 5", &["Travail", "dexyu"], 9)]).unwrap();
        s.set_meta("chrome_exe", r"C:\Chrome\chrome.exe").unwrap();
        s.put_alias(&Alias { key: "crm".into(), name: "mon CRM".into(), target: AliasTarget::Site("https://app.exemple.fr/".into()), label: "app.exemple.fr".into() })
            .unwrap();
        s.add_success(r"C:\Menu\Bloc-notes.lnk").unwrap();
        s.add_success(r"C:\Menu\Bloc-notes.lnk").unwrap();
        let i = s.load_index(&["mabanque".to_string()]).unwrap();
        assert_eq!(i.len(), 2, "site de la liste noire écarté au chargement");
        assert_eq!(i.site("exemple.fr").and_then(|e| e.profile.as_deref()), Some("Profile 5"));
        assert_eq!(i.profiles[0].names, vec!["Travail", "dexyu"]);
        assert_eq!(i.alias("mon crm").map(|a| a.label.as_str()), Some("app.exemple.fr"));
        assert_eq!(i.success.get(r"C:\Menu\Bloc-notes.lnk"), Some(&2));
        assert_eq!(i.chrome_exe.as_deref(), Some(r"C:\Chrome\chrome.exe"));
        // Nouveau scan d'une source : remplacée, les autres gardées.
        s.replace_source("demarrer", &[]).unwrap();
        let i = s.load_index(&[]).unwrap();
        assert_eq!(i.len(), 2);
        assert!(s.delete_alias("crm").unwrap());
        assert!(!s.delete_alias("crm").unwrap());
        // Liste noire : succès et alias de site purgés, ignorés au chargement en attendant.
        s.add_success("mabanque.fr").unwrap();
        s.put_alias(&Alias { key: "banque".into(), name: "ma banque".into(), target: AliasTarget::Site("https://www.mabanque.fr/".into()), label: "www.mabanque.fr".into() })
            .unwrap();
        s.replace_source("recents", &[Entry { kind: Kind::File, name: "facture".into(), target: r"C:\Dl\facture.js".into(), source: "recents".into(), visits: 0, profile: None }])
            .unwrap();
        let bl = ["mabanque".to_string()];
        let i = s.load_index(&bl).unwrap();
        assert!(!i.success.contains_key("mabanque.fr"));
        assert!(i.entries().all(|e| e.kind != Kind::File), "fichier exécutable écarté au chargement");
        assert_eq!(s.purge_blacklisted(&bl).unwrap(), 2);
        assert_eq!(s.load_index(&[]).unwrap().success.get("mabanque.fr"), None);
        assert!(s.load_index(&[]).unwrap().alias("ma banque").is_none());
    }
}

//! Fil `sv-connaissance` : scans, surveillance du menu Démarrer, écriture de la base et de
//! `PC.md`. Le pilote lit l'index en mémoire (`KbHandle::index`, une copie `Arc` : aucune attente
//! sur SQLite ni sur un scan) ; ce qu'il apprend (alias, succès) est appliqué tout de suite à
//! l'index en mémoire puis enregistré par ce fil.
//!
//! Cohérence : le fil recharge l'index depuis SQLite après chaque scan. Le verrou `swap` couvre
//! « lire les messages en attente, les enregistrer, recharger, remplacer » d'un côté, et
//! « modifier l'index en mémoire, envoyer le message » de l'autre : un alias appris pendant un scan
//! n'est jamais perdu au remplacement de l'index.
//!
//! Rien ne fait planter Sooavoice : panique rattrapée (`catch_unwind`), erreurs journalisées, base
//! illisible = index vide (les ordres simples marchent comme avant).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender, unbounded};
use tracing::{debug, error, info, warn};

use super::scan::{self, ScanReport, ScanSettings};
use super::store::Store;
use super::{Alias, Index, export};
use crate::types::PilotSettings;

/// Paniques rattrapées au plus avant l'arrêt du fil.
const MAX_PANICS: u32 = 5;
/// Pas de la boucle (messages, surveillance du menu Démarrer).
const STEP: Duration = Duration::from_millis(500);
/// Attente après un changement dans le menu Démarrer (une installation écrit plusieurs fichiers).
const MENU_SETTLE: Duration = Duration::from_secs(3);

/// Réglages du fil.
#[derive(Debug, Clone)]
pub struct KbConfig {
    pub scan: ScanSettings,
    /// Scan complet au démarrage et toutes les `rescan` ; faux : base lue seulement (essais).
    pub scan_enabled: bool,
    pub rescan: Duration,
}

impl KbConfig {
    pub fn from_settings(s: &PilotSettings, dir: &std::path::Path) -> Self {
        Self {
            scan: ScanSettings {
                blacklist: s.sites_liste_noire.clone(),
                min_visits: s.sites_visites_min,
                days: s.sites_jours,
                tmp: dir.join("tmp"),
            },
            scan_enabled: true,
            rescan: Duration::from_secs(u64::from(s.rescan_minutes.max(1)) * 60),
        }
    }
}

enum KbMsg {
    Alias(Alias),
    Forget(String),
    Success(String),
    #[allow(dead_code)] // `KbHandle::rescan`, pour la partie B (délégation) et les menus.
    Rescan,
    Shutdown,
}

struct Shared {
    index: RwLock<Arc<Index>>,
    swap: Mutex<()>,
    dir: Option<PathBuf>,
    /// Index enregistré chargé au moins une fois (ou base inutilisable).
    loaded: std::sync::atomic::AtomicBool,
}

/// Poignée de la base (clonable).
#[derive(Clone)]
pub struct KbHandle {
    shared: Arc<Shared>,
    tx: Sender<KbMsg>,
    #[allow(dead_code)] // lu par `shutdown`.
    thread: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl KbHandle {
    /// Démarre le fil `sv-connaissance` sur le dossier `dir` (`pc.sqlite`, `PC.md`). L'index
    /// enregistré est chargé tout de suite par le fil, le scan suit.
    pub fn spawn(cfg: KbConfig, dir: PathBuf) -> Result<Self> {
        let (tx, rx) = unbounded();
        let shared = Arc::new(Shared {
            index: RwLock::new(Arc::new(Index::default())),
            swap: Mutex::new(()),
            dir: Some(dir.clone()),
            loaded: std::sync::atomic::AtomicBool::new(false),
        });
        let s2 = shared.clone();
        let thread = std::thread::Builder::new()
            .name("sv-connaissance".into())
            .spawn(move || run_guarded(&s2, &rx, &cfg, &dir))
            .context("création du fil sv-connaissance")?;
        Ok(Self { shared, tx, thread: Arc::new(Mutex::new(Some(thread))) })
    }

    /// Base fixe, sans fil ni enregistrement (tests, essais) : ce qui est appris reste en mémoire.
    #[allow(dead_code)] // API pour les essais et la partie B (délégation).
    pub fn detached(index: Index) -> Self {
        let (tx, _rx) = unbounded();
        let shared = Arc::new(Shared { index: RwLock::new(Arc::new(index)), swap: Mutex::new(()), dir: None, loaded: std::sync::atomic::AtomicBool::new(true) });
        Self { shared, tx, thread: Arc::new(Mutex::new(None)) }
    }

    /// Attend (au plus `timeout`) le premier chargement de l'index enregistré ; vrai s'il est fait.
    /// Jamais dans le fil audio ni le pilote : pour l'essai sans micro et les tests.
    pub fn wait_loaded(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while !self.shared.loaded.load(std::sync::atomic::Ordering::SeqCst) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    /// Index en mémoire (copie partagée : à garder le temps d'une résolution).
    pub fn index(&self) -> Arc<Index> {
        self.shared.index.read().map(|g| g.clone()).unwrap_or_else(|e| e.into_inner().clone())
    }

    /// Modifie l'index en mémoire (copie modifiée puis remplacée) et envoie `msg` au fil.
    fn patch(&self, f: impl FnOnce(&mut Index), msg: KbMsg) {
        let _g = self.shared.swap.lock().unwrap_or_else(|e| e.into_inner());
        let mut idx = (*self.index()).clone();
        f(&mut idx);
        match self.shared.index.write() {
            Ok(mut w) => *w = Arc::new(idx),
            Err(e) => *e.into_inner() = Arc::new(idx),
        }
        let _ = self.tx.send(msg);
    }

    /// Ajoute (ou remplace) un alias.
    pub fn learn(&self, a: Alias) {
        let a2 = a.clone();
        self.patch(|i| i.set_alias(a2), KbMsg::Alias(a));
    }

    /// Supprime un alias ; renvoie celui qui existait.
    pub fn forget(&self, key: &str) -> Option<Alias> {
        let old = self.index().aliases.iter().find(|a| a.key == key).cloned()?;
        let k = key.to_string();
        self.patch(|i| drop(i.remove_alias(&k)), KbMsg::Forget(key.to_string()));
        Some(old)
    }

    /// Ouverture réussie de `target` (`QuickCommand::learn_key`) : score augmenté.
    pub fn success(&self, target: &str) {
        let t = target.to_string();
        self.patch(|i| *i.success.entry(t).or_default() += 1, KbMsg::Success(target.to_string()));
    }

    /// Scan complet demandé (hors calendrier).
    #[allow(dead_code)] // API pour la partie B (délégation) et les menus.
    pub fn rescan(&self) {
        let _ = self.tx.send(KbMsg::Rescan);
    }

    /// `PC.md` (None pour une base détachée).
    pub fn pc_md_path(&self) -> Option<PathBuf> {
        self.shared.dir.as_ref().map(|d| d.join("PC.md"))
    }

    /// Demande l'arrêt du fil sans l'attendre (arrêt de Sooavoice : un scan en cours n'est pas
    /// attendu).
    pub fn request_stop(&self) {
        let _ = self.tx.send(KbMsg::Shutdown);
    }

    /// Arrête le fil (attend la fin du scan en cours).
    #[allow(dead_code)] // API pour les essais et la partie B (délégation).
    pub fn shutdown(&self) {
        let _ = self.tx.send(KbMsg::Shutdown);
        let t = self.thread.lock().ok().and_then(|mut g| g.take());
        if let Some(t) = t {
            let _ = t.join();
        }
    }
}

/// Scan complet synchrone dans `dir` (sous-commande `connaissance`) : base, `PC.md`, index.
pub fn scan_now(cfg: &KbConfig, dir: &std::path::Path) -> Result<(ScanReport, Index)> {
    std::fs::create_dir_all(dir).with_context(|| format!("dossier {}", dir.display()))?;
    let mut store = Store::open(&dir.join("pc.sqlite")).context("ouverture de la base")?;
    let report = scan::full_scan(&mut store, &cfg.scan);
    let index = store.load_index(&cfg.scan.blacklist).context("lecture de la base")?;
    export::write(&index, &dir.join("PC.md")).context("écriture de PC.md")?;
    Ok((report, index))
}

fn run_guarded(shared: &Arc<Shared>, rx: &Receiver<KbMsg>, cfg: &KbConfig, dir: &std::path::Path) {
    let mut panics = 0;
    loop {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(shared, rx, cfg, dir, panics == 0))) {
            Ok(()) => break,
            Err(e) => {
                panics += 1;
                let what = e.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| e.downcast_ref::<String>().cloned()).unwrap_or_default();
                error!(paniques = panics, "sv-connaissance : panique rattrapée ({what})");
                if panics >= MAX_PANICS {
                    error!("sv-connaissance : trop de paniques, fil arrêté (l'index en mémoire reste utilisable)");
                    break;
                }
            }
        }
    }
    debug!("sv-connaissance terminé");
}

/// Applique un message à la base ; vrai pour l'arrêt. `changed` : alias modifiés (rechargement).
fn apply(store: &mut Option<Store>, m: KbMsg, changed: &mut bool, rescan: &mut bool) -> bool {
    let warn_err = |what: &str, r: rusqlite::Result<()>| {
        if let Err(e) = r {
            warn!("connaissance : {what} non enregistré : {e}");
        }
    };
    match m {
        KbMsg::Alias(a) => {
            if let Some(s) = store {
                warn_err("alias", s.put_alias(&a));
            }
            *changed = true;
        }
        KbMsg::Forget(k) => {
            if let Some(s) = store {
                warn_err("oubli", s.delete_alias(&k).map(|_| ()));
            }
            *changed = true;
        }
        KbMsg::Success(t) => {
            if let Some(s) = store {
                warn_err("succès", s.add_success(&t));
            }
        }
        KbMsg::Rescan => *rescan = true,
        KbMsg::Shutdown => return true,
    }
    false
}

/// Sous le verrou `swap` : messages en attente enregistrés, index rechargé et remplacé, `PC.md`
/// réécrit. Vrai si un arrêt a été demandé entre-temps.
fn reload(shared: &Shared, rx: &Receiver<KbMsg>, store: &mut Option<Store>, cfg: &KbConfig, dir: &std::path::Path, rescan: &mut bool) -> bool {
    let _g = shared.swap.lock().unwrap_or_else(|e| e.into_inner());
    let mut stop = false;
    let mut changed = false;
    while let Ok(m) = rx.try_recv() {
        stop |= apply(store, m, &mut changed, rescan);
    }
    let Some(s) = store else { return stop };
    let started = Instant::now();
    match s.load_index(&cfg.scan.blacklist) {
        Ok(idx) => {
            debug!(elements = idx.len(), profils = idx.profiles.len(), alias = idx.aliases.len(), ms = started.elapsed().as_millis() as u64, "connaissance : index rechargé");
            if let Err(e) = export::write(&idx, &dir.join("PC.md")) {
                warn!("connaissance : PC.md non écrit : {e}");
            }
            match shared.index.write() {
                Ok(mut w) => *w = Arc::new(idx),
                Err(e) => *e.into_inner() = Arc::new(idx),
            }
        }
        Err(e) => warn!("connaissance : base illisible : {e}"),
    }
    stop
}

fn run(shared: &Arc<Shared>, rx: &Receiver<KbMsg>, cfg: &KbConfig, dir: &std::path::Path, first: bool) {
    let mut store = match Store::open(&dir.join("pc.sqlite")) {
        Ok(s) => Some(s),
        Err(e) => {
            warn!("connaissance : base {} inutilisable : {e} (index vide)", dir.join("pc.sqlite").display());
            None
        }
    };
    if first {
        // Copies complètes de l'historique laissées par un arrêt brutal (PC éteint pendant un
        // scan) : supprimées tout de suite, aucun scan ne tourne encore.
        scan::remove_copies(&cfg.scan.tmp, Duration::ZERO);
    }
    let mut rescan = false;
    let stop = reload(shared, rx, &mut store, cfg, dir, &mut rescan);
    shared.loaded.store(true, std::sync::atomic::Ordering::SeqCst);
    if stop {
        return;
    }
    let mut next_full = if cfg.scan_enabled && first { Some(Instant::now()) } else if cfg.scan_enabled { Some(Instant::now() + cfg.rescan) } else { None };
    let watch = if cfg.scan_enabled { watch::Watch::new(&scan::start_menu_dirs()) } else { watch::Watch::default() };
    let mut menu_due: Option<Instant> = None;
    loop {
        let mut changed = false;
        let mut stop = false;
        match rx.recv_timeout(STEP) {
            Ok(m) => stop = apply(&mut store, m, &mut changed, &mut rescan),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => stop = true,
        }
        if stop {
            break;
        }
        if changed && reload(shared, rx, &mut store, cfg, dir, &mut rescan) {
            break;
        }
        if watch.changed() {
            debug!("connaissance : menu Démarrer modifié");
            menu_due = Some(Instant::now() + MENU_SETTLE);
        }
        let now = Instant::now();
        if rescan || next_full.is_some_and(|t| now >= t) {
            rescan = false;
            menu_due = None;
            if let Some(s) = &mut store {
                let started = Instant::now();
                let r = scan::full_scan(s, &cfg.scan);
                info!(ms = started.elapsed().as_millis() as u64, "connaissance : scan complet ({})", r.summary());
                for e in &r.errors {
                    warn!("connaissance : {e}");
                }
            }
            next_full = cfg.scan_enabled.then(|| Instant::now() + cfg.rescan);
            if reload(shared, rx, &mut store, cfg, dir, &mut rescan) {
                break;
            }
        } else if menu_due.is_some_and(|t| now >= t) {
            menu_due = None;
            if let Some(s) = &mut store {
                let mut r = ScanReport::default();
                scan::scan_start_menu_into(s, &mut r);
                info!("connaissance : menu Démarrer relu ({})", r.summary());
            }
            if reload(shared, rx, &mut store, cfg, dir, &mut rescan) {
                break;
            }
        }
    }
}

/// Surveillance des dossiers du menu Démarrer (`FindFirstChangeNotificationW`, sous-dossiers
/// compris) : une application installée devient lançable en quelques secondes.
mod watch {
    use std::path::PathBuf;
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows::Win32::Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FindCloseChangeNotification, FindFirstChangeNotificationW,
        FindNextChangeNotification,
    };
    use windows::Win32::System::Threading::WaitForSingleObject;
    use windows::core::HSTRING;

    #[derive(Default)]
    pub struct Watch(Vec<HANDLE>);

    // SAFETY : les poignées de notification ne sont utilisées que par le fil propriétaire.
    unsafe impl Send for Watch {}

    impl Watch {
        pub fn new(dirs: &[PathBuf]) -> Self {
            let mut v = Vec::new();
            for d in dirs {
                // SAFETY : chaîne valide le temps de l'appel ; poignée fermée au Drop.
                match unsafe { FindFirstChangeNotificationW(&HSTRING::from(d.as_os_str()), true, FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME) } {
                    Ok(h) if !h.is_invalid() => v.push(h),
                    Ok(_) => tracing::warn!("connaissance : surveillance impossible de {}", d.display()),
                    Err(e) => tracing::warn!("connaissance : surveillance impossible de {} : {e}", d.display()),
                }
            }
            Self(v)
        }

        /// Vrai si un dossier a changé depuis le dernier appel (non bloquant).
        pub fn changed(&self) -> bool {
            let mut any = false;
            for h in &self.0 {
                // SAFETY : poignée valide (ouverte par `new`, fermée au Drop seulement).
                unsafe {
                    if WaitForSingleObject(*h, 0) == WAIT_OBJECT_0 {
                        any = true;
                        let _ = FindNextChangeNotification(*h);
                    }
                }
            }
            any
        }
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            for h in &self.0 {
                // SAFETY : poignée ouverte par `new`, fermée une seule fois.
                unsafe {
                    let _ = FindCloseChangeNotification(*h);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pilot::kb::AliasTarget;

    fn cfg(dir: &std::path::Path) -> KbConfig {
        let mut c = KbConfig::from_settings(&PilotSettings::default(), dir);
        c.scan_enabled = false;
        c
    }

    /// Alias et succès enregistrés par le fil, retrouvés au redémarrage ; `PC.md` écrit.
    #[test]
    fn persistance_par_le_fil() {
        let dir = std::env::temp_dir().join(format!("sooavoice-kb-fil-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let kb = KbHandle::spawn(cfg(&dir), dir.clone()).unwrap();
        kb.learn(Alias { key: "crm".into(), name: "mon CRM".into(), target: AliasTarget::Site("https://app.exemple.fr/".into()), label: "app.exemple.fr".into() });
        assert!(kb.index().alias("crm").is_some(), "appliqué tout de suite en mémoire");
        kb.success("app.exemple.fr");
        kb.learn(Alias { key: "temp".into(), name: "temp".into(), target: AliasTarget::Shell("notepad.exe".into()), label: "Bloc-notes".into() });
        assert_eq!(kb.forget("temp").map(|a| a.label), Some("Bloc-notes".into()));
        assert!(kb.forget("temp").is_none());
        kb.shutdown();
        let kb = KbHandle::spawn(cfg(&dir), dir.clone()).unwrap();
        assert!(kb.wait_loaded(Duration::from_secs(10)));
        let idx = kb.index();
        assert_eq!(idx.aliases.len(), 1);
        assert_eq!(idx.alias("mon crm").map(|a| a.label.as_str()), Some("app.exemple.fr"));
        assert_eq!(idx.success.get("app.exemple.fr"), Some(&1));
        let md = std::fs::read_to_string(kb.pc_md_path().unwrap()).unwrap();
        assert!(md.contains("- mon CRM → app.exemple.fr"), "{md}");
        assert!(!md.contains("https://"), "{md}");
        kb.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn base_detachee() {
        let kb = KbHandle::detached(crate::pilot::kb::tests::sample());
        assert!(kb.pc_md_path().is_none());
        kb.success(r"C:\Menu\Alpha Lite.lnk");
        assert_eq!(kb.index().success.get(r"C:\Menu\Alpha Lite.lnk"), Some(&1));
        kb.shutdown();
    }
}

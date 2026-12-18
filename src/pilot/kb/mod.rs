//! Base de connaissance du PC pour le mode pilote
//! (docs/superpowers/specs/2026-12-18-pilote-connaissance-delegation-design.md, partie A).
//!
//! Ce que contient CE PC, pour ouvrir juste du premier coup : applications (menu Démarrer,
//! Store, App Paths), sites visités souvent (domaines seulement, avec le profil Chrome où ils sont
//! le plus visités), profils Chrome, dossiers (accès rapide, récents, projets `dev\*`), plus ce que
//! le pilote apprend (alias, succès).
//!
//! - Stockage : SQLite `%LOCALAPPDATA%\Sooavoice\connaissance\pc.sqlite` (`store`), export
//!   lisible `PC.md` (`export`).
//! - Mise à jour : fil `sv-connaissance` (`worker`) : scan complet au démarrage puis toutes les
//!   `rescan_minutes`, surveillance des dossiers du menu Démarrer.
//! - Lecture : `Index` en mémoire (copie partagée `Arc`), jamais de requête SQLite pendant la
//!   résolution d'un ordre : quelques millisecondes au plus.
//!
//! API pour les autres modules (délégation à Claude, partie B) : `KbHandle::index()` puis
//! `Index::resolve_folder` (dossier nommé à la voix), `Index::resolve_profile` (profil Chrome),
//! `Index::resolve` (tout élément), `Index::alias`, `KbHandle::pc_md_path()`.

pub mod chrome;
pub mod export;
pub mod fuzzy;
pub mod learn;
pub mod privacy;
pub mod scan;
pub mod store;
mod worker;

use std::collections::HashMap;

pub use worker::{KbConfig, KbHandle, scan_now};

use crate::voicecmd::normalize;

/// Nature d'un élément connu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    App,
    Folder,
    File,
    Site,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::App => "app",
            Kind::Folder => "dossier",
            Kind::File => "fichier",
            Kind::Site => "site",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "app" => Kind::App,
            "dossier" => Kind::Folder,
            "fichier" => Kind::File,
            "site" => Kind::Site,
            _ => return None,
        })
    }

    /// Priorité à score égal : une application installée avant un dossier, avant un site.
    fn rank(self) -> u8 {
        match self {
            Kind::App => 0,
            Kind::Folder => 1,
            Kind::File => 2,
            Kind::Site => 3,
        }
    }
}

/// Élément connu du PC.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub kind: Kind,
    /// Nom affiché (« Affinity Photo 2 », « Factures », titre ou hôte d'un site).
    pub name: String,
    /// Cible : `ShellExecute` (raccourci .lnk, `shell:AppsFolder\…`, exe, chemin) ou hôte d'un site.
    pub target: String,
    /// Source du scan (« demarrer », « store », « apppaths », « historique », « projets »,
    /// « acces-rapide », « recents »).
    pub source: String,
    /// Sites : visites sur la période ; autres : 0.
    pub visits: u32,
    /// Sites : profil Chrome (dossier) où le site est le plus visité ; None : navigateur par défaut.
    pub profile: Option<String>,
}

/// Profil Chrome.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    /// Dossier du profil (« Default », « Profile 5 »), argument de `--profile-directory`.
    pub dir: String,
    /// Noms reconnus (nom du profil, du raccourci, du compte, domaine du compte).
    pub names: Vec<String>,
    /// Visites des sites gardés dans ce profil (départage des doublons de noms).
    pub visits: u32,
}

impl Profile {
    /// Nom affiché : le premier nom, sinon le dossier.
    pub fn label(&self) -> &str {
        self.names.first().map(String::as_str).unwrap_or(&self.dir)
    }
}

/// Ce que désigne un alias appris.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AliasTarget {
    /// Cible `ShellExecute` (application, dossier, fichier).
    Shell(String),
    /// Site : adresse `https://hôte/`.
    Site(String),
    /// Profil Chrome (dossier).
    Profile(String),
}

impl AliasTarget {
    pub fn kind_str(&self) -> &'static str {
        match self {
            AliasTarget::Shell(_) => "shell",
            AliasTarget::Site(_) => "site",
            AliasTarget::Profile(_) => "profil",
        }
    }

    pub fn value(&self) -> &str {
        match self {
            AliasTarget::Shell(v) | AliasTarget::Site(v) | AliasTarget::Profile(v) => v,
        }
    }

    pub fn from_parts(kind: &str, value: String) -> Option<Self> {
        Some(match kind {
            "shell" => AliasTarget::Shell(value),
            "site" => AliasTarget::Site(value),
            "profil" => AliasTarget::Profile(value),
            _ => return None,
        })
    }
}

/// Alias appris (« Retiens : mon CRM, c'est app.exemple.fr »).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alias {
    /// Nom normalisé, sans article ni possessif en tête (« crm »).
    pub key: String,
    /// Nom tel que dit (« mon CRM »).
    pub name: String,
    pub target: AliasTarget,
    /// Libellé de la cible pour la bulle et `PC.md` (« app.exemple.fr », « profil Travail »).
    pub label: String,
}

/// Élément avec ses noms de correspondance précalculés.
#[derive(Debug, Clone)]
struct Indexed {
    entry: Entry,
    keys: Vec<String>,
}

/// Index en mémoire de la base (copie partagée, remplacée après chaque scan).
#[derive(Debug, Clone, Default)]
pub struct Index {
    entries: Vec<Indexed>,
    pub profiles: Vec<Profile>,
    pub aliases: Vec<Alias>,
    /// Ouvertures réussies par cible (`QuickCommand::learn_key`).
    pub success: HashMap<String, u32>,
    /// chrome.exe trouvé au dernier scan.
    pub chrome_exe: Option<String>,
}

/// Seuil par défaut de la correspondance floue (`[pilot] seuil_correspondance`).
pub const DEFAULT_THRESHOLD: f64 = 0.8;

/// Score d'un nom dérivé identique (sans version, hôte sans « www »…) : décisif, mais sous le nom
/// complet identique.
const DERIVED_EXACT: f64 = 0.97;

/// Score minimal d'un nom « exact » (identique, sans espaces, mots dans un autre ordre, dérivé).
pub const EXACT_ONLY: f64 = 0.95;

/// Sources des dossiers où Claude peut être lancé sans alias (projets, accès rapide).
const WORK_FOLDER_SOURCES: &[&str] = &["projets", "acces-rapide"];

/// Écart de score sous lequel deux éléments partiels ou flous sont ex aequo (doute).
const TIE: f64 = 0.02;

/// Noms de correspondance d'un site : hôte normalisé (« app exemple fr »), sans « www », nom de
/// domaine (« exemple »), sous-domaine + nom (« app exemple »), titre de l'accueil court.
pub fn site_keys(host: &str, title: Option<&str>) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    let mut push = |k: String| {
        if !k.is_empty() && !keys.contains(&k) {
            keys.push(k);
        }
    };
    let bare = privacy::site_key(host);
    push(normalize(host));
    push(normalize(bare));
    let labels: Vec<&str> = bare.split('.').collect();
    if labels.len() >= 2 {
        let mut i = labels.len() - 2;
        if i > 0 && matches!(labels[i], "co" | "com" | "gouv" | "org") && labels[labels.len() - 1].len() == 2 {
            i -= 1;
        }
        push(normalize(labels[i]));
        if i > 0 {
            push(normalize(&labels[..=i].join(" ")));
        }
    }
    if let Some(t) = title {
        let n = normalize(t);
        if !n.is_empty() && n.split(' ').count() <= 4 {
            push(n);
        }
    }
    keys
}

impl Index {
    /// Construit l'index (profils, alias, succès à part) ; les doublons d'applications (même nom,
    /// plusieurs sources) gardent la première source dans l'ordre menu Démarrer, Store, App Paths.
    pub fn new(mut entries: Vec<Entry>, profiles: Vec<Profile>, aliases: Vec<Alias>, success: HashMap<String, u32>, chrome_exe: Option<String>) -> Self {
        let src_rank = |s: &str| match s {
            "demarrer" => 0,
            "store" => 1,
            "apppaths" => 2,
            _ => 3,
        };
        entries.sort_by(|a, b| a.kind.rank().cmp(&b.kind.rank()).then(src_rank(&a.source).cmp(&src_rank(&b.source))).then(b.visits.cmp(&a.visits)));
        let mut seen_apps: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut seen_targets: std::collections::HashSet<(Kind, String)> = std::collections::HashSet::new();
        let mut out = Vec::with_capacity(entries.len());
        for e in entries {
            let keys = match e.kind {
                Kind::Site => site_keys(&e.target, (e.name != e.target).then_some(e.name.as_str())),
                _ => fuzzy::name_keys(&e.name),
            };
            if keys.is_empty() {
                continue;
            }
            let t = (e.kind, e.target.to_lowercase());
            if seen_targets.contains(&t) {
                continue;
            }
            if e.kind == Kind::App && !seen_apps.insert(keys[0].clone()) {
                continue;
            }
            seen_targets.insert(t);
            out.push(Indexed { entry: e, keys });
        }
        Self { entries: out, profiles, aliases, success, chrome_exe }
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().map(|i| &i.entry)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.profiles.is_empty() && self.aliases.is_empty()
    }

    /// Usage d'un élément : visites + 5 par ouverture réussie.
    pub fn usage(&self, e: &Entry) -> u32 {
        let key = match e.kind {
            Kind::Site => privacy::site_key(&e.target).to_string(),
            _ => e.target.clone(),
        };
        e.visits.saturating_add(self.success.get(&key).copied().unwrap_or(0).saturating_mul(5))
    }

    /// Élément désigné par `spoken` (tel que dit, normalisé ici) parmi les natures `kinds`
    /// (toutes si vide). Exact d'abord ; partiel ou flou seulement au-dessus de `threshold` et
    /// sans ex aequo (sinon : None, dans le doute rien n'est lancé).
    pub fn resolve(&self, spoken: &str, kinds: &[Kind], threshold: f64) -> Option<&Entry> {
        self.resolve_by(spoken, |e| kinds.is_empty() || kinds.contains(&e.kind), threshold)
    }

    /// `resolve` parmi les éléments que `keep` accepte.
    fn resolve_by(&self, spoken: &str, keep: impl Fn(&Entry) -> bool, threshold: f64) -> Option<&Entry> {
        let q = normalize(spoken);
        if q.is_empty() {
            return None;
        }
        let mut cands: Vec<(f64, &Entry)> = self
            .entries
            .iter()
            .filter(|i| keep(&i.entry))
            .filter_map(|i| {
                // Nom complet identique : 1 ; nom dérivé identique (sans version, sans « www ») : 0,97,
                // pour que « Python » préfère l'appli « Python » à « Python 3.12 (64 bits) ».
                let s = i
                    .keys
                    .iter()
                    .enumerate()
                    .map(|(n, k)| match fuzzy::score(&q, k) {
                        s if n > 0 && s >= 1.0 => DERIVED_EXACT,
                        s => s,
                    })
                    .fold(0.0, f64::max);
                (s >= threshold).then_some((s, &i.entry))
            })
            .collect();
        if cands.is_empty() {
            return None;
        }
        cands.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.1.kind.rank().cmp(&b.1.kind.rank()))
                .then(self.usage(b.1).cmp(&self.usage(a.1)))
        });
        let (top_score, top) = cands[0];
        if top_score >= 0.95 {
            return Some(top);
        }
        // Partiel ou flou : les éléments presque aussi proches sont ex aequo ; l'usage les départage
        // s'il est net (au moins 5 et deux fois plus que chacun des autres), sinon doute → None.
        let group: Vec<&Entry> = cands.iter().filter(|(s, _)| *s >= top_score - TIE).map(|(_, e)| *e).collect();
        let best = group.iter().copied().max_by_key(|e| self.usage(e)).unwrap_or(top);
        let u = self.usage(best);
        // Rivaux : les ex aequo, plus les éléments dont le nom COMMENCE par le nom dit, même trop
        // longs pour le seuil (« Windows » : « Windows PowerShell », « Windows Media Player »… face
        // à « Outils Windows »).
        let word_prefix = format!("{q} ");
        let family = self
            .entries
            .iter()
            .filter(|i| keep(&i.entry))
            .filter(|i| i.keys.iter().any(|k| k.starts_with(&word_prefix)))
            .map(|i| &i.entry);
        let contested = group
            .iter()
            .copied()
            .chain(family)
            .any(|e| e.target != best.target && !(u >= 5 && u >= self.usage(e).saturating_mul(2)));
        if contested {
            return None;
        }
        Some(best)
    }

    /// Dossier (accès rapide, récents, projets `dev\*`) nommé à la voix (« dans Sooavoice »).
    pub fn resolve_folder(&self, spoken: &str, threshold: f64) -> Option<&Entry> {
        if let Some(Alias { target: AliasTarget::Shell(t), .. }) = self.alias(spoken)
            && let Some(e) = self.entries().find(|e| e.kind == Kind::Folder && e.target.eq_ignore_ascii_case(t))
        {
            return Some(e);
        }
        self.resolve(spoken, &[Kind::Folder], threshold)
    }

    /// Dossier de travail d'une délégation à Claude, lancé en mode « tout autorisé » : alias appris
    /// (choix explicite), sinon projets `dev\*` et accès rapide seulement (jamais un dossier récent :
    /// Téléchargements, archive décompressée, dépôt inconnu). `fuzzy` : correspondance floue permise
    /// (dossier marqué, « dans le dossier X ») ; sinon nom exact ou dérivé exact (« dans le code »
    /// n'est pas le dossier « codex »).
    pub fn resolve_work_folder(&self, spoken: &str, fuzzy: bool, threshold: f64) -> Option<&Entry> {
        if let Some(Alias { target: AliasTarget::Shell(t), .. }) = self.alias(spoken)
            && let Some(e) = self.entries().find(|e| e.kind == Kind::Folder && e.target.eq_ignore_ascii_case(t))
        {
            return Some(e);
        }
        let threshold = if fuzzy { threshold } else { threshold.max(EXACT_ONLY) };
        self.resolve_by(spoken, |e| e.kind == Kind::Folder && WORK_FOLDER_SOURCES.contains(&e.source.as_str()), threshold)
    }

    /// Site connu par son hôte (avec ou sans « www. »).
    pub fn site(&self, host: &str) -> Option<&Entry> {
        let k = privacy::site_key(&host.to_ascii_lowercase()).to_string();
        self.entries().find(|e| e.kind == Kind::Site && privacy::site_key(&e.target) == k)
    }

    /// Alias appris pour ce nom (tel que dit ; articles et possessifs en tête ignorés).
    pub fn alias(&self, spoken: &str) -> Option<&Alias> {
        let key = learn::alias_key(spoken);
        if key.is_empty() {
            return None;
        }
        self.aliases.iter().find(|a| a.key == key)
    }

    /// Profil Chrome nommé à la voix : alias de profil, puis noms reconnus (exacts, puis flous) ;
    /// doublon de nom : le profil le plus visité l'emporte.
    pub fn resolve_profile(&self, spoken: &str) -> Option<&Profile> {
        if let Some(Alias { target: AliasTarget::Profile(dir), .. }) = self.alias(spoken)
            && let Some(p) = self.profiles.iter().find(|p| &p.dir == dir)
        {
            return Some(p);
        }
        let q = normalize(spoken);
        if q.is_empty() {
            return None;
        }
        let mut best: Option<(f64, &Profile)> = None;
        for p in &self.profiles {
            let s = p
                .names
                .iter()
                .chain(std::iter::once(&p.dir))
                .map(|n| fuzzy::score(&q, &normalize(n)))
                .fold(0.0, f64::max);
            if s < 0.85 {
                continue;
            }
            let better = match best {
                None => true,
                Some((bs, bp)) => s > bs + 1e-9 || ((s - bs).abs() < 1e-9 && p.visits > bp.visits),
            };
            if better {
                best = Some((s, p));
            }
        }
        best.map(|(_, p)| p)
    }

    /// Profil où un site est le plus visité (None : inconnu, ou plus visité dans Edge).
    pub fn site_profile(&self, host: &str) -> Option<&str> {
        self.site(host).and_then(|e| e.profile.as_deref())
    }

    /// Remplace (ou ajoute) un alias.
    pub fn set_alias(&mut self, a: Alias) {
        self.aliases.retain(|x| x.key != a.key);
        self.aliases.push(a);
    }

    /// Supprime un alias ; renvoie celui qui a été supprimé.
    pub fn remove_alias(&mut self, key: &str) -> Option<Alias> {
        let i = self.aliases.iter().position(|a| a.key == key)?;
        Some(self.aliases.remove(i))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn app(name: &str, target: &str) -> Entry {
        Entry { kind: Kind::App, name: name.into(), target: target.into(), source: "demarrer".into(), visits: 0, profile: None }
    }

    pub fn site(host: &str, title: Option<&str>, visits: u32, profile: Option<&str>) -> Entry {
        Entry {
            kind: Kind::Site,
            name: title.unwrap_or(host).into(),
            target: host.into(),
            source: "historique".into(),
            visits,
            profile: profile.map(String::from),
        }
    }

    pub fn folder(name: &str, path: &str) -> Entry {
        Entry { kind: Kind::Folder, name: name.into(), target: path.into(), source: "acces-rapide".into(), visits: 0, profile: None }
    }

    pub fn profile(dir: &str, names: &[&str], visits: u32) -> Profile {
        Profile { dir: dir.into(), names: names.iter().map(|s| s.to_string()).collect(), visits }
    }

    /// Base fictive des tests (aucune donnée réelle).
    pub fn sample() -> Index {
        Index::new(
            vec![
                app("Affinity Photo 2", r"C:\Menu\Affinity Photo 2.lnk"),
                app("Star Wars Outlaws", r"C:\Menu\Star Wars Outlaws.lnk"),
                app("Adobe Acrobat", r"C:\Menu\Adobe Acrobat.lnk"),
                app("Spotify", r"shell:AppsFolder\SpotifyAB.Spotify"),
                Entry { source: "store".into(), ..app("Spotify", r"shell:AppsFolder\Doublon") },
                app("Visual Studio 2022", r"C:\Menu\VS2022.lnk"),
                app("Visual Studio Code", r"C:\Menu\Code.lnk"),
                app("Outil Alpha Pro", r"C:\Menu\Alpha Pro.lnk"),
                app("Outil Alpha Lite", r"C:\Menu\Alpha Lite.lnk"),
                site("www.malt.fr", Some("Malt"), 40, Some("Profile 5")),
                site("www.vinted.fr", None, 25, Some("Default")),
                site("app.sooatek.com", None, 30, Some("Profile 5")),
                site("www.sooatek.com", None, 8, Some("Default")),
                site("outil.dev", None, 12, None),
                folder("sooavoice", r"C:\Users\x\dev\sooavoice"),
                folder("Factures", r"D:\Compta\Factures"),
            ],
            vec![
                profile("Default", &["Personne 1", "Jean"], 100),
                profile("Profile 5", &["Travail", "dexyu"], 300),
                profile("Profile 7", &["Sooatek", "sooatek"], 20),
                profile("Profile 8", &["Sooatek"], 90),
            ],
            vec![Alias { key: "developpeur".into(), name: "développeur".into(), target: AliasTarget::Profile("Profile 5".into()), label: "profil Travail".into() }],
            HashMap::new(),
            Some(r"C:\Chrome\chrome.exe".into()),
        )
    }

    fn target<'a>(i: &'a Index, s: &str) -> Option<&'a str> {
        i.resolve(s, &[], DEFAULT_THRESHOLD).map(|e| e.target.as_str())
    }

    #[test]
    fn resolution_floue() {
        let i = sample();
        assert_eq!(target(&i, "Affinity"), Some(r"C:\Menu\Affinity Photo 2.lnk"));
        assert_eq!(target(&i, "affinity photo"), Some(r"C:\Menu\Affinity Photo 2.lnk"));
        assert_eq!(target(&i, "Malte"), Some("www.malt.fr"));
        assert_eq!(target(&i, "malt.fr"), Some("www.malt.fr"));
        assert_eq!(target(&i, "Vinted"), Some("www.vinted.fr"));
        assert_eq!(target(&i, "acrobat"), Some(r"C:\Menu\Adobe Acrobat.lnk"));
        // Doublon de nom (menu Démarrer et Store) : le menu Démarrer.
        assert_eq!(target(&i, "spotify"), Some(r"shell:AppsFolder\SpotifyAB.Spotify"));
        assert_eq!(i.entries().filter(|e| e.name == "Spotify").count(), 1);
        // Jamais une autre application que celle dite.
        assert_eq!(target(&i, "Star"), None);
        assert_eq!(target(&i, "Outlaws"), None);
        assert_eq!(target(&i, "Steam"), None);
        assert_eq!(target(&i, "Photoshop"), None);
        // Version ignorée : « Visual Studio » est Visual Studio 2022 (pas Visual Studio Code).
        assert_eq!(target(&i, "Visual Studio"), Some(r"C:\Menu\VS2022.lnk"));
        // Deux applications aussi proches : doute, rien n'est lancé.
        assert_eq!(target(&i, "Outil Alpha"), None);
        // Nom au milieu d'un autre (« Acrobat » ~ « Adobe Acrobat ») : seulement si le nom dit ne
        // commence pas aussi d'autres noms (« Windows » : « Outils Windows », « Windows PowerShell »…).
        let extra = |more: &[Entry]| Index::new(sample().entries().cloned().chain(more.iter().cloned()).collect(), vec![], vec![], HashMap::new(), None);
        let outils = app("Outils Vexatron", r"C:\Menu\Outils Vexatron.lnk");
        let j = extra(&[outils.clone()]);
        assert_eq!(target(&j, "Vexatron"), Some(r"C:\Menu\Outils Vexatron.lnk"));
        let j = extra(&[outils, app("Vexatron Studio Pro Max", r"C:\Menu\Vexatron Studio.lnk"), app("Python", r"C:\Menu\Python.lnk"), app("Python 3.12 (64 bits)", r"C:\Menu\Python312.lnk")]);
        assert_eq!(target(&j, "Vexatron"), None);
        assert_eq!(target(&j, "Vexatron Studio Pro Max"), Some(r"C:\Menu\Vexatron Studio.lnk"));
        // Nom complet identique avant un nom sans version identique.
        assert_eq!(target(&j, "Python"), Some(r"C:\Menu\Python.lnk"));
        assert_eq!(target(&j, "Python 3.12"), Some(r"C:\Menu\Python312.lnk"));
        // Même nom de domaine, deux sites : le plus visité.
        assert_eq!(target(&i, "sooatek"), Some("app.sooatek.com"));
        assert_eq!(target(&i, "app sooatek"), Some("app.sooatek.com"));
        // Restreint aux dossiers.
        assert_eq!(i.resolve_folder("Sooavoice", DEFAULT_THRESHOLD).map(|e| e.target.as_str()), Some(r"C:\Users\x\dev\sooavoice"));
        assert_eq!(i.resolve_folder("factures", DEFAULT_THRESHOLD).map(|e| e.name.as_str()), Some("Factures"));
        assert_eq!(i.resolve_folder("Malt", DEFAULT_THRESHOLD), None);
        assert_eq!(i.site_profile("malt.fr"), Some("Profile 5"));
        assert_eq!(i.site_profile("outil.dev"), None);
    }

    /// L'usage (succès) départage deux candidats flous ex aequo.
    #[test]
    fn succes_departage() {
        let mut i = sample();
        assert_eq!(target(&i, "Outil Alpha"), None);
        i.success.insert(r"C:\Menu\Alpha Lite.lnk".into(), 3);
        assert_eq!(target(&i, "Outil Alpha"), Some(r"C:\Menu\Alpha Lite.lnk"));
    }

    /// Dossier de travail de Claude (« tout autorisé ») : projets et accès rapide, exacts sauf
    /// dossier marqué ; jamais un dossier récent sans alias.
    #[test]
    fn dossier_de_travail() {
        let mut entries: Vec<Entry> = sample().entries().cloned().collect();
        entries.push(Entry { source: "projets".into(), ..folder("codex", r"C:\Users\x\dev\codex") });
        entries.push(Entry { source: "recents".into(), ..folder("sooavoice-fix", r"C:\Users\x\Downloads\sooavoice-fix") });
        entries.push(Entry { source: "recents".into(), ..folder("Rapports", r"D:\Rapports") });
        let mut i = Index::new(entries, vec![], vec![], HashMap::new(), None);
        let w = |i: &Index, s: &str, fuzzy: bool| i.resolve_work_folder(s, fuzzy, DEFAULT_THRESHOLD).map(|e| e.target.clone());
        assert_eq!(w(&i, "Sooavoice", false).as_deref(), Some(r"C:\Users\x\dev\sooavoice"));
        assert_eq!(w(&i, "codex", false).as_deref(), Some(r"C:\Users\x\dev\codex"));
        // « dans le code » : pas le dossier « codex » sans marque explicite.
        assert_eq!(w(&i, "code", false), None);
        assert_eq!(w(&i, "code", true).as_deref(), Some(r"C:\Users\x\dev\codex"));
        // Dossier récent (téléchargé, décompressé) : jamais, même au nom exact.
        assert_eq!(w(&i, "sooavoice fix", false), None);
        assert_eq!(w(&i, "Rapports", true), None);
        // Sauf par un alias appris (choix explicite).
        i.set_alias(Alias { key: "rapports".into(), name: "rapports".into(), target: AliasTarget::Shell(r"D:\Rapports".into()), label: "Rapports".into() });
        assert_eq!(w(&i, "Rapports", false).as_deref(), Some(r"D:\Rapports"));
    }

    #[test]
    fn profils() {
        let i = sample();
        assert_eq!(i.resolve_profile("Travail").map(|p| p.dir.as_str()), Some("Profile 5"));
        assert_eq!(i.resolve_profile("Dexyu").map(|p| p.dir.as_str()), Some("Profile 5"));
        assert_eq!(i.resolve_profile("Jean").map(|p| p.dir.as_str()), Some("Default"));
        // Doublon de nom : le plus visité.
        assert_eq!(i.resolve_profile("Sooatek").map(|p| p.dir.as_str()), Some("Profile 8"));
        // Alias de profil.
        assert_eq!(i.resolve_profile("développeur").map(|p| p.dir.as_str()), Some("Profile 5"));
        assert_eq!(i.resolve_profile("le développeur").map(|p| p.dir.as_str()), Some("Profile 5"));
        assert_eq!(i.resolve_profile("Profile 7").map(|p| p.dir.as_str()), Some("Profile 7"));
        assert_eq!(i.resolve_profile("Inconnu"), None);
        assert_eq!(i.resolve_profile(""), None);
    }

    #[test]
    fn noms_de_site() {
        assert_eq!(site_keys("www.malt.fr", Some("Malt")), vec!["www malt fr".to_string(), "malt fr".into(), "malt".into()]);
        assert_eq!(site_keys("app.exemple.co.uk", None), vec!["app exemple co uk".to_string(), "exemple".into(), "app exemple".into()]);
    }

    #[test]
    fn alias_ajout_suppression() {
        let mut i = sample();
        i.set_alias(Alias { key: "crm".into(), name: "mon CRM".into(), target: AliasTarget::Site("https://app.sooatek.com/".into()), label: "app.sooatek.com".into() });
        assert!(i.alias("mon CRM").is_some());
        assert!(i.alias("CRM").is_some());
        assert_eq!(i.remove_alias("crm").map(|a| a.name), Some("mon CRM".into()));
        assert!(i.alias("crm").is_none());
        assert!(i.remove_alias("crm").is_none());
    }
}

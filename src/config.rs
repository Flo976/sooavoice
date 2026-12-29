//! Configuration (`%APPDATA%\Sooavoice\config.toml`) et dossiers de données.
//!
//! - Champ manquant → valeur par défaut (`#[serde(default)]` sur chaque section).
//! - Fichier illisible (TOML invalide) → renommé `config.toml.invalide-<date>`, défauts + avertissement.
//! - Valeurs absurdes (seuil VAD hors de ]0,1[, rétention nulle…) → ramenées à une valeur sûre + avertissement.
//! - Écriture atomique : fichier `.tmp` puis renommage remplaçant (`MoveFileExW` sous Windows).
//!
//! Rien de personnel n'est écrit dans le dépôt : tout vit dans `%APPDATA%` / `%LOCALAPPDATA%`.

use crate::types::*;
use anyhow::{Context, Result};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Nom du sous-dossier applicatif dans `%APPDATA%` et `%LOCALAPPDATA%`.
pub const APP_DIR_NAME: &str = "Sooavoice";
/// Nom du fichier de configuration dans `data_dir()`.
pub const CONFIG_FILE_NAME: &str = "config.toml";

/// Version courante du format de configuration (migrations dans `migrate`).
pub const CONFIG_VERSION: u32 = 2;

fn legacy_version() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    /// Absent dans les fichiers écrits avant la version 2 (valeur 1).
    #[serde(default = "legacy_version")]
    pub version: u32,
    pub hotkeys: HotkeySettings,
    pub audio: AudioSettings,
    pub vad: VadSettings,
    pub engine: EngineSettings,
    pub injection: InjectionSettings,
    pub ui: UiSettings,
    pub history: HistorySettings,
    pub commands: CommandSettings,
    pub log: LogSettings,
    /// Mode réunion.
    pub meeting: MeetingSettings,
    /// Mode pilote (ordres vocaux exécutés sur l'écran).
    pub pilot: PilotSettings,
    /// Correcteur local (« Amboary »).
    pub correcteur: CorrectorSettings,
    /// Mises à jour de Sooavoice.
    pub maj: MajSettings,
    /// Relais appairés (machines Linux atteintes par Synergy). Dernier champ : tableaux `[[relays]]`.
    pub relays: Vec<RelaySettings>,
    /// Vrai si `migrate` a modifié des réglages au chargement (à réenregistrer).
    #[serde(skip)]
    pub migrated: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            hotkeys: Default::default(),
            audio: Default::default(),
            vad: Default::default(),
            engine: Default::default(),
            injection: Default::default(),
            ui: Default::default(),
            history: Default::default(),
            commands: Default::default(),
            log: Default::default(),
            meeting: Default::default(),
            pilot: Default::default(),
            correcteur: Default::default(),
            maj: Default::default(),
            relays: Vec::new(),
            migrated: false,
        }
    }
}

// ------------------------------------------------------------------ dossiers

/// Dossier « itinérant » de l'utilisateur (`%APPDATA%`), repli sur `%USERPROFILE%\AppData\Roaming`.
fn roaming_base() -> Result<PathBuf> {
    base_dir("APPDATA", &["AppData", "Roaming"])
}

/// Dossier local de l'utilisateur (`%LOCALAPPDATA%`), repli sur `%USERPROFILE%\AppData\Local`.
fn local_base() -> Result<PathBuf> {
    base_dir("LOCALAPPDATA", &["AppData", "Local"])
}

fn base_dir(var: &str, fallback: &[&str]) -> Result<PathBuf> {
    if let Some(v) = std::env::var_os(var).filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(v));
    }
    let home = std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .with_context(|| format!("ni %{var}% ni %USERPROFILE% ne sont définis"))?;
    let mut p = PathBuf::from(home);
    for part in fallback {
        p.push(part);
    }
    Ok(p)
}

fn ensure_dir(p: PathBuf) -> Result<PathBuf> {
    std::fs::create_dir_all(&p)
        .with_context(|| format!("impossible de créer le dossier {}", p.display()))?;
    Ok(p)
}

/// %APPDATA%\Sooavoice (créé si absent).
pub fn data_dir() -> Result<PathBuf> {
    ensure_dir(roaming_base()?.join(APP_DIR_NAME))
}

/// %LOCALAPPDATA%\Sooavoice (créé si absent) : historique, banc personnel, journaux, modèles.
/// Données locales au PC, jamais synchronisées avec un profil itinérant.
pub fn local_data_dir() -> Result<PathBuf> {
    ensure_dir(local_base()?.join(APP_DIR_NAME))
}

/// Configuration de Freefall (`Path.home()/.config/freefall/config.toml`, comme Freefall) :
/// le modèle qu'il demande à Magnitude. None si le dossier personnel est inconnu.
pub fn freefall_config_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join(".config").join("freefall").join("config.toml"))
}

/// Textes personnels du banc (avec les vrais noms) : %LOCALAPPDATA%\Sooavoice\banc-perso.txt.
/// Un ancien fichier dans %APPDATA%\Sooavoice est déplacé ici au premier appel.
pub fn perso_bench_path() -> Result<PathBuf> {
    let new = local_data_dir()?.join("banc-perso.txt");
    let old = roaming_base()?.join(APP_DIR_NAME).join("banc-perso.txt");
    if !new.exists() && old.is_file() {
        std::fs::rename(&old, &new).or_else(|_| std::fs::copy(&old, &new).map(|_| ()).and_then(|_| std::fs::remove_file(&old)))
            .with_context(|| format!("déplacement de {} vers {}", old.display(), new.display()))?;
    }
    Ok(new)
}

/// Déplace l'historique de %APPDATA% (ancien emplacement) vers %LOCALAPPDATA%. Renvoie le nombre
/// de fichiers déplacés.
pub fn migrate_history_to_local(subdir: &str) -> Result<usize> {
    let old = roaming_base()?.join(APP_DIR_NAME).join(subdir);
    if !old.is_dir() {
        return Ok(0);
    }
    let new = ensure_dir(local_data_dir()?.join(subdir))?;
    let mut n = 0;
    for e in std::fs::read_dir(&old)?.flatten() {
        let dest = new.join(e.file_name());
        if dest.exists() {
            // Même jour des deux côtés : on ajoute l'ancien contenu à la fin.
            let data = std::fs::read(e.path())?;
            std::fs::OpenOptions::new().append(true).open(&dest)?.write_all(&data)?;
            std::fs::remove_file(e.path())?;
        } else {
            std::fs::rename(e.path(), &dest)
                .or_else(|_| std::fs::copy(e.path(), &dest).map(|_| ()).and_then(|_| std::fs::remove_file(e.path())))?;
        }
        n += 1;
    }
    let _ = std::fs::remove_dir(&old);
    Ok(n)
}

/// %LOCALAPPDATA%\Sooavoice\models (créé si absent).
pub fn models_dir() -> Result<PathBuf> {
    ensure_dir(local_base()?.join(APP_DIR_NAME).join("models"))
}

/// %LOCALAPPDATA%\Sooavoice\logs (créé si absent).
pub fn logs_dir() -> Result<PathBuf> {
    ensure_dir(local_base()?.join(APP_DIR_NAME).join("logs"))
}

/// %LOCALAPPDATA%\Sooavoice\banc (créé si absent).
pub fn bench_dir() -> Result<PathBuf> {
    ensure_dir(local_base()?.join(APP_DIR_NAME).join("banc"))
}

/// %APPDATA%\Sooavoice\config.toml
pub fn config_path() -> Result<PathBuf> {
    Ok(data_dir()?.join(CONFIG_FILE_NAME))
}

// ------------------------------------------------------------------ chargement / sauvegarde

impl Config {
    /// Jamais d'échec bloquant : défauts + avertissements (fichier invalide renommé).
    pub fn load_or_default(path: &Path) -> (Config, Vec<String>) {
        let text = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Config::default(), Vec::new()),
            Err(e) => {
                // Fichier verrouillé ou droits : on ne le renomme pas, il est peut-être valide.
                return (
                    Config::default(),
                    vec![format!("Configuration illisible ({e}) : réglages par défaut utilisés.")],
                );
            }
        };
        let parsed = std::str::from_utf8(&text)
            .map_err(|e| anyhow::anyhow!("le fichier n'est pas en UTF-8 ({e})"))
            .and_then(Config::from_toml_str);
        match parsed {
            Ok((cfg, warnings)) => (cfg, warnings),
            Err(e) => {
                let mut warnings = vec![format!("Configuration invalide ({e:#}) : réglages par défaut utilisés.")];
                match quarantine(path) {
                    Ok(dest) => warnings.push(format!(
                        "L'ancien fichier a été renommé en {}.",
                        dest.file_name().unwrap_or_default().to_string_lossy()
                    )),
                    Err(e2) => warnings.push(format!("Impossible de renommer le fichier invalide : {e2:#}")),
                }
                (Config::default(), warnings)
            }
        }
    }

    /// Analyse un texte TOML ; renvoie la config corrigée et les avertissements de correction.
    pub fn from_toml_str(text: &str) -> Result<(Config, Vec<String>)> {
        // Le Bloc-notes peut enregistrer avec un BOM UTF-8, que le parseur TOML refuse.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut cfg: Config = toml::from_str(text).context("TOML invalide")?;
        let mut warnings = cfg.migrate();
        cfg.migrated = !warnings.is_empty();
        // Fichier d'avant le mode pilote, ou d'une version qui n'avait pas tous ses réglages : la
        // section `[pilot]` complétée (défauts pour les clés absentes, valeurs du fichier gardées)
        // est écrite au démarrage pour être visible et modifiable (confirmations, consignes…).
        let missing = missing_pilot_keys(text);
        if !missing.is_empty() {
            tracing::info!(cles = %missing.join(", "), "configuration : section [pilot] complétée");
            cfg.migrated = true;
        }
        warnings.extend(cfg.sanitize());
        Ok((cfg, warnings))
    }

    /// Sérialisation TOML lisible (avec un en-tête explicatif).
    pub fn to_toml_string(&self) -> Result<String> {
        let body = toml::to_string_pretty(self).context("sérialisation TOML de la configuration")?;
        Ok(format!(
            "# Configuration de Sooavoice. Un champ supprimé reprend sa valeur par défaut.\n\
             # Fichier modifié par l'application (position du bouton, raccourcis…) : fermez Sooavoice\n\
             # avant de l'éditer à la main.\n\n{body}"
        ))
    }

    /// Copie de sauvegarde avant une réécriture au démarrage (migration, `[pilot]` complétée) :
    /// `config.toml.avant-<date>.bak`, à côté du fichier. Rien à copier si le fichier n'existe pas.
    pub fn backup(path: &Path) -> Result<Option<PathBuf>> {
        if !path.exists() {
            return Ok(None);
        }
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut dest = path.with_file_name(format!("{name}.avant-{stamp}.bak"));
        let mut n = 1;
        while dest.exists() {
            dest = path.with_file_name(format!("{name}.avant-{stamp}-{n}.bak"));
            n += 1;
        }
        std::fs::copy(path, &dest).with_context(|| format!("copie vers {}", dest.display()))?;
        Ok(Some(dest))
    }

    /// Écriture atomique : `<fichier>.tmp` écrit et synchronisé, puis renommé par-dessus l'ancien.
    pub fn save(&self, path: &Path) -> Result<()> {
        let text = self.to_toml_string()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("création du dossier {}", parent.display()))?;
        }
        write_atomic(path, text.as_bytes())
    }

    /// Mises à jour du format (fichiers écrits par une version précédente). Renvoie un message
    /// par changement ; la configuration doit alors être réenregistrée.
    pub fn migrate(&mut self) -> Vec<String> {
        let mut w = Vec::new();
        if self.version < 2 {
            // v2 : la casse des phrases jointes devient « smart » par défaut (pas de majuscule
            // parasite après une pause d'hésitation). L'ancien défaut « keep » est mis à jour.
            if self.injection.continuation_case == "keep" {
                self.injection.continuation_case = "smart".into();
                w.push(
                    "Configuration mise à jour : injection.continuation_case passe de \"keep\" à \"smart\" \
                     (nouveau défaut ; remettre \"keep\" dans config.toml pour l'ancien comportement)."
                        .to_string(),
                );
            }
        }
        if self.version != CONFIG_VERSION {
            self.version = CONFIG_VERSION;
        }
        w
    }

    /// Ramène les valeurs hors bornes à une valeur sûre. Renvoie un message par correction.
    pub fn sanitize(&mut self) -> Vec<String> {
        let d = Config::default();
        let mut w = self.meeting.sanitize();

        if self.hotkeys.toggle.trim().is_empty() {
            self.hotkeys.toggle = d.hotkeys.toggle.clone();
            w.push(fix("hotkeys.toggle", "vide", &self.hotkeys.toggle));
        }
        if self.hotkeys.add_selection.trim().is_empty() {
            self.hotkeys.add_selection = d.hotkeys.add_selection.clone();
            w.push(fix("hotkeys.add_selection", "vide", &self.hotkeys.add_selection));
        }

        let v = &mut self.vad;
        if !(v.threshold > 0.0 && v.threshold < 1.0) {
            v.threshold = d.vad.threshold;
            w.push(fix("vad.threshold", "hors de ]0, 1[", v.threshold));
        }
        if !(v.neg_threshold > 0.0 && v.neg_threshold < v.threshold) {
            v.neg_threshold = (v.threshold - 0.15).max(0.01);
            w.push(fix("vad.neg_threshold", "doit être entre 0 et vad.threshold", v.neg_threshold));
        }
        clamp_u32(&mut v.min_silence_ms, 100, 5_000, "vad.min_silence_ms", &mut w);
        clamp_u32(&mut v.min_speech_ms, 0, 2_000, "vad.min_speech_ms", &mut w);
        clamp_u32(&mut v.max_segment_ms, 2_000, 29_000, "vad.max_segment_ms", &mut w);
        clamp_u32(&mut v.pre_pad_ms, 0, 1_000, "vad.pre_pad_ms", &mut w);
        clamp_u32(&mut v.post_pad_ms, 0, 1_000, "vad.post_pad_ms", &mut w);
        clamp_u32(&mut v.context_frames, 1, 64, "vad.context_frames", &mut w);

        let e = &mut self.engine;
        // MVP : langue forcée en français (« auto » ou « en » donneraient une autre langue).
        if e.language.trim() != "fr" {
            let was = e.language.clone();
            e.language = d.engine.language.clone();
            w.push(fix("engine.language", &format!("doit être \"fr\" (trouvé « {was} »)"), &e.language));
        }
        // Langue de la dictée : "fr" ou "mg" (mode malgache) ; toute autre valeur → "fr".
        let lang = e.dictation_language.trim().to_ascii_lowercase();
        if lang != "fr" && lang != "mg" {
            let was = e.dictation_language.clone();
            e.dictation_language = d.engine.dictation_language.clone();
            w.push(fix("engine.dictation_language", &format!("attendu \"fr\" ou \"mg\" (trouvé « {was} »)"), &e.dictation_language));
        } else if lang != e.dictation_language {
            e.dictation_language = lang;
        }
        clamp_u32(&mut e.gpu_beam_size, 1, 8, "engine.gpu_beam_size", &mut w);
        clamp_u32(&mut e.max_prompt_chars, 0, 2_000, "engine.max_prompt_chars", &mut w);

        let i = &mut self.injection;
        clamp_u32(&mut i.chunk_chars, 1, 1_000, "injection.chunk_chars", &mut w);
        clamp_u32(&mut i.chunk_delay_ms, 0, 200, "injection.chunk_delay_ms", &mut w);
        clamp_u32(&mut i.modifier_wait_ms, 0, 10_000, "injection.modifier_wait_ms", &mut w);
        clamp_u32(&mut i.paste_restore_delay_ms, 50, 5_000, "injection.paste_restore_delay_ms", &mut w);
        if i.continuation_case != "keep" && i.continuation_case != "smart" {
            i.continuation_case = d.injection.continuation_case.clone();
            w.push(fix("injection.continuation_case", "attendu \"keep\" ou \"smart\"", &i.continuation_case));
        }

        clamp_u32(&mut self.ui.float_size, 24, 256, "ui.float_size", &mut w);
        // MVP : 30 jours au plus (un config.toml modifié ne doit pas garder le texte dicté des années).
        clamp_u32(&mut self.history.retention_days, 1, 30, "history.retention_days", &mut w);

        // Variantes des commandes : courtes (une commande seule, pas une phrase), sans doublon.
        let c = &mut self.commands;
        c.paste_variants = clean_variants(std::mem::take(&mut c.paste_variants), "paste_variants", 3, 24, &mut w);
        c.clean_variants = clean_variants(std::mem::take(&mut c.clean_variants), "clean_variants", 4, 28, &mut w);
        c.clean_all_variants =
            clean_variants(std::mem::take(&mut c.clean_all_variants), "clean_all_variants", 4, 28, &mut w);
        c.enter_variants = clean_variants(std::mem::take(&mut c.enter_variants), "enter_variants", 3, 24, &mut w);
        c.apetaho_variants = clean_variants(std::mem::take(&mut c.apetaho_variants), "apetaho_variants", 3, 24, &mut w);
        c.fafao_variants = clean_variants(std::mem::take(&mut c.fafao_variants), "fafao_variants", 3, 24, &mut w);
        c.fafao_daholo_variants =
            clean_variants(std::mem::take(&mut c.fafao_daholo_variants), "fafao_daholo_variants", 4, 28, &mut w);
        c.alefa_variants = clean_variants(std::mem::take(&mut c.alefa_variants), "alefa_variants", 3, 24, &mut w);
        c.amboary_variants = clean_variants(std::mem::take(&mut c.amboary_variants), "amboary_variants", 3, 24, &mut w);
        c.colle_variants = clean_variants(std::mem::take(&mut c.colle_variants), "colle_variants", 3, 24, &mut w);
        c.efface_variants = clean_variants(std::mem::take(&mut c.efface_variants), "efface_variants", 3, 24, &mut w);
        c.efface_tout_variants =
            clean_variants(std::mem::take(&mut c.efface_tout_variants), "efface_tout_variants", 4, 28, &mut w);
        c.envoie_variants = clean_variants(std::mem::take(&mut c.envoie_variants), "envoie_variants", 3, 24, &mut w);
        clamp_u32(&mut c.clean_words, 1, 10, "commands.clean_words", &mut w);
        clamp_u32(&mut c.enter_min_pause_ms, 0, 10_000, "commands.enter_min_pause_ms", &mut w);
        let k = &mut self.correcteur;
        clamp_u32(&mut k.arret_minutes, 0, 1_440, "correcteur.arret_minutes", &mut w);
        if k.delai_ms != 0 {
            clamp_u32(&mut k.delai_ms, 500, 30_000, "correcteur.delai_ms", &mut w);
        }
        clamp_u32(&mut k.delai_silence_s, 1, 10, "correcteur.delai_silence_s", &mut w);

        // Mode pilote.
        let p = &mut self.pilot;
        if p.hotkey.trim().is_empty() {
            p.hotkey = d.pilot.hotkey.clone();
            w.push(fix("pilot.hotkey", "vide", &p.hotkey));
        }
        if !p.touche.trim().is_empty() && crate::win::ptt::parse_key(&p.touche).is_none() {
            let old = std::mem::replace(&mut p.touche, d.pilot.touche.clone());
            w.push(fix("pilot.touche", &format!("« {old} » inconnue"), &p.touche));
        }
        match crate::voix::VOIX.iter().find(|v| v.eq_ignore_ascii_case(p.voix_nom.trim())) {
            Some(v) => p.voix_nom = v.to_string(),
            None => {
                let old = std::mem::replace(&mut p.voix_nom, d.pilot.voix_nom.clone());
                w.push(fix("pilot.voix_nom", &format!("« {old} » inconnue"), &p.voix_nom));
            }
        }
        if !(0.7..=1.5).contains(&p.voix_vitesse) {
            p.voix_vitesse = if p.voix_vitesse.is_nan() { d.pilot.voix_vitesse } else { p.voix_vitesse.clamp(0.7, 1.5) };
            w.push(fix("pilot.voix_vitesse", "hors de [0,7 ; 1,5]", p.voix_vitesse));
        }
        clamp_u32(&mut p.max_turns, 1, 30, "pilot.max_turns", &mut w);
        clamp_u32(&mut p.stop_grace_s, 1, 30, "pilot.stop_grace_s", &mut w);
        clamp_u32(&mut p.confirm_timeout_s, 5, 58, "pilot.confirm_timeout_s", &mut w);
        clamp_u32(&mut p.task_timeout_s, 30, 1_800, "pilot.task_timeout_s", &mut w);
        if p.magnitude.trim().is_empty() {
            p.magnitude = d.pilot.magnitude.clone();
            w.push(fix("pilot.magnitude", "vide", &p.magnitude));
        }
        for list in [
            &mut p.auto_confirm_apps,
            &mut p.toujours_demander_apps,
            &mut p.motifs_benins,
            &mut p.titres_messagerie,
            &mut p.editeurs_documents,
            &mut p.titres_nouveau_document,
            &mut p.sites_liste_noire,
        ] {
            *list = clean_names(std::mem::take(list));
        }
        // Base de connaissance.
        if !p.seuil_correspondance.is_finite() || !(0.6..=1.0).contains(&p.seuil_correspondance) {
            let v = if p.seuil_correspondance.is_finite() { p.seuil_correspondance.clamp(0.6, 1.0) } else { d.pilot.seuil_correspondance };
            w.push(fix("pilot.seuil_correspondance", "hors de [0,6 ; 1]", v));
            p.seuil_correspondance = v;
        }
        clamp_u32(&mut p.sites_visites_min, 1, 1_000, "pilot.sites_visites_min", &mut w);
        clamp_u32(&mut p.sites_jours, 1, 365, "pilot.sites_jours", &mut w);
        clamp_u32(&mut p.rescan_minutes, 5, 1_440, "pilot.rescan_minutes", &mut w);
        p.ajanony_variants = clean_variants(std::mem::take(&mut p.ajanony_variants), "pilot.ajanony_variants", 4, 28, &mut w);
        p.eny_variants = clean_variants(std::mem::take(&mut p.eny_variants), "pilot.eny_variants", 3, 24, &mut w);
        p.tsia_variants = clean_variants(std::mem::take(&mut p.tsia_variants), "pilot.tsia_variants", 3, 24, &mut w);

        // Relais : un par écran, nom d'écran et clé obligatoires.
        let mut relays: Vec<RelaySettings> = Vec::new();
        for mut r in std::mem::take(&mut self.relays) {
            r.screen = r.screen.trim().to_string();
            r.host = r.host.trim().to_string();
            if r.screen.is_empty() || r.host.is_empty() || !r.key.starts_with("dpapi:") {
                w.push(format!("Configuration : relais « {} » incomplet (screen, host, key) ignoré.", r.screen));
                continue;
            }
            if r.port == 0 {
                r.port = sooavoice_proto::DEFAULT_PORT;
            }
            relays.retain(|x| !x.screen.eq_ignore_ascii_case(&r.screen));
            relays.push(r);
        }
        self.relays = relays;

        let lvl = self.log.level.to_ascii_lowercase();
        if !["error", "warn", "info", "debug", "trace"].contains(&lvl.as_str()) {
            self.log.level = d.log.level.clone();
            w.push(fix("log.level", "inconnu", &self.log.level));
        } else {
            self.log.level = lvl;
        }
        w
    }
}

/// Liste de noms (programmes, motifs, mots de titre) : sans vide ni doublon (casse ignorée), 64 au plus.
fn clean_names(list: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for a in list {
        let a = a.trim().to_string();
        if !a.is_empty() && !kept.iter().any(|x| x.eq_ignore_ascii_case(&a)) && kept.len() < 64 {
            kept.push(a);
        }
    }
    kept
}

/// Clés de `[pilot]` (réglages par défaut) absentes du fichier : la section est alors réécrite
/// au démarrage, valeurs existantes conservées, pour que les nouveaux réglages soient visibles.
fn missing_pilot_keys(text: &str) -> Vec<String> {
    let Ok(file) = text.parse::<toml::Table>() else { return Vec::new() };
    let Ok(toml::Value::Table(defaults)) = toml::Value::try_from(PilotSettings::default()) else { return Vec::new() };
    let have = file.get("pilot").and_then(|v| v.as_table());
    defaults.keys().filter(|k| !have.is_some_and(|t| t.contains_key(k.as_str()))).cloned().collect()
}

/// Variantes d'une commande vocale : au plus `max_words` mots et `max_chars` caractères, 20 au plus.
fn clean_variants(list: Vec<String>, field: &str, max_words: usize, max_chars: usize, w: &mut Vec<String>) -> Vec<String> {
    // Champ de [commands] sans préfixe, des autres sections avec (« pilot.eny_variants »).
    let field = if field.contains('.') { field.to_string() } else { format!("commands.{field}") };
    let mut kept: Vec<String> = Vec::new();
    for v in list {
        let v = v.trim().to_string();
        let words = v.split_whitespace().count();
        if v.is_empty() || words > max_words || v.chars().count() > max_chars {
            w.push(format!(
                "Configuration : {field} « {v} » ignorée ({max_words} mots et {max_chars} caractères au plus)."
            ));
            continue;
        }
        if !kept.contains(&v) {
            kept.push(v);
        }
    }
    if kept.len() > 20 {
        kept.truncate(20);
        w.push(format!("Configuration : {field} limitée à 20 variantes."));
    }
    kept
}

fn fix(field: &str, why: &str, new: impl std::fmt::Display) -> String {
    format!("Configuration : {field} {why}, remplacé par {new}.")
}

fn clamp_u32(v: &mut u32, min: u32, max: u32, field: &str, w: &mut Vec<String>) {
    if *v < min || *v > max {
        let new = (*v).clamp(min, max);
        w.push(fix(field, &format!("hors de [{min}, {max}] ({})", *v), new));
        *v = new;
    }
}

/// Renomme un fichier invalide en `<nom>.invalide-AAAA-MM-JJ_HHhMMmSS` (sans écraser un précédent).
fn quarantine(path: &Path) -> Result<PathBuf> {
    let stamp = chrono::Local::now().format("%Y-%m-%d_%Hh%Mm%S");
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut dest = path.with_file_name(format!("{name}.invalide-{stamp}"));
    let mut n = 1;
    while dest.exists() {
        dest = path.with_file_name(format!("{name}.invalide-{stamp}-{n}"));
        n += 1;
    }
    std::fs::rename(path, &dest).with_context(|| format!("renommage vers {}", dest.display()))?;
    Ok(dest)
}

/// Écrit `bytes` dans `path` de façon atomique (tmp + flush disque + renommage remplaçant).
/// `std::fs::rename` utilise `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` sous Windows.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let tmp = path.with_file_name(format!("{name}.tmp"));
    {
        let mut f = std::fs::File::create(&tmp).with_context(|| format!("création de {}", tmp.display()))?;
        f.write_all(bytes).with_context(|| format!("écriture de {}", tmp.display()))?;
        f.sync_all().ok();
    }
    std::fs::rename(&tmp, path).with_context(|| format!("remplacement de {}", path.display()))?;
    Ok(())
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    /// Une majuscule ou une faute de frappe ne doit pas faire rejeter tout le fichier.
    #[test]
    fn apparence_tolerante() {
        use crate::types::Apparence;
        for (ecrit, lu) in [("Sombre", Apparence::Sombre), (" windows ", Apparence::Windows), ("auto", Apparence::Clair)] {
            let (c, _) = Config::from_toml_str(&format!("[ui]\napparence = \"{ecrit}\"\nfloat_size = 64\n")).unwrap();
            assert_eq!((c.ui.apparence, c.ui.float_size), (lu, 64), "{ecrit}");
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "sooavoice-test-config-{tag}-{}-{}",
            std::process::id(),
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn defaults_follow_architecture() {
        let c = Config::default();
        assert_eq!(c.hotkeys.toggle, "Ctrl+Alt+Space");
        assert_eq!(c.hotkeys.add_selection, "Ctrl+Alt+M");
        assert_eq!(c.vad.min_silence_ms, 500);
        assert_eq!(c.engine.language, "fr");
        assert_eq!(c.history.retention_days, 30);
        assert!(c.ui.float_visible);
        assert_eq!(c.ui.float_pos, None);
        assert!(!c.log.log_text);
    }

    #[test]
    fn toml_round_trip() {
        let mut c = Config::default();
        c.hotkeys.toggle = "Ctrl+Shift+F9".into();
        c.audio.device = Some(DeviceId("{0.0.1.00000000}.{abc}".into()));
        c.ui.float_pos = Some((-1200, 340));
        c.ui.float_visible = false;
        c.injection.mode = InjectMode::Auto;
        c.history.retention_days = 7;
        c.vad.threshold = 0.6;
        c.commands.paste_enabled = false;
        c.commands.paste_variants = vec!["Sois colle".into()];
        c.injection.allow_terminals = true;
        c.relays = vec![RelaySettings {
            screen: "ubuntu-2823a28e".into(),
            host: "192.168.3.44".into(),
            port: 47310,
            key: "dpapi:00ff".into(),
            hostname: "Flo976".into(),
            paired_at: "2026-11-02 08:00".into(),
        }];
        let text = c.to_toml_string().unwrap();
        let (back, warnings) = Config::from_toml_str(&text).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back, c);
    }

    #[test]
    fn default_round_trip_has_no_warning() {
        let text = Config::default().to_toml_string().unwrap();
        let (back, warnings) = Config::from_toml_str(&text).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back, Config::default());
    }

    /// Une configuration d'avant le mode pilote (sans `[pilot]`, avec des relais) se charge avec
    /// les défauts du pilote ; réécrite, `[pilot]` passe avant les tableaux `[[relays]]`.
    #[test]
    fn section_pilote_migration_et_bornes() {
        let old = "version = 2\n\n[hotkeys]\ntoggle = \"Ctrl+Alt+Shift+Space\"\n\n[[relays]]\nscreen = \"ubuntu\"\nhost = \"10.0.0.2\"\nport = 47310\nkey = \"dpapi:00\"\n";
        let (c, warnings) = Config::from_toml_str(old).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(c.migrated, "section [pilot] absente : le fichier doit être réécrit");
        let c = Config { migrated: false, ..c };
        assert_eq!(c.pilot, PilotSettings::default());
        assert_eq!(c.pilot.hotkey, "Ctrl+Alt+Shift+O");
        assert!(c.pilot.confirmations == ConfirmMode::Voix && c.pilot.quick_commands && c.pilot.check_model);
        assert_eq!(c.relays.len(), 1);
        let text = c.to_toml_string().unwrap();
        let (pilot, relays) = (text.find("[pilot]").unwrap(), text.find("[[relays]]").unwrap());
        assert!(pilot < relays, "{text}");
        let (back, w) = Config::from_toml_str(&text).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(back, c);

        let bad = "[pilot]\nhotkey = \"\"\nmax_turns = 0\nstop_grace_s = 99\nconfirm_timeout_s = 120\nmagnitude = \" \"\neny_variants = [\"Hé ni\", \"une phrase bien trop longue\"]\ncommand = [\"powershell.exe\", \"-File\", \"faux.ps1\"]\n";
        let (c, w) = Config::from_toml_str(bad).unwrap();
        assert_eq!(c.pilot.hotkey, "Ctrl+Alt+Shift+O");
        assert_eq!(c.pilot.max_turns, 1);
        assert_eq!(c.pilot.stop_grace_s, 30);
        assert_eq!(c.pilot.confirm_timeout_s, 58);
        assert_eq!(c.pilot.magnitude, "127.0.0.1:10100");
        assert_eq!(c.pilot.eny_variants, vec!["Hé ni".to_string()]);
        assert_eq!(c.pilot.command.len(), 3);
        assert!(w.iter().any(|m| m.contains("pilot.eny_variants")), "{w:?}");
        assert_eq!(w.len(), 6, "{w:?}");
    }

    /// Réponses à voix haute : défauts, nom sans casse, bornes.
    #[test]
    fn section_pilote_voix() {
        let (c, w) = Config::from_toml_str("[pilot]\n").unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert!(c.pilot.voix);
        assert_eq!((c.pilot.voix_nom.as_str(), c.pilot.voix_vitesse), ("F1", 1.0));
        let (c, w) = Config::from_toml_str("[pilot]\nvoix = false\nvoix_nom = \" windows \"\nvoix_vitesse = 1.1\n").unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert!(!c.pilot.voix);
        assert_eq!((c.pilot.voix_nom.as_str(), c.pilot.voix_vitesse), ("Windows", 1.1));
        let (c, w) = Config::from_toml_str("[pilot]\nvoix_nom = \"F9\"\nvoix_vitesse = 4.0\n").unwrap();
        assert_eq!((c.pilot.voix_nom.as_str(), c.pilot.voix_vitesse), ("F1", 1.5));
        assert_eq!(w.len(), 2, "{w:?}");
        let (c, _) = Config::from_toml_str("[pilot]\nvoix_vitesse = nan\n").unwrap();
        assert_eq!(c.pilot.voix_vitesse, 1.0);
    }

    /// Réglages de la base de connaissance : défauts, bornes, liste noire nettoyée.
    #[test]
    fn section_pilote_base_de_connaissance() {
        let (c, w) = Config::from_toml_str("[pilot]\n").unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert!(c.pilot.connaissance && !c.pilot.repli_menu_demarrer);
        assert_eq!((c.pilot.seuil_correspondance, c.pilot.sites_visites_min, c.pilot.sites_jours, c.pilot.rescan_minutes), (0.8, 5, 90, 30));
        assert!(c.pilot.sites_liste_noire.iter().any(|m| m == "banque"));
        assert!(c.pilot.consigne_connexion.contains("mot de passe"));
        let bad = "[pilot]\nseuil_correspondance = 2.5\nsites_visites_min = 0\nsites_jours = 900\nrescan_minutes = 1\nsites_liste_noire = [\" banque \", \"BANQUE\", \"\", \"exemple\"]\nrepli_menu_demarrer = true\n";
        let (c, w) = Config::from_toml_str(bad).unwrap();
        assert_eq!(c.pilot.seuil_correspondance, 1.0);
        assert_eq!((c.pilot.sites_visites_min, c.pilot.sites_jours, c.pilot.rescan_minutes), (1, 365, 5));
        assert_eq!(c.pilot.sites_liste_noire, vec!["banque".to_string(), "exemple".into()]);
        assert!(c.pilot.repli_menu_demarrer);
        assert_eq!(w.len(), 4, "{w:?}");
        let (c, _) = Config::from_toml_str("[pilot]\nseuil_correspondance = 0.1\n").unwrap();
        assert_eq!(c.pilot.seuil_correspondance, 0.6);
    }

    /// `[pilot]` d'une version précédente (sans les réglages de confirmation, ancien booléen) :
    /// complétée au démarrage, valeurs de l'utilisateur gardées, copie de sauvegarde.
    #[test]
    fn section_pilote_completee_valeurs_gardees() {
        let old = "version = 2\n\n[pilot]\nhotkey = \"Ctrl+Alt+P\"\nconfirmations = true\nmax_turns = 12\nconsignes = \"Sois bref.\"\nauto_confirm_apps = [\"CalculatorApp.exe\"]\neny_variants = [\"Hé ni\"]\n";
        let (c, w) = Config::from_toml_str(old).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert!(c.migrated, "clés [pilot] absentes : le fichier doit être réécrit");
        assert_eq!(c.pilot.hotkey, "Ctrl+Alt+P");
        assert_eq!(c.pilot.confirmations, ConfirmMode::Voix);
        assert_eq!(c.pilot.max_turns, 12);
        assert_eq!(c.pilot.consignes, "Sois bref.");
        assert_eq!(c.pilot.auto_confirm_apps, vec!["CalculatorApp.exe".to_string()]);
        assert_eq!(c.pilot.eny_variants, vec!["Hé ni".to_string()]);
        assert_eq!(c.pilot.motifs_benins, PilotSettings::default().motifs_benins);
        assert!(c.pilot.toujours_demander_apps.iter().any(|a| a == "WhatsApp.Root.exe"));
        // Réécrit : nouvelles clés présentes, valeurs gardées, plus rien à compléter ensuite.
        let text = c.to_toml_string().unwrap();
        for k in ["motifs_benins", "toujours_demander_apps", "titres_messagerie", "confirmations = \"voix\"", "max_turns = 12", "Ctrl+Alt+P", "Sois bref."] {
            assert!(text.contains(k), "{k} absent :\n{text}");
        }
        let (back, w) = Config::from_toml_str(&text).unwrap();
        assert!(!back.migrated && w.is_empty(), "{w:?}");
        assert_eq!(back.pilot, c.pilot);
        // Ancien `false` : « jamais » ; texte accepté sans casse ; valeur inconnue : « voix ».
        let (c, _) = Config::from_toml_str("[pilot]\nconfirmations = false\n").unwrap();
        assert_eq!(c.pilot.confirmations, ConfirmMode::Jamais);
        let (c, _) = Config::from_toml_str("[pilot]\nconfirmations = \"Toujours\"\n").unwrap();
        assert_eq!(c.pilot.confirmations, ConfirmMode::Toujours);
        let (c, _) = Config::from_toml_str("[pilot]\nconfirmations = \"parfois\"\n").unwrap();
        assert_eq!(c.pilot.confirmations, ConfirmMode::Voix);
        // Copie de sauvegarde à côté du fichier, contenu identique.
        let dir = std::env::temp_dir().join(format!("sooavoice-cfg-bak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        assert_eq!(Config::backup(&path).unwrap(), None);
        std::fs::write(&path, old).unwrap();
        let b = Config::backup(&path).unwrap().unwrap();
        assert!(b.file_name().unwrap().to_string_lossy().starts_with("config.toml.avant-"));
        assert_eq!(std::fs::read_to_string(&b).unwrap(), old);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_fields_take_defaults() {
        let text = "[hotkeys]\ntoggle = \"Ctrl+Alt+F1\"\n\n[history]\nenabled = false\n";
        let (c, warnings) = Config::from_toml_str(text).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(c.hotkeys.toggle, "Ctrl+Alt+F1");
        assert_eq!(c.hotkeys.add_selection, HotkeySettings::default().add_selection);
        assert!(!c.history.enabled);
        assert_eq!(c.history.retention_days, 30);
        assert_eq!(c.vad, VadSettings::default());
        assert_eq!(c.engine, EngineSettings::default());
    }

    #[test]
    fn mvp_limits_and_migration() {
        let text = "[engine]\nlanguage = \"auto\"\ndictation_language = \"MG\"\n\n[history]\nretention_days = 365\n\n[injection]\ncontinuation_case = \"keep\"\n";
        let (c, w) = Config::from_toml_str(text).unwrap();
        assert_eq!(c.engine.language, "fr");
        // Dictée en malgache gardée (casse normalisée, sans avertissement) ; Whisper reste en français.
        assert_eq!(c.engine.dictation_language, "mg");
        assert_eq!(c.history.retention_days, 30);
        assert_eq!(c.injection.continuation_case, "smart");
        assert!(c.migrated);
        assert_eq!(c.version, CONFIG_VERSION);
        assert_eq!(w.len(), 3, "{w:?}");
        // Fichier déjà en version 2 : « keep » choisi par l'utilisateur est respecté.
        let pilot = toml::to_string(&toml::Table::from_iter([(
            "pilot".to_string(),
            toml::Value::try_from(PilotSettings::default()).unwrap(),
        )]))
        .unwrap();
        let text = format!("version = 2\n\n[injection]\ncontinuation_case = \"keep\"\n\n{pilot}");
        let (c, w) = Config::from_toml_str(&text).unwrap();
        assert_eq!(c.injection.continuation_case, "keep");
        assert!(!c.migrated && w.is_empty(), "{w:?}");
    }

    #[test]
    fn dictation_language_setting() {
        assert_eq!(Config::default().engine.dictation_language, "fr");
        // Ancien fichier sans le champ : français.
        let (c, w) = Config::from_toml_str("version = 2\n\n[engine]\nuse_prompt = true\n").unwrap();
        assert_eq!(c.engine.dictation_language, "fr");
        assert!(w.iter().all(|m| !m.contains("dictation_language")), "{w:?}");
        let (c, w) = Config::from_toml_str("[engine]\ndictation_language = \"en\"\n").unwrap();
        assert_eq!(c.engine.dictation_language, "fr");
        assert!(w.iter().any(|m| m.contains("engine.dictation_language")), "{w:?}");
    }

    #[test]
    fn paste_command_settings() {
        let c = Config::default();
        assert!(c.commands.paste_enabled && c.commands.paste_remote);
        assert!(c.commands.paste_variants.is_empty());
        let text = "[commands]\npaste_variants = [\"Sois colle\", \" Sois colle \", \"\", \"une phrase beaucoup trop longue pour une commande\"]\n";
        let (c, w) = Config::from_toml_str(text).unwrap();
        assert_eq!(c.commands.paste_variants, vec!["Sois colle".to_string()]);
        assert!(c.commands.paste_enabled);
        assert_eq!(w.len(), 2, "{w:?}");
    }

    #[test]
    fn relays_settings() {
        let c = Config::default();
        assert!(c.relays.is_empty());
        assert!(!c.injection.allow_terminals, "terminaux refusés par défaut");
        let text = "[[relays]]\nscreen = \"ubuntu-2823a28e\"\nhost = \"192.168.3.44\"\nkey = \"dpapi:ab\"\n\n\
                    [[relays]]\nscreen = \"laptop1\"\nhost = \"\"\nkey = \"dpapi:cd\"\n\n\
                    [[relays]]\nscreen = \"x\"\nhost = \"10.0.0.2\"\nkey = \"en clair\"\n";
        let (c, w) = Config::from_toml_str(text).unwrap();
        assert_eq!(c.relays.len(), 1);
        assert_eq!(c.relays[0].port, 47310);
        assert_eq!(w.len(), 2, "{w:?}");
        let t = c.to_toml_string().unwrap();
        assert!(t.contains("[[relays]]"), "{t}");
    }

    #[test]
    fn clean_command_settings() {
        let c = Config::default();
        assert!(c.commands.clean_enabled && c.commands.clean_all_enabled);
        assert_eq!(c.commands.clean_words, 5);
        assert_eq!(c.commands.enter_min_pause_ms, 1_200);
        assert!(c.commands.enter_accept_soit);
        assert!(!c.commands.clean_fallback_ctrl_backspace);
        let text = "[commands]\nclean_words = 0\nclean_variants = [\"Sois clean\", \"une phrase bien trop longue ici\"]\nclean_all_variants = [\"Sois clean tout\"]\n";
        let (c, w) = Config::from_toml_str(text).unwrap();
        assert_eq!(c.commands.clean_words, 1);
        assert_eq!(c.commands.clean_variants, vec!["Sois clean".to_string()]);
        assert_eq!(c.commands.clean_all_variants, vec!["Sois clean tout".to_string()]);
        assert_eq!(w.len(), 2, "{w:?}");
        let (c, _) = Config::from_toml_str("[commands]\nclean_words = 40\n").unwrap();
        assert_eq!(c.commands.clean_words, 10);
    }

    #[test]
    fn commandes_malgaches_et_anciennes() {
        // Défaut : anciennes commandes « Sooa » désactivées, aucune variante.
        let c = Config::default();
        assert!(!c.commands.legacy_sooa);
        assert!(c.commands.apetaho_variants.is_empty() && c.commands.alefa_variants.is_empty());
        assert!(c.commands.correct_enabled && c.commands.amboary_variants.is_empty());
        // Config de Florent avant la migration : ses variantes « Sooa » sont gardées (inactives).
        let text = "[commands]\npaste_variants = [\"soit col\", \"so colle\"]\nclean_variants = [\"so clean\"]\n";
        let (c, w) = Config::from_toml_str(text).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert!(!c.commands.legacy_sooa);
        assert_eq!(c.commands.paste_variants, vec!["soit col".to_string(), "so colle".to_string()]);
        let text = "[commands]\nlegacy_sooa = true\napetaho_variants = [\"Apetahou\", \"Apetahou\"]\n\
                    fafao_variants = [\"Fafaw\"]\nfafao_daholo_variants = [\"Fafa o da olo\", \"une phrase bien trop longue pour une commande\"]\n\
                    alefa_variants = [\"Halefa\"]\namboary_variants = [\"Ambo ari\", \"Ambo ari\", \"une phrase bien trop longue pour une commande\"]\n";
        let (c, w) = Config::from_toml_str(text).unwrap();
        assert!(c.commands.legacy_sooa);
        assert_eq!(c.commands.apetaho_variants, vec!["Apetahou".to_string()]);
        assert_eq!(c.commands.fafao_variants, vec!["Fafaw".to_string()]);
        assert_eq!(c.commands.fafao_daholo_variants, vec!["Fafa o da olo".to_string()]);
        assert_eq!(c.commands.alefa_variants, vec!["Halefa".to_string()]);
        assert_eq!(c.commands.amboary_variants, vec!["Ambo ari".to_string()]);
        assert_eq!(w.len(), 2, "{w:?}");
        let t = c.to_toml_string().unwrap();
        assert!(t.contains("legacy_sooa = true") && t.contains("alefa_variants") && t.contains("amboary_variants"), "{t}");
    }

    #[test]
    fn variantes_du_mode_malgache_a_part() {
        // Clés distinctes : les variantes malgaches (Apetaho…) ne sont pas touchées.
        let text = "[commands]\napetaho_variants = [\"Apetahou\"]\ncolle_variants = [\"kaolah\", \"kaolah\"]\n\
                    efface_variants = [\"efasah\"]\nefface_tout_variants = [\"efa sy toha\", \"une phrase bien trop longue pour une commande\"]\n\
                    envoie_variants = [\"anvoah\"]\n";
        let (c, w) = Config::from_toml_str(text).unwrap();
        assert_eq!(c.commands.apetaho_variants, vec!["Apetahou".to_string()]);
        assert_eq!(c.commands.colle_variants, vec!["kaolah".to_string()]);
        assert_eq!(c.commands.efface_variants, vec!["efasah".to_string()]);
        assert_eq!(c.commands.efface_tout_variants, vec!["efa sy toha".to_string()]);
        assert_eq!(c.commands.envoie_variants, vec!["anvoah".to_string()]);
        assert_eq!(w.len(), 1, "{w:?}");
        let d = Config::default();
        assert!(d.commands.colle_variants.is_empty() && d.commands.envoie_variants.is_empty());
        let t = c.to_toml_string().unwrap();
        assert!(t.contains("colle_variants") && t.contains("efface_tout_variants"), "{t}");
    }

    #[test]
    fn empty_file_is_default() {
        let (c, w) = Config::from_toml_str("").unwrap();
        assert!(w.is_empty());
        // Sans `[pilot]` : réécrit au démarrage (avec les défauts).
        assert!(c.migrated);
        assert_eq!(Config { migrated: false, ..c }, Config::default());
    }

    #[test]
    fn bom_is_accepted() {
        let (c, _) = Config::from_toml_str("\u{feff}[ui]\nfloat_size = 64\n").unwrap();
        assert_eq!(c.ui.float_size, 64);
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let (c, _) = Config::from_toml_str("[ui]\nfloat_size = 40\nancien_reglage = 3\n\n[inconnu]\nx = 1\n").unwrap();
        assert_eq!(c.ui.float_size, 40);
    }

    #[test]
    fn apercu_direct_eteint_par_defaut_et_garde() {
        assert!(!Config::default().ui.apercu_direct);
        // Fichier d'une version antérieure : le réglage absent reste éteint.
        let (c, _) = Config::from_toml_str("[ui]\nfloat_visible = true\n").unwrap();
        assert!(!c.ui.apercu_direct);
        let d = temp_dir("apercu-direct");
        let p = d.join("config.toml");
        let mut c = Config::default();
        c.ui.apercu_direct = true;
        c.save(&p).unwrap();
        assert!(Config::load_or_default(&p).0.ui.apercu_direct);
        std::fs::remove_dir_all(d).ok();
    }

    /// Mode « correction auto » : éteint et 2 s par défaut, délai borné de 1 à 10 s, gardé.
    #[test]
    fn correction_auto_reglages_et_persistance() {
        let c = Config::default();
        assert!(!c.correcteur.correction_auto);
        assert_eq!(c.correcteur.delai_silence_s, 2);
        let (c, w) = Config::from_toml_str("[correcteur]\ncorrection_auto = true\ndelai_silence_s = 0\n").unwrap();
        assert!(c.correcteur.correction_auto);
        assert_eq!(c.correcteur.delai_silence_s, 1);
        assert_eq!(w.len(), 1, "{w:?}");
        let (c, _) = Config::from_toml_str("[correcteur]\ndelai_silence_s = 60\n").unwrap();
        assert_eq!(c.correcteur.delai_silence_s, 10);
        let d = temp_dir("correction-auto");
        let p = d.join("config.toml");
        let mut c = Config::default();
        c.correcteur.correction_auto = true;
        c.correcteur.delai_silence_s = 7;
        c.save(&p).unwrap();
        let (back, w) = Config::load_or_default(&p);
        assert!(w.is_empty(), "{w:?}");
        assert!(back.correcteur.correction_auto);
        assert_eq!(back.correcteur.delai_silence_s, 7);
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn invalid_values_are_sanitized() {
        let text = "[vad]\nthreshold = 1.5\nmin_silence_ms = 10\n\n[history]\nretention_days = 0\n\n\
                    [hotkeys]\ntoggle = \"  \"\n\n[log]\nlevel = \"bavard\"\n";
        let (c, w) = Config::from_toml_str(text).unwrap();
        assert_eq!(c.vad.threshold, VadSettings::default().threshold);
        assert_eq!(c.vad.min_silence_ms, 100);
        assert_eq!(c.history.retention_days, 1);
        assert_eq!(c.hotkeys.toggle, "Ctrl+Alt+Space");
        assert_eq!(c.log.level, "info");
        assert_eq!(w.len(), 5, "{w:?}");
    }

    #[test]
    fn type_error_is_an_error() {
        assert!(Config::from_toml_str("[ui]\nfloat_size = \"grand\"\n").is_err());
        assert!(Config::from_toml_str("[ui\nfloat_size = 3").is_err());
    }

    #[test]
    fn missing_file_gives_defaults_without_warning() {
        let d = temp_dir("missing");
        let (c, w) = Config::load_or_default(&d.join("config.toml"));
        assert_eq!(c, Config::default());
        assert!(w.is_empty());
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn invalid_file_is_renamed_and_defaults_used() {
        let d = temp_dir("invalid");
        let p = d.join("config.toml");
        std::fs::write(&p, "ceci n'est pas du TOML = = =").unwrap();
        let (c, w) = Config::load_or_default(&p);
        assert_eq!(c, Config::default());
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(!p.exists(), "le fichier invalide doit être renommé");
        let renamed: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("config.toml.invalide-"))
            .collect();
        assert_eq!(renamed.len(), 1);
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn save_then_load() {
        let d = temp_dir("save");
        let p = d.join("sous-dossier").join("config.toml");
        let mut c = Config::default();
        c.ui.float_pos = Some((10, 20));
        c.save(&p).unwrap();
        // Une deuxième sauvegarde remplace la première (renommage par-dessus un fichier existant).
        c.ui.float_pos = Some((30, 40));
        c.save(&p).unwrap();
        assert!(!p.with_file_name("config.toml.tmp").exists());
        let (back, w) = Config::load_or_default(&p);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(back.ui.float_pos, Some((30, 40)));
        std::fs::remove_dir_all(d).ok();
    }
}

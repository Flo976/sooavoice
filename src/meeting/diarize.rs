//! Diarisation de la piste « les autres » et empreintes de locuteur, avec sherpa-onnx (CPU).
//!
//! - Segmentation pyannote 3.0 (ONNX) + empreintes 3D-Speaker / WeSpeaker + regroupement
//!   (`OfflineSpeakerDiarization`).
//! - Empreinte d'un intervenant : moyenne des empreintes de ses tours de parole
//!   (`SpeakerEmbeddingExtractor`, même modèle), pour l'appariement aux voix mémorisées.
//!
//! Windows : la DLL `sherpa-onnx-c-api.dll` est chargée en différé, [`sherpa_status`] doit réussir
//! avant tout appel (sinon le premier appel ferait planter le processus). Linux et macOS : elle est
//! chargée au démarrage du programme, qui ne s'ouvre pas sans elle.

use anyhow::{Result, anyhow, bail};
use std::path::{Path, PathBuf};

/// Bibliothèques livrées, dans l'ordre de chargement. Hors de Windows, celle de sherpa trouve elle-même
/// son onnxruntime, dont le nom de fichier porte parfois une version.
const BIBLIOTHEQUES: &[&str] = if cfg!(windows) {
    &["onnxruntime.dll", "sherpa-onnx-c-api.dll"]
} else if cfg!(target_os = "macos") {
    &["libsherpa-onnx-c-api.dylib"]
} else {
    &["libsherpa-onnx-c-api.so"]
};

/// Dossiers où les chercher, pour un programme rangé dans `dir`.
fn dossiers_livres(dir: &Path, mac: bool) -> Vec<PathBuf> {
    let mut dirs = vec![dir.to_path_buf()];
    if mac && let Some(contents) = dir.parent() {
        // Contents/MacOS/sooavoice → Contents/Frameworks, comme le chemin posé par build.rs.
        dirs.push(contents.join("Frameworks"));
    }
    // Programmes d'essai (target/release/deps) : dans le dossier parent.
    if dir.file_name().is_some_and(|n| n == "deps")
        && let Some(p) = dir.parent()
    {
        dirs.push(p.to_path_buf());
    }
    dirs
}

/// Charge sherpa-onnx et SON onnxruntime depuis le dossier de l'exécutable (sinon : raison).
///
/// Windows fournit un autre `onnxruntime.dll` (1.17) dans System32, que le chargeur prendrait
/// pour la dépendance de sherpa si la bonne DLL n'est pas à côté de l'exe (plantage à la
/// première diarisation). Les deux DLL sont donc chargées par CHEMIN COMPLET, onnxruntime
/// d'abord : les chargements par nom qui suivent (dépendance, chargement différé) les
/// retrouvent déjà en mémoire.
/// Raison de l'indisponibilité de sherpa-onnx, le cas échéant.
pub fn sherpa_status() -> Result<(), String> {
    static OK: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    OK.get_or_init(|| {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let dir = exe.parent().ok_or("dossier de l'exécutable inconnu")?;
        charger_depuis(&dossiers_livres(dir, cfg!(target_os = "macos")))
    })
    .clone()
}

fn charger_depuis(dirs: &[PathBuf]) -> Result<(), String> {
    let found = dirs.iter().find(|d| BIBLIOTHEQUES.iter().all(|n| d.join(n).is_file())).ok_or_else(|| {
        let refaire = if cfg!(windows) { "relancer scripts\\build.ps1 puis scripts\\install.ps1" } else { "réinstallez Sooavoice" };
        format!("{} introuvables à côté de l'exécutable ({refaire})", BIBLIOTHEQUES.join(" et "))
    })?;
    for name in BIBLIOTHEQUES {
        // La bibliothèque reste chargée pour la durée du processus.
        crate::sys::processus::charger_bibliotheque(&found.join(name).to_string_lossy())
            .map_err(|e| format!("chargement de {name} : {e}"))?;
    }
    Ok(())
}

/// Tour de parole d'un intervenant (secondes de piste).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turn {
    pub start: f64,
    pub end: f64,
    pub cluster: usize,
}

#[derive(Debug, Clone)]
pub struct DiarSettings {
    pub segmentation_model: PathBuf,
    pub embedding_model: PathBuf,
    /// Seuil de regroupement de sherpa-onnx : DISTANCE cosinus (1 − similarité) maximale entre
    /// deux fenêtres d'un même groupe, lien complet (`FastClustering`, fastcluster
    /// `HCLUST_METHOD_COMPLETE` + `cutree_cdist`). Plus petit = plus d'intervenants.
    pub cluster_threshold: f32,
    /// Nombre d'intervenants connu (sherpa `num_clusters` ; le seuil est alors ignoré).
    pub num_clusters: Option<usize>,
    /// Pas de la fenêtre glissante de segmentation (fraction de la fenêtre de 10 s).
    pub window_shift: f32,
    pub threads: i32,
}

fn model_str(p: &Path) -> Result<String> {
    if !p.is_file() {
        bail!("modèle introuvable : {} ({})", p.display(), crate::engine::OBTENIR_LES_MODELES);
    }
    // sherpa-onnx ouvre les fichiers avec la page de code ANSI : nom court 8.3 si accents.
    crate::win::ansi_safe_path(p)
}

/// Extracteur d'empreintes de locuteur.
pub struct Embedder {
    ex: sherpa_onnx::SpeakerEmbeddingExtractor,
    pub model_name: String,
}

impl Embedder {
    pub fn load(model: &Path, threads: i32) -> Result<Self> {
        if let Err(e) = sherpa_status() {
            bail!("{e}");
        }
        let cfg = sherpa_onnx::SpeakerEmbeddingExtractorConfig {
            model: Some(model_str(model)?),
            num_threads: threads.max(1),
            debug: false,
            provider: Some("cpu".into()),
        };
        let ex = sherpa_onnx::SpeakerEmbeddingExtractor::create(&cfg)
            .ok_or_else(|| anyhow!("chargement du modèle d'empreinte {} impossible", model.display()))?;
        Ok(Self { ex, model_name: model_file_name(model) })
    }

    /// Empreinte d'un extrait 16 kHz (None s'il est trop court pour le modèle).
    pub fn embed(&self, samples: &[f32]) -> Option<Vec<f32>> {
        let stream = self.ex.create_stream()?;
        stream.accept_waveform(crate::types::SAMPLE_RATE as i32, samples);
        stream.input_finished();
        if !self.ex.is_ready(&stream) {
            return None;
        }
        self.ex.compute(&stream)
    }
}

pub fn model_file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Diarisation complète d'une piste 16 kHz : tours de parole triés, intervenants numérotés
/// 0, 1, 2… dans l'ordre de première prise de parole.
pub fn diarize(samples: &[f32], s: &DiarSettings) -> Result<Vec<Turn>> {
    if let Err(e) = sherpa_status() {
        bail!("{e}");
    }
    if samples.len() < crate::types::SAMPLE_RATE as usize {
        return Ok(Vec::new());
    }
    let mut cfg = sherpa_onnx::OfflineSpeakerDiarizationConfig::default();
    cfg.segmentation.pyannote.model = Some(model_str(&s.segmentation_model)?);
    cfg.segmentation.num_threads = s.threads.max(1);
    cfg.segmentation.pyannote.window_shift_ratio = s.window_shift.clamp(0.05, 1.0);
    cfg.embedding.model = Some(model_str(&s.embedding_model)?);
    cfg.embedding.num_threads = s.threads.max(1);
    cfg.clustering.num_clusters = s.num_clusters.filter(|n| *n > 0).map(|n| n as i32).unwrap_or(-1);
    cfg.clustering.threshold = s.cluster_threshold;
    cfg.min_duration_on = 0.3;
    cfg.min_duration_off = 0.5;
    let sd = sherpa_onnx::OfflineSpeakerDiarization::create(&cfg)
        .ok_or_else(|| anyhow!("initialisation de la diarisation impossible (modèles invalides ?)"))?;
    let res = sd.process(samples).ok_or_else(|| anyhow!("échec de la diarisation"))?;
    let raw: Vec<Turn> = res
        .sort_by_start_time()
        .into_iter()
        .filter(|t| t.end > t.start)
        .map(|t| Turn { start: t.start as f64, end: t.end as f64, cluster: t.speaker.max(0) as usize })
        .collect();
    Ok(renumber(raw))
}

/// Renumérote les intervenants dans l'ordre de première prise de parole.
pub fn renumber(mut turns: Vec<Turn>) -> Vec<Turn> {
    turns.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut map: Vec<(usize, usize)> = Vec::new();
    for t in &mut turns {
        let n = match map.iter().find(|(old, _)| *old == t.cluster) {
            Some((_, n)) => *n,
            None => {
                let n = map.len();
                map.push((t.cluster, n));
                n
            }
        };
        t.cluster = n;
    }
    turns
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Les bibliothèques de sherpa-onnx, copiées à côté du programme par la compilation, se chargent.
    #[test]
    fn bibliotheques_livrees_chargees() {
        assert_eq!(sherpa_status(), Ok(()));
        let d = std::env::temp_dir().join(format!("sooavoice-test-sherpa-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let e = charger_depuis(std::slice::from_ref(&d)).unwrap_err();
        assert!(e.contains(BIBLIOTHEQUES[0]) && e.contains("introuvables"), "{e}");
        // Présentes, mais pas de vraies bibliothèques. Pas sous Windows, qui pourrait ouvrir une fenêtre.
        #[cfg(unix)]
        {
            for n in BIBLIOTHEQUES {
                std::fs::write(d.join(n), "texte").unwrap();
            }
            assert!(charger_depuis(std::slice::from_ref(&d)).unwrap_err().starts_with("chargement de"));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dossiers_des_bibliotheques() {
        let app = Path::new("Sooavoice.app").join("Contents");
        assert_eq!(dossiers_livres(&app.join("MacOS"), true), [app.join("MacOS"), app.join("Frameworks")]);
        assert_eq!(dossiers_livres(Path::new("app"), false), [PathBuf::from("app")]);
        let cible = Path::new("target").join("release");
        assert_eq!(dossiers_livres(&cible.join("deps"), false), [cible.join("deps"), cible]);
    }

    #[test]
    fn renumerotation_ordre_de_parole() {
        let t = |s: f64, c: usize| Turn { start: s, end: s + 1.0, cluster: c };
        let r = renumber(vec![t(5.0, 0), t(1.0, 3), t(3.0, 0), t(7.0, 1)]);
        assert_eq!(r.iter().map(|t| t.cluster).collect::<Vec<_>>(), vec![0, 1, 1, 2]);
    }
}

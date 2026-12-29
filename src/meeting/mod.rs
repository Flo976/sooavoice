//! Mode réunion : deux pistes (micro = moi, son de l'ordinateur = les autres), transcription en
//! direct, passe finale propre (retranscription + diarisation + empreintes), nommage, sorties
//! Markdown et JSON. Voir docs/UTILISATION.md, section « Mode réunion ».

pub mod diarize;
pub mod doc;
pub mod eval;
pub mod final_pass;
pub mod live;
pub mod mots;
pub mod naming;
pub mod output;
pub mod recherche;
pub mod recorder;
pub mod redacteur;
pub mod regroup;
pub mod resume;
pub mod session;
pub mod title;
pub mod voiceprint;

use std::path::PathBuf;

pub use crate::types::MeetingSettings;

/// Réglages de la passe finale à partir de la configuration.
pub fn final_settings(ms: &MeetingSettings, models_dir: &std::path::Path, vad_model: PathBuf) -> final_pass::FinalSettings {
    let m = |p: &PathBuf| if p.is_absolute() { p.clone() } else { models_dir.join(p) };
    final_pass::FinalSettings {
        vad_model,
        diar: diarize::DiarSettings {
            segmentation_model: m(&ms.segmentation_model),
            embedding_model: m(&ms.embedding_model),
            cluster_threshold: ms.cluster_threshold,
            num_clusters: None,
            window_shift: ms.segmentation_step,
            threads: ms.diarization_threads as i32,
        },
        voiceprint_threshold: ms.voiceprint_threshold,
        self_name: ms.self_name.clone(),
        regroup: regroup::RegroupSettings { min_group_s: ms.min_group_seconds as f64, merge_similarity: ms.merge_similarity },
        remote_speakers: (ms.remote_speakers > 0).then_some(ms.remote_speakers as usize),
    }
}

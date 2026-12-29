//! Présence et taille des modèles. Seuls les fichiers livrés avec Sooavoice sont nommés.

use std::path::Path;

/// Fichiers ou dossiers connus du dossier des modèles, et leur rôle.
pub const NOMS: &[(&str, &str)] = &[
    ("ggml-large-v3-turbo.bin", "transcription, carte graphique"),
    ("ggml-large-v3-turbo-q8_0.bin", "transcription, carte graphique, réduit"),
    ("ggml-large-v3-turbo-q5_0.bin", "transcription, carte graphique, très réduit"),
    ("ggml-small-q5_1.bin", "transcription, processeur"),
    ("ggml-silero-v6.2.0.bin", "détection de la voix"),
    (crate::malgache::MODEL_DIR, "dictée en malgache"),
    ("pyannote-segmentation-3-0.onnx", "réunions, qui parle"),
    ("3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx", "réunions, voix"),
    (crate::correct::MODELE_GRAND, "correcteur, grand"),
    (crate::correct::MODELE_PETIT, "correcteur, petit"),
    ("sherpa-onnx-supertonic-3-tts-int8-2026-05-11", "voix du pilote"),
];

pub fn lire(dossier: &Path) -> Vec<String> {
    let mut l: Vec<String> = NOMS
        .iter()
        .map(|(nom, role)| match taille(&dossier.join(nom)) {
            Some(t) => format!("{nom} ({role}) : présent, {}", humaine(t)),
            None => format!("{nom} ({role}) : absent"),
        })
        .collect();
    let connus = |n: &str| NOMS.iter().any(|(c, _)| *c == n);
    let autres = std::fs::read_dir(dossier).map_or(0, |rd| rd.flatten().filter(|e| !e.file_name().to_str().is_some_and(connus)).count());
    if autres > 0 {
        l.push(format!("autres fichiers, non nommés : {autres}"));
    }
    l
}

/// Taille d'un fichier, ou des fichiers d'un dossier (sans ses sous-dossiers).
fn taille(p: &Path) -> Option<u64> {
    let m = std::fs::metadata(p).ok()?;
    if m.is_file() {
        return Some(m.len());
    }
    let fichiers = std::fs::read_dir(p).ok()?.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file());
    Some(fichiers.map(|m| m.len()).sum())
}

/// Les octets exacts servent à reconnaître un téléchargement coupé.
fn humaine(o: u64) -> String {
    format!("{:.1} Mo ({o} octets)", o as f64 / 1e6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modeles_presents_absents_et_personnels() {
        let d = std::env::temp_dir().join(format!("sooavoice-rapport-modeles-{}", std::process::id()));
        std::fs::create_dir_all(d.join(crate::malgache::MODEL_DIR)).unwrap();
        std::fs::write(d.join("ggml-small-q5_1.bin"), [0; 1500]).unwrap();
        std::fs::write(d.join(crate::malgache::MODEL_DIR).join("a"), [0; 7]).unwrap();
        std::fs::write(d.join("secret.bin"), [0; 9]).unwrap();
        let t = lire(&d).join("\n");
        let _ = std::fs::remove_dir_all(&d);
        assert!(t.contains("processeur) : présent, 0.0 Mo (1500 octets)") && t.contains("malgache) : présent, 0.0 Mo (7 octets)"), "{t}");
        assert!(t.contains("ggml-large-v3-turbo.bin (transcription, carte graphique) : absent"), "{t}");
        assert!(t.contains("autres fichiers, non nommés : 1") && !t.contains("secret"), "{t}");
        assert!(lire(&d).iter().all(|l| l.ends_with("absent")), "dossier absent");
    }

    /// Les modèles des réglages d'origine sont tous nommés ici.
    #[test]
    fn modeles_d_origine_connus() {
        let c = crate::config::Config::default();
        for m in [&c.engine.gpu_model, &c.engine.cpu_model, &c.engine.vad_model, &c.meeting.segmentation_model, &c.meeting.embedding_model] {
            assert!(NOMS.iter().any(|(n, _)| m.to_str() == Some(n)), "{m:?}");
        }
    }
}

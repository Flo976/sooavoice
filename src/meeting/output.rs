//! Écriture des transcriptions : `Documents\Sooavoice\Réunions\AAAA-MM-JJ HHhMM - <titre>\`
//! avec `transcription.md` et `transcription.json`. Pas de purge automatique.

use super::doc::{self, MeetingDoc};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub const MD_FILE: &str = "transcription.md";
pub const JSON_FILE: &str = "transcription.json";

/// Dossier « Documents » de l'utilisateur (suit la redirection OneDrive), repli %USERPROFILE%\Documents.
pub fn documents_dir() -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Documents, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath};
    // SAFETY : la chaîne renvoyée est libérée par CoTaskMemFree.
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Documents, KNOWN_FOLDER_FLAG(0), None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
    }
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default().join("Documents")
}

/// Dossier racine des réunions.
pub fn meetings_root(custom: Option<&Path>) -> PathBuf {
    match custom {
        Some(p) => p.to_path_buf(),
        None => documents_dir().join("Sooavoice").join("Réunions"),
    }
}

/// Écrit (ou réécrit) la transcription. Si `previous` est le dossier d'une écriture précédente
/// de la même réunion et que le titre a changé, le dossier est renommé. Renvoie le dossier.
pub fn write(doc: &MeetingDoc, root: &Path, previous: Option<&Path>) -> Result<PathBuf> {
    std::fs::create_dir_all(root).with_context(|| format!("création de {}", root.display()))?;
    let wanted = root.join(doc::folder_name(&doc.meeting.start, &doc.meeting.title));
    let dir = match previous {
        Some(prev) if prev != wanted && prev.exists() => {
            let target = unique(&wanted);
            match std::fs::rename(prev, &target) {
                Ok(()) => target,
                Err(e) => {
                    tracing::warn!("renommage du dossier de réunion : {e}");
                    prev.to_path_buf()
                }
            }
        }
        Some(prev) if prev.exists() => prev.to_path_buf(),
        _ => unique(&wanted),
    };
    std::fs::create_dir_all(&dir).with_context(|| format!("création de {}", dir.display()))?;
    atomic_write(&dir.join(MD_FILE), doc.to_markdown().as_bytes())?;
    atomic_write(&dir.join(JSON_FILE), doc.to_json().as_bytes())?;
    Ok(dir)
}

/// Nom libre : « … (2) », « … (3) » si le dossier existe déjà (deux réunions la même minute).
fn unique(p: &Path) -> PathBuf {
    if !p.exists() {
        return p.to_path_buf();
    }
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    for i in 2..1000 {
        let c = p.with_file_name(format!("{name} ({i})"));
        if !c.exists() {
            return c;
        }
    }
    p.to_path_buf()
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data).with_context(|| format!("écriture de {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("écriture de {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::doc::*;

    #[test]
    fn ecriture_et_renommage() {
        let root = std::env::temp_dir().join(format!("sooavoice-out-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let start = chrono::DateTime::parse_from_rfc3339("2026-11-02T14:00:00+01:00").unwrap();
        let mut d = MeetingDoc {
            schema_version: SCHEMA_VERSION,
            meeting: MeetingInfo { title: "Réunion".into(), start, end: start, duration: 0.0, recorded_duration: 0.0, language: "fr".into() },
            speakers: vec![],
            segments: vec![],
            pauses: vec![],
            generator: Generator { app: "a".into(), version: "v".into(), asr_model: "m".into(), diarization: "d".into(), final_pass_seconds: 0.0 },
        };
        let d1 = write(&d, &root, None).unwrap();
        assert!(d1.ends_with("2026-11-02 14h00 - Réunion"));
        assert!(d1.join(MD_FILE).exists() && d1.join(JSON_FILE).exists());
        // une autre réunion à la même minute ne l'écrase pas
        let other = write(&d, &root, None).unwrap();
        assert!(other.ends_with("2026-11-02 14h00 - Réunion (2)"));
        // titre changé au nommage : dossier renommé
        d.meeting.title = "Point budget".into();
        let d2 = write(&d, &root, Some(&d1)).unwrap();
        assert!(d2.ends_with("2026-11-02 14h00 - Point budget"));
        assert!(!d1.exists());
        assert!(std::fs::read_to_string(d2.join(MD_FILE)).unwrap().starts_with("# Point budget"));
        let _ = std::fs::remove_dir_all(&root);
    }
}

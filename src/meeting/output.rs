//! Écriture des transcriptions : `Documents\Sooavoice\Réunions\AAAA-MM-JJ HHhMM - <titre>\`
//! avec `transcription.md` et `transcription.json`. Pas de purge automatique.

use super::doc::{self, MeetingDoc};
use super::mots;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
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

/// Endroit d'un mot dans la transcription : segment, et rang parmi les écritures identiques du segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub segment: usize,
    pub rang: usize,
}

/// Ce qu'une correction change : toutes les occurrences, ou un seul passage (mot français courant).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Portee {
    Partout,
    Passage(Place),
}

/// Un passage corrigé : sa place dans l'ancien texte du segment, et la longueur de ce qui y est écrit.
#[derive(Debug, Clone, PartialEq)]
pub struct Passage {
    pub segment: usize,
    pub place: std::ops::Range<usize>,
    pub longueur: usize,
}

/// Résultat d'une correction.
#[derive(Debug, Clone)]
pub struct Correction {
    pub doc: MeetingDoc,
    /// Passages corrigés dans la transcription.
    pub passages: Vec<Passage>,
    /// Le Markdown, retouché à la main, n'a pas permis de retrouver le passage : il est inchangé.
    pub md_inchange: bool,
}

/// Relit la transcription d'un dossier. Les erreurs ne citent ni chemin (il contient le titre) ni
/// contenu : elles vont au journal.
pub fn lire(dir: &Path) -> Result<MeetingDoc> {
    let json = std::fs::read(dir.join(JSON_FILE)).context("lecture de la transcription")?;
    let Ok(doc) = serde_json::from_slice::<MeetingDoc>(&json) else { bail!("transcription illisible") };
    if doc.schema_version != doc::SCHEMA_VERSION {
        bail!("transcription d'une autre version de Sooavoice");
    }
    Ok(doc)
}

/// Corrige un mot dans la transcription déjà écrite, sur place (contrairement à [`write`], le
/// dossier n'est jamais renommé). Un Markdown retouché à la main (différent de celui que donne le
/// JSON) n'est pas refait : seuls les mots y changent.
pub fn corriger(dir: &Path, entendu: &str, bon: &str, portee: Portee) -> Result<Correction> {
    let ancien = lire(dir)?;
    let mut doc = ancien.clone();
    let mut passages = Vec::new();
    match portee {
        Portee::Partout => {
            for (segment, s) in doc.segments.iter_mut().enumerate() {
                let (texte, places) = mots::remplacer_partout(&s.text, entendu, bon);
                s.text = texte;
                passages.extend(places.into_iter().map(|(place, longueur)| Passage { segment, place, longueur }));
            }
        }
        Portee::Passage(p) => {
            let place = doc.segments.get(p.segment).and_then(|s| mots::occurrences(&s.text, entendu, true).into_iter().nth(p.rang));
            if let Some(place) = place {
                doc.segments[p.segment].text.replace_range(place.clone(), bon);
                passages.push(Passage { segment: p.segment, place, longueur: bon.len() });
            }
        }
    }
    let mut md_inchange = false;
    let chemin = dir.join(MD_FILE);
    let md = match std::fs::read(&chemin) {
        Ok(octets) => Some(String::from_utf8(octets).ok().context("Markdown illisible")?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).context("lecture du Markdown"),
    };
    let nouveau = match (&md, portee) {
        (None, _) => None,
        (Some(md), _) if *md == ancien.to_markdown() => Some(doc.to_markdown()),
        (Some(md), Portee::Partout) => Some(mots::remplacer_partout(md, entendu, &doc::escape_md(bon)).0),
        (Some(md), Portee::Passage(p)) => {
            let r = passages.first().and_then(|x| corriger_passage(md, &ancien.segments[p.segment].text, x.place.clone(), &doc::escape_md(bon)));
            md_inchange = r.is_none();
            r
        }
    };
    // Markdown d'abord : si la seconde écriture échoue, un nouvel essai retrouve encore le mot dans
    // le JSON, et le Markdown passe alors pour retouché (seuls les mots y changeront).
    if let Some(n) = nouveau.filter(|n| md.as_ref() != Some(n)) {
        atomic_write(&chemin, n.as_bytes())?;
    }
    if doc != ancien {
        atomic_write(&dir.join(JSON_FILE), doc.to_json().as_bytes())?;
    }
    Ok(Correction { doc, passages, md_inchange })
}

/// Corrige un seul passage dans un Markdown retouché : cherché avec le plus possible de ce qui
/// l'entourait, et seulement s'il n'y a pas d'ambiguïté.
fn corriger_passage(md: &str, segment: &str, place: std::ops::Range<usize>, bon: &str) -> Option<String> {
    for rayon in [usize::MAX, 80, 40, 20] {
        let debut = segment[..place.start].char_indices().rev().take(rayon).last().map_or(place.start, |(i, _)| i);
        let fin = segment[place.end..].char_indices().nth(rayon).map_or(segment.len(), |(i, _)| place.end + i);
        let avant = doc::escape_md(&segment[debut..place.start]);
        let mot = doc::escape_md(&segment[place.clone()]);
        let cherche = format!("{avant}{mot}{}", doc::escape_md(&segment[place.end..fin]));
        let mut trouves = md.match_indices(&cherche);
        if let (Some((i, _)), None) = (trouves.next(), trouves.next()) {
            let i = i + avant.len();
            return Some(format!("{}{bon}{}", &md[..i], &md[i + mot.len()..]));
        }
    }
    None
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

pub(super) fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let r = std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r.with_context(|| format!("écriture de {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::doc::*;

    fn reunion(nom: &str, textes: &[&str]) -> (PathBuf, PathBuf, MeetingDoc) {
        let root = std::env::temp_dir().join(format!("sooavoice-corr-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let start = chrono::DateTime::parse_from_rfc3339("2026-11-02T14:00:00+01:00").unwrap();
        let d = MeetingDoc {
            schema_version: SCHEMA_VERSION,
            meeting: MeetingInfo { title: "Point devis".into(), start, end: start, duration: 60.0, recorded_duration: 60.0, language: "fr".into() },
            speakers: vec![Speaker { id: "s1".into(), name: "Odalie Renn".into(), is_self: false, voiceprint_matched: false, score: None }],
            segments: textes
                .iter()
                .enumerate()
                .map(|(i, t)| Segment { start: i as f64 * 4.0, end: i as f64 * 4.0 + 3.0, speaker_id: "s1".into(), text: t.to_string() })
                .collect(),
            pauses: vec![],
            generator: Generator { app: "a".into(), version: "v".into(), asr_model: "m".into(), diarization: "d".into(), final_pass_seconds: 0.0 },
        };
        let dir = write(&d, &root, None).unwrap();
        (root, dir, d)
    }

    fn md(dir: &Path) -> String {
        std::fs::read_to_string(dir.join(MD_FILE)).unwrap()
    }

    #[test]
    fn correction_partout_mots_entiers_et_casse() {
        let (root, dir, _) = reunion(
            "partout",
            &["On voit ça avec Kervadeck. KERVADECK est d'accord.", "L'offre de l'Kervadeck, pas Kervadecks ni Kervadeck-Nord."],
        );
        let c = corriger(&dir, "Kervadeck", "Kervadec", Portee::Partout).unwrap();
        assert_eq!(c.passages.len(), 3);
        assert!(!c.md_inchange);
        assert_eq!(c.doc.segments[0].text, "On voit ça avec Kervadec. KERVADEC est d'accord.");
        assert_eq!(c.doc.segments[1].text, "L'offre de l'Kervadec, pas Kervadecks ni Kervadeck-Nord.");
        // Les deux fichiers disent la même chose, sur place : ni renommage ni fichier temporaire.
        assert_eq!(lire(&dir).unwrap(), c.doc);
        assert_eq!(md(&dir), c.doc.to_markdown());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        // Plusieurs mots, espaces du texte compris.
        let c = corriger(&dir, "Kervadec est", "Yann Kervadec est", Portee::Partout).unwrap();
        assert_eq!(c.passages.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mot_courant_un_seul_passage() {
        let (root, dir, _) = reunion("passage", &["Une rose, puis madame rose arrive.", "La rose est belle. La rose est belle."]);
        let c = corriger(&dir, "rose", "Roze", Portee::Passage(Place { segment: 0, rang: 1 })).unwrap();
        assert_eq!(c.passages.len(), 1);
        assert_eq!(c.doc.segments[0].text, "Une rose, puis madame Roze arrive.");
        assert_eq!(c.doc.segments[1].text, "La rose est belle. La rose est belle.");
        assert_eq!(md(&dir), c.doc.to_markdown());
        // Passage disparu : rien n'est écrit.
        let avant = md(&dir);
        assert_eq!(corriger(&dir, "rose", "Roze", Portee::Passage(Place { segment: 0, rang: 5 })).unwrap().passages.len(), 0);
        assert_eq!(corriger(&dir, "rose", "Roze", Portee::Passage(Place { segment: 9, rang: 0 })).unwrap().passages.len(), 0);
        assert_eq!(md(&dir), avant);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn compte_rendu_retouche_a_la_main_preserve() {
        let (root, dir, _) = reunion("retouche", &["Kervadeck valide le devis.", "On demande à madame rose. Une rose suffit.", "Oui. Une rose suffit."]);
        let retouche = md(&dir).replace("valide le devis", "**valide** le devis (à relancer)").replace("\n", "\r\n") + "## Mes notes\r\nRappeler Kervadeck lundi.\r\n";
        std::fs::write(dir.join(MD_FILE), &retouche).unwrap();
        corriger(&dir, "Kervadeck", "Kervadec", Portee::Partout).unwrap();
        assert_eq!(md(&dir), retouche.replace("Kervadeck", "Kervadec"), "seul le mot change, notes et fins de ligne gardées");
        assert_eq!(lire(&dir).unwrap().segments[0].text, "Kervadec valide le devis.");
        // Mot courant : le passage est retrouvé par ce qui l'entoure.
        let c = corriger(&dir, "rose", "Roze", Portee::Passage(Place { segment: 1, rang: 0 })).unwrap();
        assert!(!c.md_inchange);
        assert!(md(&dir).contains("madame Roze. Une rose suffit."), "{}", md(&dir));
        // Passage introuvable (phrase effacée par l'utilisateur) : son fichier n'est pas touché.
        let sans = md(&dir).replace("Oui. Une rose suffit.", "");
        std::fs::write(dir.join(MD_FILE), &sans).unwrap();
        let c = corriger(&dir, "rose", "Roze", Portee::Passage(Place { segment: 2, rang: 0 })).unwrap();
        assert!(c.md_inchange && c.passages.len() == 1);
        assert_eq!(md(&dir), sans);
        // Markdown supprimé : il n'est pas recréé.
        std::fs::remove_file(dir.join(MD_FILE)).unwrap();
        corriger(&dir, "devis", "Devis", Portee::Partout).unwrap();
        assert!(!dir.join(MD_FILE).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn format_inconnu_jamais_reecrit() {
        let (root, dir, mut d) = reunion("format", &["Kervadeck."]);
        d.schema_version = SCHEMA_VERSION + 1;
        std::fs::write(dir.join(JSON_FILE), d.to_json()).unwrap();
        let avant = md(&dir);
        assert!(corriger(&dir, "Kervadeck", "Kervadec", Portee::Partout).is_err());
        assert_eq!(md(&dir), avant);
        let _ = std::fs::remove_dir_all(&root);
    }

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

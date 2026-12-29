//! Résumé d'une réunion dans son dossier : `resume.json` (versionné) et `resume.md`.
//!
//! La rédaction est dans le crate `sooavoice-correcteur` ([`sooavoice_correcteur::resume`]), le fil et
//! le modèle dans [`super::redacteur`]. Ici : ce qui est lu de la transcription, son empreinte, et des
//! fichiers qui ne sont jamais écrits pour un autre texte que celui qui a été résumé.

use super::doc::{MeetingDoc, escape_md};
use super::output::{self, atomic_write};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sooavoice_correcteur::resume::{Element, Replique, Resume};
use std::path::Path;

pub const JSON_FILE: &str = "resume.json";
pub const MD_FILE: &str = "resume.md";
/// Un seul fil écrit à la fois : la rédaction, ou [`signaler`].
static ECRITURE: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// Version du format de `resume.json`. À incrémenter à tout changement incompatible.
pub const VERSION: u32 = 1;
const TAILLE_MAX: u64 = 4 * 1024 * 1024;
pub const MENTION: &str = "Rédigé automatiquement, à relire";
const A_REFAIRE: &str = "À refaire : le compte rendu a changé depuis ce résumé.";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fiche {
    pub version: u32,
    pub redige_le: DateTime<FixedOffset>,
    /// Fichier du modèle ; vide si la réunion était trop courte pour qu'il soit appelé.
    pub modele: String,
    /// [`empreinte`] de la transcription résumée.
    pub transcription: String,
    /// SHA-256 du Markdown écrit : différent, il a été retouché à la main.
    #[serde(default)]
    pub markdown: String,
    #[serde(default)]
    pub trop_courte: bool,
    /// Les passages sont des rangs dans `segments` de la transcription, à partir de 0.
    pub contenu: Resume,
}

/// Ce que le résumé utilise de la transcription : qui parle, et ce qu'il dit. Un mot corrigé ou un nom
/// changé la modifie ; un titre changé, non.
pub fn empreinte(doc: &MeetingDoc) -> String {
    let mut h = Sha256::new();
    for r in repliques(doc) {
        h.update((r.qui.len() as u64).to_le_bytes());
        h.update(r.qui.as_bytes());
        h.update((r.texte.len() as u64).to_le_bytes());
        h.update(r.texte.as_bytes());
    }
    format!("{:x}", h.finalize())
}

pub fn repliques(doc: &MeetingDoc) -> Vec<Replique> {
    doc.segments.iter().map(|s| Replique { qui: doc.speaker_name(&s.speaker_id), texte: s.text.clone() }).collect()
}

/// Résumé d'un dossier. None : aucun, illisible, ou d'une autre version.
pub fn lire(dossier: &Path) -> Option<Fiche> {
    let f = dossier.join(JSON_FILE);
    if std::fs::metadata(&f).ok()?.len() > TAILLE_MAX {
        return None;
    }
    let f: Fiche = serde_json::from_slice(&std::fs::read(&f).ok()?).ok()?;
    (f.version == VERSION).then_some(f)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ecrit {
    Oui,
    /// La transcription a changé depuis qu'elle a été lue : rien n'est écrit.
    Change,
}

/// Écrit le résumé, si la transcription du dossier est toujours celle qui a été résumée. Le dossier
/// n'est jamais recréé.
pub fn ecrire(dossier: &Path, mut fiche: Fiche) -> Result<Ecrit> {
    let _seul = ECRITURE.lock().unwrap_or_else(|e| e.into_inner());
    let doc = output::lire(dossier)?;
    if empreinte(&doc) != fiche.transcription {
        return Ok(Ecrit::Change);
    }
    let md = markdown(&fiche, &doc);
    let ancien = dossier.join(MD_FILE);
    if let Ok(present) = std::fs::read(&ancien)
        && lire(dossier).is_none_or(|f| f.markdown != sha(&present))
    {
        std::fs::rename(&ancien, libre(dossier)).context("résumé retouché non mis de côté")?;
    }
    fiche.markdown = sha(md.as_bytes());
    // Le JSON en dernier : c'est lui que l'application lit.
    atomic_write(&ancien, md.as_bytes())?;
    let json = serde_json::to_string_pretty(&fiche).context("résumé")?;
    atomic_write(&dossier.join(JSON_FILE), json.as_bytes())?;
    // Corrigée pendant l'écriture : l'empreinte écrite le dira à la lecture.
    Ok(Ecrit::Oui)
}

/// Où mettre de côté un résumé retouché à la main, sans écraser celui d'avant.
fn libre(dossier: &Path) -> std::path::PathBuf {
    let mut p = dossier.join("resume (ancien).md");
    for i in 2..1000 {
        if !p.exists() {
            break;
        }
        p = dossier.join(format!("resume (ancien {i}).md"));
    }
    p
}

/// La transcription vient de changer : `resume.md` le dit aussi, pour qui l'ouvre sans Sooavoice.
/// Retouché à la main, il est laissé tel quel.
pub fn signaler(dossier: &Path) -> Result<()> {
    let _seul = ECRITURE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut fiche) = lire(dossier) else { return Ok(()) };
    let (chemin, md) = (dossier.join(MD_FILE), markdown(&fiche, &output::lire(dossier)?));
    if sha(md.as_bytes()) == fiche.markdown || std::fs::read(&chemin).map_or(true, |p| sha(&p) != fiche.markdown) {
        return Ok(());
    }
    fiche.markdown = sha(md.as_bytes());
    atomic_write(&chemin, md.as_bytes())?;
    atomic_write(&dossier.join(JSON_FILE), serde_json::to_string_pretty(&fiche).context("résumé")?.as_bytes())
}

fn sha(d: &[u8]) -> String {
    format!("{:x}", Sha256::digest(d))
}

/// Un passage existe-t-il encore ? Un `resume.json` retouché ne doit rien casser.
fn heures(passages: &[usize], doc: &MeetingDoc) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for s in passages.iter().filter_map(|p| doc.segments.get(*p)) {
        let h = doc.clock(s.start).format("%H:%M").to_string();
        if !v.contains(&h) {
            v.push(h);
        }
    }
    v
}

/// Une rubrique : titre, ce qui est dit quand elle est vide, et ses lignes.
pub struct Rubrique {
    pub cle: &'static str,
    pub titre: &'static str,
    pub vide: &'static str,
    pub lignes: Vec<Ligne>,
}
pub struct Ligne {
    /// « Tsiory, vendredi » : pour une action.
    pub qui: String,
    pub quand: String,
    pub texte: String,
    pub passages: Vec<usize>,
}

pub fn rubriques(f: &Fiche) -> Vec<Rubrique> {
    let simples = |l: &[Element]| {
        l.iter().map(|e| Ligne { qui: String::new(), quand: String::new(), texte: e.texte.clone(), passages: e.passages.clone() }).collect::<Vec<_>>()
    };
    let r = &f.contenu;
    let actions = r
        .actions
        .iter()
        .map(|a| Ligne {
            qui: a.personne.clone().unwrap_or_default(),
            quand: a.echeance.clone().unwrap_or_default(),
            texte: a.texte.clone(),
            passages: a.passages.clone(),
        })
        .collect();
    let mut v = vec![
        Rubrique { cle: "resume", titre: "En bref", vide: "", lignes: simples(&r.resume) },
        Rubrique { cle: "points", titre: "Points abordés", vide: "", lignes: simples(&r.points) },
        Rubrique { cle: "decisions", titre: "Décisions", vide: "Aucune décision relevée.", lignes: simples(&r.decisions) },
        Rubrique { cle: "actions", titre: "Qui fait quoi", vide: "Aucune tâche relevée.", lignes: actions },
        Rubrique { cle: "questions", titre: "Questions ouvertes", vide: "", lignes: simples(&r.questions) },
    ];
    v.retain(|r| !(r.lignes.is_empty() && r.vide.is_empty()));
    v
}

pub const TROP_COURTE: &str = "Réunion trop courte pour un résumé.";

/// Titre, puis (titre de rubrique, lignes). `echappe` : pour du Markdown.
fn composer(f: &Fiche, doc: &MeetingDoc, titre: &dyn Fn(&str) -> String, echappe: &dyn Fn(&str) -> String) -> String {
    let mut t = format!("{MENTION}.\n");
    if f.transcription != empreinte(doc) {
        t.push_str(&format!("\n{A_REFAIRE}\n"));
    }
    if f.trop_courte {
        return format!("{t}\n{TROP_COURTE}\n");
    }
    for r in rubriques(f) {
        t.push_str(&format!("\n{}\n\n", titre(r.titre)));
        if r.lignes.is_empty() {
            t.push_str(&format!("{}\n", r.vide));
        }
        for l in r.lignes {
            let qui = if l.qui.is_empty() { String::new() } else { format!("{} : ", echappe(&l.qui)) };
            let quand = if l.quand.is_empty() { String::new() } else { format!(" ({})", echappe(&l.quand)) };
            let h = heures(&l.passages, doc);
            let h = if h.is_empty() { String::new() } else { format!(" [{}]", h.join(", ")) };
            t.push_str(&format!("- {qui}{}{quand}{h}\n", echappe(&l.texte)));
        }
    }
    t
}

fn titre_de(doc: &MeetingDoc) -> &str {
    let t = doc.meeting.title.trim();
    if t.is_empty() { "Réunion" } else { t }
}

pub fn markdown(f: &Fiche, doc: &MeetingDoc) -> String {
    format!("# Résumé : {}\n\n{}", escape_md(titre_de(doc)), composer(f, doc, &|t| format!("## {t}"), &escape_md))
}

/// Texte de « Copier le résumé ».
pub fn texte(dossier: &Path) -> Result<String> {
    let doc = output::lire(dossier)?;
    let Some(f) = lire(dossier) else { bail!("pas de résumé") };
    Ok(format!("{}\n{}", titre_de(&doc), composer(&f, &doc, &str::to_string, &str::to_string)).replace('\n', "\r\n"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::meeting::doc::SELF_ID;
    use sooavoice_correcteur::resume::Action;
    use std::path::PathBuf;

    pub(crate) fn reunion(nom: &str) -> (PathBuf, PathBuf) {
        let racine = std::env::temp_dir().join(format!("sooavoice-test-resume-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&racine);
        std::fs::create_dir_all(&racine).unwrap();
        let n = crate::ui::principale::donnees::tests::ecrire(&racine, "Point hebdo", 28, "On remonte le bouton. Tsiory, tu peux le faire ?");
        (racine.clone(), racine.join(n))
    }

    pub(crate) fn fiche(doc: &MeetingDoc) -> Fiche {
        let e = |t: &str, p: &[usize]| Element { texte: t.into(), passages: p.to_vec() };
        Fiche {
            version: VERSION,
            redige_le: doc.meeting.end,
            modele: "essai".into(),
            transcription: empreinte(doc),
            markdown: String::new(),
            trop_courte: false,
            contenu: Resume {
                resume: vec![e("Le bouton de contact remonte.", &[0])],
                points: vec![e("Place du *bouton*", &[0, 1])],
                decisions: vec![],
                actions: vec![Action { texte: "Remonter le bouton".into(), personne: Some("Tsiory".into()), echeance: Some("vendredi".into()), passages: vec![2, 99] }],
                questions: vec![],
            },
        }
    }

    #[test]
    fn ecriture_relecture_et_mise_en_forme() {
        let (racine, d) = reunion("ecrit");
        let doc = output::lire(&d).unwrap();
        assert_eq!(ecrire(&d, fiche(&doc)).unwrap(), Ecrit::Oui);
        let f = lire(&d).unwrap();
        assert_eq!(f.contenu, fiche(&doc).contenu);
        let md = std::fs::read_to_string(d.join(MD_FILE)).unwrap();
        assert!(md.starts_with("# Résumé : Point hebdo\n\nRédigé automatiquement, à relire.\n"), "{md}");
        // Une rubrique vide le dit ; un passage inexistant n'est pas cité.
        assert!(md.contains("## Décisions\n\nAucune décision relevée.") && md.contains("- Tsiory : Remonter le bouton (vendredi) [14:05]\n"), "{md}");
        assert!(!md.contains("Questions ouvertes") && md.contains("\\*bouton\\*"), "{md}");
        let t = texte(&d).unwrap();
        assert!(t.contains("Place du *bouton* [14:03, 14:04]\r\n") && !t.contains('#'), "{t}");
        let _ = std::fs::remove_dir_all(&racine);
    }

    #[test]
    fn transcription_changee_ou_dossier_disparu() {
        let (racine, d) = reunion("change");
        let doc = output::lire(&d).unwrap();
        let f = fiche(&doc);
        output::corriger(&d, "bouton", "menu", output::Portee::Partout).unwrap();
        assert_eq!(ecrire(&d, f.clone()).unwrap(), Ecrit::Change);
        assert!(!d.join(JSON_FILE).exists() && !d.join(MD_FILE).exists(), "rien n'est écrit pour un autre texte");
        // Un nom changé compte aussi, un titre non.
        let mut autre = output::lire(&d).unwrap();
        let avant = empreinte(&autre);
        autre.meeting.title = "Autre".into();
        assert_eq!(empreinte(&autre), avant);
        autre.speakers.iter_mut().find(|s| s.id == SELF_ID).unwrap().name = "Odalie".into();
        assert_ne!(empreinte(&autre), avant);
        std::fs::remove_dir_all(&d).unwrap();
        assert!(ecrire(&d, f).is_err());
        assert!(!d.exists(), "un dossier supprimé n'est pas recréé");
        let _ = std::fs::remove_dir_all(&racine);
    }

    #[test]
    fn fichier_abime_ou_retouche() {
        let (racine, d) = reunion("abime");
        let doc = output::lire(&d).unwrap();
        for x in ["", "{", "{\"version\":99}", "[1,2]"] {
            std::fs::write(d.join(JSON_FILE), x).unwrap();
            assert!(lire(&d).is_none(), "{x}");
        }
        ecrire(&d, fiche(&doc)).unwrap();
        ecrire(&d, fiche(&doc)).unwrap();
        assert!(!d.join("resume (ancien).md").exists(), "non retouché : refait sur place");
        for (notes, nom) in [("mes notes", "resume (ancien).md"), ("autres notes", "resume (ancien 2).md")] {
            std::fs::write(d.join(MD_FILE), notes).unwrap();
            ecrire(&d, fiche(&doc)).unwrap();
            assert_eq!(std::fs::read_to_string(d.join(nom)).unwrap(), notes);
        }
        assert_eq!(std::fs::read_to_string(d.join("resume (ancien).md")).unwrap(), "mes notes", "jamais écrasé");
        let mut f = lire(&d).unwrap();
        f.version = VERSION + 1;
        std::fs::write(d.join(JSON_FILE), serde_json::to_string(&f).unwrap()).unwrap();
        assert!(lire(&d).is_none(), "autre version");
        let _ = std::fs::remove_dir_all(&racine);
    }

    #[test]
    fn fichier_perime_le_dit() {
        let (racine, d) = reunion("perime");
        signaler(&d).unwrap();
        assert!(!d.join(MD_FILE).exists(), "sans résumé, rien n'est écrit");
        let doc = output::lire(&d).unwrap();
        ecrire(&d, fiche(&doc)).unwrap();
        let md = || std::fs::read_to_string(d.join(MD_FILE)).unwrap();
        signaler(&d).unwrap();
        assert!(!md().contains(A_REFAIRE));
        output::corriger(&d, "bouton", "menu", output::Portee::Partout).unwrap();
        signaler(&d).unwrap();
        assert!(md().contains(A_REFAIRE) && texte(&d).unwrap().contains(A_REFAIRE), "{}", md());
        // Ce n'est pas une retouche : refait sur place.
        ecrire(&d, fiche(&output::lire(&d).unwrap())).unwrap();
        assert!(!md().contains(A_REFAIRE) && !d.join("resume (ancien).md").exists());
        // Retouché à la main : laissé tel quel.
        std::fs::write(d.join(MD_FILE), "mes notes").unwrap();
        output::corriger(&d, "menu", "lien", output::Portee::Partout).unwrap();
        signaler(&d).unwrap();
        assert_eq!(md(), "mes notes");
        let _ = std::fs::remove_dir_all(&racine);
    }

    #[test]
    fn reunion_trop_courte() {
        let (racine, d) = reunion("courte");
        let doc = output::lire(&d).unwrap();
        let md = markdown(&Fiche { trop_courte: true, ..fiche(&doc) }, &doc);
        assert!(md.contains(TROP_COURTE) && !md.contains("##"));
        let _ = std::fs::remove_dir_all(&racine);
    }
}

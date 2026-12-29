//! Listes de la grande fenêtre (vocabulaire, historique, réunions, voix mémorisées, compte rendu) :
//! trop longues pour l'état, elles sont envoyées à part, quand elles sont montrées ou changent.
//! Tout est du texte brut : la page l'affiche par `textContent`.

use crate::meeting::doc::{Block, MeetingDoc, SELF_ID, blocks, format_duration};
use crate::meeting::mots;
use crate::meeting::output::JSON_FILE;
use crate::meeting::voiceprint::Voiceprint;
use crate::types::{HistoryEntry, Replacement};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Datelike, FixedOffset, NaiveDate};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// Comptes rendus listés, les plus récents d'abord.
const REUNIONS_MAX: usize = 200;
/// Un compte rendu plus gros n'a pas été écrit par Sooavoice (dix heures de réunion font 5 Mo).
const COMPTE_RENDU_MAX: u64 = 30 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Vocabulaire {
    /// Le plus récent d'abord.
    pub mots: Vec<String>,
    /// (forme entendue, bonne forme), la plus récente d'abord.
    pub remplacements: Vec<(String, String)>,
}

impl Vocabulaire {
    pub fn nouveau(mots: &[String], regles: &[Replacement]) -> Self {
        Self {
            mots: mots.iter().rev().cloned().collect(),
            remplacements: regles.iter().rev().map(|r| (r.from.clone(), r.to.clone())).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Phrase {
    pub cle: String,
    pub jour: String,
    pub heure: String,
    pub texte: String,
    /// Application, ou autre ordinateur ; et ce qui n'a pas pu être tapé.
    pub ou: String,
}

pub fn historique(entrees: &[HistoryEntry], aujourdhui: NaiveDate) -> Vec<Phrase> {
    entrees
        .iter()
        .filter(|e| !e.text.trim().is_empty())
        .map(|e| {
            let ou = match e.dest.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
                Some(d) => d.trim_start_matches("→ ").to_string(),
                None => {
                    let app = super::etat::application(&e.app);
                    let suite = match (e.delivered, e.in_clipboard) {
                        (true, _) => "",
                        (false, true) => "non tapé, laissé dans le presse-papiers",
                        (false, false) => "non tapé",
                    };
                    [app.as_str(), suite].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")
                }
            };
            Phrase {
                cle: super::etat::cle(e),
                jour: jour(e.at.date_naive(), aujourdhui),
                heure: e.at.format("%H:%M").to_string(),
                texte: e.text.trim().to_string(),
                ou,
            }
        })
        .collect()
}

/// « Aujourd'hui », « Hier », « Vendredi 25 décembre », et l'année si ce n'est pas la même.
pub fn jour(d: NaiveDate, aujourdhui: NaiveDate) -> String {
    const JOURS: [&str; 7] = ["Lundi", "Mardi", "Mercredi", "Jeudi", "Vendredi", "Samedi", "Dimanche"];
    const MOIS: [&str; 12] =
        ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];
    match (aujourdhui - d).num_days() {
        0 => return "Aujourd'hui".into(),
        1 => return "Hier".into(),
        _ => {}
    }
    let n = if d.day() == 1 { "1er".to_string() } else { d.day().to_string() };
    let annee = if d.year() == aujourdhui.year() { String::new() } else { format!(" {}", d.year()) };
    format!("{} {n} {}{annee}", JOURS[d.weekday().num_days_from_monday() as usize], MOIS[d.month0() as usize])
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reunion {
    /// Nom de son dossier : c'est aussi ce que la page renvoie pour l'ouvrir.
    pub dossier: String,
    pub titre: String,
    /// « Aujourd'hui, 14:03, 42 min, 3 personnes ».
    pub detail: String,
}

/// Ce que la liste lit d'un compte rendu, sans garder son texte.
#[derive(Deserialize)]
struct Apercu {
    meeting: ApercuReunion,
    segments: Vec<ApercuSegment>,
}
#[derive(Deserialize)]
struct ApercuReunion {
    title: String,
    start: DateTime<FixedOffset>,
    duration: f64,
}
#[derive(Deserialize)]
struct ApercuSegment {
    speaker_id: String,
}

fn detail(debut: DateTime<FixedOffset>, duree: f64, personnes: usize, aujourdhui: NaiveDate) -> String {
    let personnes = match personnes {
        0 => String::new(),
        1 => ", 1 personne".into(),
        n => format!(", {n} personnes"),
    };
    format!("{}, {}, {}{personnes}", jour(debut.date_naive(), aujourdhui), debut.format("%H:%M"), format_duration(duree))
}

fn titre(t: &str) -> String {
    let t = t.trim();
    if t.is_empty() { "Réunion".into() } else { t.into() }
}

/// Comptes rendus du dossier des réunions. Les autres dossiers et les fichiers illisibles sont ignorés.
pub fn reunions(racine: &Path, aujourdhui: NaiveDate) -> Vec<Reunion> {
    let mut dossiers: Vec<String> = std::fs::read_dir(racine)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| dossier(racine, n).is_ok())
        .collect();
    // Leur nom commence par la date.
    dossiers.sort_by(|a, b| b.cmp(a));
    dossiers.truncate(REUNIONS_MAX);
    let mut lues: Vec<(DateTime<FixedOffset>, Reunion)> = dossiers
        .into_iter()
        .filter_map(|nom| {
            let a: Apercu = serde_json::from_slice(&lire(&racine.join(&nom)).ok()?).ok()?;
            let voix: std::collections::HashSet<_> = a.segments.iter().map(|s| s.speaker_id.as_str()).collect();
            let detail = detail(a.meeting.start, a.meeting.duration, voix.len(), aujourdhui);
            Some((a.meeting.start, Reunion { dossier: nom, titre: titre(&a.meeting.title), detail }))
        })
        .collect();
    lues.sort_by(|a, b| b.0.cmp(&a.0));
    lues.into_iter().map(|(_, r)| r).collect()
}

/// Dossier d'une réunion, d'après son nom venu de la page : directement dans `racine`, et avec un
/// compte rendu. Tout le reste est refusé.
pub fn dossier(racine: &Path, nom: &str) -> Result<PathBuf> {
    let mut parties = Path::new(nom).components();
    if !matches!((parties.next(), parties.next()), (Some(Component::Normal(_)), None)) || nom.contains([':', '/', '\\']) {
        bail!("nom de dossier refusé");
    }
    let d = racine.join(nom);
    if !d.join(JSON_FILE).is_file() {
        bail!("pas de compte rendu dans ce dossier");
    }
    Ok(d)
}

fn lire(dossier: &Path) -> Result<Vec<u8>> {
    let f = dossier.join(JSON_FILE);
    if std::fs::metadata(&f)?.len() > COMPTE_RENDU_MAX {
        bail!("compte rendu trop gros");
    }
    std::fs::read(&f).with_context(|| format!("lecture de {}", f.display()))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompteRendu {
    pub dossier: String,
    pub titre: String,
    pub detail: String,
    pub tours: Vec<Tour>,
    pub resume: super::resume::VueResume,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tour {
    pub heure: String,
    /// Vide : pause de la réunion.
    pub qui: String,
    /// 0 : l'utilisateur ; 1, 2… : les autres, dans l'ordre où ils parlent.
    pub voix: usize,
    #[serde(skip)]
    pub texte: String,
    /// Le même texte, coupé autour des mots à vérifier : (morceau, numéro du mot ; 0 : aucun).
    pub morceaux: Vec<(String, u32)>,
}

pub fn compte_rendu(racine: &Path, nom: &str, aujourdhui: NaiveDate) -> Result<CompteRendu> {
    let d = dossier(racine, nom)?;
    let doc: MeetingDoc = serde_json::from_slice(&lire(&d)?).context("compte rendu illisible")?;
    let douteux = mots::douteux(&d);
    let autres: Vec<&str> = doc.active_speakers().iter().map(|s| s.id.as_str()).filter(|id| *id != SELF_ID).collect();
    let tours = blocks(&doc)
        .into_iter()
        .map(|b| match b {
            Block::Turn { start, speaker_id, text } => Tour {
                heure: doc.clock(start).format("%H:%M").to_string(),
                qui: doc.speaker_name(&speaker_id),
                voix: autres.iter().position(|a| *a == speaker_id).map_or(0, |i| i + 1),
                morceaux: mots::souligner(&text, &douteux),
                texte: text,
            },
            Block::Pause { start, end } => {
                let texte = format!("Réunion en pause pendant {}", format_duration(end - start));
                Tour { heure: doc.clock(start).format("%H:%M").to_string(), qui: String::new(), voix: 0, morceaux: vec![(texte.clone(), 0)], texte }
            }
        })
        .collect();
    Ok(CompteRendu {
        dossier: nom.into(),
        titre: titre(&doc.meeting.title),
        detail: detail(doc.meeting.start, doc.meeting.duration, doc.active_speakers().len(), aujourdhui),
        tours,
        resume: super::resume::vue(&d, &doc),
    })
}

impl CompteRendu {
    /// Texte de « Copier le texte », sans mise en forme.
    pub fn texte(&self) -> String {
        let mut t = format!("{}\r\n{}\r\n", self.titre, self.detail);
        for x in &self.tours {
            let qui = if x.qui.is_empty() { String::new() } else { format!(" {}", x.qui) };
            t.push_str(&format!("\r\n{}{qui}\r\n{}\r\n", x.heure, x.texte));
        }
        t
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UneVoix {
    pub id: String,
    pub nom: String,
    pub detail: String,
}

pub fn voix(liste: &[Voiceprint], aujourdhui: NaiveDate) -> Vec<UneVoix> {
    liste
        .iter()
        .map(|v| UneVoix {
            id: v.id.clone(),
            nom: v.name.clone(),
            detail: format!(
                "{} réunion{}, dernière : {}",
                v.count,
                if v.count > 1 { "s" } else { "" },
                jour(v.updated.date_naive(), aujourdhui).to_lowercase()
            ),
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use chrono::TimeZone;

    fn le(a: i32, m: u32, j: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(a, m, j).unwrap()
    }

    /// Réunion fictive écrite dans `racine` ; rend le nom de son dossier.
    pub(crate) fn ecrire(racine: &Path, titre: &str, jour: u32, texte: &str) -> String {
        use crate::meeting::doc::{Generator, MeetingInfo, Pause, SCHEMA_VERSION, Segment, Speaker};
        let start = FixedOffset::east_opt(3 * 3600).unwrap().with_ymd_and_hms(2026, 12, jour, 14, 3, 0).unwrap();
        let p = |id: &str, nom: &str| Speaker { id: id.into(), name: nom.into(), is_self: id == SELF_ID, voiceprint_matched: false, score: None };
        let s = |start: f64, id: &str, t: &str| Segment { start, end: start + 5.0, speaker_id: id.into(), text: t.into() };
        let doc = MeetingDoc {
            schema_version: SCHEMA_VERSION,
            meeting: MeetingInfo { title: titre.into(), start, end: start + chrono::Duration::minutes(42), duration: 2520.0, recorded_duration: 2500.0, language: "fr".into() },
            speakers: vec![p(SELF_ID, "Moi"), p("s1", "Tsiory"), p("s2", "Intervenant 2")],
            segments: vec![s(0.0, SELF_ID, texte), s(60.0, "s2", "Bonjour."), s(120.0, "s1", "C'est prêt."), s(400.0, SELF_ID, "Merci.")],
            pauses: vec![Pause { start: 200.0, end: 380.0 }],
            generator: Generator { app: "Sooavoice".into(), version: "0".into(), asr_model: String::new(), diarization: String::new(), final_pass_seconds: 1.0 },
        };
        let d = crate::meeting::output::write(&doc, racine, None).unwrap();
        d.file_name().unwrap().to_str().unwrap().to_string()
    }

    fn temporaire(nom: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sooavoice-test-donnees-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn jours_lisibles() {
        let a = le(2026, 12, 29);
        assert_eq!(jour(a, a), "Aujourd'hui");
        assert_eq!(jour(le(2026, 12, 28), a), "Hier");
        assert_eq!(jour(le(2026, 12, 25), a), "Vendredi 25 décembre");
        assert_eq!(jour(le(2025, 8, 1), a), "Vendredi 1er août 2025");
        // Horloge reculée : la date, jamais « Hier ».
        assert_eq!(jour(le(2026, 12, 30), a), "Mercredi 30 décembre");
    }

    #[test]
    fn liste_et_lecture_des_reunions() {
        let r = temporaire("reunions");
        let html = "<img src=x onerror=alert(1)> **gras**";
        ecrire(&r, "Ancienne", 20, "a");
        let n = ecrire(&r, "Point hebdo", 28, html);
        std::fs::create_dir_all(r.join("Autre dossier")).unwrap();
        std::fs::create_dir_all(r.join("2026-12-29 10h00 - Abîmée")).unwrap();
        std::fs::write(r.join("2026-12-29 10h00 - Abîmée").join(JSON_FILE), "{").unwrap();
        let l = reunions(&r, le(2026, 12, 29));
        assert_eq!(l.iter().map(|x| x.titre.as_str()).collect::<Vec<_>>(), ["Point hebdo", "Ancienne"]);
        assert_eq!(l[0].detail, "Hier, 14:03, 42 min, 3 personnes");
        assert_eq!(l[0].dossier, n);

        let c = compte_rendu(&r, &n, le(2026, 12, 29)).unwrap();
        assert_eq!(c.tours[0].texte, html, "le texte arrive tel quel");
        let vus: Vec<_> = c.tours.iter().map(|t| (t.qui.as_str(), t.voix, t.heure.as_str())).collect();
        assert_eq!(vus, [("Moi", 0, "14:03"), ("Intervenant 2", 1, "14:04"), ("Tsiory", 2, "14:05"), ("", 0, "14:06"), ("Moi", 0, "14:09")]);
        assert!(c.tours[3].texte.contains("3 min"));
        assert!(c.texte().starts_with("Point hebdo\r\nHier, 14:03") && c.texte().contains("\r\n14:04 Intervenant 2\r\nBonjour.\r\n"));
        assert!(reunions(&r.join("absent"), le(2026, 12, 29)).is_empty());
        let _ = std::fs::remove_dir_all(&r);
    }

    /// Un nom venu de la page ne sort jamais du dossier des réunions.
    #[test]
    fn dossier_hors_des_reunions_refuse() {
        let r = temporaire("dossier");
        let n = ecrire(&r, "Vraie", 28, "a");
        let dedans = r.join("dedans");
        std::fs::create_dir_all(&dedans).unwrap();
        assert!(dossier(&r, &n).is_ok());
        for nom in ["", ".", "..", "dedans", r"C:\Windows"] {
            assert!(dossier(&r, nom).is_err(), "{nom}");
        }
        for nom in [format!("../{n}"), format!(r"..\{n}"), r.join(&n).display().to_string(), format!("./{n}")] {
            assert!(dossier(&dedans, &nom).is_err() && dossier(&r, &nom).is_err(), "{nom}");
        }
        let _ = std::fs::remove_dir_all(&r);
    }

    #[test]
    fn historique_lisible() {
        let e = |j: u32, livre: bool, pp: bool, dest: Option<&str>| HistoryEntry {
            at: chrono::Local.with_ymd_and_hms(2026, 12, j, 9, 5, 0).unwrap(),
            app: "notepad.exe".into(),
            text: " Un ".into(),
            delivered: livre,
            in_clipboard: pp,
            latency_ms: 0,
            backend: crate::types::BackendKind::Gpu,
            dest: dest.map(Into::into),
        };
        let h = historique(&[e(29, true, false, None), e(28, false, true, None), e(28, true, false, Some("→ pilote"))], le(2026, 12, 29));
        assert_eq!((h[0].jour.as_str(), h[0].heure.as_str(), h[0].texte.as_str(), h[0].ou.as_str()), ("Aujourd'hui", "09:05", "Un", "Bloc-notes"));
        assert_eq!(h[1].ou, "Bloc-notes, non tapé, laissé dans le presse-papiers");
        let nom = |app: &str| historique(&[HistoryEntry { app: app.into(), ..e(29, true, false, None) }], le(2026, 12, 29))[0].ou.clone();
        for (app, lu) in [("WINWORD.EXE", "Word"), ("Notepad.exe", "Bloc-notes"), ("chrome.exe", "Chrome"), ("mon-outil.EXE", "Mon-outil"), ("Synergy", "Synergy"), ("", "")] {
            assert_eq!(nom(app), lu, "{app}");
        }
        assert_eq!((h[2].jour.as_str(), h[2].ou.as_str()), ("Hier", "pilote"));
    }
}

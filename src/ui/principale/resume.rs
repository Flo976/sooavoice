//! Résumé d'une réunion tel que la page le montre : ses rubriques, et pour chaque ligne les passages où
//! aller. Envoyé à part (« resume »), sans relire le compte rendu affiché.

use crate::meeting::doc::{Block, MeetingDoc, blocks};
use crate::meeting::{output, resume};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct VueResume {
    pub dossier: String,
    pub existe: bool,
    /// La transcription a changé depuis.
    pub perime: bool,
    /// Phrase à montrer à la place des rubriques, ou en plus (petit modèle).
    pub note: &'static str,
    pub mention: &'static str,
    pub rubriques: Vec<VueRubrique>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VueRubrique {
    pub cle: &'static str,
    pub titre: &'static str,
    /// Ce qui est dit quand il n'y a aucune ligne.
    pub vide: &'static str,
    pub lignes: Vec<VueLigne>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VueLigne {
    pub qui: String,
    pub quand: String,
    pub texte: String,
    pub passages: Vec<Passage>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Passage {
    pub heure: String,
    /// Rang dans les paragraphes du compte rendu affiché.
    pub tour: usize,
}

/// Paragraphe du compte rendu où se trouve chaque segment. [`blocks`] joint les segments d'un
/// paragraphe par une espace, dans l'ordre.
fn tours(doc: &MeetingDoc) -> Vec<usize> {
    let mut v = Vec::with_capacity(doc.segments.len());
    for (i, b) in blocks(doc).iter().enumerate() {
        let Block::Turn { text, .. } = b else { continue };
        let mut lu = 0;
        while lu < text.len() || (lu == 0 && text.is_empty()) {
            let Some(s) = doc.segments.get(v.len()) else { break };
            lu += s.text.len() + 1;
            v.push(i);
            if text.is_empty() {
                break;
            }
        }
    }
    v
}

pub fn vue(dossier: &Path, doc: &MeetingDoc) -> VueResume {
    let nom = dossier.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let Some(f) = resume::lire(dossier) else { return VueResume { dossier: nom, ..Default::default() } };
    let tours = tours(doc);
    // Transcription changée : les passages peuvent ne plus être les bons, seules les phrases restent.
    let perime = f.transcription != resume::empreinte(doc);
    let passages = |p: &[usize]| {
        let mut v: Vec<Passage> = Vec::new();
        for (s, tour) in p.iter().filter(|_| !perime).filter_map(|i| Some((doc.segments.get(*i)?, *tours.get(*i)?))) {
            if !v.iter().any(|x| x.tour == tour) {
                v.push(Passage { heure: doc.clock(s.start).format("%H:%M").to_string(), tour });
            }
        }
        v
    };
    let rubriques = if f.trop_courte { Vec::new() } else { resume::rubriques(&f) };
    VueResume {
        dossier: nom,
        existe: true,
        perime,
        note: if f.trop_courte { resume::TROP_COURTE } else { "" },
        mention: resume::MENTION,
        rubriques: rubriques
            .into_iter()
            .map(|r| VueRubrique {
                cle: r.cle,
                titre: r.titre,
                vide: r.vide,
                lignes: r.lignes.into_iter().map(|l| VueLigne { qui: l.qui, quand: l.quand, passages: passages(&l.passages), texte: l.texte }).collect(),
            })
            .collect(),
    }
}

/// Lit le dossier ; None s'il n'est plus lisible.
pub fn lire(dossier: &Path) -> Option<VueResume> {
    Some(vue(dossier, &output::lire(dossier).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::doc::{Pause, Segment};
    use crate::meeting::resume::tests::{fiche, reunion};

    #[test]
    fn chaque_segment_a_son_paragraphe() {
        let (racine, d) = reunion("vue-tours");
        let mut doc = output::lire(&d).unwrap();
        let s = |start: f64, id: &str, t: &str| Segment { start, end: start + 2.0, speaker_id: id.into(), text: t.into() };
        doc.segments = vec![s(0.0, "moi", "Un."), s(3.0, "moi", "Deux."), s(6.0, "s1", "Trois."), s(9.0, "moi", "Quatre."), s(60.0, "moi", "Cinq."), s(63.0, "moi", "Six.")];
        doc.pauses = vec![Pause { start: 20.0, end: 50.0 }];
        // Un paragraphe par tour, la pause en est un aussi.
        assert_eq!(tours(&doc), [0, 0, 1, 2, 4, 4]);
        let b = blocks(&doc);
        for (s, t) in doc.segments.iter().zip(tours(&doc)) {
            assert!(matches!(&b[t], Block::Turn { text, .. } if text.contains(&s.text)));
        }
        let _ = std::fs::remove_dir_all(&racine);
    }

    #[test]
    fn passages_perimes_et_absents() {
        let (racine, d) = reunion("vue");
        assert!(!lire(&d).unwrap().existe);
        let doc = output::lire(&d).unwrap();
        resume::ecrire(&d, fiche(&doc)).unwrap();
        let v = lire(&d).unwrap();
        assert!(v.existe && !v.perime && v.note.is_empty());
        let action = &v.rubriques.iter().find(|r| r.cle == "actions").unwrap().lignes[0];
        assert_eq!((action.qui.as_str(), action.quand.as_str(), action.passages.as_slice()), ("Tsiory", "vendredi", &[Passage { heure: "14:05".into(), tour: 2 }][..]));
        output::corriger(&d, "bouton", "menu", output::Portee::Partout).unwrap();
        let v = lire(&d).unwrap();
        assert!(v.perime && v.rubriques.iter().flat_map(|r| &r.lignes).all(|l| l.passages.is_empty()));
        let _ = std::fs::remove_dir_all(&racine);
        assert!(lire(&d).is_none());
    }
}

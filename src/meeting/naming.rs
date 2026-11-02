//! Application des noms saisis à l'écran de nommage (ou par `--memoriser`) :
//!
//! - tous les intervenants distants qui reçoivent le même nom (casse et espaces ignorés, voir
//!   [`name_key`]) sont fusionnés en un seul : un seul identifiant (le premier), segments
//!   réunis (les tours consécutifs se fondent alors dans le Markdown, voir `doc::blocks`) ;
//! - une seule empreinte par personne : moyenne des empreintes des groupes dont la case
//!   « a accepté » est cochée, pondérée par leur durée de parole.

use super::doc::{MeetingDoc, SELF_ID};
use super::final_pass::SpeakerDetail;
use super::voiceprint::{mean_embedding, name_key};

/// Une saisie de l'écran de nommage.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub consent: bool,
}

/// Empreinte à créer ou mettre à jour pour une personne.
#[derive(Debug, Clone, PartialEq)]
pub struct ToRemember {
    pub name: String,
    /// Empreinte déjà reconnue pour l'un des groupes de cette personne (mise à jour).
    pub matched_id: Option<String>,
    pub embedding: Vec<f32>,
    /// Identifiants des groupes moyennés.
    pub from: Vec<String>,
}

/// Résultat de l'application des noms.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Applied {
    pub remember: Vec<ToRemember>,
    /// Cases cochées sans nom (impossible de mémoriser).
    pub consent_without_name: usize,
    /// Intervenants retirés par fusion (absorbés par un autre de même nom).
    pub merged: usize,
}

/// Applique les noms au document, fusionne les homonymes, et calcule les empreintes à mémoriser.
pub fn apply(doc: &mut MeetingDoc, details: &[SpeakerDetail], entries: &[Entry]) -> Applied {
    let mut out = Applied::default();
    // Noms saisis (non vides), intervenants distants seulement.
    let named: Vec<(&Entry, String)> = entries
        .iter()
        .filter(|e| e.id != SELF_ID)
        .filter_map(|e| {
            let n = e.name.split_whitespace().collect::<Vec<_>>().join(" ");
            if n.is_empty() {
                if e.consent {
                    out.consent_without_name += 1;
                }
                None
            } else {
                Some((e, n))
            }
        })
        .collect();
    for (e, n) in &named {
        if let Some(sp) = doc.speakers.iter_mut().find(|s| s.id == e.id) {
            sp.name = n.clone();
        }
    }
    // Regroupement par nom, dans l'ordre des intervenants du document.
    let order_ids: Vec<String> = doc.speakers.iter().map(|s| s.id.clone()).collect();
    let order = |id: &str| order_ids.iter().position(|s| s == id).unwrap_or(usize::MAX);
    let mut keys: Vec<String> = Vec::new();
    for (_, n) in &named {
        let k = name_key(n);
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    for k in keys {
        let mut members: Vec<&(&Entry, String)> = named.iter().filter(|(_, n)| name_key(n) == k).collect();
        members.sort_by_key(|(e, _)| order(&e.id));
        let target = members[0].0.id.clone();
        let display = members[0].1.clone();
        let ids: Vec<String> = members.iter().map(|(e, _)| e.id.clone()).collect();
        if ids.len() > 1 {
            for seg in doc.segments.iter_mut().filter(|s| ids[1..].contains(&s.speaker_id)) {
                seg.speaker_id = target.clone();
            }
            let matched = doc.speakers.iter().filter(|s| ids.contains(&s.id)).any(|s| s.voiceprint_matched);
            let score = doc.speakers.iter().filter(|s| ids.contains(&s.id)).filter_map(|s| s.score).reduce(f32::max);
            if let Some(t) = doc.speakers.iter_mut().find(|s| s.id == target) {
                t.voiceprint_matched = matched;
                t.score = score;
            }
            let before = doc.speakers.len();
            doc.speakers.retain(|s| !ids[1..].contains(&s.id));
            out.merged += before - doc.speakers.len();
        }
        // Empreinte : groupes consentis, moyenne pondérée par la durée de parole.
        let consented: Vec<&SpeakerDetail> = members
            .iter()
            .filter(|(e, _)| e.consent)
            .filter_map(|(e, _)| details.iter().find(|d| d.id == e.id))
            .collect();
        let items: Vec<(Vec<f32>, f32)> =
            consented.iter().filter_map(|d| d.embedding.clone().map(|e| (e, d.speech_seconds.max(0.1) as f32))).collect();
        if let Some(embedding) = mean_embedding(&items) {
            let matched_id = ids.iter().filter_map(|id| details.iter().find(|d| &d.id == id)).find_map(|d| d.matched_id.clone());
            out.remember.push(ToRemember {
                name: display,
                matched_id,
                embedding,
                from: consented.iter().filter(|d| d.embedding.is_some()).map(|d| d.id.clone()).collect(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::doc::*;

    fn det(id: &str, e: [f32; 2], secs: f64, matched: Option<&str>) -> SpeakerDetail {
        SpeakerDetail {
            id: id.into(),
            embedding: Some(e.to_vec()),
            matched_id: matched.map(str::to_string),
            excerpt: String::new(),
            excerpt_audio: None,
            speech_seconds: secs,
        }
    }

    fn doc() -> MeetingDoc {
        let start = chrono::DateTime::parse_from_rfc3339("2026-11-02T08:09:00+01:00").unwrap();
        let sp = |id: &str, name: &str, m: bool, sc: Option<f32>| Speaker { id: id.into(), name: name.into(), is_self: id == SELF_ID, voiceprint_matched: m, score: sc };
        let seg = |s: f64, who: &str, t: &str| Segment { start: s, end: s + 2.0, speaker_id: who.into(), text: t.into() };
        MeetingDoc {
            schema_version: SCHEMA_VERSION,
            meeting: MeetingInfo { title: "t".into(), start, end: start, duration: 60.0, recorded_duration: 60.0, language: "fr".into() },
            speakers: vec![
                sp(SELF_ID, "Moi", false, None),
                sp("s1", "Marc", true, Some(0.7)),
                sp("s2", "Intervenant 2", false, Some(0.5)),
                sp("s3", "Intervenant 3", false, Some(0.2)),
                sp("s4", "Intervenant 4", false, None),
            ],
            segments: vec![
                seg(0.0, "s1", "Bonjour."),
                seg(2.5, "s2", "Ça va ?"),
                seg(5.0, SELF_ID, "Oui."),
                seg(8.0, "s3", "On commence."),
                seg(10.5, "s4", "D'accord."),
            ],
            pauses: vec![],
            generator: Generator { app: "a".into(), version: "v".into(), asr_model: "m".into(), diarization: "d".into(), final_pass_seconds: 0.0 },
        }
    }

    #[test]
    fn fusion_par_nom_et_empreinte_unique() {
        let mut d = doc();
        let details = vec![
            det("s1", [1.0, 0.0], 300.0, Some("vp-marc")),
            det("s2", [0.0, 1.0], 100.0, None),
            det("s3", [0.0, 1.0], 10.0, None),
            det("s4", [0.0, 1.0], 5.0, None),
        ];
        let e = |id: &str, n: &str, c: bool| Entry { id: id.into(), name: n.into(), consent: c };
        let entries = vec![e("s1", "Marc", true), e("s2", " marc ", true), e("s3", "MARC", false), e("s4", "", true)];
        let a = apply(&mut d, &details, &entries);
        // s2 et s3 fondus dans s1
        let ids: Vec<&str> = d.speakers.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec![SELF_ID, "s1", "s4"]);
        assert_eq!(a.merged, 2);
        assert_eq!(a.consent_without_name, 1);
        assert_eq!(d.segments.iter().filter(|s| s.speaker_id == "s1").count(), 3);
        let marc = d.speakers.iter().find(|s| s.id == "s1").unwrap();
        assert_eq!(marc.name, "Marc");
        assert!(marc.voiceprint_matched);
        assert_eq!(marc.score, Some(0.7));
        // une seule empreinte : s1 (300 s) et s2 (100 s) consentis, s3 non
        assert_eq!(a.remember.len(), 1);
        let r = &a.remember[0];
        assert_eq!(r.from, vec!["s1".to_string(), "s2".to_string()]);
        assert_eq!(r.matched_id.as_deref(), Some("vp-marc"));
        assert!((r.embedding[0] / r.embedding[1] - 3.0).abs() < 1e-3, "pondéré par la durée : {:?}", r.embedding);
        // Markdown : les tours de s1 et s2 consécutifs ne font qu'un paragraphe
        let md = d.to_markdown();
        assert!(md.contains("**08:09 Marc :** Bonjour. Ça va ?"), "{md}");
        assert!(md.contains("- **Participants :** Marc (voix reconnue), Moi, Intervenant 4"), "{md}");
    }

    #[test]
    fn sans_homonyme_rien_ne_fusionne() {
        let mut d = doc();
        let details = vec![det("s1", [1.0, 0.0], 30.0, None), det("s2", [0.0, 1.0], 30.0, None)];
        let entries = vec![Entry { id: "s1".into(), name: "Marc".into(), consent: false }, Entry { id: "s2".into(), name: "Léa".into(), consent: true }];
        let a = apply(&mut d, &details, &entries);
        assert_eq!(a.merged, 0);
        assert_eq!(d.speakers.len(), 5);
        assert_eq!(a.remember.len(), 1);
        assert_eq!(a.remember[0].name, "Léa");
    }
}

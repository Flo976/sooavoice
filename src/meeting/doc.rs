//! Document de réunion : structure stable et versionnée (`transcription.json`), fusion des deux
//! pistes, marqueurs de pause, rendu Markdown (`transcription.md`).
//!
//! Temps : toutes les durées du document sont en secondes depuis le début de la réunion, en temps
//! « horloge » (pauses comprises). Les pistes audio, elles, ne contiennent pas les pauses : la
//! conversion se fait par [`Timeline`].

use chrono::{DateTime, Duration as ChronoDuration, FixedOffset};
use serde::{Deserialize, Serialize};

/// Version du format de `transcription.json`. À incrémenter à tout changement incompatible
/// (champ retiré ou renommé, sens d'une valeur modifié) ; les ajouts de champs optionnels n'en
/// demandent pas.
pub const SCHEMA_VERSION: u32 = 1;

/// Identifiant réservé de l'utilisateur du PC (piste micro).
pub const SELF_ID: &str = "moi";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeetingDoc {
    pub schema_version: u32,
    pub meeting: MeetingInfo,
    pub speakers: Vec<Speaker>,
    pub segments: Vec<Segment>,
    pub pauses: Vec<Pause>,
    /// Programme et réglages qui ont produit le document (traçabilité, pas d'audio ni de chemin).
    pub generator: Generator,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeetingInfo {
    pub title: String,
    /// Début (RFC 3339, heure locale avec fuseau).
    pub start: DateTime<FixedOffset>,
    pub end: DateTime<FixedOffset>,
    /// Durée totale en secondes (fin − début, pauses comprises).
    pub duration: f64,
    /// Durée enregistrée en secondes (hors pauses).
    pub recorded_duration: f64,
    /// Toujours « fr ».
    pub language: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Speaker {
    /// « moi » pour l'utilisateur, « s1 », « s2 »… pour les autres (stables dans le document).
    pub id: String,
    pub name: String,
    pub is_self: bool,
    /// Vrai si l'intervenant a été reconnu par une empreinte vocale mémorisée.
    pub voiceprint_matched: bool,
    /// Meilleure similarité cosinus avec une empreinte mémorisée (même sous le seuil), si calculée.
    pub score: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub speaker_id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pause {
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Generator {
    pub app: String,
    pub version: String,
    pub asr_model: String,
    pub diarization: String,
    /// Durée de la passe finale (secondes), pour le critère « < 3 min pour 1 h ».
    pub final_pass_seconds: f64,
}

// ======================================================================= pauses / temps

/// Pauses vues depuis les pistes : à la position `at` (secondes d'audio enregistré), une pause
/// de `duration` secondes d'horloge a eu lieu.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Timeline {
    pub pauses: Vec<TrackPause>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackPause {
    pub at: f64,
    pub duration: f64,
}

impl Timeline {
    /// Temps d'horloge (depuis le début) d'un instant de piste. Un début de segment situé
    /// exactement sur une pause est placé APRÈS elle ; une fin, AVANT.
    pub fn to_wall(&self, t: f64, is_end: bool) -> f64 {
        let shift: f64 = self
            .pauses
            .iter()
            .filter(|p| if is_end { p.at < t } else { p.at <= t })
            .map(|p| p.duration)
            .sum();
        t + shift
    }

    /// Pauses en temps d'horloge.
    pub fn wall_pauses(&self) -> Vec<Pause> {
        let mut out = Vec::new();
        let mut shift = 0.0;
        for p in &self.pauses {
            let start = p.at + shift;
            out.push(Pause { start, end: start + p.duration });
            shift += p.duration;
        }
        out
    }
}

// ======================================================================= fusion

/// Segment d'une piste avant fusion (temps de piste).
#[derive(Debug, Clone, PartialEq)]
pub struct TrackSegment {
    pub start: f64,
    pub end: f64,
    pub speaker_id: String,
    pub text: String,
}

/// Fusionne les segments des deux pistes (déjà attribués) en un seul fil, trié par début, en
/// temps d'horloge. Les segments vides sont retirés ; à début égal, la piste « moi » d'abord.
pub fn merge_tracks(mic: &[TrackSegment], others: &[TrackSegment], timeline: &Timeline) -> Vec<Segment> {
    let mut all: Vec<&TrackSegment> = mic.iter().chain(others.iter()).filter(|s| !s.text.trim().is_empty()).collect();
    all.sort_by(|a, b| {
        a.start
            .total_cmp(&b.start)
            .then_with(|| (b.speaker_id == SELF_ID).cmp(&(a.speaker_id == SELF_ID)))
            .then_with(|| a.end.total_cmp(&b.end))
    });
    all.into_iter()
        .map(|s| Segment {
            start: round_ms(timeline.to_wall(s.start, false)),
            end: round_ms(timeline.to_wall(s.end, true).max(timeline.to_wall(s.start, false))),
            speaker_id: s.speaker_id.clone(),
            text: s.text.trim().to_string(),
        })
        .collect()
}

fn round_ms(t: f64) -> f64 {
    (t * 1000.0).round() / 1000.0
}

// ======================================================================= tours de parole

/// Paragraphe du rendu : tour de parole d'un intervenant, ou pause.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Turn { start: f64, speaker_id: String, text: String },
    Pause { start: f64, end: f64 },
}

/// Écart au-delà duquel un même intervenant commence un nouveau paragraphe.
const TURN_GAP_S: f64 = 30.0;
/// Durée au-delà de laquelle un long monologue est coupé en paragraphes horodatés.
const TURN_MAX_S: f64 = 120.0;

/// Regroupe les segments en tours de parole et y insère les pauses à leur place.
pub fn blocks(doc: &MeetingDoc) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut pauses = doc.pauses.clone();
    pauses.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut pi = 0;
    let mut last_end = f64::NEG_INFINITY;
    for s in &doc.segments {
        let mut paused = false;
        while pi < pauses.len() && pauses[pi].start <= s.start {
            out.push(Block::Pause { start: pauses[pi].start, end: pauses[pi].end });
            pi += 1;
            paused = true;
        }
        let extend = !paused
            && matches!(out.last(), Some(Block::Turn { speaker_id, start, .. })
                if *speaker_id == s.speaker_id && s.start - last_end < TURN_GAP_S && s.end - *start < TURN_MAX_S);
        if extend {
            if let Some(Block::Turn { text, .. }) = out.last_mut() {
                text.push(' ');
                text.push_str(&s.text);
            }
        } else {
            out.push(Block::Turn { start: s.start, speaker_id: s.speaker_id.clone(), text: s.text.clone() });
        }
        last_end = last_end.max(s.end);
    }
    for p in &pauses[pi..] {
        out.push(Block::Pause { start: p.start, end: p.end });
    }
    out
}

// ======================================================================= rendu

impl MeetingDoc {
    pub fn speaker_name(&self, id: &str) -> String {
        self.speakers.iter().find(|s| s.id == id).map(|s| s.name.clone()).unwrap_or_else(|| id.to_string())
    }

    /// Heure d'horloge d'un instant du document.
    pub fn clock(&self, t: f64) -> DateTime<FixedOffset> {
        self.meeting.start + ChronoDuration::milliseconds((t * 1000.0).round() as i64)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into())
    }

    /// Intervenants qui ont parlé (dans l'ordre de première prise de parole), « moi » compris.
    pub fn active_speakers(&self) -> Vec<&Speaker> {
        let mut seen: Vec<&str> = Vec::new();
        for s in &self.segments {
            if !seen.contains(&s.speaker_id.as_str()) {
                seen.push(&s.speaker_id);
            }
        }
        seen.iter().filter_map(|id| self.speakers.iter().find(|s| s.id == *id)).collect()
    }

    pub fn to_markdown(&self) -> String {
        let mut md = String::new();
        let title = if self.meeting.title.trim().is_empty() { "Réunion" } else { self.meeting.title.trim() };
        md.push_str(&format!("# {}\n\n", escape_md(title)));
        let start = self.meeting.start;
        let end = self.meeting.end;
        md.push_str(&format!(
            "- **Date :** {} {} {} {}, {}–{}\n",
            weekday_fr(start.format("%u").to_string().parse().unwrap_or(1)),
            start.format("%-d"),
            month_fr(start.format("%m").to_string().parse().unwrap_or(1)),
            start.format("%Y"),
            start.format("%H:%M"),
            end.format("%H:%M")
        ));
        let pause = self.meeting.duration - self.meeting.recorded_duration;
        let mut dur = format_duration(self.meeting.duration);
        if pause >= 30.0 {
            dur.push_str(&format!(" (dont {} de pause)", format_duration(pause)));
        }
        md.push_str(&format!("- **Durée :** {dur}\n"));
        let names: Vec<String> = self
            .active_speakers()
            .iter()
            .map(|s| {
                let mut n = escape_md(&s.name);
                if s.voiceprint_matched {
                    n.push_str(" (voix reconnue)");
                }
                n
            })
            .collect();
        md.push_str(&format!(
            "- **Participants :** {}\n\n---\n\n",
            if names.is_empty() { "—".to_string() } else { names.join(", ") }
        ));
        for b in blocks(self) {
            match b {
                Block::Turn { start, speaker_id, text } => md.push_str(&format!(
                    "**{} {} :** {}\n\n",
                    self.clock(start).format("%H:%M"),
                    escape_md(&self.speaker_name(&speaker_id)),
                    escape_md(&text)
                )),
                Block::Pause { start, end } => md.push_str(&format!(
                    "*[pause {}–{}]*\n\n",
                    self.clock(start).format("%H:%M"),
                    self.clock(end).format("%H:%M")
                )),
            }
        }
        md
    }
}

/// Échappe les caractères qui casseraient le Markdown (gras, liens, titres en début de ligne).
pub fn escape_md(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '*' | '_' | '`' | '[' | ']' | '<' | '>' | '#' | '\\') {
            out.push('\\');
        }
        if c == '\n' || c == '\r' {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

/// « 1 h 02 min », « 12 min », « 45 s ».
pub fn format_duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    let (h, m) = (s / 3600, (s % 3600) / 60);
    if h > 0 {
        format!("{h} h {m:02} min")
    } else if m > 0 {
        format!("{m} min")
    } else {
        format!("{s} s")
    }
}

fn weekday_fr(n: u32) -> &'static str {
    ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"][(n.clamp(1, 7) - 1) as usize]
}

fn month_fr(n: u32) -> &'static str {
    [
        "janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre",
        "décembre",
    ][(n.clamp(1, 12) - 1) as usize]
}

/// Nom de dossier d'une réunion : « AAAA-MM-JJ HHhMM - <titre> » (caractères interdits retirés).
pub fn folder_name(start: &DateTime<FixedOffset>, title: &str) -> String {
    let t = sanitize_file_part(title);
    let t = if t.is_empty() { "Réunion".to_string() } else { t };
    format!("{} - {}", start.format("%Y-%m-%d %Hh%M"), t)
}

/// Retire ce que Windows refuse dans un nom de fichier, et borne la longueur.
pub fn sanitize_file_part(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { ' ' } else { c })
        .collect();
    let mut t = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > 80 {
        t = t.chars().take(80).collect::<String>().trim_end().to_string();
    }
    t.trim_end_matches(['.', ' ']).to_string()
}

// ======================================================================= tests

#[cfg(test)]
mod tests {
    use super::*;

    fn t0() -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339("2026-11-02T14:00:00+01:00").unwrap()
    }

    fn seg(start: f64, end: f64, who: &str, text: &str) -> TrackSegment {
        TrackSegment { start, end, speaker_id: who.into(), text: text.into() }
    }

    fn doc(segments: Vec<Segment>, pauses: Vec<Pause>, total: f64) -> MeetingDoc {
        MeetingDoc {
            schema_version: SCHEMA_VERSION,
            meeting: MeetingInfo {
                title: "Point projet".into(),
                start: t0(),
                end: t0() + ChronoDuration::seconds(total as i64),
                duration: total,
                recorded_duration: total - pauses.iter().map(|p| p.end - p.start).sum::<f64>(),
                language: "fr".into(),
            },
            speakers: vec![
                Speaker { id: SELF_ID.into(), name: "Moi".into(), is_self: true, voiceprint_matched: false, score: None },
                Speaker { id: "s1".into(), name: "Marc".into(), is_self: false, voiceprint_matched: true, score: Some(0.81) },
                Speaker { id: "s2".into(), name: "Intervenant 2".into(), is_self: false, voiceprint_matched: false, score: Some(0.2) },
            ],
            segments,
            pauses,
            generator: Generator {
                app: "sooavoice".into(),
                version: "test".into(),
                asr_model: "x".into(),
                diarization: "y".into(),
                final_pass_seconds: 1.0,
            },
        }
    }

    #[test]
    fn fusion_trie_et_decale_les_pauses() {
        let tl = Timeline { pauses: vec![TrackPause { at: 60.0, duration: 300.0 }] };
        let mic = vec![seg(10.0, 12.0, SELF_ID, "Bonjour."), seg(70.0, 75.0, SELF_ID, "On reprend.")];
        let oth = vec![seg(5.0, 9.0, "s1", "Salut."), seg(10.0, 11.0, "s2", "Oui."), seg(50.0, 55.0, "s1", " "), seg(62.0, 64.0, "s2", "Ok.")];
        let m = merge_tracks(&mic, &oth, &tl);
        let got: Vec<(f64, &str)> = m.iter().map(|s| (s.start, s.speaker_id.as_str())).collect();
        // segment vide retiré ; à début égal, « moi » d'abord ; après la pause, +300 s
        assert_eq!(got, vec![(5.0, "s1"), (10.0, "moi"), (10.0, "s2"), (362.0, "s2"), (370.0, "moi")]);
        assert_eq!(m[3].end, 364.0);
    }

    #[test]
    fn timeline_bornes_de_pause() {
        let tl = Timeline { pauses: vec![TrackPause { at: 60.0, duration: 30.0 }, TrackPause { at: 100.0, duration: 10.0 }] };
        assert_eq!(tl.to_wall(60.0, false), 90.0); // début sur la pause : après
        assert_eq!(tl.to_wall(60.0, true), 60.0); // fin sur la pause : avant
        assert_eq!(tl.to_wall(120.0, false), 160.0);
        assert_eq!(tl.wall_pauses(), vec![Pause { start: 60.0, end: 90.0 }, Pause { start: 130.0, end: 140.0 }]);
    }

    #[test]
    fn tours_de_parole_et_marqueurs_de_pause() {
        let segs = vec![
            Segment { start: 0.0, end: 2.0, speaker_id: "s1".into(), text: "Un.".into() },
            Segment { start: 2.5, end: 4.0, speaker_id: "s1".into(), text: "Deux.".into() },
            Segment { start: 4.5, end: 6.0, speaker_id: SELF_ID.into(), text: "Trois.".into() },
            Segment { start: 70.0, end: 72.0, speaker_id: SELF_ID.into(), text: "Quatre.".into() }, // > 30 s : nouveau paragraphe
            Segment { start: 400.0, end: 402.0, speaker_id: SELF_ID.into(), text: "Cinq.".into() }, // après la pause
        ];
        let d = doc(segs, vec![Pause { start: 100.0, end: 380.0 }], 410.0);
        let b = blocks(&d);
        assert_eq!(
            b,
            vec![
                Block::Turn { start: 0.0, speaker_id: "s1".into(), text: "Un. Deux.".into() },
                Block::Turn { start: 4.5, speaker_id: SELF_ID.into(), text: "Trois.".into() },
                Block::Turn { start: 70.0, speaker_id: SELF_ID.into(), text: "Quatre.".into() },
                Block::Pause { start: 100.0, end: 380.0 },
                Block::Turn { start: 400.0, speaker_id: SELF_ID.into(), text: "Cinq.".into() },
            ]
        );
    }

    #[test]
    fn pause_finale_sans_segment_apres() {
        let segs = vec![Segment { start: 0.0, end: 2.0, speaker_id: "s1".into(), text: "Un.".into() }];
        let d = doc(segs, vec![Pause { start: 10.0, end: 20.0 }], 20.0);
        assert_eq!(blocks(&d).last(), Some(&Block::Pause { start: 10.0, end: 20.0 }));
    }

    #[test]
    fn markdown_format() {
        let segs = vec![
            Segment { start: 180.0, end: 185.0, speaker_id: "s1".into(), text: "On regarde le *planning* ?".into() },
            Segment { start: 186.0, end: 190.0, speaker_id: SELF_ID.into(), text: "Oui, allons-y.".into() },
            Segment { start: 1500.0, end: 1502.0, speaker_id: SELF_ID.into(), text: "C'est bon.".into() },
        ];
        let d = doc(segs, vec![Pause { start: 1200.0, end: 1500.0 }], 3720.0);
        let md = d.to_markdown();
        assert!(md.starts_with("# Point projet\n\n"), "{md}");
        assert!(md.contains("- **Date :** lundi 2 novembre 2026, 14:00–15:02\n"), "{md}");
        assert!(md.contains("- **Durée :** 1 h 02 min (dont 5 min de pause)\n"), "{md}");
        assert!(md.contains("- **Participants :** Marc (voix reconnue), Moi\n"), "{md}");
        assert!(md.contains("**14:03 Marc :** On regarde le \\*planning\\* ?\n\n**14:03 Moi :** Oui, allons-y.\n\n"), "{md}");
        assert!(md.contains("*[pause 14:20–14:25]*\n\n**14:25 Moi :** C'est bon.\n"), "{md}");
        // l'intervenant muet n'est pas listé
        assert!(!md.contains("Intervenant 2"));
    }

    #[test]
    fn json_stable_et_versionne() {
        let segs = vec![Segment { start: 1.0, end: 2.0, speaker_id: "s1".into(), text: "Bonjour".into() }];
        let d = doc(segs, vec![Pause { start: 5.0, end: 6.0 }], 10.0);
        let j = d.to_json();
        let v: serde_json::Value = serde_json::from_str(&j).unwrap();
        assert_eq!(v["schema_version"], 1);
        for k in ["title", "start", "end", "duration"] {
            assert!(v["meeting"].get(k).is_some(), "meeting.{k}");
        }
        for k in ["id", "name", "is_self", "voiceprint_matched", "score"] {
            assert!(v["speakers"][0].get(k).is_some(), "speakers.{k}");
        }
        for k in ["start", "end", "speaker_id", "text"] {
            assert!(v["segments"][0].get(k).is_some(), "segments.{k}");
        }
        assert_eq!(v["pauses"][0]["start"], 5.0);
        assert_eq!(v["meeting"]["start"], "2026-11-02T14:00:00+01:00");
        let back: MeetingDoc = serde_json::from_str(&j).unwrap();
        assert_eq!(back, d);
    }

    #[test]
    fn noms_de_dossier() {
        assert_eq!(folder_name(&t0(), "Meet : a/b?"), "2026-11-02 14h00 - Meet a b");
        assert_eq!(folder_name(&t0(), "  "), "2026-11-02 14h00 - Réunion");
        assert_eq!(sanitize_file_part("fin..."), "fin");
        assert_eq!(sanitize_file_part(&"x".repeat(100)).len(), 80);
    }

    #[test]
    fn durees() {
        assert_eq!(format_duration(45.0), "45 s");
        assert_eq!(format_duration(720.0), "12 min");
        assert_eq!(format_duration(3720.0), "1 h 02 min");
    }
}

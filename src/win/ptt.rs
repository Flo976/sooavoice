//! Touche à maintenir pour parler au pilote (`[pilot] touche`, par défaut Ctrl droit).
//!
//! `RegisterHotKey` ne sait ni signaler un relâchement ni prendre une touche de modification seule :
//! l'état de la touche est lu toutes les 10 ms (`GetAsyncKeyState`, pas de crochet clavier). Si une
//! autre touche est enfoncée en même temps (Ctrl droit + C), c'était un raccourci : la phrase est
//! abandonnée. Un appui bref ne fait rien.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

use crate::types::{AppEvent, EventSink};
use crate::vad::{PttState, set_ptt};

pub const DEFAULT_KEY: &str = "Ctrl droit";

const POLL: Duration = Duration::from_millis(10);
/// Appui plus court : touche effleurée, rien n'est envoyé.
const MIN_HOLD: Duration = Duration::from_millis(250);
/// Le relâchement est signalé à l'App après ce délai : le micro, s'il n'a été ouvert que pour cette
/// phrase, reste ouvert le temps de capter la fin du dernier mot (`vad::PTT_TAIL_MS`).
const UP_DELAY: Duration = Duration::from_millis(400);

/// Touches admises : (nom, code virtuel). Aucune ne tape de caractère.
const KEYS: &[(&str, u16)] = &[
    ("Ctrl droit", 0xA3),
    ("Maj droite", 0xA1),
    ("Windows droite", 0x5C),
    ("Menu", 0x5D),
    ("Pause", 0x13),
    ("Arrêt défil", 0x91),
    ("Inser", 0x2D),
];

/// Noms de toutes les touches admises, dans l'ordre proposé.
pub fn noms() -> Vec<String> {
    KEYS.iter().map(|(n, _)| n.to_string()).chain((13..=24).map(|f| format!("F{f}"))).collect()
}

/// Touche de ce nom (sans casse ni accents) : nom affiché et code virtuel. F13 à F24 aussi.
pub fn parse_key(name: &str) -> Option<(String, u16)> {
    let n = crate::voicecmd::normalize(name);
    if let Some((label, vk)) = KEYS.iter().find(|(k, _)| crate::voicecmd::normalize(k) == n) {
        return Some((label.to_string(), *vk));
    }
    let f: u16 = n.strip_prefix('f')?.parse().ok()?;
    (13..=24).contains(&f).then(|| (format!("F{f}"), 0x70 + f - 1))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Begin,
    /// Phrase finie, à transcrire.
    End,
    /// Raccourci ou appui trop bref : rien à transcrire.
    Cancel,
}

/// Suivi de la touche (pur).
#[derive(Default)]
struct Tracker {
    since: Option<Instant>,
    /// Touche encore enfoncée après un abandon : attendre son relâchement.
    blocked: bool,
}

impl Tracker {
    fn step(&mut self, down: bool, other: bool, now: Instant) -> Option<Action> {
        match (down, self.since) {
            (true, None) if self.blocked => None,
            (true, None) if other => {
                self.blocked = true;
                None
            }
            (true, None) => {
                self.since = Some(now);
                Some(Action::Begin)
            }
            (true, Some(_)) if other => {
                self.since = None;
                self.blocked = true;
                Some(Action::Cancel)
            }
            (true, Some(_)) => None,
            (false, since) => {
                self.blocked = false;
                self.since = None;
                since.map(|t| if now.saturating_duration_since(t) < MIN_HOLD { Action::Cancel } else { Action::End })
            }
        }
    }
}

fn is_down(vk: u16) -> bool {
    // SAFETY : lecture sans effet de bord.
    unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

/// Une autre touche du clavier est enfoncée (boutons de la souris exclus ; Ctrl, Maj et Alt
/// génériques aussi : ils répètent la touche de droite).
fn other_down(vk: u16) -> bool {
    // 0xE8 : touche sans affectation que Sooavoice émet lui-même (prise du premier plan).
    (0x08..=0xFEu16).filter(|k| *k != vk && *k != 0xE8 && !(0x10..=0x12).contains(k)).any(is_down)
}

/// Fil `sv-touche`, arrêté quand la valeur est détruite.
pub struct PttKey {
    pub label: String,
    stop: Arc<AtomicBool>,
}

impl PttKey {
    pub fn spawn(name: &str, sink: EventSink) -> anyhow::Result<Self> {
        let (label, vk) = parse_key(name).ok_or_else(|| anyhow::anyhow!("touche « {name} » inconnue"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        std::thread::Builder::new().name("sv-touche".into()).spawn(move || {
            let mut tracker = Tracker::default();
            let mut up_at: Option<Instant> = None;
            while !s.load(Ordering::Relaxed) {
                std::thread::sleep(POLL);
                let now = Instant::now();
                let down = is_down(vk);
                match tracker.step(down, down && other_down(vk), now) {
                    Some(Action::Begin) => {
                        up_at = None;
                        // Avant la capture : la voix ne doit pas entrer dans la phrase.
                        crate::voix::poignee().couper();
                        set_ptt(PttState::Held);
                        sink.send(AppEvent::PilotKey(true));
                    }
                    Some(a) => {
                        set_ptt(if a == Action::End { PttState::Up } else { PttState::Cancelled });
                        up_at = Some(now + UP_DELAY);
                    }
                    None => {}
                }
                if up_at.is_some_and(|t| now >= t) {
                    up_at = None;
                    sink.send(AppEvent::PilotKey(false));
                }
            }
            set_ptt(PttState::Cancelled);
        })?;
        Ok(Self { label, stop })
    }
}

impl Drop for PttKey {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noms_de_touches() {
        assert_eq!(parse_key(DEFAULT_KEY), Some(("Ctrl droit".into(), 0xA3)));
        assert_eq!(parse_key("CTRL DROIT").map(|k| k.1), Some(0xA3));
        assert_eq!(parse_key("arret defil").map(|k| k.1), Some(0x91));
        assert_eq!(parse_key("f13"), Some(("F13".into(), 0x7C)));
        assert_eq!(parse_key("F24").map(|k| k.1), Some(0x87));
        for n in ["", "a", "F5", "Ctrl", "Espace"] {
            assert_eq!(parse_key(n), None, "{n}");
        }
    }

    #[test]
    fn suivi_de_la_touche() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut t = Tracker::default();
        // Phrase normale.
        assert_eq!(t.step(false, false, at(0)), None);
        assert_eq!(t.step(true, false, at(10)), Some(Action::Begin));
        assert_eq!(t.step(true, false, at(900)), None);
        assert_eq!(t.step(false, false, at(1000)), Some(Action::End));
        // Appui bref.
        assert_eq!(t.step(true, false, at(2000)), Some(Action::Begin));
        assert_eq!(t.step(false, false, at(2100)), Some(Action::Cancel));
        // Raccourci (Ctrl droit + C) : abandon, et rien avant le relâchement.
        assert_eq!(t.step(true, false, at(3000)), Some(Action::Begin));
        assert_eq!(t.step(true, true, at(3100)), Some(Action::Cancel));
        assert_eq!(t.step(true, false, at(3900)), None);
        assert_eq!(t.step(false, false, at(4000)), None);
        // Autre touche déjà enfoncée : rien ne commence.
        assert_eq!(t.step(true, true, at(5000)), None);
        assert_eq!(t.step(true, false, at(5100)), None);
        assert_eq!(t.step(false, false, at(5200)), None);
        assert_eq!(t.step(true, false, at(5300)), Some(Action::Begin));
    }
}

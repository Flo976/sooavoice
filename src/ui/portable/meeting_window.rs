//! Fenêtre latérale du mode réunion : pas encore porté.

pub use super::commun::{LiveSpeaker, MeetingUiAction, Phase};
use crate::types::EventSink;
use anyhow::{Result, bail};

/// Sans valeur tant que `create` n'est pas porté.
pub enum MeetingWindow {}

impl MeetingWindow {
    pub fn create(_title: &str, _place: Option<(i32, i32, i32, i32)>, _pinned: bool, _sink: EventSink) -> Result<Self> {
        bail!(crate::sys::pas_encore("fenêtre de la réunion"))
    }
    pub fn set_title(&self, _t: &str) {
        match *self {}
    }
    pub fn set_phase(&self, _p: Phase) {
        match *self {}
    }
    pub fn set_remote(&self, _n: Option<usize>) {
        match *self {}
    }
    pub fn set_pinned(&self, _on: bool) {
        match *self {}
    }
    pub fn push_entry(&self, _at: chrono::DateTime<chrono::Local>, _speaker: LiveSpeaker, _text: &str) {
        match *self {}
    }
    pub fn relabel(&self, _index: usize, _label: &str) {
        match *self {}
    }
    pub fn push_pause_start(&self, _from: &str) {
        match *self {}
    }
    pub fn push_pause_end(&self, _to: &str) {
        match *self {}
    }
    pub fn push_notice(&self, _text: &str) {
        match *self {}
    }
    pub fn placement(&self) -> (i32, i32, i32, i32) {
        match *self {}
    }
    pub fn show(&self) {
        match *self {}
    }
}

//! Bouton flottant : pas encore porté.

use crate::types::{EventSink, UiStatus};
use anyhow::{Result, bail};

/// Sans valeur tant que `create` n'est pas porté.
pub enum FloatButton {}

impl FloatButton {
    pub fn create(_pos: Option<(i32, i32)>, _size: u32, _status: &UiStatus, _sink: EventSink) -> Result<Self> {
        bail!(crate::sys::pas_encore("bouton flottant"))
    }

    pub fn set_status(&mut self, _status: &UiStatus) {
        match *self {}
    }

    pub fn set_meeting(&mut self, _on: bool) {
        match *self {}
    }

    pub fn set_visible(&mut self, _visible: bool) {
        match *self {}
    }

    pub fn position(&self) -> (i32, i32) {
        match *self {}
    }

    pub fn hwnd(&self) -> isize {
        match *self {}
    }
}

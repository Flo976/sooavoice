//! Suivi des frappes et des clics : pas encore porté. `active` est faux : rien n'est jamais effacé.

pub fn seq() -> u64 {
    0
}

pub fn strict_seq() -> u64 {
    0
}

pub fn clics() -> u64 {
    0
}

pub fn active() -> bool {
    false
}

pub fn start() {
    tracing::warn!("{}", crate::sys::pas_encore("suivi des frappes"));
}

pub fn restore_foreground_after_menu() {}

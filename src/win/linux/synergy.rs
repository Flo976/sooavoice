//! Relais Synergy depuis ce poste : absent hors de Windows. Le clavier est toujours celui d'ici.

pub use super::commun::{Detection, Source};
use crate::types::ActiveScreen;

pub fn active_screen() -> Detection {
    Detection { screen: ActiveScreen::Local, source: Source::NoSynergy }
}

pub fn start_tracker() {}

pub fn configured_screens() -> (Vec<String>, Option<String>) {
    (Vec::new(), None)
}

pub fn client_ips_from_logs() -> Vec<std::net::Ipv4Addr> {
    Vec::new()
}

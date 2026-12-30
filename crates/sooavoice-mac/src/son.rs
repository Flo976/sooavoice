//! Écoute d'un WAV déjà en mémoire.

use crate::fil;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_app_kit::NSSound;
use objc2_foundation::NSData;
use std::cell::RefCell;
use std::time::Duration;

/// Au-delà, le fil principal est bloqué et le son partirait trop tard.
const ATTENTE: Duration = Duration::from_secs(2);

thread_local! {
    /// Son en cours, gardé en vie pendant l'écoute. Fil principal seulement.
    static EN_COURS: RefCell<Option<Retained<NSSound>>> = const { RefCell::new(None) };
}

fn couper() {
    if let Some(s) = EN_COURS.with(|c| c.borrow_mut().take()) {
        s.stop();
    }
}

/// Lance l'écoute et rend la main. Remplace celle en cours.
pub fn jouer_wav(octets: Vec<u8>) -> Result<(), String> {
    fil::sur_le_principal(ATTENTE, move |_| {
        couper();
        let s = NSSound::initWithData(NSSound::alloc(), &NSData::from_vec(octets)).ok_or("son illisible")?;
        if !s.play() {
            return Err("macOS a refusé de jouer le son".to_string());
        }
        EN_COURS.with(|c| *c.borrow_mut() = Some(s));
        Ok(())
    })?
}

pub fn arreter() {
    let _ = fil::sur_le_principal(ATTENTE, |_| couper());
}

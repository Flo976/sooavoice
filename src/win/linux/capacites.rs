//! Ce que cette session permet vraiment. Les deux réponses qui passent par D-Bus peuvent se faire attendre :
//! elles sont lues sur un fil à part, et relues quand elles ont vieilli.
//!
//! Sous Wayland, tout est faux, sauf l'icône si le bureau a une zone de notification.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sooavoice_linux::{Session, champ, notification, session};

use super::{Capacites, userinput};

const AGE: Duration = Duration::from_secs(10);

static CHAMP: AtomicBool = AtomicBool::new(false);
static ICONE: AtomicBool = AtomicBool::new(false);
static LECTURE: Mutex<Option<Instant>> = Mutex::new(None);

pub fn capacites() -> Capacites {
    relire();
    let x11 = matches!(session(), Session::X11);
    Capacites {
        fenetre_lisible: x11,
        saisies_suivies: userinput::active(),
        raccourcis_globaux: x11,
        champ_lisible: x11 && CHAMP.load(Ordering::Relaxed),
        icone_notification: ICONE.load(Ordering::Relaxed),
    }
}

/// À appeler tôt : la première lecture prend un instant.
pub(super) fn relire() {
    let mut derniere = LECTURE.lock().unwrap_or_else(|e| e.into_inner());
    if derniere.is_some_and(|d| d.elapsed() < AGE) {
        return;
    }
    *derniere = Some(Instant::now());
    let fil = std::thread::Builder::new().name("sv-capacites".into()).spawn(|| {
        CHAMP.store(champ::disponible(), Ordering::Relaxed);
        ICONE.store(notification::zone(), Ordering::Relaxed);
    });
    if let Err(e) = fil {
        tracing::warn!("lecture des capacités : {e}");
    }
}

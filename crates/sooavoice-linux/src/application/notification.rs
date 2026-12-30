//! Zone de notification du bureau, où va l'icône.

use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;

use super::serveur::{Rep, Serveur};

/// Le bureau affiche les icônes : par D-Bus (KDE, extension de GNOME), ou à l'ancienne par X11. Peut
/// attendre une seconde un bus qui ne répond pas.
pub fn zone() -> bool {
    pollster::block_on(par_dbus()).unwrap_or(false) || par_x11().unwrap_or(false)
}

async fn par_dbus() -> Option<bool> {
    let bus = zbus::connection::Builder::session().method_timeout(Duration::from_secs(1)).build().await.ok()?;
    let dbus = Some("org.freedesktop.DBus");
    let r = bus.call_method(dbus, "/org/freedesktop/DBus", dbus, "NameHasOwner", &("org.kde.StatusNotifierWatcher",)).await.ok()?;
    r.body().deserialize().ok()
}

fn par_x11() -> Rep<bool> {
    let s = Serveur::ouvrir()?;
    for ecran in 0..s.c.setup().roots.len() {
        let nom = s.c.intern_atom(false, format!("_NET_SYSTEM_TRAY_S{ecran}").as_bytes())?.reply()?.atom;
        if s.c.get_selection_owner(nom)?.reply()?.owner != x11rb::NONE {
            return Ok(true);
        }
    }
    Ok(false)
}

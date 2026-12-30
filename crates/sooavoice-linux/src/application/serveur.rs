//! Connexion au serveur X et lecture des fenêtres.

use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, MapState, Window};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

use super::Fenetre;

/// Erreur du serveur X, en texte.
#[derive(Debug)]
pub struct Panne(pub String);

pub type Rep<T> = Result<T, Panne>;

macro_rules! panne {
    ($($t:ty),*) => { $(impl From<$t> for Panne {
        fn from(e: $t) -> Self { Panne(format!("serveur X : {e}")) }
    })* };
}
panne!(x11rb::errors::ConnectionError, x11rb::errors::ReplyError, x11rb::errors::ReplyOrIdError, x11rb::errors::ConnectError);

x11rb::atom_manager! {
    pub Atomes: AtomesCookie {
        _NET_ACTIVE_WINDOW,
        _NET_CLIENT_LIST_STACKING,
        _NET_WM_PID,
        _NET_WM_NAME,
        _NET_WM_PING,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DESKTOP,
        _NET_WM_WINDOW_TYPE_DOCK,
        _NET_WM_WINDOW_TYPE_MENU,
        _NET_WM_WINDOW_TYPE_DROPDOWN_MENU,
        _NET_WM_WINDOW_TYPE_POPUP_MENU,
        WM_PROTOCOLS,
        UTF8_STRING,
        CLIPBOARD,
        TARGETS,
        MULTIPLE,
        TIMESTAMP,
        SAVE_TARGETS,
        DELETE,
        INSERT_SELECTION,
        INSERT_PROPERTY,
        INCR,
        TEXT,
        TEXTE_UTF8: b"text/plain;charset=utf-8",
        CONFIDENTIEL: b"x-kde-passwordManagerHint",
        SOOAVOICE_LECTURE,
    }
}

pub struct Serveur {
    pub c: RustConnection,
    pub racine: Window,
    pub a: Atomes,
    /// L'extension X-Resource donne le vrai processus d'une fenêtre.
    ressources: bool,
}

impl Serveur {
    pub fn ouvrir() -> Rep<Self> {
        if std::env::var_os("DISPLAY").is_none_or(|v| v.is_empty()) {
            return Err(Panne("pas d'écran X (DISPLAY absent)".into()));
        }
        let (c, n) = x11rb::connect(None)?;
        let racine = c.setup().roots[n].root;
        let a = Atomes::new(&c)?.reply()?;
        let ressources = c.res_query_version(1, 2).is_ok_and(|r| r.reply().is_ok_and(|v| (v.server_major, v.server_minor) >= (1, 2)));
        Ok(Self { c, racine, a, ressources })
    }

    /// Événements non lus (changements de clavier, envoyés à tous) : jetés.
    pub fn vider(&self) {
        while let Ok(Some(_)) = self.c.poll_for_event() {}
    }

    /// Prochain événement ; None à l'échéance.
    pub fn attendre(&self, fin: Instant) -> Rep<Option<Event>> {
        loop {
            if let Some(e) = self.c.poll_for_event()? {
                return Ok(Some(e));
            }
            let reste = fin.saturating_duration_since(Instant::now());
            if reste.is_zero() {
                return Ok(None);
            }
            let mut p = libc::pollfd { fd: self.c.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // Réveil au moins toutes les 50 ms : une réponse lue ailleurs a pu ranger un événement en mémoire.
            let ms = reste.min(Duration::from_millis(50)).as_millis().max(1) as libc::c_int;
            // SAFETY : un seul descripteur, valide tant que la connexion vit.
            unsafe { libc::poll(&mut p, 1, ms) };
        }
    }

    /// Fenêtre qui reçoit les touches. None : aucune, ou inconnue.
    pub fn active(&self) -> Rep<Option<Window>> {
        Ok(self.active_et_focus()?.map(|f| f.0))
    }

    /// Avec la fenêtre X (parfois une fille) qui a le clavier.
    pub fn active_et_focus(&self) -> Rep<Option<(Window, Window)>> {
        // Un menu qui se ferme ou un changement de fenêtre laissent un instant sans fenêtre connue.
        for _ in 0..5 {
            if let Some(f) = self.active_maintenant()? {
                return Ok(Some(f));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(None)
    }

    /// Sans attendre : le seul permis pendant que le serveur nous est réservé.
    pub fn active_maintenant(&self) -> Rep<Option<(Window, Window)>> {
        let p = self.c.get_property(false, self.racine, self.a._NET_ACTIVE_WINDOW, AtomEnum::WINDOW, 0, 1)?;
        let f = self.c.get_input_focus()?;
        let active = p.reply()?.value32().and_then(|mut v| v.next()).unwrap_or(0);
        let focus = f.reply()?.focus;
        if active == 0 || focus == active {
            return Ok((active != 0).then_some((active, focus)));
        }
        // Le bureau annonce une fenêtre, mais les touches vont ailleurs (lanceur, écran de verrouillage) :
        // accepté seulement pour une fenêtre du même programme ou placée dans la fenêtre annoncée.
        // 0 et 1 : aucune fenêtre, ou celle sous le pointeur.
        if focus > 1 && (self.meme_client(focus, active) || self.dans(focus, active)?) {
            return Ok(Some((active, focus)));
        }
        Ok(None)
    }

    /// Deux ressources créées par la même connexion.
    pub fn meme_client(&self, a: u32, b: u32) -> bool {
        let m = !self.c.setup().resource_id_mask;
        a & m == b & m
    }

    fn dans(&self, mut fille: Window, mere: Window) -> Rep<bool> {
        for _ in 0..32 {
            if fille == mere {
                return Ok(true);
            }
            if fille == 0 || fille == self.racine {
                return Ok(false);
            }
            fille = self.c.query_tree(fille)?.reply()?.parent;
        }
        Ok(false)
    }

    /// Processus à qui appartient la fenêtre, vu par le serveur ; à défaut, celui qu'elle annonce.
    pub fn pid(&self, f: Window) -> Option<u32> {
        if self.ressources {
            let demande = [ClientIdSpec { client: f, mask: ClientIdMask::LOCAL_CLIENT_PID }];
            // Pas de repli si le serveur ne sait pas : programme d'une autre machine, dont le numéro
            // annoncé désignerait ici n'importe quel processus.
            let ids = self.c.res_query_client_ids(&demande).ok()?.reply().ok()?.ids;
            return ids.first().and_then(|i| i.value.first().copied()).filter(|p| *p != 0);
        }
        let r = self.c.get_property(false, f, self.a._NET_WM_PID, AtomEnum::CARDINAL, 0, 1).ok()?.reply().ok()?;
        r.value32().and_then(|mut v| v.next()).filter(|p| *p != 0)
    }

    pub fn decrire(&self, f: Window) -> Rep<Fenetre> {
        let classe = self.c.get_property(false, f, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)?;
        let nom = self.c.get_property(false, f, self.a._NET_WM_NAME, self.a.UTF8_STRING, 0, 1024)?;
        let ancien = self.c.get_property(false, f, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 1024)?;
        // « instance\0classe\0 ».
        let classe = classe.reply()?.value;
        let mut parts = classe.split(|b| *b == 0).filter(|p| !p.is_empty());
        let instance = parts.next().unwrap_or_default();
        let classe = String::from_utf8_lossy(parts.next().unwrap_or(instance)).into_owned();
        let (nom, ancien) = (nom.reply()?.value, ancien.reply()?);
        let titre = if !nom.is_empty() {
            String::from_utf8_lossy(&nom).into_owned()
        } else if ancien.type_ == u32::from(AtomEnum::STRING) {
            latin1(&ancien.value)
        } else {
            String::from_utf8_lossy(&ancien.value).into_owned()
        };
        Ok(Fenetre { id: f.into(), pid: self.pid(f).unwrap_or(0), classe, titre })
    }

    /// Fond de l'écran, ou panneau.
    pub fn est_du_bureau(&self, f: Window) -> Rep<bool> {
        let r = self.c.get_property(false, f, self.a._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, 0, 8)?.reply()?;
        let genres = [self.a._NET_WM_WINDOW_TYPE_DESKTOP, self.a._NET_WM_WINDOW_TYPE_DOCK];
        Ok(r.value32().is_some_and(|mut v| v.any(|t| genres.contains(&t))))
    }

    /// Fenêtres ouvertes, de l'avant vers l'arrière.
    pub fn liste(&self) -> Rep<Vec<Window>> {
        let r = self.c.get_property(false, self.racine, self.a._NET_CLIENT_LIST_STACKING, AtomEnum::WINDOW, 0, 4096)?.reply()?;
        let mut v: Vec<Window> = r.value32().map(|v| v.collect()).unwrap_or_default();
        v.reverse();
        Ok(v)
    }

    /// Un menu (fenêtre affichée hors du gestionnaire de fenêtres, qui se dit menu) est ouvert.
    pub fn menu_ouvert(&self) -> Rep<bool> {
        let filles = self.c.query_tree(self.racine)?.reply()?.children;
        let mut demandes = Vec::with_capacity(filles.len());
        for f in filles {
            let attributs = self.c.get_window_attributes(f)?;
            let genre = self.c.get_property(false, f, self.a._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, 0, 8)?;
            demandes.push((attributs, genre));
        }
        let menus = [self.a._NET_WM_WINDOW_TYPE_MENU, self.a._NET_WM_WINDOW_TYPE_DROPDOWN_MENU, self.a._NET_WM_WINDOW_TYPE_POPUP_MENU];
        let mut ouvert = false;
        for (attributs, genre) in demandes {
            // Une fenêtre peut disparaître entre-temps : elle n'est plus un menu ouvert.
            let (Ok(a), Ok(g)) = (attributs.reply(), genre.reply()) else { continue };
            ouvert |= a.override_redirect
                && a.map_state == MapState::VIEWABLE
                && g.value32().is_some_and(|mut v| v.any(|t: Atom| menus.contains(&t)));
        }
        Ok(ouvert)
    }
}

/// Le serveur ne sert que nous tant que cette valeur vit : ni le bureau ni une application ne change la
/// fenêtre active entre un contrôle et l'appui qui le suit. Très court, sans rien attendre d'un autre programme.
pub struct Exclusif<'a>(&'a Serveur);

impl<'a> Exclusif<'a> {
    pub fn prendre(s: &'a Serveur) -> Rep<Self> {
        s.c.grab_server()?;
        Ok(Self(s))
    }
}

impl Drop for Exclusif<'_> {
    fn drop(&mut self) {
        let _ = self.0.c.ungrab_server();
        let _ = self.0.c.flush();
    }
}

pub fn latin1(octets: &[u8]) -> String {
    octets.iter().map(|b| char::from(*b)).collect()
}

//! X11 (x11rb, protocole en Rust pur, sans libX11) : fenêtre active (_NET_ACTIVE_WINDOW), sa
//! classe (WM_CLASS) et son processus (_NET_WM_PID), et temps depuis la dernière saisie de
//! l'utilisateur (extension MIT-SCREEN-SAVER), table du clavier et groupe XKB actif (disposition
//! réellement utilisée pour taper).

use std::sync::Mutex;

use x11rb::connection::Connection;
use x11rb::protocol::screensaver::ConnectionExt as _;
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActiveWin {
    pub id: u32,
    /// WM_CLASS : (instance, classe), ex. ("gnome-terminal-server", "Gnome-terminal").
    pub instance: String,
    pub class: String,
    pub pid: Option<u32>,
    /// Nom du processus (/proc/<pid>/comm).
    pub comm: String,
}

/// Classes (WM_CLASS, instance ou classe, en minuscules) des terminaux.
pub const TERMINALS: &[&str] = &[
    "gnome-terminal-server", "gnome-terminal", "kgx", "org.gnome.console", "konsole", "xterm", "uxterm",
    "alacritty", "kitty", "wezterm", "org.wezfurlong.wezterm", "wezterm-gui", "tilix", "com.gexperts.tilix",
    "terminator", "xfce4-terminal", "urxvt", "rxvt", "st", "st-256color", "mate-terminal", "lxterminal",
    "qterminal", "terminology", "guake", "tilda", "yakuake", "foot", "footclient", "ptyxis", "org.gnome.ptyxis",
    "blackbox", "com.raggesilver.blackbox", "hyper", "tabby", "warp", "dev.warp.warp", "cool-retro-term",
    "sakura", "deepin-terminal", "io.elementary.terminal", "eterm", "aterm", "termite", "ghostty",
    "com.mitchellh.ghostty", "contour", "rio",
];

/// Fenêtres de bureau à distance (classe ou nom de processus).
pub const REMOTE_DESKTOPS: &[&str] = &[
    "nxplayer.bin", "nxrunner.bin", "nxplayer", "nxrunner", "nomachine", "remmina", "org.remmina.remmina",
    "vncviewer", "tigervnc", "xtightvncviewer", "xfreerdp", "wlfreerdp", "rdesktop", "anydesk", "teamviewer",
    "rustdesk", "vinagre", "krdc", "virt-viewer", "remote-viewer", "org.gnome.connections", "gnome-connections",
];

pub(crate) fn matches_any(list: &[&str], names: &[&str]) -> bool {
    names.iter().any(|n| !n.is_empty() && list.iter().any(|l| n.eq_ignore_ascii_case(l)))
}

pub fn is_terminal(w: &ActiveWin) -> bool {
    matches_any(TERMINALS, &[&w.instance, &w.class])
}

pub fn is_remote_desktop(w: &ActiveWin) -> bool {
    matches_any(REMOTE_DESKTOPS, &[&w.instance, &w.class, &w.comm])
}

struct Conn {
    c: RustConnection,
    root: Window,
    active_atom: u32,
    pid_atom: u32,
    /// Extension XKB disponible (groupe actif lisible).
    xkb: bool,
}

static CONN: Mutex<Option<Conn>> = Mutex::new(None);

fn with_conn<T>(f: impl Fn(&Conn) -> Result<T, String>) -> Result<T, String> {
    let mut g = CONN.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(open()?);
    }
    match f(g.as_ref().unwrap()) {
        Ok(v) => Ok(v),
        Err(_) => {
            // Connexion perdue (serveur X relancé, nouvelle session) : un nouvel essai.
            *g = Some(open()?);
            f(g.as_ref().unwrap())
        }
    }
}

fn open() -> Result<Conn, String> {
    let (c, n) = x11rb::connect(None).map_err(|e| format!("connexion X11 impossible ({e}) : DISPLAY={:?}", std::env::var("DISPLAY").ok()))?;
    let root = c.setup().roots[n].root;
    let atom = |name: &[u8]| -> Result<u32, String> {
        Ok(c.intern_atom(false, name).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?.atom)
    };
    let active_atom = atom(b"_NET_ACTIVE_WINDOW")?;
    let pid_atom = atom(b"_NET_WM_PID")?;
    let xkb = c.xkb_use_extension(1, 0).ok().and_then(|ck| ck.reply().ok()).is_some_and(|r| r.supported);
    Ok(Conn { c, root, active_atom, pid_atom, xkb })
}

/// Fenêtre active. `_NET_ACTIVE_WINDOW` vaut 0 (fenêtre « 0x0 ») quand AUCUNE fenêtre n'a le
/// focus clavier (clic sur le bureau, fenêtre qui vient de se fermer, menu du tableau de bord) :
/// `id == 0`, la phrase va alors au presse-papiers avec une notification.
pub fn active_window() -> Result<ActiveWin, String> {
    with_conn(|k| {
        let e = |x: &dyn std::fmt::Display| x.to_string();
        let r = k.c.get_property(false, k.root, k.active_atom, AtomEnum::WINDOW, 0, 1).map_err(|x| e(&x))?.reply().map_err(|x| e(&x))?;
        let id = r.value32().and_then(|mut it| it.next()).unwrap_or(0);
        if id == 0 {
            return Ok(ActiveWin::default());
        }
        let cls = k.c.get_property(false, id, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256).map_err(|x| e(&x))?.reply().map_err(|x| e(&x))?;
        let mut parts = cls.value.split(|&b| b == 0).map(|s| String::from_utf8_lossy(s).into_owned());
        let instance = parts.next().unwrap_or_default();
        let class = parts.next().unwrap_or_default();
        let pid = k
            .c
            .get_property(false, id, k.pid_atom, AtomEnum::CARDINAL, 0, 1)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().and_then(|mut it| it.next()));
        let comm = pid
            .and_then(|p| std::fs::read_to_string(format!("/proc/{p}/comm")).ok())
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        Ok(ActiveWin { id, instance, class, pid, comm })
    })
}

/// Millisecondes depuis la dernière saisie (clavier, souris) vue par le serveur X. Nos propres
/// frappes simulées comptent aussi : c'est ce qui permet de savoir si l'utilisateur a tapé ou
/// cliqué APRÈS la dernière phrase.
pub fn idle_ms() -> Option<u32> {
    with_conn(|k| {
        let r = k.c.screensaver_query_info(k.root).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
        Ok(r.ms_since_user_input)
    })
    .ok()
}

/// Symboles des niveaux 1 à 4 du GROUPE XKB ACTIF (pas l'union des groupes) et numéro de ce groupe
/// (0 = premier). Erreur si la table ou le groupe sont illisibles (ou plus de deux groupes).
pub fn active_group_keysyms() -> Result<(Vec<u32>, u8), String> {
    with_conn(|k| {
        let e = |x: &dyn std::fmt::Display| x.to_string();
        let group = if k.xkb {
            let st = k.c.xkb_get_state(xkb::ID::USE_CORE_KBD.into()).map_err(|x| e(&x))?.reply().map_err(|x| e(&x))?;
            u8::from(st.group)
        } else {
            0
        };
        let setup = k.c.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let map = k.c.get_keyboard_mapping(min, max - min + 1).map_err(|x| e(&x))?.reply().map_err(|x| e(&x))?;
        let syms = crate::keymap::group_keysyms(&map.keysyms, map.keysyms_per_keycode as usize, group)
            .ok_or_else(|| format!("groupe XKB {} : emplacement inconnu dans la table du clavier", group + 1))?;
        Ok((syms, group))
    })
}

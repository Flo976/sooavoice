//! Frappe au curseur local et garde-fous.
//!
//! X11 (session de Florent) : la phrase est tapée par `xdotool type --clearmodifiers` (frappe
//! Unicode par l'extension XTEST, xdotool remappant au besoin un code de touche libre pour les
//! caractères absents du clavier : « ✓ », « ’ », « « »…). Au-delà de `paste_threshold_chars`, ou
//! en mode `clipboard` : presse-papiers (xclip) + Ctrl+V.
//!
//! Garde-fous (mêmes principes que sur Windows) :
//! - écran verrouillé (logind LockedHint) : rien n'est tapé ;
//! - terminal au premier plan (WM_CLASS) : refus sauf `allow_terminals` (un terminal peut exécuter
//!   une ligne dictée) ; la phrase va au presse-papiers avec une notification ;
//! - bureau à distance (NoMachine, Remmina, VNC…) au premier plan : même règle
//!   (`allow_remote_desktop`), la frappe partirait sur une autre machine encore ;
//! - Ctrl/Alt/Maj enfoncés : `--clearmodifiers` les relâche pendant la frappe puis les remet ;
//! - Wayland : pas de frappe simulée fiable (non couvert) : presse-papiers (wl-copy) seulement.
//!
//! Jonction : le PC fixe envoie aussi la phrase précédée de l'espace de jonction ; elle n'est
//! utilisée que si la fenêtre active est la même qu'à la phrase précédente, depuis moins de 2 min,
//! et que l'utilisateur n'a rien tapé ni cliqué depuis (temps d'inactivité X11).

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use sooavoice_proto::{Outcome, Request};

use crate::store::Config;
use crate::x11;

static CONNECTED: AtomicBool = AtomicBool::new(false);

pub fn set_connected(on: bool) {
    CONNECTED.store(on, Ordering::Relaxed);
}

const JOIN_WINDOW: Duration = Duration::from_secs(120);
/// Marge entre la fin de notre frappe et ce que le serveur X compte comme dernière saisie.
const IDLE_SLACK_MS: u128 = 400;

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

fn matches_any(list: &[&str], names: &[&str]) -> bool {
    names.iter().any(|n| !n.is_empty() && list.iter().any(|l| n.eq_ignore_ascii_case(l)))
}

pub fn is_terminal(w: &x11::ActiveWin) -> bool {
    matches_any(TERMINALS, &[&w.instance, &w.class])
}

pub fn is_remote_desktop(w: &x11::ActiveWin) -> bool {
    matches_any(REMOTE_DESKTOPS, &[&w.instance, &w.class, &w.comm])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionKind {
    X11,
    Wayland,
    Unknown,
}

fn session_kind() -> SessionKind {
    match std::env::var("XDG_SESSION_TYPE").unwrap_or_default().to_ascii_lowercase().as_str() {
        "x11" => SessionKind::X11,
        "wayland" => SessionKind::Wayland,
        _ if std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var_os("DISPLAY").is_none() => SessionKind::Wayland,
        _ if std::env::var_os("DISPLAY").is_some() => SessionKind::X11,
        _ => SessionKind::Unknown,
    }
}

pub fn session_summary() -> String {
    let kind = session_kind();
    let win = if kind == SessionKind::X11 {
        match x11::active_window() {
            Ok(w) => format!("fenêtre active « {} / {} » (processus {})", w.instance, w.class, if w.comm.is_empty() { "?" } else { &w.comm }),
            Err(e) => format!("fenêtre active illisible : {e}"),
        }
    } else {
        String::new()
    };
    format!(
        "{:?}, DISPLAY={}, XDG_SESSION_TYPE={} ; {}",
        kind,
        std::env::var("DISPLAY").unwrap_or_else(|_| "(absent)".into()),
        std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "(absent)".into()),
        win
    )
}

struct Last {
    win: u32,
    end: Instant,
}

pub struct Injector {
    cfg: Config,
    dry_run: bool,
    log_text: bool,
    last: Mutex<Option<Last>>,
}

/// Résultat d'une décision (pur, testé) : ce qu'il faut faire de la phrase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Type,
    Paste,
    ClipboardOnly(Why),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Locked,
    Terminal,
    RemoteDesktop,
    Wayland,
    NoWindow,
}

impl Why {
    fn label(self) -> &'static str {
        match self {
            Why::Locked => "écran verrouillé",
            Why::Terminal => "fenêtre active = terminal (allow_terminals = false)",
            Why::RemoteDesktop => "fenêtre active = bureau à distance (allow_remote_desktop = false)",
            Why::Wayland => "session Wayland : frappe simulée non prise en charge",
            Why::NoWindow => "aucune fenêtre active",
        }
    }
}

/// Décision pour une phrase (fonction pure).
pub fn decide(cfg: &Config, locked: bool, wayland: bool, win: Option<&x11::ActiveWin>, chars: usize) -> Decision {
    if locked {
        return Decision::ClipboardOnly(Why::Locked);
    }
    if wayland {
        return Decision::ClipboardOnly(Why::Wayland);
    }
    let Some(w) = win.filter(|w| w.id != 0) else { return Decision::ClipboardOnly(Why::NoWindow) };
    if is_terminal(w) && !cfg.allow_terminals {
        return Decision::ClipboardOnly(Why::Terminal);
    }
    if is_remote_desktop(w) && !cfg.allow_remote_desktop {
        return Decision::ClipboardOnly(Why::RemoteDesktop);
    }
    let long = cfg.paste_threshold_chars > 0 && chars > cfg.paste_threshold_chars as usize;
    if cfg.mode.eq_ignore_ascii_case("clipboard") || long { Decision::Paste } else { Decision::Type }
}

/// Jonction possible : même fenêtre, moins de 2 min, aucune saisie de l'utilisateur depuis la fin
/// de la phrase précédente (`idle_ms` inconnu : on suppose qu'il n'y en a pas eu).
pub fn can_join(last_win: u32, since_end: Duration, now_win: u32, idle_ms: Option<u32>) -> bool {
    last_win == now_win
        && since_end <= JOIN_WINDOW
        && idle_ms.is_none_or(|i| i as u128 + IDLE_SLACK_MS >= since_end.as_millis())
}

impl Injector {
    pub fn new(cfg: Config, dry_run: bool, log_text: bool) -> Self {
        Self { cfg, dry_run, log_text, last: Mutex::new(None) }
    }

    pub fn handle(&self, req: &Request) -> (Outcome, String) {
        match req {
            Request::Text { text, joined, .. } => self.text(text, joined.as_deref()),
            Request::Paste { .. } => self.paste_cmd(),
            Request::Ping { .. } => (Outcome::Simulated, String::new()),
        }
    }

    fn text(&self, text: &str, joined: Option<&str>) -> (Outcome, String) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if self.dry_run {
            let join = last.as_ref().is_some_and(|l| l.end.elapsed() <= JOIN_WINDOW);
            let body = if join { joined.unwrap_or(text) } else { text };
            if self.log_text {
                crate::log!("ESSAI, aurait tapé : {body:?}");
            }
            *last = Some(Last { win: 0, end: Instant::now() });
            return (Outcome::Simulated, format!("{} caractères", body.chars().count()));
        }
        let kind = session_kind();
        let win = if kind == SessionKind::X11 { x11::active_window().ok() } else { None };
        let decision = decide(&self.cfg, screen_locked(), kind == SessionKind::Wayland, win.as_ref(), text.chars().count());
        let terminal = win.as_ref().is_some_and(is_terminal);
        if let Decision::ClipboardOnly(why) = decision {
            *last = None;
            let ok = set_clipboard(text, kind).is_ok();
            if why != Why::Locked {
                self.notify(&format!(
                    "Phrase {} ({}).{}",
                    if ok { "copiée dans le presse-papiers" } else { "non tapée" },
                    why.label(),
                    if why == Why::Terminal { " Ctrl+Maj+V pour coller." } else { "" }
                ));
            }
            let o = if ok { Outcome::Clipboard } else { Outcome::Refused };
            return (o, why.label().to_string());
        }
        let w = win.unwrap_or_default();
        let join = last.as_ref().is_some_and(|l| can_join(l.win, l.end.elapsed(), w.id, x11::idle_ms()));
        let body = if join { joined.unwrap_or(text) } else { text };
        let r = match decision {
            Decision::Paste => set_clipboard(body, kind).and_then(|_| key(if terminal { "ctrl+shift+v" } else { "ctrl+v" })),
            _ => type_text(body, self.cfg.type_delay_ms),
        };
        match r {
            Ok(()) => {
                *last = Some(Last { win: w.id, end: Instant::now() });
                (if decision == Decision::Paste { Outcome::Pasted } else { Outcome::Typed }, String::new())
            }
            Err(e) => {
                *last = None;
                let ok = set_clipboard(text, kind).is_ok();
                self.notify(&format!("Phrase non tapée ({e}){}", if ok { " : copiée dans le presse-papiers." } else { "." }));
                (if ok { Outcome::Clipboard } else { Outcome::Refused }, e)
            }
        }
    }

    /// « Sooa colle » : Ctrl+V au curseur (Ctrl+Maj+V dans un terminal autorisé).
    fn paste_cmd(&self) -> (Outcome, String) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if self.dry_run {
            return (Outcome::Simulated, "Ctrl+V".into());
        }
        let kind = session_kind();
        let win = if kind == SessionKind::X11 { x11::active_window().ok() } else { None };
        match decide(&self.cfg, screen_locked(), kind == SessionKind::Wayland, win.as_ref(), 0) {
            Decision::ClipboardOnly(why) => {
                if why != Why::Locked {
                    self.notify(&format!("« Sooa colle » non exécuté : {}.", why.label()));
                }
                (Outcome::Refused, why.label().to_string())
            }
            _ => {
                let combo = if win.as_ref().is_some_and(is_terminal) { "ctrl+shift+v" } else { "ctrl+v" };
                match key(combo) {
                    Ok(()) => (Outcome::Pasted, combo.into()),
                    Err(e) => (Outcome::Refused, e),
                }
            }
        }
    }

    fn notify(&self, msg: &str) {
        if !self.cfg.notifications || self.dry_run {
            return;
        }
        let child = Command::new("notify-send")
            .args(["-a", "Sooavoice", "-i", "input-keyboard", "-t", "5000", "Sooavoice", msg])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut c) = child {
            std::thread::spawn(move || {
                let _ = c.wait();
            });
        }
    }
}

fn run_with_timeout(cmd: &mut Command, input: Option<&str>, timeout: Duration) -> Result<(), String> {
    let name = format!("{:?}", cmd.get_program());
    let mut c = cmd
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{name} introuvable ou non exécutable ({e})"))?;
    if let Some(t) = input {
        if let Some(mut si) = c.stdin.take() {
            si.write_all(t.as_bytes()).map_err(|e| format!("{name} : {e}"))?;
        }
    }
    let deadline = Instant::now() + timeout;
    loop {
        match c.try_wait() {
            Ok(Some(st)) if st.success() => return Ok(()),
            Ok(Some(st)) => {
                let mut err = String::new();
                if let Some(mut e) = c.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut e, &mut err);
                }
                return Err(format!("{name} : {st} {}", err.trim()));
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Ok(None) => {
                let _ = c.kill();
                return Err(format!("{name} : pas de fin après {} ms", timeout.as_millis()));
            }
            Err(e) => return Err(format!("{name} : {e}")),
        }
    }
}

/// Frappe Unicode par xdotool (XTEST).
fn type_text(text: &str, delay_ms: u32) -> Result<(), String> {
    let n = text.chars().count() as u64;
    let timeout = Duration::from_millis(3000 + n * (delay_ms as u64 + 8));
    run_with_timeout(
        Command::new("xdotool").args(["type", "--clearmodifiers", "--delay", &delay_ms.to_string(), "--"]).arg(text),
        None,
        timeout,
    )
}

fn key(combo: &str) -> Result<(), String> {
    run_with_timeout(Command::new("xdotool").args(["key", "--clearmodifiers", combo]), None, Duration::from_secs(3))
}

fn set_clipboard(text: &str, kind: SessionKind) -> Result<(), String> {
    match kind {
        SessionKind::Wayland => run_with_timeout(&mut Command::new("wl-copy"), Some(text), Duration::from_secs(2)),
        // xclip reste en arrière-plan pour servir la sélection ; le processus lancé rend la main.
        _ => run_with_timeout(Command::new("xclip").args(["-selection", "clipboard", "-i"]), Some(text), Duration::from_secs(2)),
    }
}

/// Session verrouillée d'après logind (LockedHint, posé par GNOME).
fn screen_locked() -> bool {
    static SESSION: OnceLock<Option<String>> = OnceLock::new();
    let id = SESSION.get_or_init(|| {
        if let Some(s) = std::env::var("XDG_SESSION_ID").ok().filter(|s| !s.is_empty()) {
            return Some(s);
        }
        // Service systemd --user : pas de XDG_SESSION_ID ; session graphique de l'utilisateur.
        let uid = unsafe { libc::getuid() };
        let out = Command::new("loginctl").args(["show-user", &uid.to_string(), "-p", "Display", "--value"]).output().ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!s.is_empty()).then_some(s)
    });
    let Some(id) = id else { return false };
    Command::new("loginctl")
        .args(["show-session", id, "-p", "LockedHint", "--value"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "yes")
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(instance: &str, class: &str, comm: &str) -> x11::ActiveWin {
        x11::ActiveWin { id: 42, instance: instance.into(), class: class.into(), pid: Some(1), comm: comm.into() }
    }

    #[test]
    fn terminaux_et_bureaux_a_distance() {
        assert!(is_terminal(&w("gnome-terminal-server", "Gnome-terminal", "gnome-terminal-")));
        assert!(is_terminal(&w("kgx", "kgx", "kgx")));
        assert!(is_terminal(&w("Alacritty", "Alacritty", "alacritty")));
        assert!(is_terminal(&w("xterm", "XTerm", "xterm")));
        assert!(is_terminal(&w("org.wezfurlong.wezterm", "org.wezfurlong.wezterm", "wezterm-gui")));
        assert!(!is_terminal(&w("gedit", "Gedit", "gedit")));
        assert!(!is_terminal(&w("Navigator", "firefox", "firefox")));
        // Code (VS Code) : son terminal intégré n'est pas détectable (limite documentée).
        assert!(!is_terminal(&w("code", "Code", "code")));
        assert!(is_remote_desktop(&w("nxplayer.bin", "Nxplayer.bin", "nxplayer.bin")));
        assert!(is_remote_desktop(&w("x", "y", "nxrunner.bin")));
        assert!(is_remote_desktop(&w("org.remmina.Remmina", "org.remmina.Remmina", "remmina")));
    }

    #[test]
    fn decisions() {
        let c = Config::default();
        let ed = w("gedit", "Gedit", "gedit");
        let term = w("gnome-terminal-server", "Gnome-terminal", "x");
        let nx = w("nxplayer.bin", "Nxplayer.bin", "nxplayer.bin");
        assert_eq!(decide(&c, false, false, Some(&ed), 20), Decision::Type);
        assert_eq!(decide(&c, false, false, Some(&ed), 500), Decision::Paste);
        assert_eq!(decide(&c, true, false, Some(&ed), 20), Decision::ClipboardOnly(Why::Locked));
        assert_eq!(decide(&c, false, true, Some(&ed), 20), Decision::ClipboardOnly(Why::Wayland));
        assert_eq!(decide(&c, false, false, None, 20), Decision::ClipboardOnly(Why::NoWindow));
        assert_eq!(decide(&c, false, false, Some(&term), 20), Decision::ClipboardOnly(Why::Terminal));
        assert_eq!(decide(&c, false, false, Some(&nx), 20), Decision::ClipboardOnly(Why::RemoteDesktop));
        let allow = Config { allow_terminals: true, allow_remote_desktop: true, ..Config::default() };
        assert_eq!(decide(&allow, false, false, Some(&term), 20), Decision::Type);
        assert_eq!(decide(&allow, false, false, Some(&nx), 20), Decision::Type);
        let clip = Config { mode: "clipboard".into(), ..Config::default() };
        assert_eq!(decide(&clip, false, false, Some(&ed), 5), Decision::Paste);
    }

    #[test]
    fn jonction() {
        let s = Duration::from_secs(5);
        // Même fenêtre, aucune saisie depuis (inactif depuis aussi longtemps) : jonction.
        assert!(can_join(7, s, 7, Some(5_100)));
        assert!(can_join(7, s, 7, None));
        // L'utilisateur a cliqué il y a 1 s : pas de jonction.
        assert!(!can_join(7, s, 7, Some(1_000)));
        // Autre fenêtre, ou trop tard.
        assert!(!can_join(7, s, 8, Some(5_100)));
        assert!(!can_join(7, Duration::from_secs(200), 7, None));
    }
}

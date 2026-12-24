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
//!
//! Wayland (GNOME, seule session d'Ubuntu 25.10 et suivantes) : frappe par le portail
//! RemoteDesktop (`portal`, autorisation de GNOME donnée une fois), presse-papiers wl-copy. La
//! fenêtre active n'est pas lisible (aucune API Wayland pour cela) : garde-fous adaptés :
//! - terminal non détectable : sauf `allow_terminals`, retours à la ligne et tabulations sont
//!   remplacés par une espace partout (rien ne s'exécute tout seul) ; collage par Ctrl+V ;
//! - bureau à distance non détectable : pas de refus ;
//! - saisies de l'utilisateur : temps d'inactivité de Mutter ; s'il est illisible, on suppose une
//!   saisie récente (ni jonction ni « Sooaclean », plutôt qu'effacer au mauvais endroit).
//!
//! Jonction : le PC fixe envoie aussi la phrase précédée de l'espace de jonction ; elle n'est
//! utilisée que si la fenêtre active est la même qu'à la phrase précédente, depuis moins de 2 min,
//! et que l'utilisateur n'a rien tapé ni cliqué depuis (temps d'inactivité X11).

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use sooavoice_proto::erase::{plan, ContextBuffer, ErasePlan, EraseScope};
use sooavoice_proto::{Outcome, Request};

use crate::store::Config;
use crate::{keymap, portal, x11};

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
pub enum SessionKind {
    X11,
    Wayland,
    Unknown,
}

/// Type de session. WAYLAND_DISPLAY l'emporte : sous Wayland, DISPLAY existe aussi (XWayland), et
/// un XDG_SESSION_TYPE=x11 resté dans l'environnement de systemd --user d'une ancienne session
/// ferait taper xdotool dans le vide (XTEST n'atteint que les fenêtres XWayland).
pub fn session_kind() -> SessionKind {
    kind_from(
        std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()),
        &std::env::var("XDG_SESSION_TYPE").unwrap_or_default(),
        std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()),
    )
}

fn kind_from(wayland_display: bool, session_type: &str, display: bool) -> SessionKind {
    if wayland_display {
        return SessionKind::Wayland;
    }
    match session_type.to_ascii_lowercase().as_str() {
        "wayland" => SessionKind::Wayland,
        "x11" => SessionKind::X11,
        _ if display => SessionKind::X11,
        _ => SessionKind::Unknown,
    }
}

/// Pseudo-fenêtre « active » sous Wayland : illisible, toujours la même (les changements de
/// fenêtre se voient au temps d'inactivité : clic, Alt+Tab).
const WAYLAND_WIN: u32 = u32::MAX;

fn wayland_win() -> x11::ActiveWin {
    x11::ActiveWin { id: WAYLAND_WIN, instance: "(wayland)".into(), class: "(wayland)".into(), pid: None, comm: String::new() }
}

/// Fenêtre active (Wayland : pseudo-fenêtre ; session inconnue : aucune).
fn focus(kind: SessionKind) -> Option<x11::ActiveWin> {
    match kind {
        SessionKind::X11 => x11::active_window().ok(),
        SessionKind::Wayland => Some(wayland_win()),
        SessionKind::Unknown => None,
    }
}

/// Temps d'inactivité de l'utilisateur. Wayland : Mutter ; illisible : 0 (saisie supposée).
fn idle(kind: SessionKind) -> Option<u32> {
    match kind {
        SessionKind::Wayland => Some(portal::idle_ms().unwrap_or(0)),
        _ => x11::idle_ms(),
    }
}

pub fn session_summary() -> String {
    let kind = session_kind();
    let win = match kind {
        SessionKind::X11 => match x11::active_window() {
            Ok(w) => format!("fenêtre active « {} / {} » (processus {})", w.instance, w.class, if w.comm.is_empty() { "?" } else { &w.comm }),
            Err(e) => format!("fenêtre active illisible : {e}"),
        },
        SessionKind::Wayland => format!(
            "frappe par le portail : {} ; inactivité (Mutter) : {} ; fenêtre active non lisible sous Wayland",
            portal::summary(),
            portal::idle_ms().map_or_else(|| "illisible".to_string(), |ms| format!("{ms} ms"))
        ),
        SessionKind::Unknown => String::new(),
    };
    format!(
        "{:?}, DISPLAY={}, XDG_SESSION_TYPE={} ; {}",
        kind,
        std::env::var("DISPLAY").unwrap_or_else(|_| "(absent)".into()),
        std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "(absent)".into()),
        win
    )
}

/// Disposition du clavier vue par le relais (commande `etat`) : groupe XKB actif, et ce qui sera
/// tapé ou collé pour quelques caractères témoins.
pub fn keyboard_summary() -> String {
    match x11::active_group_keysyms() {
        Ok((syms, group)) => {
            let t = keymap::Typable::from_keysyms(syms);
            let probe = ["é", "è", "à", "ç", "ù", "’", "«", "€", "ô", "ê", "œ", "✓"];
            let (typed, pasted): (Vec<&str>, Vec<&str>) = probe.iter().partition(|c| t.first_missing(c).is_none());
            format!("groupe XKB actif {} ; tapés : {} ; collés : {}", group + 1, typed.join(" "), pasted.join(" "))
        }
        Err(e) => format!("disposition illisible ({e}) : toutes les phrases seront collées"),
    }
}

struct Last {
    win: u32,
    end: Instant,
}

/// Contexte du tampon d'effacement : fenêtre active et numéro de mise en route de l'écoute sur le
/// PC fixe. Les frappes et clics de l'utilisateur se voient au temps d'inactivité X11 (`fresh`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EraseCtx {
    win: u32,
    epoch: Option<u64>,
}

/// État partagé (un seul verrou : frappe et effacement ne s'entrelacent jamais).
#[derive(Default)]
struct State {
    /// Fin de la dernière frappe (ou du dernier effacement) réussie.
    last: Option<Last>,
    /// « Sooaclean » : texte exact tapé ou collé par le relais dans le contexte courant.
    typed: ContextBuffer<EraseCtx>,
}

pub struct Injector {
    cfg: Config,
    dry_run: bool,
    log_text: bool,
    state: Mutex<State>,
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
    NoWindow,
}

impl Why {
    fn label(self) -> &'static str {
        match self {
            Why::Locked => "écran verrouillé",
            Why::Terminal => "fenêtre active = terminal (allow_terminals = false)",
            Why::RemoteDesktop => "fenêtre active = bureau à distance (allow_remote_desktop = false)",
            Why::NoWindow => "aucune fenêtre n'a le focus (_NET_ACTIVE_WINDOW = 0) : cliquer dans la fenêtre où écrire",
        }
    }
}

/// Décision pour une phrase (fonction pure).
pub fn decide(cfg: &Config, locked: bool, win: Option<&x11::ActiveWin>, chars: usize) -> Decision {
    if locked {
        return Decision::ClipboardOnly(Why::Locked);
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

/// Aucune saisie de l'utilisateur (touche, clic) depuis `since_end` d'après le temps d'inactivité
/// X11 (`idle_ms` inconnu : on suppose qu'il n'y en a pas eu).
pub fn no_input_since(since_end: Duration, idle_ms: Option<u32>) -> bool {
    idle_ms.is_none_or(|i| i as u128 + IDLE_SLACK_MS >= since_end.as_millis())
}

/// Jonction possible : même fenêtre, moins de 2 min, aucune saisie de l'utilisateur depuis la fin
/// de la phrase précédente (`idle_ms` inconnu : on suppose qu'il n'y en a pas eu).
pub fn can_join(last_win: u32, since_end: Duration, now_win: u32, idle_ms: Option<u32>) -> bool {
    last_win == now_win && since_end <= JOIN_WINDOW && no_input_since(since_end, idle_ms)
}

/// Texte pour un terminal : retours à la ligne et tabulations remplacés par une espace. Aucune
/// touche Entrée n'est jamais envoyée à un terminal : un texte dicté ne s'exécute pas tout seul.
pub fn terminal_safe(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\n', '\r', '\t'], " ")
}

/// Délai minimal entre deux caractères pour xdotool : à 0 ms, des caractères se perdent ou
/// s'inversent dans certaines applications.
pub const MIN_TYPE_DELAY_MS: u32 = 8;
/// Retour arrière envoyés par commande xdotool (fenêtre et saisies vérifiées entre deux).
const BACKSPACE_BATCH: usize = 10;

impl Injector {
    pub fn new(cfg: Config, dry_run: bool, log_text: bool) -> Self {
        Self { cfg, dry_run, log_text, state: Mutex::new(State::default()) }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn handle(&self, req: &Request) -> (Outcome, String) {
        match req {
            Request::Text { text, joined, epoch, .. } => self.text(text, joined.as_deref(), *epoch),
            Request::Paste { .. } => self.paste_cmd(),
            Request::Key { key, .. } => self.key_cmd(key),
            Request::Ping { .. } => (Outcome::Simulated, String::new()),
            Request::Erase { words, epoch, .. } => self.erase(EraseScope::Words((*words).clamp(1, 50) as usize), *epoch),
            Request::EraseAll { epoch, .. } => self.erase(EraseScope::All, *epoch),
            Request::Son { .. } | Request::Transcrire { .. } => (Outcome::Refused, "ce relais ne transcrit pas".into()),
        }
    }

    fn text(&self, text: &str, joined: Option<&str>, epoch: Option<u64>) -> (Outcome, String) {
        let mut st = self.state();
        if self.dry_run {
            let join = st.last.as_ref().is_some_and(|l| l.end.elapsed() <= JOIN_WINDOW);
            let body = if join { joined.unwrap_or(text) } else { text };
            if self.log_text {
                crate::log!("ESSAI, aurait tapé : {body:?}");
            }
            if !join {
                st.typed.clear();
            }
            st.typed.record(EraseCtx { win: 0, epoch }, body);
            st.last = Some(Last { win: 0, end: Instant::now() });
            return (Outcome::Simulated, format!("{} caractères", body.chars().count()));
        }
        let kind = session_kind();
        let win = focus(kind);
        let decision = decide(&self.cfg, screen_locked(), win.as_ref(), text.chars().count());
        let terminal = win.as_ref().is_some_and(is_terminal);
        // Wayland : terminal non détectable ; sans `allow_terminals`, texte rendu inoffensif partout.
        let unsafe_unknown = kind == SessionKind::Wayland && !self.cfg.allow_terminals;
        if let Decision::ClipboardOnly(why) = decision {
            st.last = None;
            st.typed.clear();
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
        let idle = idle(kind);
        // Curseur resté là où le relais a écrit : même fenêtre, aucune frappe ni aucun clic depuis.
        let fresh = st.last.as_ref().is_some_and(|l| l.win == w.id && no_input_since(l.end.elapsed(), idle));
        let join = st.last.as_ref().is_some_and(|l| can_join(l.win, l.end.elapsed(), w.id, idle));
        let body = if join { joined.unwrap_or(text) } else { text };
        let body = if terminal || unsafe_unknown { terminal_safe(body) } else { body.to_string() };
        // Frappe seulement si chaque caractère est sur une touche du groupe actif ; sinon collage.
        let mut detail = String::new();
        let method = match decision {
            Decision::Type => match missing_char(&body) {
                None => Decision::Type,
                Some(why) => {
                    detail = format!("collé : {why}");
                    Decision::Paste
                }
            },
            d => d,
        };
        let r = match method {
            Decision::Paste => self.paste_text(&body, kind, terminal),
            _ => type_text(kind, &body, self.cfg.type_delay_ms),
        };
        match r {
            Ok(()) => {
                if !fresh {
                    st.typed.clear();
                }
                st.typed.record(EraseCtx { win: w.id, epoch }, &body);
                st.last = Some(Last { win: w.id, end: Instant::now() });
                (if method == Decision::Paste { Outcome::Pasted } else { Outcome::Typed }, detail)
            }
            Err(e) => {
                st.last = None;
                st.typed.clear();
                let ok = set_clipboard(text, kind).is_ok();
                self.notify(&format!("Phrase non tapée ({e}){}", if ok { " : copiée dans le presse-papiers." } else { "." }));
                (if ok { Outcome::Clipboard } else { Outcome::Refused }, e)
            }
        }
    }

    /// Colle `body` (Ctrl+V, Ctrl+Maj+V dans un terminal autorisé), puis remet l'ancien texte du
    /// presse-papiers s'il en avait un et si personne n'y a écrit entre-temps.
    ///
    /// Synergy partage le presse-papiers : la phrase y passe aussi côté Windows le temps du
    /// collage, puis l'ancien contenu y est remis (deux mises à jour du presse-papiers partagé).
    /// Un contenu qui n'est pas du texte (image, fichiers) n'est pas sauvegardé : il est remplacé.
    fn paste_text(&self, body: &str, kind: SessionKind, terminal: bool) -> Result<(), String> {
        let saved = get_clipboard(kind);
        set_clipboard(body, kind)?;
        // xclip rend la main avant d'être propriétaire de la sélection : petit délai.
        std::thread::sleep(Duration::from_millis(60));
        key(kind, if terminal { "ctrl+shift+v" } else { "ctrl+v" })?;
        // Pas de preuve de lecture sous X11 : délai réglable (`paste_restore_delay_ms`).
        std::thread::sleep(Duration::from_millis(self.cfg.paste_restore_delay_ms.clamp(100, 5_000) as u64));
        if let Some(old) = saved.filter(|o| o != body) {
            if get_clipboard(kind).as_deref() == Some(body) {
                let _ = set_clipboard(&old, kind);
            }
        }
        Ok(())
    }

    /// « Sooaclean » : efface par des Retour arrière ce que le relais a tapé dans le contexte
    /// courant (même fenêtre, aucune frappe ni aucun clic de l'utilisateur depuis, même écoute sur le
    /// PC fixe), jamais au-delà. Mêmes garde-fous que la frappe.
    fn erase(&self, scope: EraseScope, epoch: Option<u64>) -> (Outcome, String) {
        let mut st = self.state();
        let all_label = |p: &ErasePlan, done: usize| -> String {
            let mut s = if p.words <= 1 { format!("{} mot effacé", p.words) } else { format!("{} mots effacés", p.words) };
            if done < p.backspaces {
                s = format!("effacement interrompu après {done} Retour arrière sur {}", p.backspaces);
            } else if p.keep == 0 && matches!(scope, EraseScope::Words(_)) {
                s.push_str(" (tout ce que Sooavoice avait tapé ici)");
            }
            s
        };
        if self.dry_run {
            let ctx = EraseCtx { win: 0, epoch };
            let Some(text) = st.typed.text_in(&ctx).filter(|t| !t.is_empty()).map(str::to_owned) else {
                return (Outcome::Refused, "rien à effacer (essai)".into());
            };
            let p = plan(&text, scope);
            if self.log_text {
                crate::log!("ESSAI, aurait effacé {} caractères : {:?}", p.chars, &text[p.keep..]);
            }
            st.typed.truncate(p.keep, ctx);
            return (Outcome::Simulated, format!("{} ({} Retour arrière)", all_label(&p, p.backspaces), p.backspaces));
        }
        let kind = session_kind();
        let win = focus(kind);
        if let Decision::ClipboardOnly(why) = decide(&self.cfg, screen_locked(), win.as_ref(), 0) {
            return (Outcome::Refused, why.label().to_string());
        }
        let w = win.unwrap_or_default();
        let ctx = EraseCtx { win: w.id, epoch };
        let fresh = st.last.as_ref().is_some_and(|l| l.win == w.id && no_input_since(l.end.elapsed(), idle(kind)));
        let text = st.typed.text_in(&ctx).filter(|t| fresh && !t.is_empty()).map(str::to_owned);
        let Some(text) = text else {
            st.typed.clear();
            return (
                Outcome::Refused,
                "rien à effacer : rien tapé ici depuis votre dernière frappe, votre dernier clic ou le dernier changement de fenêtre".into(),
            );
        };
        let p = plan(&text, scope);
        let mut done = 0usize;
        let mut batch_end = st.last.as_ref().map_or_else(Instant::now, |l| l.end);
        let mut stop: Option<String> = None;
        while done < p.backspaces {
            // Entre deux paquets : même fenêtre, aucune saisie de l'utilisateur.
            let now = focus(kind).map(|a| a.id).unwrap_or(0);
            if now != w.id {
                stop = Some("la fenêtre active a changé".into());
                break;
            }
            if !no_input_since(batch_end.elapsed(), idle(kind)) {
                stop = Some("frappe ou clic pendant l'effacement".into());
                break;
            }
            let n = (p.backspaces - done).min(BACKSPACE_BATCH);
            if let Err(e) = backspaces(kind, n) {
                stop = Some(e);
                break;
            }
            done += n;
            batch_end = Instant::now();
        }
        if let Some(why) = stop {
            st.typed.clear();
            st.last = None;
            let msg = format!("{} : {why}", all_label(&p, done));
            if done > 0 {
                self.notify(&format!("« Sooaclean » : {msg}."));
            }
            return (Outcome::Refused, msg);
        }
        st.typed.truncate(p.keep, ctx);
        st.last = Some(Last { win: w.id, end: Instant::now() });
        (Outcome::Erased, all_label(&p, done))
    }

    /// « Sooa valide » : touche Entrée réelle au curseur (`xdotool key --clearmodifiers Return`,
    /// Wayland : portail), mêmes garde-fous que la frappe (écran verrouillé, pas de fenêtre, terminal
    /// sans `allow_terminals`, bureau à distance ; sous Wayland, seul le verrouillage est vérifiable :
    /// c'est une commande explicite, protégée par les pauses du PC fixe). Seule `Return` est acceptée. Ligne validée : le
    /// tampon d'effacement et la jonction repartent de zéro.
    fn key_cmd(&self, key_name: &str) -> (Outcome, String) {
        if key_name != sooavoice_proto::KEY_RETURN {
            return (Outcome::Refused, format!("touche non autorisée : {key_name}"));
        }
        {
            let mut st = self.state();
            st.last = None;
            st.typed.clear();
        }
        if self.dry_run {
            return (Outcome::Simulated, "Entrée".into());
        }
        let kind = session_kind();
        let win = focus(kind);
        match decide(&self.cfg, screen_locked(), win.as_ref(), 0) {
            Decision::ClipboardOnly(why) => {
                if why != Why::Locked {
                    self.notify(&format!("« Sooa valide » non exécuté : {}.", why.label()));
                }
                (Outcome::Refused, why.label().to_string())
            }
            _ => match key(kind, sooavoice_proto::KEY_RETURN) {
                Ok(()) => (Outcome::Typed, "Entrée".into()),
                Err(e) => (Outcome::Refused, e),
            },
        }
    }

    /// « Sooa colle » : Ctrl+V au curseur (Ctrl+Maj+V dans un terminal autorisé).
    fn paste_cmd(&self) -> (Outcome, String) {
        {
            let mut st = self.state();
            st.last = None;
            st.typed.clear();
        }
        if self.dry_run {
            return (Outcome::Simulated, "Ctrl+V".into());
        }
        let kind = session_kind();
        let win = focus(kind);
        match decide(&self.cfg, screen_locked(), win.as_ref(), 0) {
            Decision::ClipboardOnly(why) => {
                if why != Why::Locked {
                    self.notify(&format!("« Sooa colle » non exécuté : {}.", why.label()));
                }
                (Outcome::Refused, why.label().to_string())
            }
            _ => {
                let combo = if win.as_ref().is_some_and(is_terminal) { "ctrl+shift+v" } else { "ctrl+v" };
                match key(kind, combo) {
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

/// Caractère de `text` qui n'est pas sur une touche du groupe XKB actif (avec la raison), ou None
/// si tout peut être tapé sans remappage.
fn missing_char(text: &str) -> Option<String> {
    match x11::active_group_keysyms() {
        Ok((syms, group)) => keymap::Typable::from_keysyms(syms)
            .first_missing(text)
            .map(|c| format!("« {c} » (U+{:04X}) absent du groupe {} du clavier", c as u32, group + 1)),
        Err(e) => Some(format!("disposition du clavier illisible ({e})")),
    }
}

/// Frappe d'un texte dont chaque caractère est dans la disposition (`missing_char`). X11 : xdotool
/// (XTEST), qui n'a alors rien à remapper ; Wayland : portail RemoteDesktop, symboles exacts de la
/// disposition.
fn type_text(kind: SessionKind, text: &str, delay_ms: u32) -> Result<(), String> {
    let delay_ms = delay_ms.max(MIN_TYPE_DELAY_MS);
    if kind == SessionKind::Wayland {
        let (syms, _) = x11::active_group_keysyms()?;
        let ks = keymap::Typable::from_keysyms(syms)
            .keysyms(text)
            .map_err(|c| format!("« {c} » absent de la disposition"))?;
        return portal::send(&portal::taps(&ks), Duration::from_millis(delay_ms as u64));
    }
    let n = text.chars().count() as u64;
    let timeout = Duration::from_millis(3000 + n * (delay_ms as u64 + 8));
    run_with_timeout(
        Command::new("xdotool").args(["type", "--clearmodifiers", "--delay", &delay_ms.to_string(), "--"]).arg(text),
        None,
        timeout,
    )
}

fn key(kind: SessionKind, combo: &str) -> Result<(), String> {
    if kind == SessionKind::Wayland {
        let ev = portal::combo_events(combo).ok_or_else(|| format!("combinaison inconnue : {combo}"))?;
        return portal::send(&ev, Duration::ZERO);
    }
    run_with_timeout(Command::new("xdotool").args(["key", "--clearmodifiers", combo]), None, Duration::from_secs(3))
}

/// `n` Retour arrière en une commande xdotool (touche réelle BackSpace, modificateurs relâchés),
/// ou par le portail sous Wayland.
fn backspaces(kind: SessionKind, n: usize) -> Result<(), String> {
    if kind == SessionKind::Wayland {
        let ev = portal::taps(&vec![portal::XK_BACKSPACE; n]);
        return portal::send(&ev, Duration::from_millis(MIN_TYPE_DELAY_MS as u64));
    }
    let mut cmd = Command::new("xdotool");
    cmd.args(["key", "--clearmodifiers", "--delay", &MIN_TYPE_DELAY_MS.to_string()]);
    cmd.args(std::iter::repeat_n("BackSpace", n));
    run_with_timeout(&mut cmd, None, Duration::from_millis(3000 + n as u64 * 30))
}

/// Texte du presse-papiers (None : vide, pas du texte, ou illisible).
fn get_clipboard(kind: SessionKind) -> Option<String> {
    let mut cmd = match kind {
        SessionKind::Wayland => {
            let mut c = Command::new("wl-paste");
            c.arg("--no-newline");
            c
        }
        _ => {
            let mut c = Command::new("xclip");
            c.args(["-selection", "clipboard", "-o", "-t", "UTF8_STRING"]);
            c
        }
    };
    let out = run_capture(&mut cmd, Duration::from_millis(800)).ok()?;
    String::from_utf8(out).ok().filter(|s| !s.is_empty())
}

/// Lance `cmd` et renvoie sa sortie standard (délai borné).
fn run_capture(cmd: &mut Command, timeout: Duration) -> Result<Vec<u8>, String> {
    let name = format!("{:?}", cmd.get_program());
    let mut c = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{name} introuvable ({e})"))?;
    let mut out = c.stdout.take().ok_or("sortie absente")?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::Read::read_to_end(&mut out, &mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    loop {
        match c.try_wait() {
            Ok(Some(st)) if st.success() => return reader.join().map_err(|_| format!("{name} : lecture")),
            Ok(Some(st)) => return Err(format!("{name} : {st}")),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Ok(None) => {
                let _ = c.kill();
                return Err(format!("{name} : pas de fin après {} ms", timeout.as_millis()));
            }
            Err(e) => return Err(format!("{name} : {e}")),
        }
    }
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

    /// « Sooa valide » en mode essai : Entrée simulée, tampon d'effacement vidé ; autre touche refusée.
    #[test]
    fn touche_entree_en_essai() {
        let inj = Injector::new(Config::default(), true, false);
        let _ = inj.handle(&Request::Text { id: 1, text: "ls -la".into(), joined: None, epoch: Some(1) });
        assert_eq!(inj.handle(&Request::Key { id: 2, key: "Return".into() }), (Outcome::Simulated, "Entrée".into()));
        let (o, _) = inj.handle(&Request::Erase { id: 3, words: 5, epoch: Some(1) });
        assert_eq!(o, Outcome::Refused, "rien d'effaçable après une ligne validée");
        let (o, d) = inj.handle(&Request::Key { id: 4, key: "ctrl+alt+Delete".into() });
        assert_eq!(o, Outcome::Refused);
        assert!(d.contains("non autorisée"), "{d}");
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
        assert_eq!(decide(&c, false, Some(&ed), 20), Decision::Type);
        assert_eq!(decide(&c, false, Some(&ed), 500), Decision::Paste);
        assert_eq!(decide(&c, true, Some(&ed), 20), Decision::ClipboardOnly(Why::Locked));
        assert_eq!(decide(&c, false, None, 20), Decision::ClipboardOnly(Why::NoWindow));
        assert_eq!(decide(&c, false, Some(&term), 20), Decision::ClipboardOnly(Why::Terminal));
        assert_eq!(decide(&c, false, Some(&nx), 20), Decision::ClipboardOnly(Why::RemoteDesktop));
        // Wayland : pseudo-fenêtre, frappe (le portail fait le reste) ; verrouillage toujours vérifié.
        assert_eq!(decide(&c, false, Some(&wayland_win()), 20), Decision::Type);
        assert_eq!(decide(&c, true, Some(&wayland_win()), 20), Decision::ClipboardOnly(Why::Locked));
        let allow = Config { allow_terminals: true, allow_remote_desktop: true, ..Config::default() };
        assert_eq!(decide(&allow, false, Some(&term), 20), Decision::Type);
        assert_eq!(decide(&allow, false, Some(&nx), 20), Decision::Type);
        let clip = Config { mode: "clipboard".into(), ..Config::default() };
        assert_eq!(decide(&clip, false, Some(&ed), 5), Decision::Paste);
    }

    /// Ubuntu 26.04 : session Wayland même si un XDG_SESSION_TYPE=x11 périmé traîne dans
    /// l'environnement de systemd --user (DISPLAY existe aussi : XWayland).
    #[test]
    fn type_de_session() {
        assert_eq!(kind_from(true, "x11", true), SessionKind::Wayland);
        assert_eq!(kind_from(false, "wayland", true), SessionKind::Wayland);
        assert_eq!(kind_from(false, "x11", true), SessionKind::X11);
        assert_eq!(kind_from(false, "", true), SessionKind::X11);
        assert_eq!(kind_from(false, "", false), SessionKind::Unknown);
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

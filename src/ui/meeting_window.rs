//! Fenêtre latérale du mode réunion : transcription en direct (heure, intervenant, texte),
//! boutons Pause / Reprendre, Arrêter, Titre…, Toujours au-dessus ; puis avancement de la passe
//! finale et accès au dossier.
//!
//! Ne prend JAMAIS le focus : `WS_EX_NOACTIVATE`, `WM_MOUSEACTIVATE` → `MA_NOACTIVATE`, affichage
//! par `SW_SHOWNOACTIVATE`, et aucun contrôle enfant (tout est dessiné, boutons compris). La
//! molette fait défiler la fenêtre survolée (réglage Windows par défaut). Redimensionnable ;
//! fermer pendant la réunion la réduit (la réunion continue).

use crate::types::{AppEvent, EventSink};
use crate::ui::paint::{self, ButtonStyle, LEFT_WRAP, LINE};
use crate::ui::theme::{self, FontKind, Rgb, brand, size, space};
use anyhow::{Result, bail};
use std::cell::RefCell;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{DT_RIGHT, DT_SINGLELINE, DT_VCENTER, InvalidateRect, ScreenToClient};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::SetScrollInfo;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS: PCWSTR = w!("SooavoiceMeeting");
const TIMER_CLOCK: usize = 1;
const HEADER_H: i32 = 64;
const TOOLBAR_H: i32 = 48;
/// Ligne « Interlocuteurs distants » sous la barre d'actions (pendant la réunion).
const REMOTE_H: i32 = 40;
/// Choix proposés (0 = automatique).
const REMOTE_CHOICES: [u8; 6] = [0, 1, 2, 3, 4, 5];
/// Deux phrases du même intervenant à moins de 20 s : même paragraphe.
const SAME_TURN_S: i64 = 20;

/// Intervenant affiché : 0 = moi, 1… = autres.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveSpeaker {
    pub index: usize,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq)]
enum Line {
    Entry { at: chrono::DateTime<chrono::Local>, speaker: LiveSpeaker, text: String },
    Pause { from: String, to: Option<String> },
    Notice(String),
}

/// Étape de la réunion vue par la fenêtre.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Recording,
    Paused,
    /// Passe finale en cours (texte d'avancement).
    Finalizing(String),
    /// Écran de nommage ouvert.
    Naming,
    /// Transcription enregistrée dans ce dossier.
    Done(std::path::PathBuf),
    Failed(String),
}

/// Actions de la fenêtre, envoyées à l'App.
#[derive(Debug, Clone, PartialEq)]
pub enum MeetingUiAction {
    Pause,
    Resume,
    Stop,
    EditTitle,
    TogglePin,
    OpenFolder,
    /// Fenêtre fermée après la réunion.
    Closed,
    /// Position et taille (pixels écran) à retenir.
    Placed(i32, i32, i32, i32),
    /// Nombre d'interlocuteurs distants annoncé (None = automatique).
    Remote(Option<usize>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Btn {
    Pause,
    Resume,
    Stop,
    Title,
    Pin,
    Open,
    Close,
    /// Interlocuteurs distants (0 = automatique).
    Remote(u8),
}

struct State {
    sink: EventSink,
    title: String,
    phase: Phase,
    pinned: bool,
    started: std::time::Instant,
    paused_total: std::time::Duration,
    paused_since: Option<std::time::Instant>,
    lines: Vec<Line>,
    scroll: i32,
    content_h: i32,
    follow: bool,
    hot: Option<Btn>,
    buttons: Vec<(Btn, RECT)>,
    /// Interlocuteurs distants annoncés (None = automatique).
    remote: Option<usize>,
}

impl State {
    /// Hauteur (px logiques) de tout ce qui est au-dessus de la transcription.
    fn top_h(&self) -> i32 {
        HEADER_H + TOOLBAR_H + if matches!(self.phase, Phase::Recording | Phase::Paused) { REMOTE_H } else { 0 }
    }
}

pub struct MeetingWindow {
    hwnd: HWND,
    state: *const RefCell<State>,
}

impl MeetingWindow {
    /// Crée et affiche la fenêtre SANS l'activer. `place` = (x, y, l, h) écran ; None = bord droit.
    pub fn create(title: &str, place: Option<(i32, i32, i32, i32)>, pinned: bool, sink: EventSink) -> Result<Self> {
        theme::load_fonts();
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wndproc),
                hInstance: hinst.into(),
                lpszClassName: CLASS,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hIcon: paint::exe_hicon(paint::icon_sizes().0).unwrap_or_default(),
                hIconSm: paint::exe_hicon(paint::icon_sizes().1).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let (x, y, wdt, hgt) = place.filter(|p| on_screen(*p)).unwrap_or_else(default_place);
            let x = paint::place_x(x);
            let state = Box::into_raw(Box::new(RefCell::new(State {
                sink,
                title: title.to_string(),
                phase: Phase::Recording,
                pinned,
                started: std::time::Instant::now(),
                paused_total: Default::default(),
                paused_since: None,
                lines: Vec::new(),
                scroll: 0,
                content_h: 0,
                follow: true,
                hot: None,
                buttons: Vec::new(),
                remote: None,
            })));
            let ex = WS_EX_NOACTIVATE | WS_EX_APPWINDOW | if pinned { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) };
            let hwnd = match CreateWindowExW(
                ex,
                CLASS,
                &windows::core::HSTRING::from(window_caption(title)),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_VSCROLL,
                x,
                y,
                wdt,
                hgt,
                None,
                None,
                Some(hinst.into()),
                Some(state as *const core::ffi::c_void),
            ) {
                Ok(h) if !h.is_invalid() => h,
                _ => {
                    drop(Box::from_raw(state));
                    bail!("fenêtre réunion non créée");
                }
            };
            paint::style_caption(hwnd, theme::current().dark);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetTimer(Some(hwnd), TIMER_CLOCK, 1000, None);
            Ok(Self { hwnd, state })
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        // SAFETY : l'état vit tant que la fenêtre existe (libéré par WM_NCDESTROY, après Drop).
        let r = f(&mut unsafe { &*self.state }.borrow_mut());
        self.redraw();
        r
    }

    fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub fn set_title(&self, t: &str) {
        self.with(|s| s.title = t.to_string());
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &windows::core::HSTRING::from(window_caption(t)));
        }
    }

    pub fn set_phase(&self, p: Phase) {
        let now = std::time::Instant::now();
        self.with(|s| {
            match (&s.phase, &p) {
                (Phase::Recording, Phase::Paused) => s.paused_since = Some(now),
                (Phase::Paused, Phase::Recording) => {
                    if let Some(t) = s.paused_since.take() {
                        s.paused_total += now - t;
                    }
                }
                _ => {}
            }
            if !matches!(p, Phase::Recording | Phase::Paused) && s.paused_since.is_none() {
                // Fin : le chronomètre s'arrête.
                s.paused_since = Some(now);
            }
            s.phase = p;
        });
    }

    /// Nombre d'interlocuteurs distants affiché (None = automatique).
    pub fn set_remote(&self, n: Option<usize>) {
        self.with(|s| s.remote = n);
    }

    pub fn set_pinned(&self, on: bool) {
        self.with(|s| s.pinned = on);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(if on { HWND_TOPMOST } else { HWND_NOTOPMOST }),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    /// Phrase en direct (regroupée avec la précédente si même intervenant, peu après).
    pub fn push_entry(&self, at: chrono::DateTime<chrono::Local>, speaker: LiveSpeaker, text: &str) {
        self.with(|s| {
            if let Some(Line::Entry { at: a, speaker: sp, text: t }) = s.lines.last_mut()
                && *sp == speaker
                && (at - *a).num_seconds() < SAME_TURN_S
            {
                t.push(' ');
                t.push_str(text);
                *a = at;
                return;
            }
            s.lines.push(Line::Entry { at, speaker, text: text.to_string() });
        });
    }

    /// Intervenant renommé (voix reconnue en cours de route) : met à jour les lignes affichées.
    pub fn relabel(&self, index: usize, label: &str) {
        self.with(|s| {
            for l in s.lines.iter_mut() {
                if let Line::Entry { speaker, .. } = l
                    && speaker.index == index
                {
                    speaker.label = label.to_string();
                }
            }
        });
    }

    pub fn push_pause_start(&self, from: &str) {
        self.with(|s| s.lines.push(Line::Pause { from: from.into(), to: None }));
    }

    pub fn push_pause_end(&self, to: &str) {
        self.with(|s| {
            if let Some(Line::Pause { to: t, .. }) = s.lines.iter_mut().rev().find(|l| matches!(l, Line::Pause { to: None, .. })) {
                *t = Some(to.into());
            }
        });
    }

    pub fn push_notice(&self, text: &str) {
        self.with(|s| s.lines.push(Line::Notice(text.into())));
    }

    /// Position et taille actuelles (écran).
    pub fn placement(&self) -> (i32, i32, i32, i32) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        (r.left, r.top, r.right - r.left, r.bottom - r.top)
    }

    /// Ramène la fenêtre (réduite) sans l'activer.
    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }
}

impl Drop for MeetingWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CLOCK);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn window_caption(title: &str) -> String {
    format!("Réunion — {}", if title.trim().is_empty() { "sans titre" } else { title.trim() })
}

fn on_screen(p: (i32, i32, i32, i32)) -> bool {
    let (x, y, w, h) = p;
    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    w >= 200 && h >= 200 && x + 80 > vx && y + 20 > vy && x + 80 < vx + vw && y + 20 < vy + vh
}

/// Bord droit de la zone de travail, 400 px logiques de large, toute la hauteur.
fn default_place() -> (i32, i32, i32, i32) {
    let mut work = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() };
    let w = theme::px(400, dpi);
    (work.right - w, work.top, w, work.bottom - work.top)
}

fn clock(d: std::time::Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

/// Couleurs de l'étiquette et de la pastille d'un intervenant.
fn speaker_colors(index: usize, p: &theme::Palette) -> (Rgb, Rgb) {
    if index == 0 {
        (theme::self_label_color(p), theme::SELF_CHIP)
    } else {
        let c = theme::speaker_color(index, p);
        (c, c)
    }
}

// ======================================================================= dessin

fn paint(hwnd: HWND, s: &mut State, target: Option<windows::Win32::Graphics::Gdi::HDC>) {
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let pal = *theme::current();
    let draw = |c: &paint::Canvas, rc: RECT| {
        let p = |v| c.px(v);
        s.buttons.clear();
        // --- en-tête nuit
        let head = RECT { left: 0, top: 0, right: rc.right, bottom: p(HEADER_H) };
        c.night_header(head);
        c.wordmark(p(space::S4), p(14), 16);
        let elapsed = {
            let end = s.paused_since.unwrap_or_else(std::time::Instant::now);
            end.saturating_duration_since(s.started).saturating_sub(s.paused_total)
        };
        let (status, scol) = match &s.phase {
            Phase::Recording => (format!("● REC {}", clock(elapsed)), brand::ON_NIGHT_ACCENT),
            Phase::Paused => (format!("PAUSE {}", clock(elapsed)), brand::ON_NIGHT_2),
            Phase::Finalizing(_) => ("FINALISATION".to_string(), brand::ON_NIGHT_ACCENT),
            Phase::Naming => ("NOMMAGE".to_string(), brand::ON_NIGHT_ACCENT),
            Phase::Done(_) => (format!("TERMINÉE {}", clock(elapsed)), brand::ON_NIGHT_2),
            Phase::Failed(_) => ("ERREUR".to_string(), brand::ON_NIGHT_ACCENT),
        };
        let sr = RECT { left: rc.right / 2, top: p(10), right: rc.right - p(space::S4), bottom: p(30) };
        c.text(&status, sr, FontKind::Mono, size::LABEL, scol, DT_RIGHT | DT_SINGLELINE | DT_VCENTER);
        let tr = RECT { left: p(space::S4), top: p(34), right: rc.right - p(space::S4), bottom: p(HEADER_H - 8) };
        c.text(if s.title.trim().is_empty() { "Réunion" } else { &s.title }, tr, FontKind::Strong, size::TITLE, brand::ON_NIGHT, LINE);

        // --- barre d'actions
        let bar = RECT { left: 0, top: head.bottom, right: rc.right, bottom: head.bottom + p(TOOLBAR_H) };
        c.fill(bar, pal.bg_subtle);
        c.fill(RECT { left: 0, top: bar.bottom - p(1), right: rc.right, bottom: bar.bottom }, pal.line);
        let buttons: Vec<(Btn, &str, ButtonStyle)> = match &s.phase {
            Phase::Recording => vec![(Btn::Pause, "Pause", ButtonStyle::Secondary), (Btn::Stop, "Arrêter", ButtonStyle::Primary), (Btn::Title, "Titre…", ButtonStyle::Quiet)],
            Phase::Paused => vec![(Btn::Resume, "Reprendre", ButtonStyle::Secondary), (Btn::Stop, "Arrêter", ButtonStyle::Primary), (Btn::Title, "Titre…", ButtonStyle::Quiet)],
            Phase::Finalizing(_) | Phase::Naming => vec![],
            Phase::Done(_) => vec![(Btn::Open, "Ouvrir le dossier", ButtonStyle::Primary), (Btn::Close, "Fermer", ButtonStyle::Secondary)],
            Phase::Failed(_) => vec![(Btn::Close, "Fermer", ButtonStyle::Secondary)],
        };
        let mut x = p(space::S3);
        let bh = p(32);
        let by = bar.top + (p(TOOLBAR_H) - bh) / 2;
        for (b, label, style) in buttons {
            let w = c.text_width(label, FontKind::Strong, size::SMALL) + p(space::S5);
            let r = RECT { left: x, top: by, right: x + w, bottom: by + bh };
            c.button(r, label, style, s.hot == Some(b));
            s.buttons.push((b, r));
            x = r.right + p(space::S2);
        }
        // « Toujours au-dessus » à droite
        let pin_label = if s.pinned { "Au-dessus ✓" } else { "Au-dessus" };
        let w = c.text_width(pin_label, FontKind::Strong, size::SMALL) + p(space::S4);
        let r = RECT { left: rc.right - p(space::S3) - w, top: by, right: rc.right - p(space::S3), bottom: by + bh };
        if r.left > x {
            c.button(r, pin_label, ButtonStyle::Quiet, s.hot == Some(Btn::Pin));
            s.buttons.push((Btn::Pin, r));
        }

        // --- interlocuteurs distants (pendant la réunion) : utile à la passe finale
        let mut top = bar.bottom;
        if matches!(s.phase, Phase::Recording | Phase::Paused) {
            let row = RECT { left: 0, top: bar.bottom, right: rc.right, bottom: bar.bottom + p(REMOTE_H) };
            c.fill(row, pal.bg_subtle);
            c.fill(RECT { left: 0, top: row.bottom - p(1), right: rc.right, bottom: row.bottom }, pal.line);
            let label = "Interlocuteurs distants";
            let lw = c.text_width(label, FontKind::Text, size::SMALL);
            let lr = RECT { left: p(space::S3), top: row.top, right: p(space::S3) + lw, bottom: row.bottom - p(4) };
            c.text(label, lr, FontKind::Text, size::SMALL, pal.text_2, DT_SINGLELINE | DT_VCENTER);
            let mut x = lr.right + p(space::S2);
            let bh = p(26);
            let by = row.top + (p(REMOTE_H) - p(4) - bh) / 2;
            for n in REMOTE_CHOICES {
                let text = if n == 0 { "auto".to_string() } else { n.to_string() };
                let w = c.text_width(&text, FontKind::Strong, size::SMALL) + p(space::S4);
                let r = RECT { left: x, top: by, right: x + w, bottom: by + bh };
                if r.right > rc.right - p(space::S2) {
                    break;
                }
                let on = s.remote.unwrap_or(0) == n as usize;
                let style = if on { ButtonStyle::Primary } else { ButtonStyle::Quiet };
                c.button(r, &text, style, s.hot == Some(Btn::Remote(n)));
                s.buttons.push((Btn::Remote(n), r));
                x = r.right + p(space::S1);
            }
            top = row.bottom;
        }

        // --- zone de transcription
        let area = RECT { left: 0, top, right: rc.right, bottom: rc.bottom };
        let inner_w = rc.right - p(space::S4) * 2;
        let mut y = top + p(space::S4) - s.scroll;
        // Le texte défile sous l'en-tête et la barre d'actions, jamais par-dessus.
        c.clipped(area, || {
            let banner = match &s.phase {
                Phase::Finalizing(t) => Some((format!("Transcription finale : {t}"), pal.accent_text, pal.accent_soft)),
                Phase::Naming => Some(("Transcription finale prête : nommez les intervenants dans la fenêtre ouverte.".to_string(), pal.accent_text, pal.accent_soft)),
                Phase::Done(d) => Some((format!("Transcription enregistrée dans {}", d.display()), pal.ok, pal.ok_bg)),
                Phase::Failed(e) => Some((format!("Échec de la transcription finale : {e}"), pal.danger, pal.bg_subtle)),
                _ => None,
            };
            if let Some((t, fg, bg)) = banner {
                let h = c.measure(&t, inner_w - p(space::S4) * 2, FontKind::Text, size::SMALL) + p(space::S3) * 2;
                let r = RECT { left: p(space::S4), top: y, right: rc.right - p(space::S4), bottom: y + h };
                c.round_rect(r, theme::radius::SM, Some(bg), Some(bg));
                let tr = RECT { left: r.left + p(space::S4), top: r.top + p(space::S3), right: r.right - p(space::S4), bottom: r.bottom };
                c.text(&t, tr, FontKind::Text, size::SMALL, fg, LEFT_WRAP);
                y += h + p(space::S4);
            }
            if s.lines.is_empty() && matches!(s.phase, Phase::Recording | Phase::Paused) {
                let r = RECT { left: p(space::S4), top: y, right: rc.right - p(space::S4), bottom: y + p(80) };
                c.text(
                    "La transcription apparaîtra ici dès les premières phrases. Votre micro = « Moi » ; le son de l'ordinateur = les autres participants.",
                    r,
                    FontKind::Text,
                    size::SMALL,
                    pal.text_3,
                    LEFT_WRAP,
                );
            }
            for l in &s.lines {
                match l {
                    Line::Entry { at, speaker, text } => {
                        let (lc, chip) = speaker_colors(speaker.index, &pal);
                        // ligne 1 : heure · pastille · nom
                        let hr = RECT { left: p(space::S4), top: y, right: rc.right - p(space::S4), bottom: y + p(20) };
                        let tw = c.text_width("00:00", FontKind::Mono, size::LABEL);
                        c.text(&at.format("%H:%M").to_string(), hr, FontKind::Mono, size::LABEL, pal.text_3, LINE);
                        let cx = hr.left + tw + p(space::S2);
                        let d = p(8);
                        let cy = y + (p(20) - d) / 2;
                        c.dot(RECT { left: cx, top: cy, right: cx + d, bottom: cy + d }, chip);
                        let nr = RECT { left: cx + d + p(space::S2), top: y, right: hr.right, bottom: hr.bottom };
                        c.text(&speaker.label, nr, FontKind::Strong, size::SMALL, lc, LINE);
                        y += p(22);
                        let h = c.measure(text, inner_w, FontKind::Text, size::BODY);
                        let br = RECT { left: p(space::S4), top: y, right: rc.right - p(space::S4), bottom: y + h };
                        if br.bottom >= area.top && br.top <= area.bottom {
                            c.text(text, br, FontKind::Text, size::BODY, pal.text, LEFT_WRAP);
                        }
                        y += h + p(space::S4);
                    }
                    Line::Pause { from, to } => {
                        let t = match to {
                            Some(to) => format!("[pause {from}–{to}]"),
                            None => format!("[pause depuis {from}]"),
                        };
                        let r = RECT { left: p(space::S4), top: y, right: rc.right - p(space::S4), bottom: y + p(20) };
                        let mid = y + p(10);
                        c.fill(RECT { left: r.left, top: mid, right: r.right, bottom: mid + p(1) }, pal.line);
                        let tw = c.text_width(&t, FontKind::Mono, size::LABEL) + p(space::S3) * 2;
                        let cx = (r.left + r.right - tw) / 2;
                        c.fill(RECT { left: cx, top: y, right: cx + tw, bottom: y + p(20) }, pal.bg);
                        c.text(&t, RECT { left: cx, top: y, right: cx + tw, bottom: y + p(20) }, FontKind::Mono, size::LABEL, pal.text_3, windows::Win32::Graphics::Gdi::DT_CENTER | DT_SINGLELINE | DT_VCENTER);
                        y += p(20) + p(space::S4);
                    }
                    Line::Notice(t) => {
                        let h = c.measure(t, inner_w - p(space::S3) * 2, FontKind::Text, size::SMALL) + p(space::S2) * 2;
                        let r = RECT { left: p(space::S4), top: y, right: rc.right - p(space::S4), bottom: y + h };
                        c.round_rect(r, theme::radius::SM, Some(pal.bg_subtle), Some(pal.line));
                        let tr = RECT { left: r.left + p(space::S3), top: r.top + p(space::S2), right: r.right - p(space::S3), bottom: r.bottom };
                        c.text(t, tr, FontKind::Text, size::SMALL, pal.text_2, LEFT_WRAP);
                        y += h + p(space::S4);
                    }
                }
            }
        });
        s.content_h = y + s.scroll - top;
    };
    match target {
        Some(hdc) => paint::render_to(hwnd, hdc, dpi, pal, draw),
        None => paint::paint_buffered(hwnd, dpi, pal, draw),
    }
}

/// Repeint en deux temps si le contenu a changé de hauteur (barre de défilement, suivi du bas).
fn update_scroll(hwnd: HWND, s: &mut State) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let view = (rc.bottom - theme::px(s.top_h(), dpi)).max(1);
    let max = (s.content_h - view).max(0);
    if s.follow {
        s.scroll = max;
    }
    s.scroll = s.scroll.clamp(0, max);
    let si = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
        nMin: 0,
        nMax: s.content_h.max(0),
        nPage: view as u32,
        nPos: s.scroll,
        nTrackPos: 0,
    };
    unsafe {
        SetScrollInfo(hwnd, SB_VERT, &si, true);
    }
}

fn scroll_by(hwnd: HWND, s: &mut State, dy: i32) {
    s.scroll = (s.scroll + dy).max(0);
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let view = (rc.bottom - theme::px(s.top_h(), dpi)).max(1);
    let max = (s.content_h - view).max(0);
    s.scroll = s.scroll.min(max);
    s.follow = s.scroll >= max;
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

// ======================================================================= procédure

fn state_of(hwnd: HWND) -> Option<&'static RefCell<State>> {
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<State>;
    // SAFETY : posé à WM_NCCREATE, libéré à WM_NCDESTROY.
    (!p.is_null()).then(|| unsafe { &*p })
}

fn button_at(s: &State, x: i32, y: i32) -> Option<Btn> {
    s.buttons.iter().find(|(_, r)| paint::hit(r, x, y)).map(|(b, _)| *b)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let Some(cell) = state_of(hwnd) else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let Ok(mut s) = cell.try_borrow_mut() else {
                    return DefWindowProcW(hwnd, msg, wp, lp);
                };
                paint(hwnd, &mut s, None);
                let before = s.scroll;
                update_scroll(hwnd, &mut s);
                if s.scroll != before {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_PRINTCLIENT => {
                if let Ok(mut s) = cell.try_borrow_mut() {
                    paint(hwnd, &mut s, Some(windows::Win32::Graphics::Gdi::HDC(wp.0 as *mut core::ffi::c_void)));
                }
                LRESULT(0)
            }
            WM_TIMER => {
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                rc.bottom = theme::px(HEADER_H, GetDpiForWindow(hwnd).max(96));
                let _ = InvalidateRect(Some(hwnd), Some(&rc), false);
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                if let Ok(mut s) = cell.try_borrow_mut() {
                    let step = theme::px(48, GetDpiForWindow(hwnd).max(96));
                    scroll_by(hwnd, &mut s, -delta * step / 120);
                }
                LRESULT(0)
            }
            WM_VSCROLL => {
                if let Ok(mut s) = cell.try_borrow_mut() {
                    let code = (wp.0 & 0xFFFF) as i32;
                    let dpi = GetDpiForWindow(hwnd).max(96);
                    let mut si = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_ALL, ..Default::default() };
                    let _ = GetScrollInfo(hwnd, SB_VERT, &mut si);
                    let dy = match SCROLLBAR_COMMAND(code) {
                        SB_LINEUP => -theme::px(32, dpi),
                        SB_LINEDOWN => theme::px(32, dpi),
                        SB_PAGEUP => -(si.nPage as i32),
                        SB_PAGEDOWN => si.nPage as i32,
                        SB_THUMBTRACK | SB_THUMBPOSITION => si.nTrackPos - s.scroll,
                        SB_TOP => -s.scroll,
                        SB_BOTTOM => s.content_h,
                        _ => 0,
                    };
                    scroll_by(hwnd, &mut s, dy);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                if let Ok(mut s) = cell.try_borrow_mut() {
                    let h = button_at(&s, x, y);
                    if h != s.hot {
                        s.hot = h;
                        let _ = InvalidateRect(Some(hwnd), None, false);
                        let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                        let _ = TrackMouseEvent(&mut tme);
                    }
                }
                LRESULT(0)
            }
            0x02A3 /* WM_MOUSELEAVE */ => {
                if let Ok(mut s) = cell.try_borrow_mut()
                    && s.hot.take().is_some()
                {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let mut pt = Default::default();
                let _ = GetCursorPos(&mut pt);
                let _ = ScreenToClient(hwnd, &mut pt);
                let over = cell.try_borrow().ok().and_then(|s| button_at(&s, pt.x, pt.y)).is_some();
                if over && (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                    SetCursor(LoadCursorW(None, IDC_HAND).ok());
                    return LRESULT(1);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_LBUTTONUP => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                let (b, sink) = match cell.try_borrow() {
                    Ok(s) => (button_at(&s, x, y), s.sink.clone()),
                    Err(_) => return LRESULT(0),
                };
                let act = match b {
                    Some(Btn::Pause) => Some(MeetingUiAction::Pause),
                    Some(Btn::Resume) => Some(MeetingUiAction::Resume),
                    Some(Btn::Stop) => Some(MeetingUiAction::Stop),
                    Some(Btn::Title) => Some(MeetingUiAction::EditTitle),
                    Some(Btn::Pin) => Some(MeetingUiAction::TogglePin),
                    Some(Btn::Open) => Some(MeetingUiAction::OpenFolder),
                    Some(Btn::Remote(n)) => Some(MeetingUiAction::Remote((n > 0).then_some(n as usize))),
                    Some(Btn::Close) => {
                        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                        None
                    }
                    None => None,
                };
                if let Some(a) = act {
                    sink.send(AppEvent::MeetingUi(a));
                }
                LRESULT(0)
            }
            WM_EXITSIZEMOVE => {
                let mut r = RECT::default();
                let _ = GetWindowRect(hwnd, &mut r);
                if let Ok(s) = cell.try_borrow() {
                    s.sink.send(AppEvent::MeetingUi(MeetingUiAction::Placed(r.left, r.top, r.right - r.left, r.bottom - r.top)));
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lp.0 as *mut MINMAXINFO);
                let dpi = GetDpiForWindow(hwnd).max(96);
                mmi.ptMinTrackSize.x = theme::px(300, dpi);
                mmi.ptMinTrackSize.y = theme::px(260, dpi);
                LRESULT(0)
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED => {
                paint::style_caption(hwnd, theme::current().dark);
                let _ = InvalidateRect(Some(hwnd), None, false);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                LRESULT(0)
            }
            WM_CLOSE => {
                let (live, sink) = match cell.try_borrow() {
                    Ok(s) => (matches!(s.phase, Phase::Recording | Phase::Paused | Phase::Finalizing(_) | Phase::Naming), s.sink.clone()),
                    Err(_) => return LRESULT(0),
                };
                if live {
                    // Réunion en cours : on réduit, on ne l'arrête pas.
                    let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
                } else {
                    sink.send(AppEvent::MeetingUi(MeetingUiAction::Closed));
                }
                LRESULT(0)
            }
            WM_NCDESTROY => {
                let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RefCell<State>;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                if !p.is_null() {
                    drop(Box::from_raw(p));
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Pompe les messages ~`ms` millisecondes (peinture des fenêtres d'aperçu).
    pub(crate) fn pump(ms: u64) {
        let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        let mut msg = MSG::default();
        while std::time::Instant::now() < end {
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }

    pub(crate) fn apercu_dir() -> std::path::PathBuf {
        let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("apercus");
        let _ = std::fs::create_dir_all(&d);
        d
    }

    /// Aperçu de la fenêtre réunion (clair et sombre), capturé hors écran en PNG dans
    /// target\apercus. Fenêtre sans activation, < 1 s, hors de l'écran.
    /// scripts\test-interactive.ps1 -Filter apercu -IncludeIgnored
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn apercu_fenetre_reunion() {
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        for dark in [false, true] {
            theme::force_dark(Some(dark));
            let (tx, _rx) = crossbeam_channel::unbounded();
            let w = MeetingWindow::create("Point hebdo produit", Some((0, 0, 420, 760)), true, EventSink::detached(tx)).unwrap();
            let t = |h: u32, m: u32| chrono::Local::now().date_naive().and_hms_opt(h, m, 0).unwrap().and_local_timezone(chrono::Local).unwrap();
            w.push_entry(t(14, 3), LiveSpeaker { index: 0, label: "Moi".into() }, "Bonjour à tous, merci d'être là. On fait le point sur la refonte du site.");
            w.push_entry(t(14, 3), LiveSpeaker { index: 1, label: "Intervenant 1".into() }, "Bonjour. Les maquettes de la page d'accueil sont terminées depuis jeudi.");
            w.push_entry(t(14, 4), LiveSpeaker { index: 2, label: "Marc".into() }, "Pour le développement, on a pris un peu de retard sur le formulaire de contact.");
            w.set_remote(Some(1));
            w.push_pause_start("14:05");
            w.push_pause_end("14:12");
            w.push_notice("La sortie audio par défaut a changé : Casque (USB). La capture du son de l'ordinateur suit la nouvelle sortie.");
            w.push_entry(t(14, 12), LiveSpeaker { index: 3, label: "Intervenant 3".into() }, "J'ai relu les textes de la section services, il reste deux paragraphes à valider.");
            pump(400);
            let hwnd = w.hwnd;
            paint::capture_png(hwnd, &apercu_dir().join(format!("reunion-{}.png", if dark { "sombre" } else { "clair" }))).unwrap();
            w.set_phase(Phase::Finalizing("transcription 12/38…".into()));
            pump(250);
            paint::capture_png(hwnd, &apercu_dir().join(format!("reunion-fin-{}.png", if dark { "sombre" } else { "clair" }))).unwrap();
            drop(w);
            pump(50);
        }
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
    }

    /// Longue réunion, défilée à plusieurs hauteurs : l'en-tête et la barre d'actions ne changent pas
    /// d'un pixel.
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn le_texte_defile_sous_l_en_tete() {
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        let (tx, _rx) = crossbeam_channel::unbounded();
        let w = MeetingWindow::create("Point hebdo", Some((0, 0, 420, 500)), true, EventSink::detached(tx)).unwrap();
        let phrase = "Une phrase assez longue pour occuper plusieurs lignes dans la fenêtre de la réunion. ".repeat(6);
        for i in 0..12 {
            w.push_entry(chrono::Local::now(), LiveSpeaker { index: i % 3, label: format!("Intervenant {i}") }, &phrase);
            w.push_pause_start("14:05");
            w.push_notice(&phrase);
        }
        // Phase au texte fixe : pas de chronomètre qui change entre deux captures.
        w.set_phase(Phase::Finalizing("transcription".into()));
        pump(200);
        // Haut de la fenêtre (cadre, en-tête, barre d'actions), sans la barre de défilement.
        let haut = || {
            let (l, h, rgb) = paint::capture_rgb(w.hwnd);
            let mut c = windows::Win32::Foundation::POINT::default();
            let mut r = RECT::default();
            let dpi = unsafe {
                let _ = windows::Win32::Graphics::Gdi::ClientToScreen(w.hwnd, &mut c);
                let _ = GetWindowRect(w.hwnd, &mut r);
                GetDpiForWindow(w.hwnd)
            };
            let lignes = c.y - r.top + theme::px(HEADER_H + TOOLBAR_H, dpi);
            assert!(lignes < h);
            let pas = (l * 3) as usize;
            let garde = pas - theme::px(40, dpi) as usize * 3;
            (rgb.chunks_exact(pas).take(lignes as usize).flat_map(|x| x[..garde].to_vec()).collect::<Vec<u8>>(), rgb)
        };
        let (reference, mut tout) = haut();
        for _ in 0..25 {
            unsafe { SendMessageW(w.hwnd, WM_MOUSEWHEEL, Some(WPARAM(37 << 16)), Some(LPARAM(0))) };
            pump(20);
            let (h, t) = haut();
            assert!(h == reference, "du texte dépasse sur l'en-tête");
            assert!(t != tout, "la fenêtre a défilé");
            tout = t;
        }
        drop(w);
        pump(50);
        paint::OFFSCREEN.with(|o| o.set(false));
    }

    #[test]
    fn chronometre() {
        assert_eq!(clock(std::time::Duration::from_secs(3725)), "01:02:05");
    }

    #[test]
    fn libelle_de_fenetre() {
        assert_eq!(window_caption(" "), "Réunion — sans titre");
        assert_eq!(window_caption("Point"), "Réunion — Point");
    }
}

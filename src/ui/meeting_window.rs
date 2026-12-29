//! Fenêtre latérale du mode réunion. En-tête fixe (titre, chronomètre, Pause ou Reprendre, Arrêter,
//! épingle), transcription en direct (heure, intervenant, texte), « Personnes à distance » en bas ;
//! puis avancement du compte rendu et accès au dossier.
//!
//! Ne prend JAMAIS le focus : `WS_EX_NOACTIVATE`, `WM_MOUSEACTIVATE` → `MA_NOACTIVATE`, affichage
//! par `SW_SHOWNOACTIVATE`, et aucun contrôle enfant (tout est dessiné, boutons et barre de
//! défilement compris). La molette fait défiler la fenêtre survolée (réglage Windows par défaut).
//! Redimensionnable ; fermer pendant la réunion la réduit (la réunion continue).

use crate::types::{AppEvent, EventSink};
use crate::ui::paint::{self, ButtonStyle, Canvas, Icon, LINE, LINE_CENTER};
use crate::ui::theme::{self, FontKind, Rgb, size, space};
use anyhow::{Result, bail};
use std::cell::{Cell, RefCell};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{HDC, InvalidateRect, ScreenToClient};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{TOOLTIPS_CLASSW, TTF_SUBCLASS, TTM_ADDTOOLW, TTM_NEWTOOLRECTW, TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, PWSTR, w};

const CLASS: PCWSTR = w!("SooavoiceMeeting");
const TIMER_CLOCK: usize = 1;
/// Marge de gauche et de droite (px logiques).
const PAD: i32 = space::S4;
/// Boutons de l'en-tête (px logiques).
const BTN_H: i32 = 30;
const BTN_PAD: i32 = 12;
/// Espace sous un paragraphe, avant le premier et après le dernier (px logiques).
const ECART: i32 = 14;
const FIN: i32 = 20;
/// Barre de défilement : largeur du curseur, hauteur minimale, zone de clic (px logiques).
const BARRE_W: i32 = 6;
const BARRE_MIN: i32 = 28;
const BARRE_CLIC: i32 = 14;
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
    /// `at` : début du paragraphe (affiché) ; `last` : dernière phrase ajoutée.
    Entry { at: chrono::DateTime<chrono::Local>, last: chrono::DateTime<chrono::Local>, speaker: LiveSpeaker, text: String },
    Pause { from: String, to: Option<String> },
    Notice(String),
}

/// Ligne affichée et sa hauteur, gardée pour une largeur et un DPI : une longue réunion n'est pas
/// remesurée à chaque seconde.
struct Block {
    line: Line,
    height: Cell<Option<(i32, u32, i32)>>,
}

impl From<Line> for Block {
    fn from(line: Line) -> Self {
        Block { line, height: Cell::new(None) }
    }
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
    /// Revenir à la dernière phrase.
    Live,
    /// Personnes à distance (0 = automatique).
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
    lines: Vec<Block>,
    scroll: i32,
    content_h: i32,
    follow: bool,
    hot: Option<Btn>,
    buttons: Vec<(Btn, RECT)>,
    /// Zone de la transcription (dernier dessin).
    zone: RECT,
    /// Curseur de la barre de défilement tenu à la souris : (ordonnée, défilement) au départ.
    drag: Option<(i32, i32)>,
    /// Personnes à distance annoncées (None = automatique).
    remote: Option<usize>,
    /// Info-bulles des boutons sans texte.
    tips: HWND,
}

impl State {
    fn live(&self) -> bool {
        matches!(self.phase, Phase::Recording | Phase::Paused)
    }
    fn max_scroll(&self) -> i32 {
        (self.content_h - (self.zone.bottom - self.zone.top)).max(0)
    }
    fn scroll_to(&mut self, y: i32) {
        self.scroll = y.clamp(0, self.max_scroll());
        self.follow = self.scroll >= self.max_scroll();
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
                zone: RECT::default(),
                drag: None,
                remote: None,
                tips: HWND::default(),
            })));
            let ex = WS_EX_NOACTIVATE | WS_EX_APPWINDOW | if pinned { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) };
            let hwnd = match CreateWindowExW(
                ex,
                CLASS,
                w!("Réunion"),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX,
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
            let dark = theme::current().dark;
            paint::style_caption(hwnd, dark);
            let tips = create_tips(hwnd);
            paint::dark_scrollbars(tips, dark);
            (*state).borrow_mut().tips = tips;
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

    /// Nombre de personnes à distance affiché (None = automatique).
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
        self.with(|s| append(&mut s.lines, at, speaker, text));
    }

    /// Intervenant renommé (voix reconnue en cours de route) : met à jour les lignes affichées.
    pub fn relabel(&self, index: usize, label: &str) {
        self.with(|s| {
            for b in s.lines.iter_mut() {
                if let Line::Entry { speaker, .. } = &mut b.line
                    && speaker.index == index
                {
                    speaker.label = label.to_string();
                }
            }
        });
    }

    pub fn push_pause_start(&self, from: &str) {
        self.with(|s| s.lines.push(Line::Pause { from: from.into(), to: None }.into()));
    }

    pub fn push_pause_end(&self, to: &str) {
        self.with(|s| {
            if let Some(Line::Pause { to: t, .. }) = s.lines.iter_mut().rev().map(|b| &mut b.line).find(|l| matches!(l, Line::Pause { to: None, .. })) {
                *t = Some(to.into());
            }
        });
    }

    pub fn push_notice(&self, text: &str) {
        self.with(|s| s.lines.push(Line::Notice(text.into()).into()));
    }

    /// Position et taille actuelles (écran).
    pub fn placement(&self) -> (i32, i32, i32, i32) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        (r.left, r.top, r.right - r.left, r.bottom - r.top)
    }

    /// Ramène la fenêtre (réduite, ou cachée derrière une autre) sans l'activer.
    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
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

/// Ajoute une phrase : à la suite du dernier paragraphe si le même intervenant vient de parler. Le
/// paragraphe garde l'heure de son début.
fn append(lines: &mut Vec<Block>, at: chrono::DateTime<chrono::Local>, speaker: LiveSpeaker, text: &str) {
    if let Some(Block { line: Line::Entry { last, speaker: sp, text: t, .. }, height }) = lines.last_mut()
        && *sp == speaker
        && (at - *last).num_seconds() < SAME_TURN_S
    {
        t.push(' ');
        t.push_str(text);
        *last = at;
        height.set(None);
        return;
    }
    lines.push(Line::Entry { at, last: at, speaker, text: text.to_string() }.into());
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

fn speaker_color(index: usize, p: &theme::Palette) -> Rgb {
    if index == 0 { theme::self_label_color(p) } else { theme::speaker_color(index, p) }
}

// ======================================================================= mise en page

/// Range des éléments de largeurs données, avec retour à la ligne : (rangée, abscisse) de chacun.
fn wrap_row(widths: &[i32], avail: i32, gap: i32) -> Vec<(i32, i32)> {
    let (mut row, mut x) = (0, 0);
    widths
        .iter()
        .map(|w| {
            if x > 0 && x + w > avail {
                row += 1;
                x = 0;
            }
            let at = (row, x);
            x += w + gap;
            at
        })
        .collect()
}

/// Curseur de la barre de défilement : (haut, hauteur) dans une piste de hauteur `track`, ou None si
/// tout le contenu est visible.
fn thumb(track: i32, view: i32, content: i32, scroll: i32, min: i32) -> Option<(i32, i32)> {
    if content <= view || track <= 0 {
        return None;
    }
    let h = ((track as i64 * view as i64 / content as i64) as i32).max(min).min(track);
    let max = (content - view) as i64;
    Some((((track - h) as i64 * scroll as i64 / max) as i32, h))
}

/// Bouton de l'en-tête : action, texte, icône, style.
type HeadBtn = (Btn, &'static str, Option<Icon>, ButtonStyle);

/// Place des parties fixes (px physiques), calculée d'après la largeur et les textes mesurés.
struct Layout {
    title: RECT,
    pen: Option<RECT>,
    pin: RECT,
    /// État à droite du titre : point éventuel, puis texte.
    status: Option<(RECT, Option<Rgb>, String)>,
    /// « En pause », à gauche du chronomètre.
    paused: Option<RECT>,
    buttons: Vec<(HeadBtn, RECT)>,
    head_bottom: i32,
    banner: Option<(RECT, String, Rgb)>,
    zone: RECT,
    remote_label: RECT,
    /// Cadre du choix, et chaque valeur.
    remote: Option<(RECT, Vec<(u8, RECT)>)>,
}

const PAUSED: &str = "En pause";
const REMOTE: &str = "Personnes à distance";

fn remote_text(n: u8) -> String {
    if n == 0 { "Auto".into() } else { n.to_string() }
}

fn layout(c: &Canvas, rc: RECT, s: &State) -> Layout {
    let p = |v| c.px(v);
    let (left, right) = (p(PAD), rc.right - p(PAD));
    let bh = p(BTN_H);
    let gap = p(space::S2);

    // --- boutons
    let list: Vec<HeadBtn> = match &s.phase {
        Phase::Recording => vec![
            (Btn::Pause, "Pause", Some(Icon::Pause), ButtonStyle::Secondary),
            (Btn::Stop, "Arrêter", Some(Icon::Stop), ButtonStyle::Danger),
        ],
        Phase::Paused => vec![
            (Btn::Resume, "Reprendre", Some(Icon::Play), ButtonStyle::Secondary),
            (Btn::Stop, "Arrêter", Some(Icon::Stop), ButtonStyle::Danger),
        ],
        Phase::Finalizing(_) | Phase::Naming => vec![],
        Phase::Done(_) => vec![
            (Btn::Open, "Ouvrir le dossier", None, ButtonStyle::Primary),
            (Btn::Close, "Fermer", None, ButtonStyle::Secondary),
        ],
        Phase::Failed(_) => vec![(Btn::Close, "Fermer", None, ButtonStyle::Secondary)],
    };
    let row1 = p(space::S2);
    // Sans bouton, l'épingle reste sur la ligne du titre.
    let row2 = if list.is_empty() { row1 } else { row1 + bh + p(10) };
    let pin = RECT { left: right - bh, top: row2, right, bottom: row2 + bh };
    let widths: Vec<i32> = list.iter().map(|b| c.button_width(b.1, b.2, BTN_PAD)).collect();
    let places = wrap_row(&widths, pin.left - gap - left, gap);
    let rows = places.last().map_or(1, |(r, _)| r + 1);
    let buttons: Vec<(HeadBtn, RECT)> = list
        .into_iter()
        .zip(widths)
        .zip(places)
        .map(|((b, w), (row, x))| {
            let top = row2 + row * (bh + gap);
            (b, RECT { left: left + x, top, right: left + x + w, bottom: top + bh })
        })
        .collect();
    let head_bottom = row2 + rows * bh + (rows - 1) * gap + p(if s.live() { 12 } else { 10 }) + p(1);

    // --- titre et état
    let elapsed = {
        let end = s.paused_since.unwrap_or_else(std::time::Instant::now);
        clock(end.saturating_duration_since(s.started).saturating_sub(s.paused_total))
    };
    let status = match &s.phase {
        Phase::Recording => Some((Some(c.pal.danger), elapsed)),
        Phase::Paused => Some((Some(c.pal.warn), elapsed)),
        Phase::Done(_) => Some((None, elapsed)),
        _ => None,
    };
    let row = |l: i32, r: i32| RECT { left: l, top: row1, right: r, bottom: row1 + bh };
    let mut end = if buttons.is_empty() { pin.left - gap } else { right };
    let status = status.map(|(dot, t)| {
        let w = c.text_width(&t, FontKind::Mono, size::LABEL) + if dot.is_some() { p(16) } else { 0 };
        let r = row(end - w, end);
        end = r.left - gap;
        (r, dot, t)
    });
    let pen_w = if s.live() { bh + p(2) } else { 0 };
    let title_w = c.text_width(title_of(s), FontKind::Strong, size::TITLE);
    let paused = (s.phase == Phase::Paused)
        .then(|| {
            // Le titre est coupé s'il le faut : la pause ne se dit pas par la seule couleur du point.
            let w = c.text_width(PAUSED, FontKind::Text, size::SMALL);
            let r = row(end - w, end);
            end = r.left - gap;
            r
        });
    let title = row(left, (left + title_w).min(end - pen_w));
    let pen = s.live().then(|| row(title.right + p(2), title.right + p(2) + bh));

    // --- bandeau (après la réunion) : fixe, il ne défile pas avec le texte
    let banner = match &s.phase {
        Phase::Finalizing(t) => Some((format!("Préparation du compte rendu : {t}"), c.pal.accent_soft)),
        Phase::Naming => Some(("Le texte est prêt. Donnez un nom à chaque personne dans la fenêtre « Fin de réunion ».".to_string(), c.pal.accent_soft)),
        Phase::Done(d) => Some((format!("Compte rendu enregistré dans {}", d.display()), c.pal.ok_bg)),
        Phase::Failed(e) => Some((format!("Le compte rendu n'a pas pu être fait : {e}"), c.pal.danger_bg)),
        _ => None,
    };
    let mut top = head_bottom;
    let banner = banner.map(|(t, bg)| {
        let h = c.measure(&t, right - left - 2 * p(PAD), FontKind::Text, size::SMALL) + 2 * p(10);
        let r = RECT { left, top: top + p(12), right, bottom: top + p(12) + h };
        // Le texte qui défile ne touche pas le bandeau.
        top = r.bottom + p(8);
        (r, t, bg)
    });

    // --- personnes à distance
    let mut bottom = rc.bottom;
    let mut remote_label = RECT::default();
    let remote = s.live().then(|| {
        let label_w = c.text_width(REMOTE, FontKind::Text, size::SMALL);
        let widths: Vec<i32> = REMOTE_CHOICES.iter().map(|n| c.text_width(&remote_text(*n), FontKind::Strong, size::SMALL) + p(18)).collect();
        let (inset, item_h) = (p(3), p(26));
        let (cw, ch) = (widths.iter().sum::<i32>() + 2 * inset, item_h + 2 * inset);
        let lh = p(size::line(size::SMALL));
        let places = wrap_row(&[label_w, cw], right - left, p(10));
        let below = places[1].0 > 0;
        let frame_bottom = rc.bottom - p(8);
        let frame = RECT { left: left + places[1].1, top: frame_bottom - ch, right: left + places[1].1 + cw, bottom: frame_bottom };
        let label_top = if below { frame.top - p(8) - lh } else { frame.top + (ch - lh) / 2 };
        remote_label = RECT { left, top: label_top, right: (left + label_w).min(right), bottom: label_top + lh };
        bottom = frame.top.min(label_top) - p(8) - p(1);
        let mut x = frame.left + inset;
        let items = REMOTE_CHOICES
            .iter()
            .zip(widths)
            .map(|(n, w)| {
                let r = RECT { left: x, top: frame.top + inset, right: x + w, bottom: frame.top + inset + item_h };
                x += w;
                (*n, r)
            })
            .collect();
        (frame, items)
    });
    let zone = RECT { left: 0, top, right: rc.right, bottom: bottom.max(top) };
    Layout { title, pen, pin, status, paused, buttons, head_bottom, banner, zone, remote_label, remote }
}

fn title_of(s: &State) -> &str {
    if s.title.trim().is_empty() { "Réunion" } else { s.title.trim() }
}

// ======================================================================= dessin

const EMPTY: &str = "Le texte apparaîtra ici dès les premières phrases. « Moi » : votre micro. Les autres personnes : le son de l'ordinateur.";

fn pause_text(from: &str, to: Option<&str>) -> String {
    match to {
        Some(to) => format!("En pause de {from} à {to}"),
        None => format!("En pause depuis {from}"),
    }
}

/// Hauteur d'une ligne, espace du dessous compris.
fn block_height(c: &Canvas, b: &Block, width: i32) -> i32 {
    if let Some((w, dpi, h)) = b.height.get()
        && (w, dpi) == (width, c.dpi)
    {
        return h;
    }
    let h = c.px(ECART)
        + match &b.line {
            Line::Entry { text, .. } => c.px(size::line(size::SMALL)) + c.measure(text, width, FontKind::Text, size::TRANSCRIPT),
            Line::Pause { .. } => c.px(size::line(size::SMALL)),
            Line::Notice(t) => c.measure(t, width - 2 * c.px(space::S3), FontKind::Text, size::SMALL) + 2 * c.px(space::S2),
        };
    b.height.set(Some((width, c.dpi, h)));
    h
}

/// Dessine une ligne dans `r` (espace du dessous compris).
fn draw_block(c: &Canvas, b: &Block, r: RECT) {
    let pal = &c.pal;
    let p = |v| c.px(v);
    let first = RECT { bottom: r.top + p(size::line(size::SMALL)), ..r };
    match &b.line {
        Line::Entry { at, speaker, text, .. } => {
            let time = at.format("%H:%M").to_string();
            c.text(&time, first, FontKind::Mono, size::LABEL, pal.text_3, LINE);
            let left = r.left + c.text_width(&time, FontKind::Mono, size::LABEL) + p(6);
            c.text(&speaker.label, RECT { left, ..first }, FontKind::Strong, size::SMALL, speaker_color(speaker.index, pal), LINE);
            c.paragraph(text, RECT { top: first.bottom, ..r }, FontKind::Text, size::TRANSCRIPT, pal.text, None);
        }
        Line::Pause { from, to } => {
            let t = pause_text(from, to.as_deref());
            let half = c.text_width(&t, FontKind::Text, size::SMALL) / 2 + p(space::S3);
            let (mid_x, mid_y) = ((r.left + r.right) / 2, (first.top + first.bottom) / 2);
            for (a, z) in [(r.left, mid_x - half), (mid_x + half, r.right)] {
                if z > a {
                    c.fill(RECT { left: a, top: mid_y, right: z, bottom: mid_y + p(1) }, pal.line);
                }
            }
            c.text(&t, first, FontKind::Text, size::SMALL, pal.text_3, LINE_CENTER);
        }
        Line::Notice(t) => {
            let card = RECT { bottom: r.bottom - p(ECART), ..r };
            c.round_rect(card, theme::radius::SM, Some(pal.bg_subtle), None);
            let inner = RECT { left: card.left + p(space::S3), top: card.top + p(space::S2), right: card.right - p(space::S3), bottom: card.bottom };
            c.paragraph(t, inner, FontKind::Text, size::SMALL, pal.text_2, None);
        }
    }
}

fn paint(hwnd: HWND, s: &mut State, target: Option<HDC>) {
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let pal = *theme::current();
    let draw = |c: &Canvas, rc: RECT| {
        let p = |v| c.px(v);
        let l = layout(c, rc, s);
        s.zone = l.zone;
        s.buttons.clear();

        // --- en-tête
        c.text(title_of(s), l.title, FontKind::Strong, size::TITLE, pal.text, LINE);
        if let Some(r) = l.pen {
            c.icon_button(r, Icon::Pen, 16, false, s.hot == Some(Btn::Title));
            s.buttons.push((Btn::Title, r));
        }
        if let Some((r, dot, t)) = &l.status {
            if let Some(col) = dot {
                let top = (r.top + r.bottom - p(8)) / 2;
                c.dot(RECT { left: r.left, top, right: r.left + p(8), bottom: top + p(8) }, *col);
            }
            c.text(t, *r, FontKind::Mono, size::LABEL, pal.text, paint::LINE_RIGHT);
        }
        if let Some(r) = l.paused {
            c.text(PAUSED, r, FontKind::Text, size::SMALL, pal.text_2, LINE);
        }
        for ((b, label, icon, style), r) in &l.buttons {
            c.button(*r, label, *icon, *style, s.hot == Some(*b));
            s.buttons.push((*b, *r));
        }
        c.icon_button(l.pin, Icon::Pin, 20, s.pinned, s.hot == Some(Btn::Pin));
        s.buttons.push((Btn::Pin, l.pin));
        c.fill(RECT { left: 0, top: l.head_bottom - p(1), right: rc.right, bottom: l.head_bottom }, pal.line);
        if let Some((r, t, bg)) = &l.banner {
            c.round_rect(*r, theme::radius::MD, Some(*bg), None);
            c.paragraph(t, RECT { left: r.left + p(PAD), top: r.top + p(10), right: r.right - p(PAD), bottom: r.bottom }, FontKind::Text, size::SMALL, pal.text, None);
        }

        // --- personnes à distance
        if let Some((frame, items)) = &l.remote {
            c.fill(RECT { left: 0, top: l.zone.bottom, right: rc.right, bottom: l.zone.bottom + p(1) }, pal.line);
            c.text(REMOTE, l.remote_label, FontKind::Text, size::SMALL, pal.text_2, LINE);
            c.round_rect(*frame, theme::radius::SM, None, Some(pal.line_strong));
            for (n, r) in items {
                let b = Btn::Remote(*n);
                c.segment(*r, &remote_text(*n), s.remote.unwrap_or(0) == *n as usize, s.hot == Some(b));
                s.buttons.push((b, *r));
            }
        }

        // --- transcription : hauteurs d'abord (en mémoire), puis seulement les lignes visibles
        let (left, right) = (p(PAD), rc.right - p(PAD));
        let heights: Vec<i32> = s.lines.iter().map(|b| block_height(c, b, right - left)).collect();
        s.content_h = p(ECART) + heights.iter().sum::<i32>() + p(FIN - ECART);
        let y = if s.follow { s.max_scroll() } else { s.scroll };
        s.scroll_to(y);
        // Le texte défile sous l'en-tête, jamais par-dessus.
        c.clipped(l.zone, || {
            let mut top = l.zone.top + p(ECART) - s.scroll;
            if s.lines.is_empty() && s.live() {
                c.paragraph(EMPTY, RECT { left, top, right, bottom: l.zone.bottom }, FontKind::Text, size::BODY, pal.text_2, None);
            }
            for (b, h) in s.lines.iter().zip(heights) {
                if top + h > l.zone.top && top < l.zone.bottom {
                    draw_block(c, b, RECT { left, top, right, bottom: top + h });
                }
                top += h;
            }
            if let Some((top, h)) = bar(s, dpi) {
                let r = RECT { left: rc.right - p(BARRE_W + 3), top, right: rc.right - p(3), bottom: top + h };
                c.round_rect(r, BARRE_W / 2, Some(pal.line_strong), None);
            }
            if !s.follow {
                let label = if s.live() { "Revenir au direct" } else { "Aller à la fin" };
                let w = c.button_width(label, None, BTN_PAD);
                let r = RECT { left: (rc.right - w) / 2, top: l.zone.bottom - p(12 + BTN_H), right: (rc.right + w) / 2, bottom: l.zone.bottom - p(12) };
                if r.top > l.zone.top {
                    // Filet du fond : le bouton se détache du texte qu'il recouvre.
                    c.round_rect(c.grow(r, 3), theme::radius::SM + 3, Some(pal.bg), None);
                    c.button(r, label, None, ButtonStyle::Primary, s.hot == Some(Btn::Live));
                    s.buttons.push((Btn::Live, r));
                }
            }
        });
    };
    match target {
        Some(hdc) => paint::render_to(hwnd, hdc, dpi, pal, draw),
        None => paint::paint_buffered(hwnd, dpi, pal, draw),
    }
}

/// Curseur de la barre de défilement (px client) : (haut, hauteur).
fn bar(s: &State, dpi: u32) -> Option<(i32, i32)> {
    let inset = theme::px(4, dpi);
    let view = s.zone.bottom - s.zone.top;
    thumb(view - 2 * inset, view, s.content_h, s.scroll, theme::px(BARRE_MIN, dpi)).map(|(y, h)| (s.zone.top + inset + y, h))
}

/// Info-bulles des deux boutons sans texte (rectangles donnés à chaque dessin).
fn create_tips(owner: HWND) -> HWND {
    // SAFETY : textes statiques ; la fenêtre d'aide est détruite avec sa propriétaire.
    unsafe {
        let style = WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX);
        let Ok(t) = CreateWindowExW(WS_EX_TOPMOST | WS_EX_NOACTIVATE, TOOLTIPS_CLASSW, PCWSTR::null(), style, 0, 0, 0, 0, Some(owner), None, None, None) else {
            return HWND::default();
        };
        for (id, text) in [(1, w!("Renommer")), (2, w!("Garder au-dessus des autres fenêtres"))] {
            let ti = TTTOOLINFOW { cbSize: size_of::<TTTOOLINFOW>() as u32, uFlags: TTF_SUBCLASS, hwnd: owner, uId: id, lpszText: PWSTR(text.0 as *mut u16), ..Default::default() };
            SendMessageW(t, TTM_ADDTOOLW, None, Some(LPARAM(&ti as *const _ as isize)));
        }
        t
    }
}

/// Place les info-bulles sur leurs boutons.
fn place_tips(owner: HWND, tips: HWND, buttons: &[(Btn, RECT)]) {
    if tips.is_invalid() {
        return;
    }
    for (id, b) in [(1, Btn::Title), (2, Btn::Pin)] {
        let rect = buttons.iter().find(|(x, _)| *x == b).map(|(_, r)| *r).unwrap_or_default();
        let ti = TTTOOLINFOW { cbSize: size_of::<TTTOOLINFOW>() as u32, hwnd: owner, uId: id, rect, ..Default::default() };
        // SAFETY : structure locale, lue pendant l'appel.
        unsafe {
            SendMessageW(tips, TTM_NEWTOOLRECTW, None, Some(LPARAM(&ti as *const _ as isize)));
        }
    }
}

/// Fait défiler de `dy` pixels et redessine.
fn scroll_by(hwnd: HWND, s: &mut State, dy: i32) {
    s.scroll_to(s.scroll + dy);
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
    // Le dernier dessiné est au-dessus.
    s.buttons.iter().rev().find(|(_, r)| paint::hit(r, x, y)).map(|(b, _)| *b)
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
            // Réduite : largeur nulle, rien à dessiner ni à mesurer (Windows valide la zone).
            WM_PAINT if IsIconic(hwnd).as_bool() => DefWindowProcW(hwnd, msg, wp, lp),
            WM_PAINT => {
                let Ok(mut s) = cell.try_borrow_mut() else {
                    return DefWindowProcW(hwnd, msg, wp, lp);
                };
                paint(hwnd, &mut s, None);
                let (tips, buttons) = (s.tips, s.buttons.clone());
                drop(s);
                place_tips(hwnd, tips, &buttons);
                LRESULT(0)
            }
            WM_PRINTCLIENT => {
                if let Ok(mut s) = cell.try_borrow_mut() {
                    paint(hwnd, &mut s, Some(HDC(wp.0 as *mut core::ffi::c_void)));
                }
                LRESULT(0)
            }
            WM_TIMER => {
                if let Ok(s) = cell.try_borrow() {
                    let _ = InvalidateRect(Some(hwnd), Some(&RECT { top: 0, bottom: s.zone.top, ..s.zone }), false);
                }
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
            WM_LBUTTONDOWN => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                if let Ok(mut s) = cell.try_borrow_mut() {
                    let dpi = GetDpiForWindow(hwnd).max(96);
                    if paint::hit(&s.zone, x, y)
                        && x >= s.zone.right - theme::px(BARRE_CLIC, dpi)
                        && let Some((top, h)) = bar(&s, dpi)
                    {
                        let page = s.zone.bottom - s.zone.top - theme::px(size::line(size::TRANSCRIPT), dpi);
                        if y < top {
                            scroll_by(hwnd, &mut s, -page);
                        } else if y >= top + h {
                            scroll_by(hwnd, &mut s, page);
                        } else {
                            s.drag = Some((y, s.scroll));
                            drop(s);
                            SetCapture(hwnd);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                if let Ok(mut s) = cell.try_borrow_mut() {
                    s.drag = None;
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                if let Ok(mut s) = cell.try_borrow_mut() {
                    if let Some((y0, scroll0)) = s.drag {
                        let dpi = GetDpiForWindow(hwnd).max(96);
                        if let Some((_, h)) = bar(&s, dpi) {
                            let course = (s.zone.bottom - s.zone.top - 2 * theme::px(4, dpi) - h).max(1) as i64;
                            let target = scroll0 as i64 + (y - y0) as i64 * s.max_scroll() as i64 / course;
                            let dy = target as i32 - s.scroll;
                            scroll_by(hwnd, &mut s, dy);
                        }
                        return LRESULT(0);
                    }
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
                let (b, sink, dragging) = match cell.try_borrow() {
                    Ok(s) => (button_at(&s, x, y), s.sink.clone(), s.drag.is_some()),
                    Err(_) => return LRESULT(0),
                };
                if dragging {
                    // WM_CAPTURECHANGED oublie le glisser.
                    let _ = ReleaseCapture();
                    return LRESULT(0);
                }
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
                    Some(Btn::Live) => {
                        if let Ok(mut s) = cell.try_borrow_mut() {
                            let bas = s.max_scroll();
                            s.scroll_to(bas);
                        }
                        let _ = InvalidateRect(Some(hwnd), None, false);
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
                let dark = theme::current().dark;
                paint::style_caption(hwnd, dark);
                if let Ok(tips) = cell.try_borrow().map(|s| s.tips) {
                    paint::dark_scrollbars(tips, dark);
                }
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

    fn at(h: u32, m: u32, s: u32) -> chrono::DateTime<chrono::Local> {
        chrono::Local::now().date_naive().and_hms_opt(h, m, s).unwrap().and_local_timezone(chrono::Local).unwrap()
    }

    fn who(index: usize, label: &str) -> LiveSpeaker {
        LiveSpeaker { index, label: label.into() }
    }

    /// Fenêtre dont la zone client a la largeur et la hauteur voulues (px logiques), hors écran.
    fn window(title: &str, w: i32, h: i32) -> MeetingWindow {
        let (tx, _rx) = crossbeam_channel::unbounded();
        let win = MeetingWindow::create(title, Some((0, 0, 600, 600)), true, EventSink::detached(tx)).unwrap();
        unsafe {
            let dpi = GetDpiForWindow(win.hwnd).max(96);
            let (mut o, mut c) = (RECT::default(), RECT::default());
            let _ = GetWindowRect(win.hwnd, &mut o);
            let _ = GetClientRect(win.hwnd, &mut c);
            let (w, h) = (theme::px(w, dpi) + o.right - o.left - c.right, theme::px(h, dpi) + o.bottom - o.top - c.bottom);
            let _ = SetWindowPos(win.hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        win
    }

    fn wheel(w: &MeetingWindow, notches: i32) {
        let wp = WPARAM(((notches * 120) as i16 as u16 as usize) << 16);
        unsafe { SendMessageW(w.hwnd, WM_MOUSEWHEEL, Some(wp), Some(LPARAM(0))) };
    }

    fn exchange(w: &MeetingWindow) {
        w.push_entry(at(14, 12, 0), who(0, "Moi"), "Bonjour à tous. On fait le point sur la page d'accueil et sur le séminaire.");
        w.push_entry(at(14, 12, 30), who(1, "Intervenant 1"), "Les maquettes sont terminées depuis jeudi. Il reste à relire les textes, puis on pourra tout envoyer à l'équipe pour validation.");
        w.push_entry(at(14, 13, 5), who(2, "Marc"), "Pour le devis de la salle, on voit ça avec Kervadeck.");
        w.push_pause_start("14:14");
        w.push_pause_end("14:20");
        w.push_notice("La sortie audio a changé : Casque (USB). Sooavoice suit la nouvelle sortie.");
        w.push_entry(at(14, 21, 0), who(3, "Intervenant 3"), "La démonstration est prévue mardi matin. Il faudrait une salle avec un grand écran et une connexion fiable.");
    }

    /// Aperçus de la fenêtre réunion (clair et sombre), capturés hors écran en PNG dans
    /// target\apercus : 320, 480 et 900 px, texte long défilé, pause, après la réunion.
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
            let shot = |w: &MeetingWindow, name: &str| {
                pump(150);
                paint::capture_png(w.hwnd, &apercu_dir().join(format!("reunion-{name}-{}.png", if dark { "sombre" } else { "clair" }))).unwrap();
            };
            for width in [320, 480, 900] {
                let w = window("Point hebdo produit", width, 620);
                if width == 480 {
                    shot(&w, "vide");
                }
                exchange(&w);
                shot(&w, &width.to_string());
                for i in 0..20 {
                    w.push_entry(at(14, 22 + i, 0), who(i as usize % 4, ["Moi", "Intervenant 1", "Marc", "Intervenant 3"][i as usize % 4]), &"Une phrase assez longue pour occuper plusieurs lignes dans la fenêtre. ".repeat(4));
                }
                pump(100);
                wheel(&w, 7);
                shot(&w, &format!("{width}-defile"));
            }
            let w = window("Comité de pilotage du projet de refonte du site et de la boutique", 320, 480);
            exchange(&w);
            w.set_remote(Some(3));
            w.set_phase(Phase::Paused);
            shot(&w, "pause-320");
            let w = window("Point hebdo produit", 480, 520);
            exchange(&w);
            w.set_phase(Phase::Paused);
            shot(&w, "pause-480");
            w.set_phase(Phase::Finalizing("transcription 12/38…".into()));
            shot(&w, "fin");
            w.set_phase(Phase::Done(r"C:\Users\Quelquun\Documents\Sooavoice\Réunions\2026-12-29 14h12 Point hebdo produit".into()));
            shot(&w, "terminee");
            w.set_phase(Phase::Failed("mémoire insuffisante".into()));
            shot(&w, "echec");
            drop(w);
            pump(50);
        }
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
    }

    /// Longue réunion, défilée à plusieurs hauteurs : l'en-tête et le bas de la fenêtre ne changent
    /// pas d'un pixel.
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn le_texte_defile_sous_l_en_tete() {
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        theme::force_dark(Some(false));
        let phrase = "Une phrase assez longue pour occuper plusieurs lignes dans la fenêtre de la réunion. ".repeat(6);
        for width in [320, 480, 900] {
            let w = window("Point hebdo", width, 500);
            for i in 0..12 {
                w.push_entry(chrono::Local::now(), who(i % 3, &format!("Intervenant {i}")), &phrase);
                w.push_pause_start("14:05");
                w.push_notice(&phrase);
            }
            // En pause : le chronomètre ne change pas entre deux captures.
            w.set_phase(Phase::Paused);
            pump(200);
            // Parties fixes (au-dessus et au-dessous de la transcription) et image entière.
            let fixed = || {
                let (l, _, rgb) = paint::capture_rgb(w.hwnd);
                let mut c = windows::Win32::Foundation::POINT::default();
                let mut r = RECT::default();
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ClientToScreen(w.hwnd, &mut c);
                    let _ = GetWindowRect(w.hwnd, &mut r);
                }
                let zone = state_of(w.hwnd).unwrap().borrow().zone;
                assert!(zone.bottom > zone.top);
                let (top, bottom) = ((c.y - r.top + zone.top) as usize, (c.y - r.top + zone.bottom) as usize);
                let row = (l * 3) as usize;
                let mut parts = rgb[..top * row].to_vec();
                parts.extend_from_slice(&rgb[bottom * row..]);
                (parts, rgb)
            };
            let (reference, mut all) = fixed();
            for _ in 0..15 {
                wheel(&w, 1);
                pump(20);
                let (f, t) = fixed();
                assert!(f == reference, "du texte dépasse de sa zone ({width} px)");
                assert!(t != all, "la fenêtre a défilé");
                all = t;
            }
            drop(w);
        }
        pump(50);
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
    }

    /// Remonter dans le texte montre « Revenir au direct » ; une nouvelle phrase ne déplace alors rien ;
    /// un clic dessus revient à la dernière phrase. Barre de défilement à la souris.
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn revenir_au_direct() {
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        theme::force_dark(Some(false));
        let w = window("Point hebdo", 420, 500);
        let state = state_of(w.hwnd).unwrap();
        let button = || state.borrow().buttons.iter().find(|(b, _)| *b == Btn::Live).map(|(_, r)| *r);
        let mouse = |msg: u32, x: i32, y: i32| unsafe {
            SendMessageW(w.hwnd, msg, Some(WPARAM(0)), Some(LPARAM((y as isize) << 16 | x as isize)));
        };
        for i in 0..15 {
            w.push_entry(at(14, i, 0), who(1, "Intervenant 1"), &"Une phrase assez longue pour plusieurs lignes. ".repeat(5));
        }
        pump(100);
        assert!(button().is_none() && state.borrow().scroll > 0, "suit la dernière phrase");
        wheel(&w, 3);
        pump(100);
        let r = button().expect("« Revenir au direct » absent");
        let scroll = state.borrow().scroll;
        w.push_entry(at(14, 30, 0), who(2, "Marc"), "Nouvelle phrase.");
        pump(100);
        assert_eq!(state.borrow().scroll, scroll, "la lecture ne bouge pas");
        mouse(WM_LBUTTONUP, (r.left + r.right) / 2, (r.top + r.bottom) / 2);
        pump(100);
        assert!(button().is_none());
        assert_eq!(state.borrow().scroll, state.borrow().max_scroll());
        // Curseur tiré jusqu'en haut.
        let dpi = unsafe { GetDpiForWindow(w.hwnd) };
        let (top, h) = bar(&state.borrow(), dpi).unwrap();
        let x = state.borrow().zone.right - theme::px(5, dpi);
        mouse(WM_LBUTTONDOWN, x, top + h / 2);
        mouse(WM_MOUSEMOVE, x, 0);
        assert_eq!(state.borrow().scroll, 0);
        mouse(WM_LBUTTONUP, x, 0);
        pump(50);
        assert!(state.borrow().drag.is_none() && button().is_some());
        drop(w);
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
    }

    /// Fenêtre réduite pendant la réunion, à toutes les étapes : rien ne s'arrête, le texte continue
    /// d'arriver, et elle revient à sa place (barre des tâches, ou « Afficher » dans Sooavoice).
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn reduire_puis_retrouver() {
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        let reduite = |w: &MeetingWindow| unsafe { IsIconic(w.hwnd).as_bool() };
        let commande = |w: &MeetingWindow, c: u32| unsafe {
            SendMessageW(w.hwnd, WM_SYSCOMMAND, Some(WPARAM(c as usize)), Some(LPARAM(0)));
        };
        // Vide, comme au tout début d'une réunion.
        let w = window("Point hebdo", 420, 500);
        pump(100);
        let place = w.placement();
        commande(&w, SC_MINIMIZE);
        assert!(reduite(&w));
        // Plus d'une seconde : le chronomètre demande un dessin.
        pump(1300);
        exchange(&w);
        for p in [Phase::Paused, Phase::Recording, Phase::Finalizing("transcription 12/38…".into()), Phase::Naming, Phase::Failed("essai".into()), Phase::Recording] {
            w.set_phase(p);
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::UpdateWindow(w.hwnd);
            }
            pump(100);
        }
        assert!(reduite(&w), "le texte qui arrive ne la rouvre pas");
        // Barre des tâches.
        commande(&w, SC_RESTORE);
        pump(100);
        assert!(!reduite(&w));
        assert_eq!(w.placement(), place);
        // Croix pendant la réunion, puis « Afficher ».
        unsafe { SendMessageW(w.hwnd, WM_CLOSE, None, None) };
        pump(1300);
        assert!(reduite(&w));
        w.show();
        pump(100);
        assert!(!reduite(&w));
        assert_eq!(w.placement(), place);
        // Hors écran, Windows ne dessine que pour une capture.
        paint::capture_png(w.hwnd, &apercu_dir().join("reunion-retrouvee.png")).unwrap();
        let s = state_of(w.hwnd).unwrap().borrow();
        assert!(!s.lines.is_empty() && s.buttons.iter().any(|(b, _)| *b == Btn::Stop), "transcription et boutons de retour");
        drop(s);
        drop(w);
        paint::OFFSCREEN.with(|o| o.set(false));
    }

    /// `[ui] apparence` change pendant une réunion : la fenêtre ouverte prend les nouvelles couleurs.
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn changement_de_theme_fenetre_ouverte() {
        use crate::types::Apparence;
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        let w = window("Point hebdo", 420, 400);
        exchange(&w);
        // Couleur la plus fréquente de la fenêtre = le fond.
        let background = || {
            pump(200);
            let mut n = std::collections::HashMap::new();
            for p in paint::capture_rgb(w.hwnd).2.chunks_exact(3) {
                *n.entry((p[0], p[1], p[2])).or_insert(0usize) += 1;
            }
            let (r, g, b) = n.into_iter().max_by_key(|(_, k)| *k).unwrap().0;
            Rgb(r, g, b)
        };
        assert_eq!(background(), theme::LIGHT.bg);
        theme::set_apparence(Apparence::Sombre);
        let dark = background();
        theme::set_apparence(Apparence::Clair);
        let light = background();
        drop(w);
        paint::OFFSCREEN.with(|o| o.set(false));
        assert_eq!((dark, light), (theme::DARK.bg, theme::LIGHT.bg));
    }

    /// Le paragraphe garde l'heure de son début ; la suite se compte depuis la dernière phrase.
    #[test]
    fn heure_de_debut_stable() {
        let mut lines = Vec::new();
        append(&mut lines, at(14, 0, 0), who(1, "A"), "un");
        lines[0].height.set(Some((300, 96, 56)));
        append(&mut lines, at(14, 0, 15), who(1, "A"), "deux");
        append(&mut lines, at(14, 0, 30), who(1, "A"), "trois");
        assert_eq!(lines.len(), 1);
        let Line::Entry { at: debut, text, .. } = &lines[0].line else { panic!() };
        assert_eq!((*debut, text.as_str()), (at(14, 0, 0), "un deux trois"));
        assert_eq!(lines[0].height.get(), None, "hauteur à remesurer");
        append(&mut lines, at(14, 0, 50), who(1, "A"), "vingt secondes plus tard");
        append(&mut lines, at(14, 0, 51), who(2, "B"), "autre personne");
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn retour_a_la_ligne() {
        assert_eq!(wrap_row(&[90, 90, 90], 300, 8), [(0, 0), (0, 98), (0, 196)]);
        assert_eq!(wrap_row(&[90, 90, 90], 200, 8), [(0, 0), (0, 98), (1, 0)]);
        // Plus large que la place : seul sur sa rangée, sans rangée vide avant.
        assert_eq!(wrap_row(&[400, 90], 200, 8), [(0, 0), (1, 0)]);
    }

    #[test]
    fn curseur_de_defilement() {
        assert_eq!(thumb(400, 400, 400, 0, 28), None);
        assert_eq!(thumb(400, 400, 800, 0, 28), Some((0, 200)));
        assert_eq!(thumb(400, 400, 800, 400, 28), Some((200, 200)));
        // Très long texte : curseur jamais plus petit que le minimum, toujours dans la piste.
        assert_eq!(thumb(400, 400, 400_000, 399_600, 28), Some((372, 28)));
    }

    /// À toute largeur et tout zoom, aucune partie fixe ne sort de la fenêtre ni n'en recouvre une autre.
    #[test]
    fn mise_en_page_sans_chevauchement() {
        let (tx, _rx) = crossbeam_channel::unbounded();
        let mut s = State {
            sink: EventSink::detached(tx),
            title: "Comité de pilotage du projet de refonte du site".into(),
            phase: Phase::Recording,
            pinned: true,
            started: std::time::Instant::now(),
            paused_total: Default::default(),
            paused_since: None,
            lines: Vec::new(),
            scroll: 0,
            content_h: 0,
            follow: true,
            hot: None,
            buttons: Vec::new(),
            zone: RECT::default(),
            drag: None,
            remote: None,
            tips: HWND::default(),
        };
        let phases = [
            Phase::Recording,
            Phase::Paused,
            Phase::Finalizing("transcription 12/38…".into()),
            Phase::Naming,
            Phase::Done(r"C:\Users\Quelquun\Documents\Sooavoice\Réunions\2026-12-29".into()),
            Phase::Failed("mémoire insuffisante".into()),
        ];
        for dpi in [96, 120, 144, 192] {
            for width in [284, 320, 480, 900] {
                for phase in &phases {
                    s.phase = phase.clone();
                    let rc = RECT { left: 0, top: 0, right: theme::px(width, dpi), bottom: theme::px(520, dpi) };
                    let l = paint::measuring(dpi, |c| layout(c, rc, &s));
                    // La pause ne se dit jamais par la seule couleur du point.
                    assert_eq!(l.paused.is_some(), *phase == Phase::Paused, "{phase:?}, {width} px, {dpi} ppp");
                    let mut parts = vec![("titre", l.title), ("épingle", l.pin)];
                    parts.extend(l.pen.map(|r| ("crayon", r)));
                    parts.extend(l.status.as_ref().map(|x| ("état", x.0)));
                    parts.extend(l.paused.map(|r| ("en pause", r)));
                    parts.extend(l.buttons.iter().map(|(b, r)| (b.1, *r)));
                    parts.extend(l.banner.as_ref().map(|b| ("bandeau", b.0)));
                    parts.push(("transcription", l.zone));
                    if let Some((frame, _)) = &l.remote {
                        parts.extend([("personnes", l.remote_label), ("choix", *frame)]);
                    }
                    for (i, (na, a)) in parts.iter().enumerate() {
                        let ici = format!("{na} ({phase:?}, {width} px, {dpi} ppp) : {a:?}");
                        assert!(a.left >= 0 && a.right <= rc.right && a.top >= 0 && a.bottom <= rc.bottom, "hors de la fenêtre : {ici}");
                        assert!(a.right > a.left && a.bottom > a.top, "vide : {ici}");
                        for (nb, b) in &parts[i + 1..] {
                            let touche = a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
                            assert!(!touche, "recouvre {nb} {b:?} : {ici}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn chronometre() {
        assert_eq!(clock(std::time::Duration::from_secs(3725)), "01:02:05");
    }
}

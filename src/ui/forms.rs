//! Formulaires du mode réunion, aux couleurs de la charte : écran de nommage des intervenants
//! (fin de réunion), titre de la réunion, liste des empreintes vocales mémorisées.
//!
//! Champs de saisie = contrôles EDIT Windows (saisie, sélection, Ctrl+C/V natifs) ; boutons et
//! cases à cocher = boutons `BS_OWNERDRAW` dessinés par `paint` (focusables au clavier : Tab,
//! Espace, Entrée). Le reste (en-tête nuit, cartes, textes) est dessiné sur la fenêtre.
//! Les formulaires s'affichent SANS prendre le focus : un clic dedans les active.

use crate::types::{AppEvent, EventSink};
use crate::ui::paint::{self, ButtonStyle, Canvas, LEFT_WRAP, LINE};
use crate::ui::theme::{self, FontKind, Rgb, brand, size, space};
use std::cell::RefCell;
use std::collections::HashMap;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DT_RIGHT, DeleteObject, HBRUSH, HDC, InvalidateRect, SetBkColor, SetTextColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, EM_SETLIMITTEXT, ODS_FOCUS, ODS_SELECTED, SetScrollInfo, ShowScrollBar};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const CLASS: PCWSTR = w!("SooavoiceForm");
const HEADER_H: i32 = 84;
const ID_OK: i32 = 1; // IDOK
const ID_CANCEL: i32 = 2; // IDCANCEL
const ID_BASE: i32 = 100;

// ======================================================================= données

/// Un intervenant à nommer.
#[derive(Debug, Clone, PartialEq)]
pub struct NamingSpeaker {
    pub id: String,
    /// « Intervenant 2 ».
    pub label: String,
    /// Couleur de l'intervenant (1, 2, 3…).
    pub color_index: usize,
    /// Nom proposé (voix reconnue) ou vide.
    pub name: String,
    /// Voix reconnue (nom, score).
    pub matched: Option<(String, f32)>,
    /// Meilleur score obtenu (même sous le seuil).
    pub best_score: Option<f32>,
    /// Empreinte calculée (sinon la case de mémorisation est désactivée).
    pub has_embedding: bool,
    pub excerpt: String,
    /// Extrait audio disponible (avant suppression de l'audio temporaire).
    pub can_listen: bool,
    /// Temps de parole attribué (secondes).
    pub speech_seconds: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NamingData {
    pub title: String,
    /// « 52 min · 3 intervenants ».
    pub summary: String,
    pub speakers: Vec<NamingSpeaker>,
    /// Nombre d'interlocuteurs distants imposé pour le regroupement affiché (None = automatique).
    pub remote: Option<usize>,
    /// Le regroupement peut être refait (« Ils étaient N »).
    pub can_regroup: bool,
}

/// Choix « Ils étaient N » proposés à l'écran de nommage.
pub const REGROUP_CHOICES: [usize; 4] = [1, 2, 3, 4];

/// Résultat du nommage : (id, nom saisi, consentement à la mémorisation).
#[derive(Debug, Clone, PartialEq)]
pub struct NamingResult {
    pub title: String,
    pub entries: Vec<(String, String, bool)>,
}

/// Ligne de la liste des empreintes.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceprintRow {
    pub id: String,
    pub name: String,
    pub detail: String,
}

/// Résultats des formulaires, envoyés à l'App.
#[derive(Debug, Clone, PartialEq)]
pub enum FormResult {
    Named(NamingResult),
    Title(String),
    /// Écouter l'extrait de cet intervenant.
    Listen(String),
    DeleteVoiceprint { id: String, name: String },
    /// « Ils étaient N » (None = revenir au regroupement automatique), avec le titre déjà saisi.
    Regroup { remote: Option<usize>, title: String },
}

// ======================================================================= description du formulaire

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Naming,
    Title,
    Voiceprints,
}

/// Élément dessiné (coordonnées logiques, contenu non défilé).
#[derive(Debug, Clone)]
enum Item {
    Text { r: RECT, s: String, kind: FontKind, size: i32, color: Color, wrap: bool, right: bool },
    Card { r: RECT },
    Chip { r: RECT, color: Color },
    Field { r: RECT },
}

/// Couleur résolue au dessin (le thème peut changer).
#[derive(Debug, Clone, Copy)]
enum Color {
    Text,
    Text2,
    Text3,
    Ok,
    Speaker(usize),
}

impl Color {
    fn rgb(self, p: &theme::Palette) -> Rgb {
        match self {
            Color::Text => p.text,
            Color::Text2 => p.text_2,
            Color::Text3 => p.text_3,
            Color::Ok => p.ok,
            Color::Speaker(0) => theme::self_label_color(p),
            Color::Speaker(i) => theme::speaker_color(i, p),
        }
    }
}

#[derive(Debug, Clone)]
struct BtnSpec {
    label: String,
    style: ButtonStyle,
    /// Case à cocher : état.
    check: Option<bool>,
    action: BtnAction,
}

#[derive(Debug, Clone, PartialEq)]
enum BtnAction {
    Submit,
    Cancel,
    Toggle,
    Listen(String),
    Delete(String, String),
    Regroup(Option<usize>),
}

struct Form {
    kind: Kind,
    sink: EventSink,
    dpi: u32,
    header_title: String,
    header_sub: String,
    items: Vec<Item>,
    buttons: HashMap<i32, BtnSpec>,
    /// (id du champ, id de l'intervenant) ; le titre a l'id « titre ».
    edits: Vec<(String, HWND)>,
    /// Case de consentement de chaque intervenant : (id contrôle, id intervenant).
    consents: Vec<(i32, String)>,
    content_h: i32,
    scroll: i32,
    edit_brush: HBRUSH,
    edit_brush_color: Rgb,
}

thread_local! {
    static OPEN: RefCell<Vec<(Kind, HWND)>> = const { RefCell::new(Vec::new()) };
}

/// Tab / Entrée / Échap dans les formulaires ouverts (appelé par la boucle de messages).
pub fn is_form_message(msg: &MSG) -> bool {
    let hwnds: Vec<HWND> = OPEN.with(|o| o.borrow().iter().map(|(_, h)| *h).collect());
    hwnds.into_iter().any(|h| unsafe { IsDialogMessageW(h, msg).as_bool() })
}

/// Ferme tous les formulaires (sortie de l'appli).
pub fn close_all() {
    let hwnds: Vec<HWND> = OPEN.with(|o| o.borrow().iter().map(|(_, h)| *h).collect());
    for h in hwnds {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

fn close_kind(kind: &Kind) -> Option<RECT> {
    let h = OPEN.with(|o| o.borrow().iter().find(|(k, _)| k == kind).map(|(_, h)| *h))?;
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(h, &mut r);
        let _ = DestroyWindow(h);
    }
    Some(r)
}

// ======================================================================= construction

/// Constructeur de mise en page (px logiques).
struct Layout {
    width: i32,
    y: i32,
    items: Vec<Item>,
    buttons: Vec<(i32, RECT, BtnSpec)>,
    edits: Vec<(String, RECT, String)>,
    next_id: i32,
    measure: Box<dyn Fn(&str, i32, FontKind, i32) -> i32>,
}

impl Layout {
    fn new(width: i32) -> Self {
        // Mesure du texte au DPI 96 (logique) avec un DC d'écran.
        let measure = Box::new(|s: &str, w: i32, k: FontKind, sz: i32| -> i32 {
            unsafe {
                let dc = windows::Win32::Graphics::Gdi::GetDC(None);
                let c = Canvas { dc, dpi: 96, pal: *theme::current() };
                let h = c.measure(s, w, k, sz);
                windows::Win32::Graphics::Gdi::ReleaseDC(None, dc);
                h
            }
        });
        Self { width, y: HEADER_H + space::S5, items: Vec::new(), buttons: Vec::new(), edits: Vec::new(), next_id: ID_BASE, measure }
    }
    fn pad(&self) -> i32 {
        space::S5
    }
    fn text(&mut self, s: &str, x: i32, w: i32, kind: FontKind, sz: i32, color: Color) -> i32 {
        let h = (self.measure)(s, w, kind, sz).max(sz + 4);
        self.items.push(Item::Text { r: RECT { left: x, top: self.y, right: x + w, bottom: self.y + h }, s: s.into(), kind, size: sz, color, wrap: true, right: false });
        h
    }
    fn button(&mut self, r: RECT, label: &str, style: ButtonStyle, action: BtnAction, check: Option<bool>, id: Option<i32>) -> i32 {
        let id = id.unwrap_or_else(|| {
            self.next_id += 1;
            self.next_id
        });
        self.buttons.push((id, r, BtnSpec { label: label.into(), style, check, action }));
        id
    }
}

/// Écran de nommage (fin de réunion). Remplace un écran de nommage déjà ouvert.
pub fn open_naming(d: &NamingData, sink: EventSink) {
    let prev = close_kind(&Kind::Naming);
    let width = 640;
    let mut l = Layout::new(width);
    let pad = l.pad();
    let inner = width - pad * 2;
    // Titre
    l.items.push(Item::Text { r: RECT { left: pad, top: l.y, right: pad + inner, bottom: l.y + 18 }, s: "Titre de la réunion".into(), kind: FontKind::Strong, size: size::SMALL, color: Color::Text2, wrap: false, right: false });
    l.y += 22;
    let fr = RECT { left: pad, top: l.y, right: pad + inner, bottom: l.y + 36 };
    l.items.push(Item::Field { r: fr });
    l.edits.push(("titre".into(), fr, d.title.clone()));
    l.y += 36 + space::S4;
    let intro = "Donnez un nom à chaque intervenant. Ne cochez la case que si la personne a accepté que sa voix soit mémorisée : son empreinte vocale, chiffrée et conservée sur ce PC seulement, permettra de la reconnaître aux prochaines réunions.";
    let h = l.text(intro, pad, inner, FontKind::Text, size::SMALL, Color::Text3);
    l.y += h + space::S4;
    if d.speakers.is_empty() {
        let h = l.text("Aucun autre intervenant n'a été entendu sur le son de l'ordinateur.", pad, inner, FontKind::Text, size::BODY, Color::Text2);
        l.y += h + space::S4;
    } else if d.can_regroup {
        // « Ils étaient N » : refait le regroupement des voix sur les empreintes déjà calculées.
        let found = d.speakers.len();
        let how = match d.remote {
            Some(n) => format!("{n} interlocuteur{} distant{} imposé{}.", plural(n), plural(n), plural(n)),
            None => format!("{found} voix distincte{} trouvée{} automatiquement.", plural(found), plural(found)),
        };
        let h = l.text(&format!("{how} Si ce n'est pas le bon nombre de personnes au bout du fil :"), pad, inner, FontKind::Text, size::SMALL, Color::Text2);
        l.y += h + space::S2;
        let mut x = pad;
        for n in REGROUP_CHOICES {
            let label = format!("Ils étaient {n}");
            let bw = 112;
            let style = if d.remote == Some(n) { ButtonStyle::Primary } else { ButtonStyle::Secondary };
            l.button(RECT { left: x, top: l.y, right: x + bw, bottom: l.y + 32 }, &label, style, BtnAction::Regroup(Some(n)), None, None);
            x += bw + space::S2;
        }
        if d.remote.is_some() {
            l.button(RECT { left: x, top: l.y, right: x + 72, bottom: l.y + 32 }, "Auto", ButtonStyle::Quiet, BtnAction::Regroup(None), None, None);
        }
        l.y += 32 + space::S4;
    }
    let mut consents = Vec::new();
    for sp in &d.speakers {
        let top = l.y;
        let card_at = l.items.len();
        let cx = pad + space::S4;
        let cw = inner - space::S4 * 2;
        l.y += space::S4;
        // ligne 1 : pastille, étiquette, état de la reconnaissance
        l.items.push(Item::Chip { r: RECT { left: cx, top: l.y + 6, right: cx + 10, bottom: l.y + 16 }, color: Color::Speaker(sp.color_index) });
        let label = format!("{} · {}", sp.label, fmt_duration(sp.speech_seconds));
        l.items.push(Item::Text { r: RECT { left: cx + 18, top: l.y, right: cx + cw / 2, bottom: l.y + 22 }, s: label, kind: FontKind::Strong, size: size::BODY, color: Color::Speaker(sp.color_index), wrap: false, right: false });
        let (status, col) = match (&sp.matched, sp.best_score, sp.has_embedding) {
            (Some((n, s)), _, _) => (format!("Voix reconnue : {n} · {}", fmt_score(*s)), Color::Ok),
            (None, Some(s), _) => (format!("Voix non reconnue · meilleur score {}", fmt_score(s)), Color::Text3),
            (None, None, true) => ("Aucune voix mémorisée à comparer".into(), Color::Text3),
            (None, None, false) => ("Trop peu de parole pour une empreinte".into(), Color::Text3),
        };
        l.items.push(Item::Text { r: RECT { left: cx + cw / 2, top: l.y, right: cx + cw, bottom: l.y + 22 }, s: status, kind: FontKind::Mono, size: size::LABEL, color: col, wrap: false, right: true });
        l.y += 26;
        // ligne 2 : extrait
        if !sp.excerpt.is_empty() {
            let ex = format!("« {} »", sp.excerpt);
            let h = l.text(&ex, cx, cw, FontKind::Text, size::SMALL, Color::Text2).min(56);
            if let Some(Item::Text { r, .. }) = l.items.last_mut() {
                r.bottom = r.top + h;
            }
            l.y += h + space::S3;
        }
        // ligne 3 : écouter + nom
        let mut x = cx;
        if sp.can_listen {
            let bw = 104;
            l.button(RECT { left: x, top: l.y, right: x + bw, bottom: l.y + 32 }, "▶ Écouter", ButtonStyle::Secondary, BtnAction::Listen(sp.id.clone()), None, None);
            x += bw + space::S3;
        }
        l.items.push(Item::Text { r: RECT { left: x, top: l.y, right: x + 40, bottom: l.y + 32 }, s: "Nom".into(), kind: FontKind::Strong, size: size::SMALL, color: Color::Text2, wrap: false, right: false });
        x += 44;
        let fr = RECT { left: x, top: l.y, right: cx + cw, bottom: l.y + 32 };
        l.items.push(Item::Field { r: fr });
        l.edits.push((sp.id.clone(), fr, sp.name.clone()));
        l.y += 32 + space::S3;
        // ligne 4 : consentement
        if sp.has_embedding {
            let id = l.button(
                RECT { left: cx, top: l.y, right: cx + cw, bottom: l.y + 24 },
                "Cette personne a accepté que sa voix soit mémorisée",
                ButtonStyle::Quiet,
                BtnAction::Toggle,
                Some(false),
                None,
            );
            consents.push((id, sp.id.clone()));
            l.y += 24;
        }
        l.y += space::S4;
        // La carte est dessinée SOUS son contenu.
        l.items.insert(card_at, Item::Card { r: RECT { left: pad, top, right: pad + inner, bottom: l.y } });
        l.y += space::S3;
    }
    // pied
    l.y += space::S2;
    l.items.push(Item::Text { r: RECT { left: pad, top: l.y, right: pad + inner - 140, bottom: l.y + 36 }, s: "Le son de la réunion est effacé à la fin, 30 minutes au plus tard.".into(), kind: FontKind::Text, size: size::SMALL, color: Color::Text3, wrap: true, right: false });
    l.button(RECT { left: pad + inner - 120, top: l.y, right: pad + inner, bottom: l.y + 36 }, "Valider", ButtonStyle::Primary, BtnAction::Submit, None, Some(ID_OK));
    l.y += 36 + space::S5;
    create_form(Kind::Naming, "Nommez les intervenants", &format!("FIN DE LA RÉUNION · {}", d.summary), l, consents, prev, sink);
}

/// « 8 min 34 s », « 45 s » (durée de parole d'un intervenant).
fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s >= 60 { format!("{} min {:02} s", s / 60, s % 60) } else { format!("{s} s") }
}

fn plural(n: usize) -> &'static str {
    if n > 1 { "s" } else { "" }
}

fn fmt_score(s: f32) -> String {
    format!("{s:.2}").replace('.', ",")
}

/// Titre de la réunion (pendant la réunion).
pub fn open_title(current: &str, sink: EventSink) {
    let prev = close_kind(&Kind::Title);
    let width = 480;
    let mut l = Layout::new(width);
    let pad = l.pad();
    let inner = width - pad * 2;
    let fr = RECT { left: pad, top: l.y, right: pad + inner, bottom: l.y + 36 };
    l.items.push(Item::Field { r: fr });
    l.edits.push(("titre".into(), fr, current.into()));
    l.y += 36 + space::S5;
    let bw = 120;
    l.button(RECT { left: pad + inner - bw * 2 - space::S2, top: l.y, right: pad + inner - bw - space::S2, bottom: l.y + 36 }, "Annuler", ButtonStyle::Secondary, BtnAction::Cancel, None, Some(ID_CANCEL));
    l.button(RECT { left: pad + inner - bw, top: l.y, right: pad + inner, bottom: l.y + 36 }, "Enregistrer", ButtonStyle::Primary, BtnAction::Submit, None, Some(ID_OK));
    l.y += 36 + space::S5;
    create_form(Kind::Title, "Titre de la réunion", "RÉUNION", l, Vec::new(), prev, sink);
}

/// Empreintes vocales mémorisées (menu). Rouvert à jour après une suppression.
pub fn open_voiceprints(rows: &[VoiceprintRow], folder: &str, sink: EventSink) {
    let prev = close_kind(&Kind::Voiceprints);
    let width = 560;
    let mut l = Layout::new(width);
    let pad = l.pad();
    let inner = width - pad * 2;
    let intro = format!(
        "Voix mémorisées avec l'accord des personnes, pour les reconnaître en réunion. Chiffrées pour votre compte Windows (DPAPI) dans {folder}, jamais envoyées ailleurs."
    );
    let h = l.text(&intro, pad, inner, FontKind::Text, size::SMALL, Color::Text3);
    l.y += h + space::S4;
    if rows.is_empty() {
        let h = l.text("Aucune empreinte vocale mémorisée.", pad, inner, FontKind::Text, size::BODY, Color::Text2);
        l.y += h + space::S4;
    }
    for r in rows {
        let top = l.y;
        let card_at = l.items.len();
        l.y += space::S3;
        l.items.push(Item::Text { r: RECT { left: pad + space::S4, top: l.y, right: pad + inner - 140, bottom: l.y + 20 }, s: r.name.clone(), kind: FontKind::Strong, size: size::BODY, color: Color::Text, wrap: false, right: false });
        l.items.push(Item::Text { r: RECT { left: pad + space::S4, top: l.y + 22, right: pad + inner - 140, bottom: l.y + 40 }, s: r.detail.clone(), kind: FontKind::Mono, size: size::LABEL, color: Color::Text3, wrap: false, right: false });
        let bw = 112;
        l.button(
            RECT { left: pad + inner - space::S4 - bw, top: l.y + 4, right: pad + inner - space::S4, bottom: l.y + 36 },
            "Supprimer",
            ButtonStyle::Danger,
            BtnAction::Delete(r.id.clone(), r.name.clone()),
            None,
            None,
        );
        l.y += 40 + space::S3;
        l.items.insert(card_at, Item::Card { r: RECT { left: pad, top, right: pad + inner, bottom: l.y } });
        l.y += space::S2;
    }
    l.y += space::S3;
    let bw = 120;
    l.button(RECT { left: pad + inner - bw, top: l.y, right: pad + inner, bottom: l.y + 36 }, "Fermer", ButtonStyle::Secondary, BtnAction::Cancel, None, Some(ID_CANCEL));
    l.y += 36 + space::S5;
    create_form(Kind::Voiceprints, "Empreintes vocales", "MODE RÉUNION", l, Vec::new(), prev, sink);
}

fn create_form(kind: Kind, title: &str, sub: &str, l: Layout, consents: Vec<(i32, String)>, prev: Option<RECT>, sink: EventSink) {
    theme::load_fonts();
    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: paint::exe_hicon(paint::icon_sizes().0).unwrap_or_default(),
            hIconSm: paint::exe_hicon(paint::icon_sizes().1).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let dpi = GetDpiForSystem().max(96);
        let p = |v: i32| theme::px(v, dpi);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN | WS_VSCROLL;
        let mut wr = RECT { left: 0, top: 0, right: p(l.width), bottom: p(l.y) };
        let _ = AdjustWindowRectEx(&mut wr, style, false, WINDOW_EX_STYLE(0));
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let w = wr.right - wr.left;
        let h = (wr.bottom - wr.top).min(work.bottom - work.top - p(24));
        let (x, y) = match prev {
            Some(r) => (r.left, r.top),
            None => ((work.left + work.right - w) / 2, (work.top + work.bottom - h) / 2),
        };
        let x = paint::place_x(x);
        let form = Box::into_raw(Box::new(RefCell::new(Form {
            kind: kind.clone(),
            sink,
            dpi,
            header_title: title.into(),
            header_sub: sub.into(),
            items: l.items,
            buttons: HashMap::new(),
            edits: Vec::new(),
            consents,
            content_h: p(l.y),
            scroll: 0,
            edit_brush: HBRUSH::default(),
            edit_brush_color: Rgb(0, 0, 0),
        })));
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            &HSTRING::from(format!("Sooavoice — {title}")),
            style,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            Some(form as *const core::ffi::c_void),
        ) else {
            drop(Box::from_raw(form));
            return;
        };
        paint::style_caption(hwnd, theme::current().dark);
        let text_font = theme::font(FontKind::Text, p(size::BODY));
        let mut first_edit: Option<HWND> = None;
        {
            let mut f = (*form).borrow_mut();
            for (key, r, text) in l.edits {
                let inset = p(space::S3);
                let fh = p(r.bottom - r.top);
                let eh = p(size::BODY + 6);
                if let Ok(e) = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("EDIT"),
                    &HSTRING::from(text),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                    p(r.left) + inset,
                    p(r.top) + (fh - eh) / 2,
                    p(r.right - r.left) - inset * 2,
                    eh,
                    Some(hwnd),
                    None,
                    Some(hinst.into()),
                    None,
                ) {
                    SendMessageW(e, WM_SETFONT, Some(WPARAM(text_font.0 as usize)), Some(LPARAM(1)));
                    SendMessageW(e, EM_SETLIMITTEXT, Some(WPARAM(120)), None);
                    first_edit.get_or_insert(e);
                    f.edits.push((key, e));
                }
            }
            for (id, r, spec) in l.buttons {
                let _ = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("BUTTON"),
                    &HSTRING::from(spec.label.as_str()),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                    p(r.left),
                    p(r.top),
                    p(r.right - r.left),
                    p(r.bottom - r.top),
                    Some(hwnd),
                    Some(HMENU(id as isize as *mut core::ffi::c_void)),
                    Some(hinst.into()),
                    None,
                );
                f.buttons.insert(id, spec);
            }
        }
        update_scrollbar(hwnd, &mut (*form).borrow_mut());
        OPEN.with(|o| o.borrow_mut().push((kind, hwnd)));
        // Affiché sans activation : l'utilisateur clique dedans quand il est prêt.
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        if let Some(e) = first_edit {
            // Le focus ira au premier champ quand la fenêtre sera activée.
            let _ = SetPropW(hwnd, w!("sv_first"), Some(windows::Win32::Foundation::HANDLE(e.0)));
        }
    }
}

// ======================================================================= procédure

fn form_of(hwnd: HWND) -> Option<&'static RefCell<Form>> {
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<Form>;
    // SAFETY : posé à WM_NCCREATE, libéré à WM_NCDESTROY.
    (!p.is_null()).then(|| unsafe { &*p })
}

fn update_scrollbar(hwnd: HWND, f: &mut Form) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
        let si = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS | SIF_DISABLENOSCROLL,
            nMin: 0,
            nMax: f.content_h,
            nPage: rc.bottom.max(1) as u32,
            nPos: f.scroll,
            nTrackPos: 0,
        };
        SetScrollInfo(hwnd, SB_VERT, &si, true);
        let need = f.content_h > rc.bottom;
        let _ = ShowScrollBar(hwnd, SB_VERT, need);
    }
}

fn scroll_to(hwnd: HWND, f: &mut Form, target: i32) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    let max = (f.content_h - rc.bottom).max(0);
    let t = target.clamp(0, max);
    let dy = f.scroll - t;
    if dy == 0 {
        return;
    }
    f.scroll = t;
    unsafe {
        let _ = ScrollWindowEx(hwnd, 0, dy, None, None, None, None, SCROLL_WINDOW_FLAGS(SW_SCROLLCHILDREN.0 | SW_INVALIDATE.0 | SW_ERASE.0));
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    update_scrollbar(hwnd, f);
}

fn paint_form(hwnd: HWND, f: &Form, target: Option<HDC>) {
    let pal = *theme::current();
    let draw = |c: &Canvas, rc: RECT| {
        let p = |v: i32| c.px(v);
        let off = f.scroll;
        let tr = |r: RECT| RECT { left: p(r.left), top: p(r.top) - off, right: p(r.right), bottom: p(r.bottom) - off };
        // en-tête nuit
        let head = RECT { left: 0, top: -off, right: rc.right, bottom: p(HEADER_H) - off };
        c.night_header(head);
        c.wordmark(p(space::S5), p(16) - off, 16);
        c.text(&f.header_sub, RECT { left: p(space::S5), top: p(40) - off, right: rc.right - p(space::S5), bottom: p(56) - off }, FontKind::Mono, size::LABEL, brand::ON_NIGHT_ACCENT, LINE);
        c.text(&f.header_title, RECT { left: p(space::S5), top: p(54) - off, right: rc.right - p(space::S5), bottom: p(HEADER_H - 6) - off }, FontKind::Strong, size::HEADING, brand::ON_NIGHT, LINE);
        for it in &f.items {
            match it {
                Item::Card { r } => c.round_rect(tr(*r), theme::radius::MD, Some(pal.surface), Some(pal.line)),
                Item::Field { r } => c.round_rect(tr(*r), theme::radius::SM, Some(pal.surface), Some(pal.line_strong)),
                Item::Chip { r, color } => {
                    let col = match color {
                        Color::Speaker(0) => theme::SELF_CHIP,
                        other => other.rgb(&pal),
                    };
                    c.dot(tr(*r), col);
                }
                Item::Text { r, s, kind, size, color, wrap, right } => {
                    let flags = if *right {
                        windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(LINE.0 & !windows::Win32::Graphics::Gdi::DT_LEFT.0 | DT_RIGHT.0)
                    } else if *wrap {
                        LEFT_WRAP
                    } else {
                        LINE
                    };
                    c.text(s, tr(*r), *kind, *size, color.rgb(&pal), flags);
                }
            }
        }
    };
    match target {
        Some(hdc) => paint::render_to(hwnd, hdc, f.dpi, pal, draw),
        None => paint::paint_buffered(hwnd, f.dpi, pal, draw),
    }
}

fn draw_button(f: &Form, dis: &DRAWITEMSTRUCT) {
    let Some(spec) = f.buttons.get(&(dis.CtlID as i32)) else { return };
    let pal = *theme::current();
    let c = Canvas { dc: dis.hDC, dpi: f.dpi, pal };
    let r = dis.rcItem;
    // Fond : celui de la carte (cases) ou de la fenêtre.
    let under = if spec.check.is_some() || matches!(spec.action, BtnAction::Listen(_) | BtnAction::Delete(..)) { pal.surface } else { pal.bg };
    c.fill(r, under);
    let focused = dis.itemState.0 & ODS_FOCUS.0 != 0;
    let pressed = dis.itemState.0 & ODS_SELECTED.0 != 0;
    match spec.check {
        Some(on) => c.checkbox(r, &spec.label, on, focused),
        None => {
            c.button(r, &spec.label, spec.style, pressed);
            if focused {
                c.round_rect(r, theme::radius::SM, None, Some(pal.focus));
            }
        }
    }
    let _: HDC = dis.hDC;
}

fn submit(hwnd: HWND, cell: &RefCell<Form>) {
    let (kind, sink, values, consents) = {
        let f = cell.borrow();
        let values: Vec<(String, String)> = f.edits.iter().map(|(k, h)| (k.clone(), window_text(*h))).collect();
        let consents: Vec<(String, bool)> =
            f.consents.iter().map(|(id, sp)| (sp.clone(), f.buttons.get(id).and_then(|b| b.check).unwrap_or(false))).collect();
        (f.kind.clone(), f.sink.clone(), values, consents)
    };
    let title = values.iter().find(|(k, _)| k == "titre").map(|(_, v)| v.trim().to_string()).unwrap_or_default();
    let res = match kind {
        Kind::Title => Some(FormResult::Title(title)),
        Kind::Naming => Some(FormResult::Named(NamingResult {
            title,
            entries: values
                .iter()
                .filter(|(k, _)| k != "titre")
                .map(|(k, v)| (k.clone(), v.trim().to_string(), consents.iter().find(|(s, _)| s == k).map(|(_, c)| *c).unwrap_or(false)))
                .collect(),
        })),
        Kind::Voiceprints => None,
    };
    if let Some(r) = res {
        sink.send(AppEvent::Form(r));
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

fn window_text(h: HWND) -> String {
    unsafe {
        let n = GetWindowTextLengthW(h).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(h, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..got])
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let Some(cell) = form_of(hwnd) else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                if let Ok(f) = cell.try_borrow() {
                    paint_form(hwnd, &f, None);
                } else {
                    return DefWindowProcW(hwnd, msg, wp, lp);
                }
                LRESULT(0)
            }
            WM_PRINTCLIENT => {
                if let Ok(f) = cell.try_borrow() {
                    paint_form(hwnd, &f, Some(HDC(wp.0 as *mut core::ffi::c_void)));
                }
                LRESULT(0)
            }
            WM_ACTIVATE => {
                // Première activation : focus sur le premier champ.
                if (wp.0 & 0xFFFF) != 0 {
                    let first = GetPropW(hwnd, w!("sv_first"));
                    if !first.is_invalid() {
                        let _ = RemovePropW(hwnd, w!("sv_first"));
                        let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(HWND(first.0)));
                        return LRESULT(0);
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_CTLCOLOREDIT => {
                let Ok(mut f) = cell.try_borrow_mut() else { return DefWindowProcW(hwnd, msg, wp, lp) };
                let pal = theme::current();
                let dc = HDC(wp.0 as *mut core::ffi::c_void);
                SetTextColor(dc, pal.text.colorref());
                SetBkColor(dc, pal.surface.colorref());
                if f.edit_brush.is_invalid() || f.edit_brush_color != pal.surface {
                    if !f.edit_brush.is_invalid() {
                        let _ = DeleteObject(f.edit_brush.into());
                    }
                    f.edit_brush = CreateSolidBrush(pal.surface.colorref());
                    f.edit_brush_color = pal.surface;
                }
                LRESULT(f.edit_brush.0 as isize)
            }
            WM_DRAWITEM => {
                let dis = &*(lp.0 as *const DRAWITEMSTRUCT);
                if let Ok(f) = cell.try_borrow() {
                    draw_button(&f, dis);
                }
                LRESULT(1)
            }
            WM_COMMAND => {
                let id = (wp.0 & 0xFFFF) as i32;
                let code = ((wp.0 >> 16) & 0xFFFF) as u32;
                if code != BN_CLICKED as u32 && id != ID_OK && id != ID_CANCEL {
                    return DefWindowProcW(hwnd, msg, wp, lp);
                }
                let action = cell.try_borrow().ok().and_then(|f| f.buttons.get(&id).map(|b| b.action.clone()));
                let kind = cell.try_borrow().map(|f| f.kind.clone()).ok();
                let action = action.or(match id {
                    ID_OK => Some(BtnAction::Submit),
                    ID_CANCEL => Some(BtnAction::Cancel),
                    _ => None,
                });
                match action {
                    Some(BtnAction::Submit) => submit(hwnd, cell),
                    Some(BtnAction::Cancel) => {
                        // Échap sur l'écran de nommage = valider tel quel (rien n'est perdu).
                        if kind == Some(Kind::Naming) {
                            submit(hwnd, cell);
                        } else {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    Some(BtnAction::Toggle) => {
                        if let Ok(mut f) = cell.try_borrow_mut()
                            && let Some(b) = f.buttons.get_mut(&id)
                        {
                            b.check = b.check.map(|c| !c);
                        }
                        if let Ok(h) = GetDlgItem(Some(hwnd), id) {
                            let _ = InvalidateRect(Some(h), None, false);
                        }
                    }
                    Some(BtnAction::Regroup(n)) => {
                        // L'App rouvre l'écran (à la même place) avec le nouveau regroupement.
                        if let Ok(f) = cell.try_borrow() {
                            let title = f.edits.iter().find(|(k, _)| k == "titre").map(|(_, h)| window_text(*h).trim().to_string()).unwrap_or_default();
                            f.sink.send(AppEvent::Form(FormResult::Regroup { remote: n, title }));
                        }
                    }
                    Some(BtnAction::Listen(sp)) => {
                        if let Ok(f) = cell.try_borrow() {
                            f.sink.send(AppEvent::Form(FormResult::Listen(sp)));
                        }
                    }
                    Some(BtnAction::Delete(id, name)) => {
                        let ok = MessageBoxW(
                            Some(hwnd),
                            &HSTRING::from(format!("Supprimer l'empreinte vocale de « {name} » ? Elle ne sera plus reconnue aux prochaines réunions.")),
                            w!("Sooavoice"),
                            MB_OKCANCEL | MB_ICONQUESTION,
                        );
                        if ok == IDOK
                            && let Ok(f) = cell.try_borrow()
                        {
                            f.sink.send(AppEvent::Form(FormResult::DeleteVoiceprint { id, name }));
                        }
                    }
                    None => {}
                }
                LRESULT(0)
            }
            0x0400 /* DM_GETDEFID */ => LRESULT(((0x534Bu32 << 16) | ID_OK as u32) as isize),
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                if let Ok(mut f) = cell.try_borrow_mut() {
                    let step = theme::px(48, f.dpi);
                    let t = f.scroll - delta * step / 120;
                    scroll_to(hwnd, &mut f, t);
                }
                LRESULT(0)
            }
            WM_VSCROLL => {
                if let Ok(mut f) = cell.try_borrow_mut() {
                    let mut si = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_ALL, ..Default::default() };
                    let _ = GetScrollInfo(hwnd, SB_VERT, &mut si);
                    let line = theme::px(40, f.dpi);
                    let t = match SCROLLBAR_COMMAND((wp.0 & 0xFFFF) as i32) {
                        SB_LINEUP => f.scroll - line,
                        SB_LINEDOWN => f.scroll + line,
                        SB_PAGEUP => f.scroll - si.nPage as i32,
                        SB_PAGEDOWN => f.scroll + si.nPage as i32,
                        SB_THUMBTRACK | SB_THUMBPOSITION => si.nTrackPos,
                        _ => f.scroll,
                    };
                    scroll_to(hwnd, &mut f, t);
                }
                LRESULT(0)
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED => {
                paint::style_caption(hwnd, theme::current().dark);
                let _ = InvalidateRect(Some(hwnd), None, true);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_CLOSE => {
                let kind = cell.try_borrow().map(|f| f.kind.clone()).ok();
                if kind == Some(Kind::Naming) {
                    // Fermer l'écran de nommage = valider ce qui est saisi (les cases cochées comprises).
                    submit(hwnd, cell);
                } else {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                OPEN.with(|o| o.borrow_mut().retain(|(_, h)| *h != hwnd));
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_NCDESTROY => {
                let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RefCell<Form>;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                if !p.is_null() {
                    let f = Box::from_raw(p);
                    let b = f.borrow().edit_brush;
                    if !b.is_invalid() {
                        let _ = DeleteObject(b.into());
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            _ => {
                let _ = GetDpiForWindow(hwnd);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Écran de nommage piloté par messages (hors écran, sans activation) : nom saisi, case de
    /// consentement cochée pour un seul intervenant, validation → résultat attendu.
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn nommage_saisie_case_et_validation() {
        use crate::ui::meeting_window::tests::pump;
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        let sp = |i: usize| NamingSpeaker {
            id: format!("s{i}"),
            label: format!("Intervenant {i}"),
            color_index: i,
            name: String::new(),
            matched: None,
            best_score: None,
            has_embedding: true,
            excerpt: "Bonjour.".into(),
            can_listen: false,
            speech_seconds: 12.0,
        };
        let (tx, rx) = crossbeam_channel::unbounded();
        open_naming(&NamingData { title: "Réunion".into(), summary: "1 min".into(), speakers: vec![sp(1), sp(2)], remote: None, can_regroup: true }, EventSink::detached(tx));
        pump(150);
        let h = OPEN.with(|o| o.borrow().last().map(|(_, h)| *h)).unwrap();
        let (edits, consents) = {
            let cell = form_of(h).unwrap();
            let f = cell.borrow();
            (f.edits.clone(), f.consents.clone())
        };
        unsafe {
            for (k, e) in &edits {
                let v = match k.as_str() { "titre" => "Point budget", "s1" => "Marc", _ => "Léa" };
                let _ = SetWindowTextW(*e, &HSTRING::from(v));
            }
            // Case de s2 cochée (clic simulé), puis Valider (Entrée = IDOK).
            let (id, _) = consents.iter().find(|(_, s)| s == "s2").cloned().unwrap();
            SendMessageW(h, WM_COMMAND, Some(WPARAM(id as usize)), Some(LPARAM(0)));
            SendMessageW(h, WM_COMMAND, Some(WPARAM(ID_OK as usize)), Some(LPARAM(0)));
        }
        pump(50);
        paint::OFFSCREEN.with(|o| o.set(false));
        let got = rx.try_iter().find_map(|e| match e {
            AppEvent::Form(FormResult::Named(n)) => Some(n),
            _ => None,
        });
        assert_eq!(
            got,
            Some(NamingResult {
                title: "Point budget".into(),
                entries: vec![("s1".into(), "Marc".into(), false), ("s2".into(), "Léa".into(), true)],
            })
        );
        assert!(OPEN.with(|o| o.borrow().is_empty()), "l'écran de nommage doit être fermé");
    }

    /// « Ils étaient 1 » : renvoie le regroupement demandé avec le titre déjà saisi, sans fermer
    /// l'écran (l'App le rouvre à la même place).
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn nommage_ils_etaient_n() {
        use crate::ui::meeting_window::tests::pump;
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        let sp = |i: usize| NamingSpeaker {
            id: format!("s{i}"),
            label: format!("Intervenant {i}"),
            color_index: i,
            name: String::new(),
            matched: None,
            best_score: None,
            has_embedding: true,
            excerpt: "Bonjour.".into(),
            can_listen: false,
            speech_seconds: 30.0,
        };
        let (tx, rx) = crossbeam_channel::unbounded();
        open_naming(&NamingData { title: "Réunion".into(), summary: "1 min".into(), speakers: vec![sp(1), sp(2), sp(3)], remote: None, can_regroup: true }, EventSink::detached(tx));
        pump(150);
        let h = OPEN.with(|o| o.borrow().last().map(|(_, h)| *h)).unwrap();
        let (edits, regroup_id) = {
            let cell = form_of(h).unwrap();
            let f = cell.borrow();
            let id = f.buttons.iter().find(|(_, b)| b.action == BtnAction::Regroup(Some(1))).map(|(id, _)| *id);
            (f.edits.clone(), id)
        };
        let regroup_id = regroup_id.expect("bouton « Ils étaient 1 » absent");
        unsafe {
            let (_, t) = edits.iter().find(|(k, _)| k == "titre").unwrap();
            let _ = SetWindowTextW(*t, &HSTRING::from("Point Marc"));
            SendMessageW(h, WM_COMMAND, Some(WPARAM(regroup_id as usize)), Some(LPARAM(0)));
        }
        pump(50);
        let got = rx.try_iter().find_map(|e| match e {
            AppEvent::Form(f @ FormResult::Regroup { .. }) => Some(f),
            _ => None,
        });
        assert_eq!(got, Some(FormResult::Regroup { remote: Some(1), title: "Point Marc".into() }));
        assert!(OPEN.with(|o| !o.borrow().is_empty()), "l'écran reste ouvert jusqu'à sa réouverture");
        close_all();
        pump(50);
        paint::OFFSCREEN.with(|o| o.set(false));
    }

    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn apercu_ecran_de_nommage() {
        use crate::ui::meeting_window::tests::{apercu_dir, pump};
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        let sp = |i: usize, name: &str, matched: Option<(&str, f32)>, best: Option<f32>, emb: bool, ex: &str| NamingSpeaker {
            id: format!("s{i}"),
            label: format!("Intervenant {i}"),
            color_index: i,
            name: name.into(),
            matched: matched.map(|(n, s)| (n.to_string(), s)),
            best_score: best,
            has_embedding: emb,
            excerpt: ex.into(),
            can_listen: true,
            speech_seconds: 95.0 * i as f64,
        };
        let data = NamingData {
            title: "Point hebdo produit".into(),
            summary: "52 min · 3 intervenants".into(),
            speakers: vec![
                sp(1, "Marc", Some(("Marc", 0.91)), Some(0.91), true, "Pour le développement, on a pris un peu de retard sur le formulaire de contact."),
                sp(2, "", None, Some(0.43), true, "J'ai fait trois propositions de bannières. Je les présente en fin de semaine, avec deux variantes de couleurs pour chacune."),
                sp(3, "", None, None, false, "Oui."),
            ],
            remote: None,
            can_regroup: true,
        };
        for dark in [false, true] {
            theme::force_dark(Some(dark));
            let (tx, _rx) = crossbeam_channel::unbounded();
            open_naming(&data, EventSink::detached(tx.clone()));
            pump(400);
            let h = OPEN.with(|o| o.borrow().last().map(|(_, h)| *h)).unwrap();
            paint::capture_png(h, &apercu_dir().join(format!("nommage-{}.png", if dark { "sombre" } else { "clair" }))).unwrap();
            open_voiceprints(
                &[VoiceprintRow { id: "a".into(), name: "Marc".into(), detail: "3 réunions · mise à jour le 02/11/2026".into() }],
                r"C:\Users\…\AppData\Local\Sooavoice\voix",
                EventSink::detached(tx),
            );
            pump(300);
            let h = OPEN.with(|o| o.borrow().last().map(|(_, h)| *h)).unwrap();
            paint::capture_png(h, &apercu_dir().join(format!("empreintes-{}.png", if dark { "sombre" } else { "clair" }))).unwrap();
            close_all();
            pump(50);
        }
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
    }

    #[test]
    fn score_a_la_francaise() {
        assert_eq!(fmt_score(0.8149), "0,81");
        assert_eq!(fmt_duration(514.4), "8 min 34 s");
        assert_eq!(fmt_duration(9.6), "10 s");
    }
}

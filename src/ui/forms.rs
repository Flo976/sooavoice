//! Formulaires du mode réunion, aux couleurs de la charte : « Qui parlait ? » (fin de réunion),
//! titre de la réunion, voix mémorisées.
//!
//! La fenêtre dessine ses parties fixes : étapes en haut, texte et boutons en bas. Le contenu est dans
//! une fenêtre enfant (`BODY_CLASS`) qui défile seule : sur un petit écran, les boutons du bas restent
//! visibles, et rien ne passe par-dessus.
//!
//! Champs de saisie = contrôles EDIT Windows (saisie, sélection, Ctrl+C/V natifs) ; boutons, choix et
//! cases à cocher = boutons `BS_OWNERDRAW` dessinés par `paint` (focusables au clavier : Tab,
//! Espace, Entrée). Les formulaires s'affichent SANS prendre le focus : un clic dedans les active.

use crate::types::{AppEvent, EventSink};
use crate::ui::paint::{self, ButtonStyle, Canvas, FOCUS_MARGIN, Icon, LINE, LINE_CENTER};
use crate::ui::theme::{self, FontKind, Rgb, size, space};
use std::cell::RefCell;
use std::collections::HashMap;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{HDC, InvalidateRect, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RedrawWindow, SetBkColor, SetTextColor};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, EM_SETLIMITTEXT, ODS_FOCUS, ODS_SELECTED, SetScrollInfo, ShowScrollBar};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const CLASS: PCWSTR = w!("SooavoiceForm");
const BODY_CLASS: PCWSTR = w!("SooavoiceFormBody");
const PAD: i32 = space::S5;
/// Hauteur des champs et des boutons (px logiques).
const FIELD_H: i32 = 36;
const BTN_PAD: i32 = 16;
/// Étapes de la fin de réunion.
const STEPS_H: i32 = 41;
const STEPS: [&str; 3] = ["Qui parlait ?", "Mots à vérifier (facultatif)", "Terminé"];
/// Fenêtre de fin de réunion (l'étape des mots s'ouvre à la même taille).
const NAMING_W: i32 = 760;
const NAMING_H: i32 = 700;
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

/// Nombres de personnes à distance proposés à l'écran de nommage (en plus d'« Auto »).
pub const REGROUP_CHOICES: [usize; 4] = [1, 2, 3, 4];

/// Résultat du nommage : (id, nom saisi, consentement à la mémorisation).
#[derive(Debug, Clone, PartialEq)]
pub struct NamingResult {
    pub title: String,
    pub entries: Vec<(String, String, bool)>,
    /// Place de l'écran validé par son bouton : la suite s'ouvre là. None : écran fermé (croix, Échap),
    /// l'utilisateur a voulu en rester là.
    pub suite: Option<(i32, i32, i32, i32)>,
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
    /// « Personnes à distance » (None = revenir au regroupement automatique), avec le titre déjà saisi.
    Regroup { remote: Option<usize>, title: String },
}

// ======================================================================= description du formulaire

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Naming,
    Title,
    Voiceprints,
}

/// Élément dessiné (px logiques, dans le contenu non défilé).
#[derive(Debug, Clone)]
enum Item {
    /// Texte replié (déjà mesuré) ou sur une ligne.
    Text { r: RECT, s: String, kind: FontKind, size: i32, color: Color, wrap: bool },
    Card { r: RECT },
    /// Filet entre deux lignes d'une carte.
    Rule { r: RECT },
    /// Pastille d'un intervenant.
    Chip { r: RECT, speaker: usize },
    /// Cadre d'un champ (`key` = celui de `Form::edits`).
    Field { r: RECT, key: String },
    /// Cadre d'un choix en ligne.
    Frame { r: RECT },
    /// Étiquette verte.
    Tag { r: RECT, s: String },
}

/// Couleur résolue au dessin (le thème peut changer).
#[derive(Debug, Clone, Copy)]
enum Color {
    Text,
    Text2,
    Text3,
}

impl Color {
    fn rgb(self, p: &theme::Palette) -> Rgb {
        match self {
            Color::Text => p.text,
            Color::Text2 => p.text_2,
            Color::Text3 => p.text_3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Look {
    Button(ButtonStyle, Option<Icon>),
    /// Case à cocher : état.
    Check(bool),
    /// Valeur d'un choix en ligne : choisie ou non.
    Segment(bool),
}

#[derive(Debug, Clone)]
struct BtnSpec {
    label: String,
    look: Look,
    action: BtnAction,
    /// Posé sur une carte (fond `surface`) ou sur la fenêtre (`bg`).
    on_card: bool,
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
    /// Fenêtre enfant qui porte le contenu et défile.
    body: HWND,
    items: Vec<Item>,
    buttons: HashMap<i32, BtnSpec>,
    /// Boutons du bas, de droite à gauche : (contrôle, largeur en px physiques).
    footer: Vec<(HWND, i32)>,
    footer_text: String,
    /// (id du champ, contrôle) ; le titre a l'id « titre », les autres celui de l'intervenant.
    edits: Vec<(String, HWND)>,
    /// Case de consentement de chaque intervenant : (id contrôle, id intervenant).
    consents: Vec<(i32, String)>,
    content_h: i32,
    scroll: i32,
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

/// Constructeur de mise en page (px logiques, textes mesurés au DPI réel).
struct Layout {
    width: i32,
    dpi: u32,
    y: i32,
    items: Vec<Item>,
    buttons: Vec<(i32, RECT, BtnSpec)>,
    /// (id, cadre, texte, aide affichée quand il est vide).
    edits: Vec<(String, RECT, String, String)>,
    /// Boutons du bas, de droite à gauche.
    footer: Vec<(i32, BtnSpec)>,
    footer_text: String,
    next_id: i32,
}

impl Layout {
    fn new(width: i32) -> Self {
        theme::load_fonts();
        // SAFETY : simple lecture.
        let dpi = unsafe { GetDpiForSystem() }.max(96);
        Self { width, dpi, y: 18, items: Vec::new(), buttons: Vec::new(), edits: Vec::new(), footer: Vec::new(), footer_text: String::new(), next_id: ID_BASE }
    }
    fn inner(&self) -> i32 {
        self.width - 2 * PAD
    }
    fn text_width(&self, s: &str, kind: FontKind, sz: i32) -> i32 {
        paint::measuring(self.dpi, |c| theme::logical(c.text_width(s, kind, sz), self.dpi))
    }
    fn button_width(&self, label: &str, icon: Option<Icon>, pad: i32) -> i32 {
        paint::measuring(self.dpi, |c| theme::logical(c.button_width(label, icon, pad), self.dpi))
    }
    /// Texte replié sous le précédent.
    fn text(&mut self, s: &str, x: i32, w: i32, kind: FontKind, sz: i32, color: Color) {
        let h = paint::measuring(self.dpi, |c| theme::logical(c.measure(s, c.px(w), kind, sz), self.dpi));
        self.items.push(Item::Text { r: RECT { left: x, top: self.y, right: x + w, bottom: self.y + h }, s: s.into(), kind, size: sz, color, wrap: true });
        self.y += h;
    }
    /// Texte sur une ligne, sans avancer.
    fn line(&mut self, s: &str, r: RECT, kind: FontKind, sz: i32, color: Color) {
        self.items.push(Item::Text { r, s: s.into(), kind, size: sz, color, wrap: false });
    }
    fn field(&mut self, r: RECT, key: &str, text: &str, help: &str) {
        self.items.push(Item::Field { r, key: key.into() });
        self.edits.push((key.into(), r, text.into(), help.into()));
    }
    fn button(&mut self, r: RECT, label: &str, look: Look, action: BtnAction, on_card: bool) -> i32 {
        self.next_id += 1;
        self.buttons.push((self.next_id, r, BtnSpec { label: label.into(), look, action, on_card }));
        self.next_id
    }
    /// Bouton du bas ; le premier ajouté est le plus à droite.
    fn footer(&mut self, id: i32, label: &str, style: ButtonStyle, action: BtnAction) {
        self.footer.push((id, BtnSpec { label: label.into(), look: Look::Button(style, None), action, on_card: false }));
    }
}

/// Amène devant l'écran de nommage déjà ouvert, avec ce qui y est saisi. Faux : il n'y en a pas.
pub fn montrer_nommage() -> bool {
    let Some(h) = OPEN.with(|o| o.borrow().iter().find(|(k, _)| *k == Kind::Naming).map(|(_, h)| *h)) else { return false };
    // SAFETY : fenêtre de ce thread, encore ouverte (retirée de la liste à sa destruction).
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
    }
    true
}

/// Écran de nommage (fin de réunion). Remplace un écran de nommage déjà ouvert.
pub fn open_naming(d: &NamingData, sink: EventSink) {
    let prev = close_kind(&Kind::Naming);
    let mut l = Layout::new(NAMING_W);
    let (inner, right) = (l.inner(), PAD + l.inner());
    let label_h = size::line(size::BODY);
    // Titre et, à droite, nombre de personnes : refait le regroupement des voix sur les empreintes
    // déjà calculées.
    let (label_y, field_y) = (l.y, l.y + label_h + 4);
    let mut title_right = right;
    if d.can_regroup && !d.speakers.is_empty() {
        let label = "Personnes à distance";
        let choices: Vec<(Option<usize>, String)> =
            std::iter::once((None, "Auto".to_string())).chain(REGROUP_CHOICES.iter().map(|n| (Some(*n), n.to_string()))).collect();
        let widths: Vec<i32> = choices.iter().map(|(_, t)| l.text_width(t, FontKind::Strong, size::SMALL) + 24).collect();
        let w = (widths.iter().sum::<i32>() + 6).max(l.text_width(label, FontKind::Strong, size::BODY));
        let left = right - w;
        l.line(label, RECT { left, top: label_y, right, bottom: label_y + label_h }, FontKind::Strong, size::BODY, Color::Text);
        l.items.push(Item::Frame { r: RECT { left, top: field_y, right: left + widths.iter().sum::<i32>() + 6, bottom: field_y + FIELD_H } });
        let mut x = left + 3;
        for ((n, text), w) in choices.into_iter().zip(widths) {
            l.button(RECT { left: x, top: field_y + 3, right: x + w, bottom: field_y + FIELD_H - 3 }, &text, Look::Segment(d.remote == n), BtnAction::Regroup(n), false);
            x += w;
        }
        title_right = left - 10;
    }
    l.line("Titre", RECT { left: PAD, top: label_y, right: title_right, bottom: label_y + label_h }, FontKind::Strong, size::BODY, Color::Text);
    l.field(RECT { left: PAD, top: field_y, right: title_right, bottom: field_y + FIELD_H }, "titre", &d.title, "Réunion");
    l.y = field_y + FIELD_H + space::S4;

    if d.speakers.is_empty() {
        l.text("Aucune autre personne n'a été entendue sur le son de l'ordinateur.", PAD, inner, FontKind::Text, size::BODY, Color::Text2);
        l.y += space::S4;
    }
    let mut consents = Vec::new();
    let (cx, cr) = (PAD + space::S4, right - space::S4);
    let card_top = l.y;
    for (i, sp) in d.speakers.iter().enumerate() {
        if i > 0 {
            l.items.push(Item::Rule { r: RECT { left: PAD + 1, top: l.y, right: right - 1, bottom: l.y + 1 } });
        }
        l.y += 14;
        // Pastille, nom, voix reconnue, écoute.
        let row = l.y;
        l.items.push(Item::Chip { r: RECT { left: cx, top: row + 13, right: cx + 10, bottom: row + 23 }, speaker: sp.color_index });
        let mut field_right = cr;
        if sp.can_listen {
            let w = l.button_width("Écouter", Some(Icon::Play), BTN_PAD);
            l.button(RECT { left: cr - w, top: row, right: cr, bottom: row + FIELD_H }, "Écouter", Look::Button(ButtonStyle::Secondary, Some(Icon::Play)), BtnAction::Listen(sp.id.clone()), true);
            field_right = cr - w - space::S4;
        }
        if sp.matched.is_some() {
            let s = "Voix reconnue";
            let w = l.text_width(s, FontKind::Text, size::LABEL) + 16;
            l.items.push(Item::Tag { r: RECT { left: field_right - w, top: row + 7, right: field_right, bottom: row + 29 }, s: s.into() });
            field_right -= w + 10;
        }
        l.field(RECT { left: cx + 20, top: row, right: field_right, bottom: row + FIELD_H }, &sp.id, &sp.name, &sp.label);
        l.y = row + FIELD_H + space::S2;
        // Extrait.
        let mut said = format!("A parlé {}.", fmt_duration(sp.speech_seconds));
        if !sp.excerpt.is_empty() {
            said.push_str(&format!(" «\u{a0}{}\u{a0}»", sp.excerpt));
        }
        l.text(&said, cx, cr - cx, FontKind::Text, size::BODY, Color::Text2);
        l.y += space::S2;
        // Accord : jamais coché d'avance, même pour une voix reconnue (fermer valide).
        if sp.has_embedding {
            let h = size::line(size::BODY) + size::line(size::SMALL);
            let id = l.button(RECT { left: cx, top: l.y, right: cr, bottom: l.y + h }, "Reconnaître cette voix la prochaine fois", Look::Check(false), BtnAction::Toggle, true);
            consents.push((id, sp.id.clone()));
            l.y += h;
        } else {
            l.text("Trop peu de paroles pour reconnaître cette voix la prochaine fois.", cx, cr - cx, FontKind::Text, size::SMALL, Color::Text3);
        }
        l.y += 14;
    }
    if !d.speakers.is_empty() {
        // La carte est dessinée sous son contenu.
        l.items.insert(0, Item::Card { r: RECT { left: PAD, top: card_top, right, bottom: l.y } });
    }
    l.y += 18;
    l.footer_text = "Le texte est déjà enregistré. Un nom laissé vide reste « Intervenant ».".into();
    l.footer(ID_OK, "Valider les noms", ButtonStyle::Primary, BtnAction::Submit);
    create_form(Kind::Naming, "Fin de réunion", l, consents, prev, sink);
}

/// « 9 min », « 45 s » (durée de parole d'un intervenant).
fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s >= 60 { format!("{} min", (s + 30) / 60) } else { format!("{s} s") }
}

/// Titre de la réunion (pendant la réunion).
pub fn open_title(current: &str, sink: EventSink) {
    let prev = close_kind(&Kind::Title);
    let mut l = Layout::new(460);
    let inner = l.inner();
    l.text("Renommer la réunion", PAD, inner, FontKind::Strong, size::TITLE, Color::Text);
    l.y += space::S3;
    let r = RECT { left: PAD, top: l.y, right: PAD + inner, bottom: l.y + FIELD_H };
    l.field(r, "titre", current, "Réunion");
    l.y += FIELD_H + space::S2;
    l.footer(ID_OK, "Enregistrer", ButtonStyle::Primary, BtnAction::Submit);
    l.footer(ID_CANCEL, "Annuler", ButtonStyle::Secondary, BtnAction::Cancel);
    create_form(Kind::Title, "Réunion", l, Vec::new(), prev, sink);
}

/// Voix mémorisées (menu). Rouvert à jour après une suppression.
pub fn open_voiceprints(rows: &[VoiceprintRow], folder: &str, sink: EventSink) {
    let prev = close_kind(&Kind::Voiceprints);
    let mut l = Layout::new(560);
    let inner = l.inner();
    let right = PAD + inner;
    l.text("Voix mémorisées", PAD, inner, FontKind::Strong, size::HEADING, Color::Text);
    l.y += 2;
    l.text("Les personnes reconnues d'une réunion à l'autre, avec leur accord. Rien ne quitte cet ordinateur.", PAD, inner, FontKind::Text, size::BODY, Color::Text2);
    l.y += space::S4;
    let card_top = l.y;
    if rows.is_empty() {
        l.y += space::S4;
        l.text("Aucune voix mémorisée.", PAD + space::S4, inner - 2 * space::S4, FontKind::Text, size::BODY, Color::Text2);
        l.y += space::S4;
    }
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            l.items.push(Item::Rule { r: RECT { left: PAD + 1, top: l.y, right: right - 1, bottom: l.y + 1 } });
        }
        let (name_h, detail_h) = (size::line(size::BODY), size::line(size::SMALL));
        let h = 9 + name_h + detail_h + 9;
        let w = l.button_width("Supprimer", None, 12);
        let btn = RECT { left: right - 10 - w, top: l.y + (h - 30) / 2, right: right - 10, bottom: l.y + (h - 30) / 2 + 30 };
        let text = RECT { left: PAD + space::S4, top: l.y + 9, right: btn.left - space::S3, bottom: l.y + 9 + name_h };
        l.line(&r.name, text, FontKind::Text, size::BODY, Color::Text);
        l.line(&r.detail, RECT { top: text.bottom, bottom: text.bottom + detail_h, ..text }, FontKind::Text, size::SMALL, Color::Text3);
        l.button(btn, "Supprimer", Look::Button(ButtonStyle::DangerLink, None), BtnAction::Delete(r.id.clone(), r.name.clone()), true);
        l.y += h;
    }
    l.items.insert(0, Item::Card { r: RECT { left: PAD, top: card_top, right, bottom: l.y } });
    l.y += space::S3;
    l.text(&format!("Fichiers chiffrés pour votre compte Windows, dans {folder}"), PAD, inner, FontKind::Text, size::SMALL, Color::Text3);
    l.y += space::S4;
    l.footer(ID_CANCEL, "Fermer", ButtonStyle::Secondary, BtnAction::Cancel);
    create_form(Kind::Voiceprints, "Sooavoice", l, Vec::new(), prev, sink);
}

/// Hauteur des étapes, en haut de la fin de réunion (px logiques).
fn header_h(kind: &Kind) -> i32 {
    if *kind == Kind::Naming { STEPS_H } else { 0 }
}

/// Hauteur du bas (px logiques) : une barre pour la fin de réunion ; ailleurs, la marge de la fenêtre.
fn footer_h(kind: &Kind) -> i32 {
    12 + FIELD_H + if *kind == Kind::Naming { 12 } else { PAD }
}

fn create_form(kind: Kind, caption: &str, l: Layout, consents: Vec<(i32, String)>, prev: Option<RECT>, sink: EventSink) {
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
        RegisterClassExW(&WNDCLASSEXW { lpfnWndProc: Some(body_wndproc), lpszClassName: BODY_CLASS, hIcon: HICON::default(), hIconSm: HICON::default(), ..wc });
        let dpi = l.dpi;
        let p = |v: i32| theme::px(v, dpi);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let mut wr = RECT { left: 0, top: 0, right: p(l.width), bottom: p(header_h(&kind) + l.y + footer_h(&kind)) };
        let _ = AdjustWindowRectEx(&mut wr, style, false, WINDOW_EX_STYLE(0));
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let w = wr.right - wr.left;
        // Fin de réunion : taille fixe ; dans tous les cas, jamais plus haut que l'écran.
        let h = if kind == Kind::Naming { p(NAMING_H) } else { wr.bottom - wr.top }.min(work.bottom - work.top - p(24));
        let (x, y) = match prev {
            Some(r) => (r.left, r.top),
            None => (paint::place_x((work.left + work.right - w) / 2), (work.top + work.bottom - h) / 2),
        };
        let form = Box::into_raw(Box::new(RefCell::new(Form {
            kind: kind.clone(),
            sink,
            dpi,
            body: HWND::default(),
            items: l.items,
            buttons: HashMap::new(),
            footer: Vec::new(),
            footer_text: l.footer_text,
            edits: Vec::new(),
            consents,
            content_h: p(l.y),
            scroll: 0,
        })));
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            CLASS,
            &HSTRING::from(caption),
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
        let dark = theme::current().dark;
        paint::style_caption(hwnd, dark);
        // WS_EX_CONTROLPARENT : Tab entre dans le contenu.
        let body = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            BODY_CLASS,
            PCWSTR::null(),
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_VSCROLL,
            0,
            0,
            0,
            0,
            Some(hwnd),
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default();
        paint::dark_scrollbars(body, dark);
        (*form).borrow_mut().body = body;
        // Contrôles créés dans l'ordre de lecture (haut en bas, gauche à droite) : c'est celui de Tab.
        enum Control {
            Edit(String, String, String),
            Button(i32, BtnSpec),
        }
        let mut controls: Vec<(RECT, Control)> = l
            .edits
            .into_iter()
            .map(|(key, r, text, help)| (r, Control::Edit(key, text, help)))
            .chain(l.buttons.into_iter().map(|(id, r, spec)| (r, Control::Button(id, spec))))
            .collect();
        // Même rangée à quelques pixels près (les choix sont en retrait de leur cadre).
        controls.sort_by_key(|(r, _)| (r.top / 8, r.left));
        let button = |parent: HWND, id: i32, r: RECT, label: &str| {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                &HSTRING::from(label),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE((BS_OWNERDRAW | BS_NOTIFY) as u32),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                Some(parent),
                Some(HMENU(id as isize as *mut core::ffi::c_void)),
                Some(hinst.into()),
                None,
            )
            .unwrap_or_default()
        };
        let mut first_edit: Option<HWND> = None;
        for (r, control) in controls {
            match control {
                Control::Edit(key, text, help) => {
                    let inset = p(space::S3);
                    let (fh, eh) = (p(r.bottom - r.top), paint::edit_line(FontKind::Text, size::BODY, dpi));
                    let Ok(e) = CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        w!("EDIT"),
                        &HSTRING::from(text),
                        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                        p(r.left) + inset,
                        p(r.top) + (fh - eh) / 2,
                        p(r.right) - p(r.left) - inset * 2,
                        eh,
                        Some(body),
                        None,
                        Some(hinst.into()),
                        None,
                    ) else {
                        continue;
                    };
                    paint::prepare_edit(e, FontKind::Text, size::BODY, dpi);
                    SendMessageW(e, EM_SETLIMITTEXT, Some(WPARAM(120)), None);
                    paint::placeholder(e, &help, dpi);
                    first_edit.get_or_insert(e);
                    (*form).borrow_mut().edits.push((key, e));
                }
                Control::Button(id, spec) => {
                    // Place du contour de focus autour du bouton ; un choix le dessine dedans.
                    let m = if matches!(spec.look, Look::Segment(_)) { 0 } else { p(FOCUS_MARGIN) };
                    let r = RECT { left: p(r.left) - m, top: p(r.top) - m, right: p(r.right) + m, bottom: p(r.bottom) + m };
                    let label = spec.label.clone();
                    (*form).borrow_mut().buttons.insert(id, spec);
                    button(body, id, r, &label);
                }
            }
        }
        // Boutons du bas : créés de gauche à droite (ordre de Tab), placés par `place_parts`.
        for (id, spec) in l.footer.into_iter().rev() {
            let w = paint::measuring(dpi, |c| c.button_width(&spec.label, None, BTN_PAD)) + 2 * p(FOCUS_MARGIN);
            let label = spec.label.clone();
            (*form).borrow_mut().buttons.insert(id, spec);
            let h = button(hwnd, id, RECT::default(), &label);
            (*form).borrow_mut().footer.insert(0, (h, w));
        }
        place_parts(hwnd, &form_parts(&(*form).borrow()));
        update_scrollbar(&mut (*form).borrow_mut());
        OPEN.with(|o| o.borrow_mut().push((kind, hwnd)));
        // Affiché sans activation : l'utilisateur clique dedans quand il est prêt.
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        if let Some(e) = first_edit {
            // Le focus ira au premier champ quand la fenêtre sera activée.
            let _ = SetPropW(hwnd, w!("sv_first"), Some(windows::Win32::Foundation::HANDLE(e.0)));
        }
    }
}

/// Ce que `place_parts` déplace (copié : déplacer une fenêtre lui envoie des messages).
struct Parts {
    dpi: u32,
    header: i32,
    bottom: i32,
    body: HWND,
    footer: Vec<(HWND, i32)>,
}

fn form_parts(f: &Form) -> Parts {
    Parts { dpi: f.dpi, header: theme::px(header_h(&f.kind), f.dpi), bottom: theme::px(footer_h(&f.kind), f.dpi), body: f.body, footer: f.footer.clone() }
}

/// Contenu entre les étapes et le bas ; boutons du bas alignés à droite, toujours visibles.
fn place_parts(hwnd: HWND, f: &Parts) {
    let p = |v: i32| theme::px(v, f.dpi);
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
        let bottom = (rc.bottom - f.bottom).max(f.header);
        let _ = SetWindowPos(f.body, None, 0, f.header, rc.right, bottom - f.header, SWP_NOZORDER | SWP_NOACTIVATE);
        let m = p(FOCUS_MARGIN);
        let mut right = rc.right - p(PAD) + m;
        for (h, w) in &f.footer {
            let _ = SetWindowPos(*h, None, right - w, bottom + p(12) - m, *w, p(FIELD_H) + 2 * m, SWP_NOZORDER | SWP_NOACTIVATE);
            right -= w - 2 * m + p(10);
        }
    }
}

// ======================================================================= procédure

fn form_of(hwnd: HWND) -> Option<&'static RefCell<Form>> {
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<Form>;
    // SAFETY : posé à WM_NCCREATE, libéré à WM_NCDESTROY.
    (!p.is_null()).then(|| unsafe { &*p })
}

/// Hauteur visible du contenu.
fn view_h(f: &Form) -> i32 {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(f.body, &mut rc);
    }
    rc.bottom
}

fn update_scrollbar(f: &mut Form) {
    let view = view_h(f);
    let need = f.content_h > view;
    unsafe {
        let si = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            nMin: 0,
            nMax: f.content_h - 1,
            nPage: view.max(1) as u32,
            nPos: f.scroll,
            nTrackPos: 0,
        };
        SetScrollInfo(f.body, SB_VERT, &si, true);
        let _ = ShowScrollBar(f.body, SB_VERT, need);
    }
}

fn scroll_to(f: &mut Form, target: i32) {
    let max = (f.content_h - view_h(f)).max(0);
    let t = target.clamp(0, max);
    let dy = f.scroll - t;
    if dy == 0 {
        return;
    }
    f.scroll = t;
    unsafe {
        let _ = ScrollWindowEx(f.body, 0, dy, None, None, None, None, SCROLL_WINDOW_FLAGS(SW_SCROLLCHILDREN.0 | SW_INVALIDATE.0 | SW_ERASE.0));
        let _ = InvalidateRect(Some(f.body), None, false);
    }
    update_scrollbar(f);
}

/// Fait défiler jusqu'au contrôle qui vient de prendre le focus (Tab), avec un peu de marge.
fn show_control(f: &mut Form, ctl: HWND) {
    let mut r = RECT::default();
    let mut o = windows::Win32::Foundation::POINT::default();
    unsafe {
        if !IsChild(f.body, ctl).as_bool() {
            return;
        }
        let _ = GetWindowRect(ctl, &mut r);
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(f.body, &mut o);
    }
    let (m, view) = (theme::px(space::S5, f.dpi), view_h(f));
    let (top, bottom) = (r.top - o.y - m, r.bottom - o.y + m);
    if top < 0 {
        scroll_to(f, f.scroll + top);
    } else if bottom > view {
        scroll_to(f, f.scroll + bottom - view);
    }
}

/// Parties fixes : étapes, filets, texte du bas.
fn paint_frame(hwnd: HWND, f: &Form, target: Option<HDC>) {
    let pal = *theme::current();
    let draw = |c: &Canvas, rc: RECT| {
        let p = |v: i32| c.px(v);
        if f.kind == Kind::Naming {
            draw_steps(c, 0);
            c.fill(RECT { left: 0, top: p(STEPS_H) - p(1), right: rc.right, bottom: p(STEPS_H) }, pal.line);
        }
        let bar = p(footer_h(&f.kind));
        let top = rc.bottom - bar;
        if f.kind == Kind::Naming || f.content_h > view_h(f) {
            c.fill(RECT { left: 0, top, right: rc.right, bottom: top + p(1) }, pal.line);
        }
        if !f.footer_text.is_empty() {
            let buttons: i32 = f.footer.iter().map(|(_, w)| w + p(10)).sum();
            let (left, right) = (p(PAD), rc.right - p(PAD) - buttons);
            let h = c.measure(&f.footer_text, right - left, FontKind::Text, size::SMALL);
            let top = top + (bar - h).max(0) / 2;
            c.paragraph(&f.footer_text, RECT { left, top, right, bottom: rc.bottom }, FontKind::Text, size::SMALL, pal.text_2, None);
        }
    };
    match target {
        Some(hdc) => paint::render_to(hwnd, hdc, f.dpi, pal, draw),
        None => paint::paint_buffered(hwnd, f.dpi, pal, draw),
    }
}

/// Étapes de la fin de réunion, `current` en cours.
fn draw_steps(c: &Canvas, current: usize) {
    let p = |v: i32| c.px(v);
    let pal = &c.pal;
    let (top, bottom) = (p(10), p(30));
    let mut x = p(PAD);
    for (i, label) in STEPS.iter().enumerate() {
        if i > 0 {
            let mid = (top + bottom) / 2;
            c.fill(RECT { left: x, top: mid, right: x + p(24), bottom: mid + p(1) }, pal.line_strong);
            x += p(24 + 8);
        }
        let on = i == current;
        let ring = RECT { left: x, top, right: x + p(20), bottom };
        c.round_rect(ring, 10, on.then_some(pal.btn), (!on).then_some(pal.line_strong));
        let kind = if on { FontKind::Strong } else { FontKind::Text };
        c.text(&(i + 1).to_string(), ring, kind, size::LABEL, if on { pal.btn_text } else { pal.text_3 }, LINE_CENTER);
        x = ring.right + p(8);
        let w = c.text_width(label, kind, size::SMALL);
        c.text(label, RECT { left: x, top, right: x + w + p(2), bottom }, kind, size::SMALL, if on { pal.text } else { pal.text_3 }, LINE);
        x += w + p(8);
    }
}

/// Contenu qui défile.
fn paint_body(f: &Form, target: Option<HDC>) {
    let pal = *theme::current();
    let focus = unsafe { GetFocus() };
    let draw = |c: &Canvas, _: RECT| {
        let p = |v: i32| c.px(v);
        let off = f.scroll;
        let tr = |r: &RECT| RECT { left: p(r.left), top: p(r.top) - off, right: p(r.right), bottom: p(r.bottom) - off };
        for it in &f.items {
            match it {
                Item::Card { r } => c.round_rect(tr(r), theme::radius::MD, Some(pal.surface), Some(pal.line)),
                Item::Rule { r } => c.fill(tr(r), pal.line),
                Item::Field { r, key } => {
                    c.round_rect(tr(r), theme::radius::SM, Some(pal.bg), Some(pal.line_strong));
                    if f.edits.iter().any(|(k, h)| k == key && *h == focus) {
                        c.focus_ring(tr(r), theme::radius::SM);
                    }
                }
                Item::Frame { r } => c.round_rect(tr(r), theme::radius::SM, Some(pal.bg), Some(pal.line_strong)),
                Item::Tag { r, s } => {
                    c.round_rect(tr(r), theme::radius::XS, Some(pal.ok_bg), None);
                    c.text(s, tr(r), FontKind::Text, size::LABEL, pal.ok, LINE_CENTER);
                }
                Item::Chip { r, speaker } => c.dot(tr(r), theme::speaker_color(*speaker, &pal)),
                Item::Text { r, s, kind, size, color, wrap: true } => c.paragraph(s, tr(r), *kind, *size, color.rgb(&pal), None),
                Item::Text { r, s, kind, size, color, wrap: false } => c.text(s, tr(r), *kind, *size, color.rgb(&pal), LINE),
            }
        }
    };
    match target {
        Some(hdc) => paint::render_to(f.body, hdc, f.dpi, pal, draw),
        None => paint::paint_buffered(f.body, f.dpi, pal, draw),
    }
}

const CONSENT_HELP: &str = "Cochez seulement si la personne a donné son accord.";

fn draw_button(f: &Form, dis: &DRAWITEMSTRUCT) {
    let Some(spec) = f.buttons.get(&(dis.CtlID as i32)) else { return };
    let pal = *theme::current();
    let c = Canvas { dc: dis.hDC, dpi: f.dpi, pal };
    let r = dis.rcItem;
    c.fill(r, if spec.on_card { pal.surface } else { pal.bg });
    let focused = dis.itemState.0 & ODS_FOCUS.0 != 0;
    let pressed = dis.itemState.0 & ODS_SELECTED.0 != 0;
    let inner = c.grow(r, -FOCUS_MARGIN);
    match spec.look {
        Look::Check(on) => c.checkbox(inner, &spec.label, CONSENT_HELP, on, focused),
        Look::Segment(on) => {
            c.segment(r, &spec.label, on, pressed);
            if focused {
                c.focus_ring(r, 6);
            }
        }
        Look::Button(style, icon) => {
            c.button(inner, &spec.label, icon, style, pressed);
            if focused {
                c.focus_ring(r, theme::radius::SM + FOCUS_MARGIN);
            }
        }
    }
}

fn submit(hwnd: HWND, cell: &RefCell<Form>, bouton: bool) {
    let mut r = RECT::default();
    // SAFETY : fenêtre de ce formulaire, encore ouverte.
    let suite = (bouton && unsafe { GetWindowRect(hwnd, &mut r) }.is_ok()).then_some((r.left, r.top, r.right - r.left, r.bottom - r.top));
    let (kind, sink, values, consents) = {
        let f = cell.borrow();
        let values: Vec<(String, String)> = f.edits.iter().map(|(k, h)| (k.clone(), window_text(*h))).collect();
        let consents: Vec<(String, bool)> =
            f.consents.iter().map(|(id, sp)| (sp.clone(), f.buttons.get(id).is_some_and(|b| b.look == Look::Check(true)))).collect();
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
            suite,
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
                    paint_frame(hwnd, &f, None);
                } else {
                    return DefWindowProcW(hwnd, msg, wp, lp);
                }
                LRESULT(0)
            }
            WM_PRINTCLIENT => {
                if let Ok(f) = cell.try_borrow() {
                    paint_frame(hwnd, &f, Some(HDC(wp.0 as *mut core::ffi::c_void)));
                }
                LRESULT(0)
            }
            WM_SIZE => {
                // Pendant la création, l'état est déjà pris : `create_form` place tout à la fin.
                let parts = cell.try_borrow().ok().filter(|f| !f.body.is_invalid()).map(|f| form_parts(&f));
                if let Some(parts) = parts {
                    place_parts(hwnd, &parts);
                    if let Ok(mut f) = cell.try_borrow_mut() {
                        let at = f.scroll;
                        scroll_to(&mut f, at);
                        update_scrollbar(&mut f);
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_ACTIVATE => {
                // Première activation : focus sur le premier champ.
                if (wp.0 & 0xFFFF) != 0 {
                    let first = GetPropW(hwnd, w!("sv_first"));
                    if !first.is_invalid() {
                        let _ = RemovePropW(hwnd, w!("sv_first"));
                        let _ = SetFocus(Some(HWND(first.0)));
                        return LRESULT(0);
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_CTLCOLOREDIT => {
                let pal = theme::current();
                let dc = HDC(wp.0 as *mut core::ffi::c_void);
                SetTextColor(dc, pal.text.colorref());
                SetBkColor(dc, pal.bg.colorref());
                LRESULT(paint::brush(pal.bg).0 as isize)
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
                let ctl = HWND(lp.0 as *mut core::ffi::c_void);
                if !ctl.is_invalid() && code != BN_CLICKED {
                    // Focus pris au clavier : le contrôle devient visible ; le cadre des champs change.
                    if let Ok(mut f) = cell.try_borrow_mut() {
                        if matches!(code, EN_SETFOCUS | BN_SETFOCUS) {
                            show_control(&mut f, ctl);
                        }
                        if matches!(code, EN_SETFOCUS | EN_KILLFOCUS) {
                            let _ = InvalidateRect(Some(f.body), None, false);
                        }
                    }
                    return LRESULT(0);
                }
                let action = cell.try_borrow().ok().and_then(|f| f.buttons.get(&id).map(|b| b.action.clone()));
                let kind = cell.try_borrow().map(|f| f.kind.clone()).ok();
                let action = action.or(match id {
                    ID_OK => Some(BtnAction::Submit),
                    ID_CANCEL => Some(BtnAction::Cancel),
                    _ => None,
                });
                match action {
                    Some(BtnAction::Submit) => submit(hwnd, cell, true),
                    Some(BtnAction::Cancel) => {
                        // Échap sur l'écran de nommage = valider tel quel (rien n'est perdu).
                        if kind == Some(Kind::Naming) {
                            submit(hwnd, cell, false);
                        } else {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    Some(BtnAction::Toggle) => {
                        if let Ok(mut f) = cell.try_borrow_mut()
                            && let Some(b) = f.buttons.get_mut(&id)
                            && let Look::Check(on) = b.look
                        {
                            b.look = Look::Check(!on);
                            if let Ok(h) = GetDlgItem(Some(f.body), id) {
                                let _ = InvalidateRect(Some(h), None, false);
                            }
                        }
                    }
                    Some(BtnAction::Regroup(n)) => {
                        // L'App rouvre l'écran (à la même place) avec le nouveau regroupement. Choix déjà
                        // actif : rien, les noms saisis seraient perdus pour rien.
                        if let Ok(f) = cell.try_borrow()
                            && f.buttons.get(&id).is_some_and(|b| b.look != Look::Segment(true))
                        {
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
                            &HSTRING::from(format!("Supprimer la voix de « {name} » ? Cette personne ne sera plus reconnue automatiquement.")),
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
                    scroll_to(&mut f, t);
                }
                LRESULT(0)
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED => {
                let dark = theme::current().dark;
                paint::style_caption(hwnd, dark);
                if let Ok(body) = cell.try_borrow().map(|f| f.body) {
                    paint::dark_scrollbars(body, dark);
                }
                let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_CLOSE => {
                let kind = cell.try_borrow().map(|f| f.kind.clone()).ok();
                if kind == Some(Kind::Naming) {
                    // Fermer l'écran de nommage = valider ce qui est saisi (les cases cochées comprises).
                    submit(hwnd, cell, false);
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
                    drop(Box::from_raw(p));
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Contenu : dessine et défile ; ce que disent ses contrôles va à la fenêtre du formulaire.
unsafe extern "system" fn body_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let form = GetParent(hwnd).unwrap_or_default();
        let Some(cell) = form_of(form) else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        match msg {
            WM_COMMAND | WM_DRAWITEM | WM_CTLCOLOREDIT => SendMessageW(form, msg, Some(wp), Some(lp)),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => match cell.try_borrow() {
                Ok(f) => {
                    paint_body(&f, None);
                    LRESULT(0)
                }
                Err(_) => DefWindowProcW(hwnd, msg, wp, lp),
            },
            WM_PRINTCLIENT => {
                if let Ok(f) = cell.try_borrow() {
                    paint_body(&f, Some(HDC(wp.0 as *mut core::ffi::c_void)));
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
                    scroll_to(&mut f, t);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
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
        theme::force_dark(Some(false));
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
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
        let got = rx.try_iter().find_map(|e| match e {
            AppEvent::Form(FormResult::Named(n)) => Some(n),
            _ => None,
        });
        let got = got.expect("noms envoyés");
        assert_eq!(got.title, "Point budget");
        assert_eq!(got.entries, [("s1".into(), "Marc".into(), false), ("s2".into(), "Léa".into(), true)]);
        assert!(got.suite.is_some(), "validé par le bouton : la suite s'ouvre à la même place");
        assert!(OPEN.with(|o| o.borrow().is_empty()), "l'écran de nommage doit être fermé");
    }

    /// « Personnes à distance : 1 » : renvoie le regroupement demandé avec le titre déjà saisi, sans fermer
    /// l'écran (l'App le rouvre à la même place).
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn nommage_ils_etaient_n() {
        use crate::ui::meeting_window::tests::pump;
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        theme::force_dark(Some(false));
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
        let regroup_id = regroup_id.expect("choix « 1 » absent");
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
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
    }

    fn speaker(i: usize, name: &str, matched: bool, emb: bool, ex: &str) -> NamingSpeaker {
        NamingSpeaker {
            id: format!("s{i}"),
            label: format!("Intervenant {i}"),
            color_index: i,
            name: name.into(),
            matched: matched.then(|| (name.to_string(), 0.91)),
            best_score: None,
            has_embedding: emb,
            excerpt: ex.into(),
            can_listen: true,
            speech_seconds: 315.0 * i as f64,
        }
    }

    fn people(n: usize) -> NamingData {
        let all = [
            speaker(1, "Marc", true, true, "Pour le développement, on a pris un peu de retard sur le formulaire de contact."),
            speaker(2, "", false, true, "J'ai fait trois propositions de bannières. Je les présente en fin de semaine, avec deux variantes de couleurs pour chacune, et un essai sur téléphone."),
            speaker(3, "", false, false, "Oui."),
            speaker(4, "Un nom de famille vraiment très long, avec son service et sa ville", true, true, "D'accord pour mardi."),
            speaker(5, "", false, true, "On se rappelle demain."),
            speaker(6, "", false, true, "Merci à tous."),
        ];
        NamingData { title: "Point hebdo produit".into(), summary: "52 min".into(), speakers: all[..n].to_vec(), remote: None, can_regroup: true }
    }

    fn last_form() -> HWND {
        OPEN.with(|o| o.borrow().last().map(|(_, h)| *h)).unwrap()
    }

    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn apercu_ecran_de_nommage() {
        use crate::ui::meeting_window::tests::{apercu_dir, pump};
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        for dark in [false, true] {
            theme::force_dark(Some(dark));
            let shot = |name: &str| {
                pump(250);
                paint::capture_png(last_form(), &apercu_dir().join(format!("{name}-{}.png", if dark { "sombre" } else { "clair" }))).unwrap();
            };
            let (tx, _rx) = crossbeam_channel::unbounded();
            let sink = EventSink::detached(tx);
            open_naming(&people(2), sink.clone());
            shot("nommage");
            open_naming(&NamingData { remote: Some(4), ..people(6) }, sink.clone());
            shot("nommage-six");
            unsafe { SendMessageW(last_form(), WM_MOUSEWHEEL, Some(WPARAM((-240i16 as u16 as usize) << 16)), None) };
            shot("nommage-six-defile");
            open_naming(&people(0), sink.clone());
            shot("nommage-personne");
            open_title("Point hebdo produit", sink.clone());
            shot("titre");
            let folder = r"C:\Users\Quelquun\AppData\Local\Sooavoice\voix";
            let row = |id: &str, name: &str, detail: &str| VoiceprintRow { id: id.into(), name: name.into(), detail: detail.into() };
            open_voiceprints(&[row("a", "Marc", "3 réunions · mise à jour le 02/11/2026"), row("b", "Léa Quelquun", "1 réunion · mise à jour le 12/12/2026")], folder, sink.clone());
            shot("empreintes");
            open_voiceprints(&[], folder, sink);
            shot("empreintes-vide");
            close_all();
            pump(50);
        }
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
    }

    /// Fenêtre peu haute (petit écran) : le contenu défile, « Valider les noms » reste visible et rien ne
    /// passe dessus ; un champ atteint au clavier devient visible.
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn petit_ecran_boutons_visibles() {
        use crate::ui::meeting_window::tests::{apercu_dir, pump};
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        theme::force_dark(Some(false));
        let (tx, _rx) = crossbeam_channel::unbounded();
        open_naming(&people(6), EventSink::detached(tx));
        let h = last_form();
        let cell = form_of(h).unwrap();
        let (dpi, body, ok, last_edit) = {
            let f = cell.borrow();
            (f.dpi, f.body, f.footer[0].0, f.edits.last().unwrap().1)
        };
        let rect = |c: HWND| {
            let mut r = RECT::default();
            unsafe {
                let _ = GetWindowRect(c, &mut r);
            }
            r
        };
        unsafe {
            let _ = SetWindowPos(h, None, 0, 0, rect(h).right - rect(h).left, theme::px(400, dpi), SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        pump(150);
        paint::capture_png(h, &apercu_dir().join("nommage-petit-ecran-clair.png")).unwrap();
        let visible = |c: HWND| rect(c).top >= rect(body).top && rect(c).bottom <= rect(body).bottom;
        assert!(rect(ok).bottom < rect(h).bottom && rect(ok).top >= rect(body).bottom);
        assert!(!visible(last_edit));
        // Ce que dit un champ qui prend le focus (aucun focus réel ici).
        unsafe { SendMessageW(body, WM_COMMAND, Some(WPARAM((EN_SETFOCUS as usize) << 16)), Some(LPARAM(last_edit.0 as isize))) };
        assert!(visible(last_edit));
        assert!(cell.borrow().scroll > 0);
        // Tab passe du contenu aux boutons du bas, puis revient au premier champ.
        let next = |c: HWND| unsafe { GetNextDlgTabItem(h, Some(c), false) }.unwrap();
        let first = cell.borrow().edits[0].1;
        let mut c = first;
        let mut seen = 1;
        while next(c) != first && seen < 100 {
            c = next(c);
            seen += 1;
        }
        assert_eq!(c, ok);
        let f = cell.borrow();
        assert_eq!(seen, f.edits.len() + f.buttons.len());
        drop(f);
        close_all();
        pump(50);
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
    }

    /// Un choix « Personnes à distance » déjà actif ne refait rien (les noms saisis seraient perdus).
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn regroupement_deja_actif_sans_effet() {
        use crate::ui::meeting_window::tests::pump;
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        theme::force_dark(Some(false));
        let (tx, rx) = crossbeam_channel::unbounded();
        open_naming(&people(2), EventSink::detached(tx));
        let h = last_form();
        let id = |n: Option<usize>| {
            let f = form_of(h).unwrap().borrow();
            f.buttons.iter().find(|(_, b)| b.action == BtnAction::Regroup(n)).map(|(id, _)| *id).unwrap()
        };
        unsafe { SendMessageW(h, WM_COMMAND, Some(WPARAM(id(None) as usize)), Some(LPARAM(0))) };
        assert_eq!(rx.try_iter().count(), 0);
        unsafe { SendMessageW(h, WM_COMMAND, Some(WPARAM(id(Some(2)) as usize)), Some(LPARAM(0))) };
        assert_eq!(rx.try_iter().count(), 1);
        close_all();
        pump(50);
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
    }

    /// Thème changé fenêtre ouverte : même image qu'une fenêtre ouverte directement en sombre.
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn changement_de_theme_fenetre_ouverte() {
        use crate::ui::meeting_window::tests::pump;
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        let (tx, _rx) = crossbeam_channel::unbounded();
        let sink = EventSink::detached(tx);
        let open = || {
            open_naming(&people(6), sink.clone());
            pump(250);
        };
        theme::force_dark(Some(false));
        open();
        let clair = paint::capture_rgb(last_form());
        theme::force_dark(Some(true));
        unsafe { SendMessageW(last_form(), WM_THEMECHANGED, None, None) };
        pump(250);
        let change = paint::capture_rgb(last_form());
        close_all();
        pump(50);
        open();
        let sombre = paint::capture_rgb(last_form());
        close_all();
        pump(50);
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
        let ecart = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(x, y)| x.abs_diff(**y) > 8).count() * 1000 / a.len();
        assert!(ecart(&clair.2, &sombre.2) > 800);
        // Au plus quelques pixels : curseur de saisie, animation de la barre de titre.
        assert!(ecart(&change.2, &sombre.2) <= 1, "{} pour mille", ecart(&change.2, &sombre.2));
    }

    #[test]
    fn duree_de_parole() {
        assert_eq!(fmt_duration(514.4), "9 min");
        assert_eq!(fmt_duration(61.0), "1 min");
        assert_eq!(fmt_duration(9.6), "10 s");
    }
}

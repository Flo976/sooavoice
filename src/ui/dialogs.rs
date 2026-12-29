//! Dialogues Win32 non modaux (thread principal) : ajouter un mot, remplacements, historique,
//! raccourcis, association d'un ordinateur Linux — aux couleurs de la charte (`theme`, `paint`).
//!
//! - Titre, fond et cadres des champs dessinés sur la fenêtre. Contrôles natifs : `STATIC` dessinés
//!   (`SS_OWNERDRAW` : hauteur de ligne de la charte, texte lisible par un lecteur d'écran), `EDIT`
//!   sans bordure posés dans un cadre arrondi, `LISTBOX` dessinée (`LBS_OWNERDRAWFIXED`), boutons
//!   `BS_OWNERDRAW` dessinés par `paint::Canvas::button`. Le thème est relu à chaque dessin.
//! - Écran peu haut : la liste ou le texte rétrécit, les boutons du bas restent visibles.
//! - Un seul exemplaire de chaque dialogue : rouvrir le ramène au premier plan.
//! - Tab / Entrée / Échap via `IsDialogMessageW` (appelé par `msgloop::run` → `is_dialog_message`).
//!   Entrée = `IDOK` (1) (réponse à `DM_GETDEFID`), Échap = `IDCANCEL` (2).
//! - Les résultats partent vers l'App par `AppEvent::Dialog(DialogResult)` ; le dialogue ne modifie
//!   jamais les fichiers lui-même.
//! - Ces fenêtres prennent le focus, c'est voulu : l'utilisateur les ouvre pour taper.

use crate::types::{AppEvent, DialogResult, EventSink, HistoryEntry, HotkeySettings, Replacement};
use crate::ui::paint::{self, ButtonStyle, Canvas, FOCUS_MARGIN, LINE};
use crate::ui::theme::{self, FontKind, Palette, Rgb, size, space};
use std::cell::RefCell;
use std::collections::HashMap;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    HDC, InvalidateRect, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RedrawWindow, SetBkColor, SetTextColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_FOCUS, ODS_SELECTED, ODT_BUTTON, ODT_LISTBOX, ODT_STATIC};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const DIALOG_CLASS: PCWSTR = w!("SooavoiceDialog");

const IDOK: i32 = 1;
const IDCANCEL: i32 = 2;
const ID_EDIT1: i32 = 101;
const ID_EDIT2: i32 = 102;
const ID_EDIT3: i32 = 103;
const ID_LIST: i32 = 110;
const ID_REMOVE: i32 = 111;
const ID_HISTORY_TEXT: i32 = 120;
const ID_COPY_ALL: i32 = 121;
const ID_OPEN_DIR: i32 = 122;
const ID_STATUS: i32 = 130;
/// EM_SETSEL (Win32_UI_Controls), défini ici pour éviter une feature de plus.
const EM_SETSEL: u32 = 0x00B1;
/// EM_SETRECT : marges du texte dans un champ de plusieurs lignes.
const EM_SETRECT: u32 = 0x00B3;
/// SS_OWNERDRAW : texte dessiné par la fenêtre (`WM_DRAWITEM`).
const SS_OWNERDRAW: u32 = 0x000D;
/// Premier identifiant des textes `STATIC` (couleur choisie par contrôle).
const ID_TEXT_BASE: i32 = 200;
/// Hauteur d'une ligne de liste (px logiques).
const LIST_ITEM_H: i32 = 32;
/// Hauteur minimale d'une liste ou d'un texte quand l'écran est peu haut (px logiques).
const ELASTIC_MIN: i32 = 80;

/// Nombre maximal d'entrées affichées dans l'historique.
pub const HISTORY_MAX: usize = 200;
/// Longueur maximale d'un mot ou nom ajouté au vocabulaire.
pub const WORD_MAX_CHARS: usize = 60;
/// Nombre maximal de mots d'une entrée de vocabulaire.
pub const WORD_MAX_WORDS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    AddWord = 1,
    Replacements = 2,
    History = 3,
    Hotkeys = 4,
    Pair = 5,
}

impl Kind {
    fn from_isize(v: isize) -> Option<Kind> {
        Some(match v {
            1 => Kind::AddWord,
            2 => Kind::Replacements,
            3 => Kind::History,
            4 => Kind::Hotkeys,
            5 => Kind::Pair,
            _ => return None,
        })
    }
}

/// Fonction de validation d'un raccourci fournie par l'App.
pub type HotkeyValidator = fn(&str) -> Result<(), String>;

/// Ton de la ligne d'état.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Tone {
    #[default]
    Info,
    Done,
    Error,
}

/// Rôle d'un contrôle texte : décide de sa police et de sa couleur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Libellé de champ.
    Label,
    /// Texte sous le titre.
    Intro,
    /// Précision.
    Note,
    /// Ligne d'état (couleur selon `Look::tone`).
    Status,
    /// Champ (EDIT, y compris en lecture seule) : fond `bg`, texte `text`.
    Field,
}

impl Role {
    fn font(self) -> (FontKind, i32) {
        match self {
            Role::Label => (FontKind::Strong, size::BODY),
            Role::Intro | Role::Field => (FontKind::Text, size::BODY),
            Role::Note | Role::Status => (FontKind::Text, size::SMALL),
        }
    }
}

/// Décor dessiné par la fenêtre (px logiques) et rôle des contrôles.
#[derive(Debug, Clone, Default)]
struct Look {
    title: String,
    /// Cadres arrondis des champs et listes, avec leur contrôle (contour de focus).
    frames: Vec<(RECT, HWND)>,
    roles: Vec<(HWND, Role)>,
    buttons: HashMap<i32, ButtonStyle>,
    tone: Tone,
    dpi: u32,
}

struct Open {
    kind: Kind,
    hwnd: HWND,
    look: Look,
    sink: Option<EventSink>,
    rules: Vec<Replacement>,
    /// Mots du vocabulaire personnel (dialogue « Ajouter un mot »).
    words: Vec<String>,
    validate: Option<HotkeyValidator>,
}

thread_local! {
    static OPEN: RefCell<Vec<Open>> = const { RefCell::new(Vec::new()) };
}

// ------------------------------------------------------------------ logique pure (testée)

/// Nettoie et valide un mot ou nom propre à ajouter au vocabulaire.
pub fn validate_word(input: &str) -> Result<String, String> {
    let word = input.split_whitespace().collect::<Vec<_>>().join(" ");
    if word.is_empty() {
        return Err("Saisissez un mot ou un nom.".into());
    }
    if word.chars().count() > WORD_MAX_CHARS {
        return Err(format!("Trop long : {WORD_MAX_CHARS} caractères au maximum."));
    }
    if word.split(' ').count() > WORD_MAX_WORDS {
        return Err(format!("Trop de mots : {WORD_MAX_WORDS} au maximum."));
    }
    Ok(word)
}

/// Nettoie et valide une règle de remplacement.
pub fn validate_replacement(from: &str, to: &str, existing: &[Replacement]) -> Result<Replacement, String> {
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let (from, to) = (norm(from), norm(to));
    if from.is_empty() || to.is_empty() {
        return Err("Remplissez les deux champs.".into());
    }
    if from == to {
        return Err("Les deux formes sont identiques.".into());
    }
    if from.chars().count() > 100 || to.chars().count() > 100 {
        return Err("Trop long : 100 caractères au maximum.".into());
    }
    if existing.iter().any(|r| r.from.to_lowercase() == from.to_lowercase() && r.to == to) {
        return Err("Cette règle existe déjà.".into());
    }
    Ok(Replacement { from, to })
}

/// Valide les deux raccourcis avec la fonction fournie par l'App, et vérifie qu'ils diffèrent.
pub fn validate_hotkeys(
    toggle: &str,
    add_selection: &str,
    validate: fn(&str) -> Result<(), String>,
) -> Result<HotkeySettings, String> {
    let (toggle, add_selection) = (toggle.trim().to_string(), add_selection.trim().to_string());
    validate(&toggle).map_err(|e| format!("Écoute : {e}"))?;
    validate(&add_selection).map_err(|e| format!("Ajout de la sélection : {e}"))?;
    let canon = |s: &str| {
        let mut parts: Vec<String> = s.split('+').map(|p| p.trim().to_lowercase()).collect();
        let key = parts.pop().unwrap_or_default();
        parts.sort();
        parts.push(key);
        parts.join("+")
    };
    if canon(&toggle) == canon(&add_selection) {
        return Err("Les deux raccourcis doivent être différents.".into());
    }
    Ok(HotkeySettings { toggle, add_selection })
}

/// Libellé d'une règle dans la liste.
pub fn replacement_line(r: &Replacement) -> String {
    format!("{}  →  {}", r.from, r.to)
}

/// Ligne d'historique : « 01/11/2026 17:23  WINWORD.EXE  texte », ou pour une autre machine
/// « 02/11/2026 06:13  → écran ubuntu-2823a28e : copié  texte ».
pub fn history_line(e: &HistoryEntry) -> String {
    let text = e.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(dest) = e.dest.as_deref().filter(|d| !d.trim().is_empty()) {
        return format!("{}  {}  {}", e.at.format("%d/%m/%Y %H:%M"), dest.trim(), text);
    }
    let app = if e.app.trim().is_empty() { "?" } else { e.app.trim() };
    let flag = match (e.delivered, e.in_clipboard) {
        (true, _) => "",
        (false, true) => "  [non tapé, laissé dans le presse-papiers]",
        (false, false) => "  [non tapé]",
    };
    format!("{}  {}  {}{}", e.at.format("%d/%m/%Y %H:%M"), app, text, flag)
}

/// Texte complet de l'historique (lignes Windows `\r\n`), au plus `HISTORY_MAX` entrées.
pub fn history_text(entries: &[HistoryEntry]) -> String {
    if entries.is_empty() {
        return "Aucune dictée dans l'historique.".into();
    }
    entries.iter().take(HISTORY_MAX).map(history_line).collect::<Vec<_>>().join("\r\n")
}

// ------------------------------------------------------------------ API

/// Tous non modaux, thread principal, un exemplaire max (réactivé s'il existe), résultats via sink.
///
/// « Ajouter un mot » : champ de saisie (pré-rempli par la sélection capturée au raccourci, à
/// confirmer par Entrée) et liste du vocabulaire personnel avec « Retirer ».
pub fn open_add_word(prefill: Option<&str>, words: &[String], sink: EventSink) {
    if let Some(h) = find(Kind::AddWord) {
        refresh_words(words);
        if let Some(p) = prefill {
            let e = child(h, ID_EDIT1);
            set_text(e, p);
            select_all(e);
            set_status(h, Tone::Info, "Texte sélectionné : Entrée pour l'ajouter, Échap pour annuler.");
        }
        activate(h);
        return;
    }
    let Some(mut d) = Builder::new(Kind::AddWord, "Vocabulaire", 460) else {
        return;
    };
    d.intro("Sooavoice reconnaîtra ces mots dès la prochaine phrase.");
    d.label("Mot ou nom");
    let edit = d.edit(ID_EDIT1, prefill.unwrap_or(""));
    d.label("Vos mots, le plus récent en premier");
    let list = d.listbox(ID_LIST, 172);
    d.status();
    d.buttons(&[(IDCANCEL, "Fermer"), (ID_REMOVE, "Retirer"), (IDOK, "Ajouter")]);
    let h = d.hwnd;
    d.finish_with_words(Some(sink), words.to_vec(), Some(edit));
    fill_words(list, words);
    select_all(edit);
    if prefill.is_some() {
        set_status(h, Tone::Info, "Texte sélectionné : Entrée pour l'ajouter, Échap pour annuler.");
    }
}

/// Rafraîchit la liste des mots si le dialogue est ouvert (après ajout / retrait).
pub fn refresh_words(words: &[String]) {
    let Some(h) = find(Kind::AddWord) else { return };
    OPEN.with(|o| {
        if let Some(e) = o.borrow_mut().iter_mut().find(|e| e.kind == Kind::AddWord) {
            e.words = words.to_vec();
        }
    });
    fill_words(child(h, ID_LIST), words);
}

pub fn open_replacements(rules: &[Replacement], sink: EventSink) {
    if let Some(h) = find(Kind::Replacements) {
        refresh_replacements(rules);
        activate(h);
        return;
    }
    let Some(mut d) = Builder::new(Kind::Replacements, "Remplacements", 500) else {
        return;
    };
    d.intro("Après chaque phrase, Sooavoice remplace la forme de gauche par celle de droite (mots entiers). Choisissez une ligne pour la corriger.");
    let list = d.listbox(ID_LIST, 200);
    d.label("Ce que Sooavoice écrit");
    let from = d.edit(ID_EDIT1, "");
    d.label("Ce qu'il faut écrire");
    d.edit(ID_EDIT2, "");
    d.status();
    d.buttons(&[(IDCANCEL, "Fermer"), (ID_REMOVE, "Supprimer"), (IDOK, "Ajouter")]);
    d.finish(Some(sink), rules.to_vec(), None, Some(from));
    fill_list(list, rules);
}

/// Rafraîchit la liste si le dialogue est ouvert (après ajout/suppression).
pub fn refresh_replacements(rules: &[Replacement]) {
    let Some(h) = find(Kind::Replacements) else { return };
    OPEN.with(|o| {
        if let Some(e) = o.borrow_mut().iter_mut().find(|e| e.kind == Kind::Replacements) {
            e.rules = rules.to_vec();
        }
    });
    fill_list(child(h, ID_LIST), rules);
}

pub fn open_history(entries: &[HistoryEntry]) {
    let text = history_text(entries);
    if let Some(h) = find(Kind::History) {
        set_text(child(h, ID_HISTORY_TEXT), &text);
        activate(h);
        return;
    }
    let Some(mut d) = Builder::new(Kind::History, "Historique", 760) else {
        return;
    };
    d.intro(&format!("Vos {HISTORY_MAX} dernières dictées. Le texte seulement, jamais le son."));
    d.multiline(ID_HISTORY_TEXT, &text, 380);
    d.buttons(&[(ID_COPY_ALL, "Copier tout"), (ID_OPEN_DIR, "Ouvrir le dossier"), (IDCANCEL, "Fermer")]);
    d.finish(None, Vec::new(), None, None);
}

/// `validate` : fonction de validation fournie par l'App (win::hotkeys::Hotkeys::validate).
pub fn open_hotkeys(current: &HotkeySettings, validate: fn(&str) -> Result<(), String>, sink: EventSink) {
    if let Some(h) = find(Kind::Hotkeys) {
        activate(h);
        return;
    }
    let Some(mut d) = Builder::new(Kind::Hotkeys, "Raccourcis clavier", 440) else {
        return;
    };
    d.intro("Par exemple Ctrl+Alt+Space, Ctrl+Shift+F9 ou Win+Alt+D. Sur un clavier français, Ctrl+Alt équivaut à AltGr.");
    d.label("Activer ou couper la dictée");
    let first = d.edit_mono(ID_EDIT1, &current.toggle);
    d.label("Ajouter le texte sélectionné au vocabulaire");
    d.edit_mono(ID_EDIT2, &current.add_selection);
    d.status();
    d.buttons(&[(IDCANCEL, "Annuler"), (IDOK, "Enregistrer")]);
    d.finish(Some(sink), Vec::new(), Some(validate), Some(first));
    select_all(first);
}

/// « Associer un ordinateur Linux » : commande à lancer sur la machine (avec le code), champs
/// facultatifs (adresse, écran Synergy), ligne d'état mise à jour par la recherche.
pub fn open_pairing(code: &str, paired: &[String], sink: EventSink) {
    if let Some(h) = find(Kind::Pair) {
        activate(h);
        return;
    }
    let Some(mut d) = Builder::new(Kind::Pair, "Associer un ordinateur Linux", 580) else {
        return;
    };
    d.intro(
        "Installez d'abord le relais sur l'autre ordinateur (scripts/install-relais-linux.sh), puis lancez-y cette commande. \
         La recherche dure trois minutes au plus.",
    );
    d.readonly_with_button(ID_EDIT3, &format!("sooavoice-relais appairer {code}"), ID_COPY_ALL, "Copier");
    d.label("Adresse, si la recherche ne trouve rien");
    let host = d.edit(ID_EDIT1, "");
    d.label("Écran Synergy, s'il y en a plusieurs");
    let screen = d.edit(ID_EDIT2, "");
    for e in [host, screen] {
        paint::placeholder(e, "Facultatif", d.dpi);
    }
    if !paired.is_empty() {
        d.note(&format!("Déjà associés : {}", paired.join(", ")));
    }
    d.status();
    d.buttons(&[(IDCANCEL, "Fermer"), (IDOK, "Rechercher")]);
    d.finish(Some(sink), Vec::new(), None, None);
}

/// Ligne d'état du dialogue d'association (s'il est ouvert).
pub fn pairing_status(text: &str) {
    if let Some(h) = find(Kind::Pair) {
        set_status(h, Tone::Info, text);
    }
}

/// Appelé par la boucle de messages pour chaque message : Tab / Entrée / Échap des dialogues.
pub fn is_dialog_message(msg: &MSG) -> bool {
    // On copie les HWND : IsDialogMessageW distribue le message, la procédure peut modifier OPEN.
    let hwnds: Vec<HWND> = OPEN.with(|o| o.borrow().iter().map(|e| e.hwnd).collect());
    hwnds.into_iter().any(|h| unsafe { IsDialogMessageW(h, msg).as_bool() })
}

/// Ferme tous les dialogues (sortie de l'application).
pub fn close_all() {
    let hwnds: Vec<HWND> = OPEN.with(|o| o.borrow().iter().map(|e| e.hwnd).collect());
    for h in hwnds {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

/// Nombre de dialogues ouverts (tests, démo).
#[allow(dead_code)] // API publique non utilisée par l'appli (tests, démo, usages futurs)
pub fn open_count() -> usize {
    OPEN.with(|o| o.borrow().len())
}

// ------------------------------------------------------------------ construction des fenêtres

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn find(kind: Kind) -> Option<HWND> {
    OPEN.with(|o| o.borrow().iter().find(|e| e.kind == kind).map(|e| e.hwnd))
}

fn child(h: HWND, id: i32) -> HWND {
    unsafe { GetDlgItem(Some(h), id).unwrap_or_default() }
}

fn activate(h: HWND) {
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
    }
}

fn set_text(h: HWND, s: &str) {
    let ws = wide(s);
    unsafe {
        let _ = SetWindowTextW(h, PCWSTR(ws.as_ptr()));
    }
}

fn get_text(h: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(h);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(h, &mut buf);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

fn select_all(edit: HWND) {
    unsafe {
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
}

fn fill_words(list: HWND, words: &[String]) {
    unsafe {
        SendMessageW(list, LB_RESETCONTENT, None, None);
        for w in words {
            let ws = wide(w);
            SendMessageW(list, LB_ADDSTRING, None, Some(LPARAM(ws.as_ptr() as isize)));
        }
    }
}

fn fill_list(list: HWND, rules: &[Replacement]) {
    unsafe {
        SendMessageW(list, LB_RESETCONTENT, None, None);
        for r in rules {
            let ws = wide(&replacement_line(r));
            SendMessageW(list, LB_ADDSTRING, None, Some(LPARAM(ws.as_ptr() as isize)));
        }
    }
}

/// Mise en page verticale, en pixels logiques convertis au DPI système.
struct Builder {
    kind: Kind,
    hwnd: HWND,
    dpi: u32,
    width: i32,
    y: i32,
    look: Look,
    next_text_id: i32,
    /// Liste ou texte qui rétrécit si l'écran est peu haut : rang de son cadre.
    elastic: Option<usize>,
}

/// Marge intérieure (px logiques).
const MARGIN: i32 = space::S5;
/// Haut du titre (px logiques).
const TITLE_Y: i32 = 18;
/// Hauteur d'un champ d'une ligne et des boutons (px logiques).
const FIELD_H: i32 = 36;

/// Hauteur retirée à la partie élastique (`elastic_h`) pour qu'un contenu de hauteur `wanted` tienne
/// dans `avail`.
fn shrink(wanted: i32, avail: i32, elastic_h: i32) -> i32 {
    (wanted - avail).clamp(0, (elastic_h - ELASTIC_MIN).max(0))
}

impl Builder {
    fn new(kind: Kind, title: &str, width: i32) -> Option<Self> {
        theme::load_fonts();
        unsafe {
            let hinst = GetModuleHandleW(None).ok()?;
            // Classe enregistrée une fois (les icônes ne sont créées qu'à ce moment).
            let mut known = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, ..Default::default() };
            if GetClassInfoExW(Some(hinst.into()), DIALOG_CLASS, &mut known).is_err() {
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(dialog_wndproc),
                    hInstance: hinst.into(),
                    lpszClassName: DIALOG_CLASS,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    hIcon: paint::exe_hicon(paint::icon_sizes().0).unwrap_or_default(),
                    hIconSm: paint::exe_hicon(paint::icon_sizes().1).unwrap_or_default(),
                    ..Default::default()
                };
                RegisterClassExW(&wc);
            }
            let hwnd = CreateWindowExW(
                WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT,
                DIALOG_CLASS,
                w!("Sooavoice"),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                100,
                100,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .ok()?;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, kind as isize);
            paint::style_caption(hwnd, theme::current().dark);
            let dpi = GetDpiForSystem().max(96);
            Some(Self {
                kind,
                hwnd,
                dpi,
                width,
                y: TITLE_Y + size::line(size::HEADING) + 2,
                look: Look { title: title.into(), dpi, ..Default::default() },
                next_text_id: ID_TEXT_BASE,
                elastic: None,
            })
        }
    }

    fn s(&self, v: i32) -> i32 {
        theme::px(v, self.dpi)
    }

    fn control(&self, class: PCWSTR, text: &str, style: WINDOW_STYLE, font: (FontKind, i32), r: RECT, id: i32) -> HWND {
        let t = wide(text);
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let c = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                PCWSTR(t.as_ptr()),
                WS_CHILD | WS_VISIBLE | style,
                self.s(r.left),
                self.s(r.top),
                self.s(r.right) - self.s(r.left),
                self.s(r.bottom) - self.s(r.top),
                Some(self.hwnd),
                Some(HMENU(id as isize as *mut core::ffi::c_void)),
                Some(hinst.into()),
                None,
            )
            .unwrap_or_default();
            let f = theme::font(font.0, self.s(font.1));
            SendMessageW(c, WM_SETFONT, Some(WPARAM(f.0 as usize)), Some(LPARAM(1)));
            c
        }
    }

    fn inner_width(&self) -> i32 {
        self.width - 2 * MARGIN
    }

    fn row(&self, h: i32) -> RECT {
        RECT { left: MARGIN, top: self.y, right: MARGIN + self.inner_width(), bottom: self.y + h }
    }

    fn text(&mut self, text: &str, role: Role, gap: i32) {
        let (kind, sz) = role.font();
        let h = paint::measuring(self.dpi, |c| theme::logical(c.measure(text, c.px(self.inner_width()), kind, sz), self.dpi));
        self.next_text_id += 1;
        let c = self.control(w!("STATIC"), text, WINDOW_STYLE(SS_OWNERDRAW), (kind, sz), self.row(h), self.next_text_id);
        self.look.roles.push((c, role));
        self.y += h + gap;
    }

    /// Phrase sous le titre.
    fn intro(&mut self, text: &str) {
        self.text(text, Role::Intro, space::S4);
    }

    /// Libellé d'un champ (juste au-dessus).
    fn label(&mut self, text: &str) {
        self.text(text, Role::Label, space::S1);
    }

    /// Précision.
    fn note(&mut self, text: &str) {
        self.text(text, Role::Note, space::S3);
    }

    /// Champ dans un cadre arrondi ; l'EDIT sans bordure est centré verticalement dedans.
    fn field(&mut self, id: i32, text: &str, style: WINDOW_STYLE, font: (FontKind, i32), fr: RECT) -> HWND {
        let eh = theme::logical(paint::edit_line(font.0, font.1, self.dpi), self.dpi);
        let top = fr.top + (FIELD_H - eh) / 2;
        let er = RECT { left: fr.left + space::S3, top, right: fr.right - space::S3, bottom: top + eh };
        let c = self.control(w!("EDIT"), text, WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32) | style, font, er, id);
        paint::prepare_edit(c, font.0, font.1, self.dpi);
        self.look.frames.push((fr, c));
        self.look.roles.push((c, Role::Field));
        self.y += FIELD_H + space::S3;
        c
    }

    fn edit(&mut self, id: i32, text: &str) -> HWND {
        self.field(id, text, WINDOW_STYLE(0), (FontKind::Text, size::BODY), self.row(FIELD_H))
    }

    /// Champ d'un raccourci clavier.
    fn edit_mono(&mut self, id: i32, text: &str) -> HWND {
        self.field(id, text, WINDOW_STYLE(0), (FontKind::Mono, size::SMALL), self.row(FIELD_H))
    }

    /// Commande à copier : champ en lecture seule (sélectionnable), bouton à sa droite.
    fn readonly_with_button(&mut self, id: i32, text: &str, button_id: i32, button: &str) {
        let row = self.row(FIELD_H);
        let w = self.button_width(button);
        self.field(id, text, WINDOW_STYLE(ES_READONLY as u32), (FontKind::Mono, size::SMALL), RECT { right: row.right - w - 10, ..row });
        self.button(button_id, button, RECT { left: row.right - w, ..row });
    }

    /// Contrôle à défilement (liste, texte multiligne) dans un cadre arrondi : retrait de quelques
    /// pixels pour laisser voir les coins.
    fn framed(&mut self, class: PCWSTR, id: i32, text: &str, style: WINDOW_STYLE, font: (FontKind, i32), h: i32) -> HWND {
        let fr = self.row(h);
        let i = space::S1;
        let r = RECT { left: fr.left + i, top: fr.top + i, right: fr.right - i, bottom: fr.bottom - i };
        let c = self.control(class, text, WS_TABSTOP | style, font, r, id);
        if theme::current().dark {
            paint::dark_scrollbars(c, true);
        }
        self.elastic = Some(self.look.frames.len());
        self.look.frames.push((fr, c));
        self.look.roles.push((c, Role::Field));
        self.y += h + space::S3;
        c
    }

    fn listbox(&mut self, id: i32, h: i32) -> HWND {
        let style = WS_VSCROLL | WINDOW_STYLE((LBS_NOTIFY | LBS_NOINTEGRALHEIGHT | LBS_OWNERDRAWFIXED | LBS_HASSTRINGS) as u32);
        self.framed(w!("LISTBOX"), id, "", style, (FontKind::Text, size::BODY), h)
    }

    /// Texte en lecture seule, replié : une longue dictée se lit sans défiler de côté.
    fn multiline(&mut self, id: i32, text: &str, h: i32) -> HWND {
        let style = WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32);
        self.framed(w!("EDIT"), id, text, style, (FontKind::Text, size::SMALL), h)
    }

    /// Ligne d'état (messages de validation, confirmations) : deux lignes réservées.
    fn status(&mut self) {
        let h = 2 * size::line(size::SMALL);
        let c = self.control(w!("STATIC"), "", WINDOW_STYLE(SS_OWNERDRAW), Role::Status.font(), self.row(h), ID_STATUS);
        self.look.roles.push((c, Role::Status));
        self.y += h + space::S2;
    }

    fn button_width(&self, text: &str) -> i32 {
        paint::measuring(self.dpi, |c| theme::logical(c.button_width(text, None, 16), self.dpi))
    }

    /// Le contrôle dépasse le bouton dessiné : place du contour de focus.
    fn button(&mut self, id: i32, text: &str, r: RECT) {
        let m = FOCUS_MARGIN;
        let r = RECT { left: r.left - m, top: r.top - m, right: r.right + m, bottom: r.bottom + m };
        self.control(w!("BUTTON"), text, WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32), (FontKind::Strong, size::SMALL), r, id);
        let style = match id {
            IDOK => ButtonStyle::Primary,
            ID_REMOVE => ButtonStyle::Danger,
            _ => ButtonStyle::Secondary,
        };
        self.look.buttons.insert(id, style);
    }

    /// Rangée de boutons alignée à droite ; `IDOK` = bouton principal (Entrée).
    fn buttons(&mut self, list: &[(i32, &str)]) {
        let gap = 10;
        let widths: Vec<i32> = list.iter().map(|(_, t)| self.button_width(t)).collect();
        let mut x = self.width - MARGIN - widths.iter().sum::<i32>() - (list.len() as i32 - 1) * gap;
        self.y += space::S1;
        for ((id, text), w) in list.iter().zip(widths) {
            self.button(*id, text, RECT { left: x, top: self.y, right: x + w, bottom: self.y + FIELD_H });
            x += w + gap;
        }
        self.y += FIELD_H + MARGIN - space::S1;
    }

    /// Écran peu haut : rétrécit la partie élastique et remonte tout ce qui est dessous.
    fn fit(&mut self, avail: i32) {
        let Some(k) = self.elastic else { return };
        let (fr, ctl) = self.look.frames[k];
        let cut = shrink(self.y, avail, fr.bottom - fr.top);
        if cut == 0 {
            return;
        }
        self.y -= cut;
        self.look.frames[k].0.bottom -= cut;
        for (r, _) in &mut self.look.frames {
            if r.top >= fr.bottom {
                r.top -= cut;
                r.bottom -= cut;
            }
        }
        unsafe {
            let mut c = GetWindow(self.hwnd, GW_CHILD).ok();
            while let Some(h) = c {
                let mut r = [windows::Win32::Foundation::POINT::default(); 2];
                let mut wr = RECT::default();
                let _ = GetWindowRect(h, &mut wr);
                (r[0].x, r[0].y, r[1].x, r[1].y) = (wr.left, wr.top, wr.right, wr.bottom);
                windows::Win32::Graphics::Gdi::MapWindowPoints(None, Some(self.hwnd), &mut r);
                let (w, height) = (r[1].x - r[0].x, r[1].y - r[0].y);
                if h == ctl {
                    let _ = SetWindowPos(h, None, 0, 0, w, height - self.s(cut), SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
                } else if r[0].y >= self.s(fr.bottom) {
                    let _ = SetWindowPos(h, None, r[0].x, r[0].y - self.s(cut), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
                c = GetWindow(h, GW_HWNDNEXT).ok();
            }
        }
    }

    fn finish_with_words(self, sink: Option<EventSink>, words: Vec<String>, focus: Option<HWND>) {
        self.finish_all(sink, Vec::new(), words, None, focus);
    }

    fn finish(
        self,
        sink: Option<EventSink>,
        rules: Vec<Replacement>,
        validate: Option<HotkeyValidator>,
        focus: Option<HWND>,
    ) {
        self.finish_all(sink, rules, Vec::new(), validate, focus);
    }

    fn finish_all(
        mut self,
        sink: Option<EventSink>,
        rules: Vec<Replacement>,
        words: Vec<String>,
        validate: Option<HotkeyValidator>,
        focus: Option<HWND>,
    ) {
        unsafe {
            let mut work = RECT::default();
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut work as *mut RECT as *mut core::ffi::c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut frame = RECT::default();
            let _ = AdjustWindowRectEx(&mut frame, style, false, WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT);
            let avail = max_height(work.bottom - work.top) - (frame.bottom - frame.top);
            self.fit((avail as i64 * 96 / self.dpi as i64) as i32);
            if let Some(k) = self.elastic {
                text_margins(self.look.frames[k].1, self.dpi);
            }
            let (w, h) = (self.s(self.width) + frame.right - frame.left, self.s(self.y) + frame.bottom - frame.top);
            // Centré sur la zone de travail de l'écran principal.
            let x = work.left + ((work.right - work.left) - w).max(0) / 2;
            let y = work.top + ((work.bottom - work.top) - h).max(0) / 2;
            let _ = SetWindowPos(self.hwnd, None, paint::place_x(x), y, w, h, SWP_NOZORDER);
            OPEN.with(|o| o.borrow_mut().push(Open { kind: self.kind, hwnd: self.hwnd, look: self.look, sink, rules, words, validate }));
            if paint::OFFSCREEN.with(|o| o.get()) {
                // Aperçus : jamais d'activation (la session de l'utilisateur reste intacte).
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                return;
            }
            let _ = ShowWindow(self.hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(self.hwnd);
            if let Some(f) = focus {
                let _ = SetFocus(Some(f));
            }
        }
    }
}

/// Marges d'un texte de plusieurs lignes dans son cadre (sans effet sur une liste).
fn text_margins(edit: HWND, dpi: u32) {
    let mut rc = RECT::default();
    unsafe {
        if GetDlgCtrlID(edit) != ID_HISTORY_TEXT {
            return;
        }
        let _ = GetClientRect(edit, &mut rc);
        let (x, y) = (theme::px(space::S2, dpi), theme::px(6, dpi));
        let r = RECT { left: x, top: y, right: rc.right - x, bottom: rc.bottom - y };
        SendMessageW(edit, EM_SETRECT, None, Some(LPARAM(&r as *const RECT as isize)));
    }
}

#[cfg(test)]
thread_local! {
    /// Hauteur d'écran imposée (essais d'un petit écran).
    static SMALL_SCREEN: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
}

/// Hauteur d'écran utilisable.
fn max_height(work: i32) -> i32 {
    #[cfg(test)]
    if let Some(h) = SMALL_SCREEN.with(|s| s.get()) {
        return h;
    }
    work
}

// ------------------------------------------------------------------ dessin

fn look_of(h: HWND) -> Option<Look> {
    OPEN.with(|o| o.borrow().iter().find(|e| e.hwnd == h).map(|e| e.look.clone()))
}

/// Titre et cadres des champs.
fn paint_dialog(c: &Canvas, rc: RECT, look: &Look) {
    let pal = c.pal;
    let p = |v: i32| c.px(v);
    let title = RECT { left: p(MARGIN), top: p(TITLE_Y), right: rc.right - p(MARGIN), bottom: p(TITLE_Y + size::line(size::HEADING)) };
    c.text(&look.title, title, FontKind::Strong, size::HEADING, pal.text, LINE);
    let focus = unsafe { GetFocus() };
    for (r, ctl) in &look.frames {
        let r = RECT { left: p(r.left), top: p(r.top), right: p(r.right), bottom: p(r.bottom) };
        c.round_rect(r, theme::radius::SM, Some(pal.bg), Some(pal.line_strong));
        if *ctl == focus {
            c.focus_ring(r, theme::radius::SM);
        }
    }
}

fn draw_item(hwnd: HWND, dis: &DRAWITEMSTRUCT) {
    let Some(look) = look_of(hwnd) else { return };
    let pal = *theme::current();
    let c = Canvas { dc: dis.hDC, dpi: look.dpi, pal };
    let r = dis.rcItem;
    let selected = dis.itemState.0 & ODS_SELECTED.0 != 0;
    let focused = dis.itemState.0 & ODS_FOCUS.0 != 0;
    if dis.CtlType == ODT_BUTTON {
        let style = look.buttons.get(&(dis.CtlID as i32)).copied().unwrap_or(ButtonStyle::Secondary);
        c.fill(r, pal.bg);
        c.button(c.grow(r, -FOCUS_MARGIN), &get_text(dis.hwndItem), None, style, selected);
        if focused {
            c.focus_ring(r, theme::radius::SM + FOCUS_MARGIN);
        }
    } else if dis.CtlType == ODT_STATIC {
        c.fill(r, pal.bg);
        let role = look.roles.iter().find(|(h, _)| *h == dis.hwndItem).map_or(Role::Note, |(_, r)| *r);
        let (kind, sz) = role.font();
        // Un message d'état imprévu, trop long, finit par des points de suspension.
        let max = (role == Role::Status).then_some(2);
        c.paragraph(&get_text(dis.hwndItem), r, kind, sz, text_color(role, look.tone, &pal), max);
    } else if dis.CtlType == ODT_LISTBOX {
        c.fill(r, pal.bg);
        if dis.itemID == u32::MAX {
            return;
        }
        let text = list_text(dis.hwndItem, dis.itemID as usize);
        let (bg, fg) = if selected { (Some(pal.accent_soft), pal.accent_text) } else { (None, pal.text) };
        let inner = RECT { left: r.left + c.px(2), top: r.top + c.px(1), right: r.right - c.px(2), bottom: r.bottom - c.px(1) };
        if let Some(bg) = bg {
            c.round_rect(inner, theme::radius::XS, Some(bg), None);
        }
        let tr = RECT { left: r.left + c.px(space::S2), top: inner.top, right: r.right - c.px(space::S2), bottom: inner.bottom };
        c.text(&text, tr, if selected { FontKind::Strong } else { FontKind::Text }, size::BODY, fg, LINE);
    }
}

fn list_text(list: HWND, i: usize) -> String {
    unsafe {
        let n = SendMessageW(list, LB_GETTEXTLEN, Some(WPARAM(i)), None).0;
        if n <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; n as usize + 1];
        let got = SendMessageW(list, LB_GETTEXT, Some(WPARAM(i)), Some(LPARAM(buf.as_mut_ptr() as isize))).0;
        String::from_utf16_lossy(&buf[..got.max(0) as usize])
    }
}

fn text_color(role: Role, tone: Tone, pal: &Palette) -> Rgb {
    match (role, tone) {
        (Role::Label | Role::Field, _) => pal.text,
        (Role::Intro, _) | (Role::Status, Tone::Info) => pal.text_2,
        (Role::Note, _) => pal.text_3,
        (Role::Status, Tone::Done) => pal.ok,
        (Role::Status, Tone::Error) => pal.danger,
    }
}

// ------------------------------------------------------------------ procédure de fenêtre

/// Suite donnée au remplacement demandé : ajouté, ou ce qui l'empêche. Un avertissement garde la
/// saisie : la même demande, refaite, est acceptée.
pub fn reponse_remplacement(ok: bool, texte: &str) {
    let Some(h) = find(Kind::Replacements) else { return };
    set_status(h, if ok { Tone::Done } else { Tone::Error }, texte);
    if ok {
        let de = child(h, ID_EDIT1);
        set_text(de, "");
        set_text(child(h, ID_EDIT2), "");
        // SAFETY : champ de ce dialogue, sur son thread.
        unsafe {
            let _ = SetFocus(Some(de));
        }
    }
}

fn set_status(h: HWND, tone: Tone, text: &str) {
    OPEN.with(|o| {
        if let Some(e) = o.borrow_mut().iter_mut().find(|e| e.hwnd == h) {
            e.look.tone = tone;
        }
    });
    let c = child(h, ID_STATUS);
    set_text(c, text);
    unsafe {
        let _ = InvalidateRect(Some(c), None, false);
    }
}

fn send(sink: &Option<EventSink>, r: DialogResult) {
    if let Some(s) = sink {
        s.send(AppEvent::Dialog(r));
    }
}

fn close(h: HWND) {
    unsafe {
        let _ = DestroyWindow(h);
    }
}

/// Copie des données utiles hors du RefCell (la procédure peut être réentrée).
#[allow(clippy::type_complexity)]
fn snapshot(h: HWND) -> Option<(Option<EventSink>, Vec<Replacement>, Vec<String>, Option<HotkeyValidator>)> {
    OPEN.with(|o| {
        o.borrow()
            .iter()
            .find(|e| e.hwnd == h)
            .map(|e| (e.sink.clone(), e.rules.clone(), e.words.clone(), e.validate))
    })
}

fn on_command(h: HWND, kind: Kind, id: i32, code: u32) {
    if matches!((id, code), (ID_EDIT1..=ID_EDIT3 | ID_HISTORY_TEXT, EN_SETFOCUS | EN_KILLFOCUS) | (ID_LIST, LBN_SETFOCUS | LBN_KILLFOCUS)) {
        // Contour de focus des cadres.
        unsafe {
            let _ = InvalidateRect(Some(h), None, false);
        }
        return;
    }
    let Some((sink, rules, words, validate)) = snapshot(h) else { return };
    match (kind, id) {
        (_, IDCANCEL) => close(h),
        (Kind::AddWord, IDOK) => match validate_word(&get_text(child(h, ID_EDIT1))) {
            Ok(word) => {
                set_status(h, Tone::Done, &format!("Ajouté : {word}"));
                send(&sink, DialogResult::AddWord(word));
                let e = child(h, ID_EDIT1);
                set_text(e, "");
                unsafe {
                    let _ = SetFocus(Some(e));
                }
            }
            Err(e) => set_status(h, Tone::Error, &e),
        },
        (Kind::AddWord, ID_REMOVE) => {
            let sel = unsafe { SendMessageW(child(h, ID_LIST), LB_GETCURSEL, None, None) }.0;
            match usize::try_from(sel).ok().and_then(|i| words.get(i)) {
                Some(w) => {
                    set_status(h, Tone::Done, &format!("Retiré : {w}"));
                    send(&sink, DialogResult::RemoveWord(w.clone()));
                }
                None => set_status(h, Tone::Error, "Choisissez d'abord un mot dans la liste."),
            }
        }
        (Kind::Replacements, IDOK) => {
            let (fe, te) = (child(h, ID_EDIT1), child(h, ID_EDIT2));
            match validate_replacement(&get_text(fe), &get_text(te), &rules) {
                // La réponse vient par `reponse_remplacement` : la règle peut être risquée.
                Ok(r) => send(&sink, DialogResult::AddReplacement(r)),
                Err(e) => set_status(h, Tone::Error, &e),
            }
        }
        (Kind::Replacements, ID_REMOVE) => {
            let sel = unsafe { SendMessageW(child(h, ID_LIST), LB_GETCURSEL, None, None) }.0;
            match usize::try_from(sel).ok().and_then(|i| rules.get(i)) {
                Some(r) => {
                    set_status(h, Tone::Done, &format!("Supprimé : {}", replacement_line(r)));
                    send(&sink, DialogResult::RemoveReplacement { from: r.from.clone() });
                }
                None => set_status(h, Tone::Error, "Choisissez d'abord une règle dans la liste."),
            }
        }
        (Kind::Replacements, ID_LIST) if code == LBN_SELCHANGE => {
            // Sélectionner une règle pré-remplit les champs (pour la corriger).
            let sel = unsafe { SendMessageW(child(h, ID_LIST), LB_GETCURSEL, None, None) }.0;
            if let Some(r) = usize::try_from(sel).ok().and_then(|i| rules.get(i)) {
                set_text(child(h, ID_EDIT1), &r.from);
                set_text(child(h, ID_EDIT2), &r.to);
            }
        }
        (Kind::Hotkeys, IDOK) => {
            let Some(v) = validate else { return };
            match validate_hotkeys(&get_text(child(h, ID_EDIT1)), &get_text(child(h, ID_EDIT2)), v) {
                Ok(hk) => {
                    send(&sink, DialogResult::SetHotkeys(hk));
                    close(h);
                }
                Err(e) => set_status(h, Tone::Error, &e),
            }
        }
        (Kind::Pair, IDOK) => {
            set_status(h, Tone::Info, "Recherche relancée…");
            send(
                &sink,
                DialogResult::PairSearch { host: get_text(child(h, ID_EDIT1)).trim().to_string(), screen: get_text(child(h, ID_EDIT2)).trim().to_string() },
            );
        }
        (Kind::Pair, ID_COPY_ALL) => {
            let e = child(h, ID_EDIT3);
            select_all(e);
            unsafe {
                SendMessageW(e, WM_COPY, None, None);
            }
            set_status(h, Tone::Done, "Commande copiée. Dans le terminal Linux, collez-la avec Ctrl+Maj+V.");
        }
        (Kind::History, IDOK) => close(h),
        (Kind::History, ID_COPY_ALL) => {
            let e = child(h, ID_HISTORY_TEXT);
            select_all(e);
            unsafe {
                SendMessageW(e, WM_COPY, None, None);
            }
        }
        (Kind::History, ID_OPEN_DIR) => {
            if let Ok(dir) = crate::config::local_data_dir() {
                let p = dir.join(crate::history::HISTORY_DIR_NAME);
                let ws = wide(&p.to_string_lossy());
                unsafe {
                    ShellExecuteW(Some(h), w!("open"), PCWSTR(ws.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
                }
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn dialog_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let kind = Kind::from_isize(unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) });
    match (msg, kind) {
        (WM_COMMAND, Some(kind)) => {
            let id = (wparam.0 & 0xFFFF) as u16 as i32;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            on_command(hwnd, kind, id, code);
            LRESULT(0)
        }
        (WM_ERASEBKGND, _) => LRESULT(1),
        (WM_PAINT, _) => {
            let look = look_of(hwnd).unwrap_or_default();
            let dpi = if look.dpi == 0 { unsafe { GetDpiForSystem() }.max(96) } else { look.dpi };
            paint::paint_buffered(hwnd, dpi, *theme::current(), |c, rc| paint_dialog(c, rc, &look));
            LRESULT(0)
        }
        (WM_PRINTCLIENT, _) => {
            let look = look_of(hwnd).unwrap_or_default();
            let dpi = if look.dpi == 0 { 96 } else { look.dpi };
            paint::render_to(hwnd, HDC(wparam.0 as *mut core::ffi::c_void), dpi, *theme::current(), |c, rc| paint_dialog(c, rc, &look));
            LRESULT(0)
        }
        (WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX, _) => {
            // Champs (en lecture seule : STATIC) et listes ; les textes sont dessinés par WM_DRAWITEM.
            let pal = theme::current();
            let dc = HDC(wparam.0 as *mut core::ffi::c_void);
            unsafe {
                SetTextColor(dc, pal.text.colorref());
                SetBkColor(dc, pal.bg.colorref());
            }
            LRESULT(paint::brush(pal.bg).0 as isize)
        }
        (WM_DRAWITEM, _) => {
            // SAFETY : lparam pointe sur un DRAWITEMSTRUCT valide pendant le message.
            let dis = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
            draw_item(hwnd, dis);
            LRESULT(1)
        }
        (WM_MEASUREITEM, _) => {
            // SAFETY : idem, MEASUREITEMSTRUCT (envoyé à la création de la liste).
            let mis = unsafe { &mut *(lparam.0 as *mut MEASUREITEMSTRUCT) };
            if mis.CtlType == ODT_LISTBOX {
                mis.itemHeight = theme::px(LIST_ITEM_H, unsafe { GetDpiForSystem() }.max(96)) as u32;
            }
            LRESULT(1)
        }
        // DM_GETDEFID : Entrée = IDOK (les boutons dessinés ne portent pas BS_DEFPUSHBUTTON).
        (0x0400, _) => LRESULT(((0x534Bu32 << 16) | IDOK as u32) as isize),
        (WM_SETTINGCHANGE | WM_THEMECHANGED, _) => {
            let dark = theme::current().dark;
            paint::style_caption(hwnd, dark);
            if let Some(look) = look_of(hwnd) {
                for (h, role) in &look.roles {
                    if *role == Role::Field {
                        paint::dark_scrollbars(*h, dark);
                    }
                }
            }
            unsafe {
                let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        (WM_CLOSE, _) => {
            close(hwnd);
            LRESULT(0)
        }
        (WM_DESTROY, _) => {
            OPEN.with(|o| o.borrow_mut().retain(|e| e.hwnd != hwnd));
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::BackendKind;
    use chrono::{Local, TimeZone};

    #[test]
    fn word_validation() {
        assert_eq!(validate_word("  Sooatek \t"), Ok("Sooatek".into()));
        assert_eq!(validate_word("Jean   Dupont\r\n"), Ok("Jean Dupont".into()));
        assert!(validate_word("   ").is_err());
        assert!(validate_word(&"a".repeat(61)).is_err());
        assert!(validate_word("un deux trois quatre cinq six").is_err());
        assert_eq!(validate_word("l’Île-Sainte-Marie"), Ok("l’Île-Sainte-Marie".into()));
    }

    #[test]
    fn replacement_validation() {
        let existing = vec![Replacement { from: "soatek".into(), to: "Sooatek".into() }];
        assert_eq!(
            validate_replacement(" so a tek ", "Sooatek", &[]),
            Ok(Replacement { from: "so a tek".into(), to: "Sooatek".into() })
        );
        assert!(validate_replacement("", "x", &[]).is_err());
        assert!(validate_replacement("x", "  ", &[]).is_err());
        assert!(validate_replacement("abc", "abc", &[]).is_err());
        assert!(validate_replacement("SOATEK", "Sooatek", &existing).is_err());
        // Même forme fautive, nouvelle cible : autorisé (l'App remplace la règle).
        assert!(validate_replacement("soatek", "SOOATEK", &existing).is_ok());
    }

    #[test]
    fn partie_elastique() {
        assert_eq!(shrink(500, 600, 172), 0);
        assert_eq!(shrink(560, 500, 172), 60);
        // Jamais sous la hauteur minimale.
        assert_eq!(shrink(900, 500, 172), 172 - ELASTIC_MIN);
        assert_eq!(shrink(900, 500, 60), 0);
    }

    /// Écran peu haut : la liste rétrécit, les boutons restent dans la fenêtre et sous la liste.
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn petit_ecran_boutons_visibles() {
        use crate::ui::meeting_window::tests::{apercu_dir, pump};
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        theme::force_dark(Some(false));
        let dpi = unsafe { GetDpiForSystem() }.max(96);
        let screen = theme::px(440, dpi);
        SMALL_SCREEN.with(|s| s.set(Some(screen)));
        let (tx, _rx) = crossbeam_channel::unbounded();
        open_add_word(None, &["Sooatek".to_string(), "Nosy Be".to_string()], EventSink::detached(tx));
        SMALL_SCREEN.with(|s| s.set(None));
        pump(150);
        let h = find(Kind::AddWord).unwrap();
        let rect = |c: HWND| {
            let mut r = RECT::default();
            unsafe {
                let _ = GetWindowRect(c, &mut r);
            }
            r
        };
        let (win, list, status, ok) = (rect(h), rect(child(h, ID_LIST)), rect(child(h, ID_STATUS)), rect(child(h, IDOK)));
        paint::capture_png(h, &apercu_dir().join("dialogue-petit-ecran-clair.png")).unwrap();
        close_all();
        pump(50);
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
        assert!(win.bottom - win.top <= screen, "fenêtre de {} px pour {screen}", win.bottom - win.top);
        assert!(list.bottom < status.top && status.bottom <= ok.top + theme::px(FOCUS_MARGIN, dpi) && ok.bottom < win.bottom);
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
            open_add_word(None, &["Sooatek".to_string()], sink.clone());
            pump(250);
        };
        theme::force_dark(Some(false));
        open();
        let clair = paint::capture_rgb(find(Kind::AddWord).unwrap());
        theme::force_dark(Some(true));
        unsafe { SendMessageW(find(Kind::AddWord).unwrap(), WM_THEMECHANGED, None, None) };
        pump(250);
        let change = paint::capture_rgb(find(Kind::AddWord).unwrap());
        close_all();
        pump(50);
        open();
        let sombre = paint::capture_rgb(find(Kind::AddWord).unwrap());
        close_all();
        pump(50);
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
        let ecart = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(x, y)| x.abs_diff(**y) > 8).count() * 1000 / a.len();
        assert!(ecart(&clair.2, &sombre.2) > 800);
        // Au plus quelques pixels : curseur de saisie, animation de la barre de titre.
        assert!(ecart(&change.2, &sombre.2) <= 1, "{} pour mille", ecart(&change.2, &sombre.2));
    }

    fn ok_validator(s: &str) -> Result<(), String> {
        if s.contains('+') { Ok(()) } else { Err("invalide".into()) }
    }

    #[test]
    fn hotkey_validation() {
        assert_eq!(
            validate_hotkeys(" Ctrl+Alt+Space ", "Ctrl+Alt+M", ok_validator),
            Ok(HotkeySettings { toggle: "Ctrl+Alt+Space".into(), add_selection: "Ctrl+Alt+M".into() })
        );
        assert!(validate_hotkeys("Space", "Ctrl+Alt+M", ok_validator).unwrap_err().starts_with("Écoute"));
        assert!(validate_hotkeys("Ctrl+Alt+M", "M", ok_validator).unwrap_err().starts_with("Ajout"));
        assert!(validate_hotkeys("Ctrl+Alt+M", "alt+ctrl+m", ok_validator).is_err());
    }

    #[test]
    fn history_lines() {
        let e = HistoryEntry {
            at: Local.with_ymd_and_hms(2026, 11, 1, 17, 5, 0).single().unwrap(),
            app: "WINWORD.EXE".into(),
            text: "Bonjour,\nc’est un essai.".into(),
            delivered: true,
            in_clipboard: false,
            latency_ms: 300,
            backend: BackendKind::Gpu,
            dest: None,
        };
        assert_eq!(history_line(&e), "01/11/2026 17:05  WINWORD.EXE  Bonjour, c’est un essai.");
        let mut e2 = e.clone();
        e2.delivered = false;
        e2.app = String::new();
        assert!(history_line(&e2).contains("?  Bonjour"));
        assert!(history_line(&e2).ends_with("[non tapé]"));
        e2.in_clipboard = true;
        assert!(history_line(&e2).ends_with("[non tapé, laissé dans le presse-papiers]"));
        let mut e3 = e2.clone();
        e3.dest = Some("→ écran ubuntu-2823a28e : copié".into());
        assert_eq!(history_line(&e3), "01/11/2026 17:05  → écran ubuntu-2823a28e : copié  Bonjour, c’est un essai.");
        assert_eq!(history_text(&[]), "Aucune dictée dans l'historique.");
        let many = vec![e; HISTORY_MAX + 10];
        assert_eq!(history_text(&many).split("\r\n").count(), HISTORY_MAX);
    }

    fn entry(h: u32, m: u32, app: &str, text: &str, dest: Option<&str>) -> HistoryEntry {
        HistoryEntry {
            at: Local.with_ymd_and_hms(2026, 11, 2, h, m, 0).single().unwrap(),
            app: app.into(),
            text: text.into(),
            delivered: true,
            in_clipboard: false,
            latency_ms: 300,
            backend: BackendKind::Gpu,
            dest: dest.map(String::from),
        }
    }

    /// Dialogue « Ajouter un mot » piloté par messages (hors écran, sans activation) : saisie,
    /// IDOK (Entrée) → résultat ; sélection dans la liste + Retirer → résultat.
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn ajout_de_mot_pilote() {
        use crate::ui::meeting_window::tests::pump;
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        theme::force_dark(Some(false));
        let (tx, rx) = crossbeam_channel::unbounded();
        open_add_word(None, &["Sooatek".to_string(), "Nosy Be".to_string()], EventSink::detached(tx));
        pump(100);
        let h = find(Kind::AddWord).unwrap();
        unsafe {
            set_text(child(h, ID_EDIT1), "  Antananarivo ");
            SendMessageW(h, WM_COMMAND, Some(WPARAM(IDOK as usize)), Some(LPARAM(0)));
            SendMessageW(child(h, ID_LIST), LB_SETCURSEL, Some(WPARAM(1)), None);
            SendMessageW(h, WM_COMMAND, Some(WPARAM(ID_REMOVE as usize)), Some(LPARAM(0)));
            // DM_GETDEFID → IDOK.
            let def = SendMessageW(h, 0x0400, None, None).0 as u32;
            assert_eq!(def & 0xFFFF, IDOK as u32);
        }
        assert_eq!(get_text(child(h, ID_STATUS)), "Retiré : Nosy Be");
        close_all();
        pump(50);
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
        let got: Vec<DialogResult> = rx.try_iter().filter_map(|e| if let AppEvent::Dialog(d) = e { Some(d) } else { None }).collect();
        assert_eq!(got, vec![DialogResult::AddWord("Antananarivo".into()), DialogResult::RemoveWord("Nosy Be".into())]);
        assert_eq!(open_count(), 0);
    }

    /// Dialogue « Remplacements » (hors écran) : rien n'est dit ajouté avant la réponse de l'App ; un
    /// avertissement garde la saisie, et la même demande repart à la seconde validation.
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn remplacement_risque_pilote() {
        use crate::ui::meeting_window::tests::pump;
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        theme::force_dark(Some(false));
        let (tx, rx) = crossbeam_channel::unbounded();
        open_replacements(&[], EventSink::detached(tx));
        pump(100);
        let h = find(Kind::Replacements).unwrap();
        let champs = || (get_text(child(h, ID_EDIT1)), get_text(child(h, ID_EDIT2)));
        let valider = || unsafe { SendMessageW(h, WM_COMMAND, Some(WPARAM(IDOK as usize)), Some(LPARAM(0))) };
        set_text(child(h, ID_EDIT1), "rose");
        set_text(child(h, ID_EDIT2), "Roze");
        valider();
        assert!(!get_text(child(h, ID_STATUS)).contains("Ajouté"));
        reponse_remplacement(false, "« rose » est un mot courant. Validez encore pour confirmer.");
        assert!(get_text(child(h, ID_STATUS)).starts_with("« rose » est un mot courant"));
        assert_eq!(champs(), ("rose".into(), "Roze".into()));
        valider();
        reponse_remplacement(true, "Ajouté");
        assert_eq!((get_text(child(h, ID_STATUS)), champs()), ("Ajouté".into(), (String::new(), String::new())));
        close_all();
        pump(50);
        reponse_remplacement(true, "Ajouté"); // dialogue fermé entre-temps
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
        let got = rx.try_iter().filter(|e| matches!(e, AppEvent::Dialog(DialogResult::AddReplacement(r)) if r.from == "rose" && r.to == "Roze")).count();
        assert_eq!(got, 2);
    }

    /// Aperçus des cinq dialogues (clair et sombre), capturés hors écran dans target\\apercus.
    #[test]
    #[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
    fn apercu_dialogues() {
        use crate::ui::meeting_window::tests::{apercu_dir, pump};
        if crate::win::in_service_session() {
            return;
        }
        paint::OFFSCREEN.with(|o| o.set(true));
        let words: Vec<String> = ["Sooatek", "PHP2Shell", "Antananarivo", "Nosy Be", "large-v3-turbo"].iter().map(|s| s.to_string()).collect();
        let rules = vec![
            Replacement { from: "so a tek".into(), to: "Sooatek".into() },
            Replacement { from: "nozy bé".into(), to: "Nosy Be".into() },
            Replacement { from: "next j s".into(), to: "Next.js".into() },
        ];
        let hist = vec![
            entry(9, 14, "WINWORD.EXE", "Bonjour à tous, voici le compte rendu de la réunion de lundi.", None),
            entry(9, 2, "OUTLOOK.EXE", "Merci pour votre retour, je vous envoie le devis dans la journée.", None),
            entry(8, 47, "", "", Some("→ écran ubuntu-2823a28e : copié")),
        ];
        let hk = HotkeySettings { toggle: "Ctrl+Alt+Space".into(), add_selection: "Ctrl+Alt+M".into() };
        for dark in [false, true] {
            theme::force_dark(Some(dark));
            let suffix = if dark { "sombre" } else { "clair" };
            let (tx, _rx) = crossbeam_channel::unbounded();
            let sink = EventSink::detached(tx);
            type Opener<'a> = Box<dyn Fn() + 'a>;
            let shots: [(&str, Opener); 5] = [
                ("dialogue-vocabulaire", Box::new(|| open_add_word(Some("Ambatondrazaka"), &words, sink.clone()))),
                ("dialogue-remplacements", Box::new(|| open_replacements(&rules, sink.clone()))),
                ("dialogue-historique", Box::new(|| open_history(&hist))),
                ("dialogue-raccourcis", Box::new(|| open_hotkeys(&hk, ok_validator, sink.clone()))),
                ("dialogue-appairage", Box::new(|| open_pairing("483-912", &["ubuntu-2823a28e".to_string()], sink.clone()))),
            ];
            for (name, open) in shots.iter() {
                open();
                pump(250);
                let h = OPEN.with(|o| o.borrow().last().map(|e| e.hwnd)).unwrap();
                if *name == "dialogue-remplacements" {
                    unsafe {
                        SendMessageW(child(h, ID_LIST), LB_SETCURSEL, Some(WPARAM(1)), None);
                    }
                    set_status(h, Tone::Done, "Ajouté : so a tek  →  Sooatek");
                    pump(100);
                }
                paint::capture_png(h, &apercu_dir().join(format!("{name}-{suffix}.png"))).unwrap();
                close_all();
                pump(50);
            }
        }
        theme::force_dark(None);
        paint::OFFSCREEN.with(|o| o.set(false));
    }
}

//! Dialogues Win32 non modaux (thread principal) : ajouter un mot, remplacements, historique,
//! raccourcis, appairage du relais — aux couleurs de la charte Sooatek (`theme`, `paint`).
//!
//! - En-tête au dégradé nuit (logo, sur-titre, titre) dessiné sur la fenêtre ; fond, cadres des
//!   champs et des listes dessinés aussi. Contrôles natifs : `STATIC` (textes), `EDIT` sans bordure
//!   posés dans un cadre arrondi, `LISTBOX` dessinée (`LBS_OWNERDRAWFIXED`), boutons `BS_OWNERDRAW`
//!   dessinés par `paint::Canvas::button`. Polices Inter / JetBrains Mono ; clair ou sombre selon
//!   Windows (relu au changement de thème).
//! - Un seul exemplaire de chaque dialogue : rouvrir le ramène au premier plan.
//! - Tab / Entrée / Échap via `IsDialogMessageW` (appelé par `msgloop::run` → `is_dialog_message`).
//!   Entrée = `IDOK` (1) (réponse à `DM_GETDEFID`), Échap = `IDCANCEL` (2).
//! - Les résultats partent vers l'App par `AppEvent::Dialog(DialogResult)` ; le dialogue ne modifie
//!   jamais les fichiers lui-même.
//! - Ces fenêtres prennent le focus, c'est voulu : l'utilisateur les ouvre pour taper.

use crate::types::{AppEvent, DialogResult, EventSink, HistoryEntry, HotkeySettings, Replacement};
use crate::ui::paint::{self, ButtonStyle, Canvas, LINE};
use crate::ui::theme::{self, FontKind, Palette, Rgb, brand, size, space};
use std::cell::RefCell;
use std::collections::HashMap;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, HBRUSH, HDC, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RedrawWindow, SetBkColor,
    SetTextColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_FOCUS, ODS_SELECTED, ODT_BUTTON, ODT_LISTBOX, SetWindowTheme};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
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
/// SS_NOPREFIX : « & » affiché tel quel dans les textes STATIC.
const SS_NOPREFIX: u32 = 0x0080;
/// Premier identifiant des textes `STATIC` (couleur choisie par contrôle).
const ID_TEXT_BASE: i32 = 200;
/// Hauteur de l'en-tête nuit (px logiques), identique aux formulaires du mode réunion.
const HEADER_H: i32 = 84;
/// Hauteur d'une ligne de liste (px logiques).
const LIST_ITEM_H: i32 = 28;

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

/// Rôle d'un contrôle texte : décide de ses couleurs (WM_CTLCOLOR*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Libellé de champ (Inter 600, `text_2`).
    Label,
    /// Texte explicatif (Inter 400, `text_3`).
    Note,
    /// Ligne d'état (Inter 400, `accent_text`).
    Status,
    /// Champ (EDIT, y compris en lecture seule) : fond `surface`, texte `text`.
    Field,
}

/// Décor dessiné par la fenêtre (px logiques) et rôle des contrôles.
#[derive(Debug, Clone, Default)]
struct Look {
    header_title: String,
    header_sub: String,
    /// Cadres arrondis des champs et listes.
    frames: Vec<RECT>,
    roles: Vec<(HWND, Role)>,
    buttons: HashMap<i32, ButtonStyle>,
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
            set_status(h, "Sélection capturée : Entrée pour l'ajouter, Échap pour annuler.");
        }
        activate(h);
        return;
    }
    let Some(mut d) = Builder::new(Kind::AddWord, "Sooavoice — vocabulaire", "Vocabulaire personnel", "DICTÉE · VOCABULAIRE", 460) else {
        return;
    };
    d.note("Mots et noms propres à faire reconnaître : ils sont passés à Whisper comme contexte.");
    d.label("Mot ou nom propre");
    let edit = d.edit(ID_EDIT1, prefill.unwrap_or(""));
    d.label("Votre vocabulaire (le plus récent en premier)");
    let list = d.listbox(ID_LIST, 172);
    d.status();
    d.buttons(&[(IDOK, "Ajouter"), (ID_REMOVE, "Retirer"), (IDCANCEL, "Fermer")]);
    let h = d.hwnd;
    d.finish_with_words(Some(sink), words.to_vec(), Some(edit));
    fill_words(list, words);
    select_all(edit);
    if prefill.is_some() {
        set_status(h, "Sélection capturée : Entrée pour l'ajouter, Échap pour annuler.");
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
    let Some(mut d) = Builder::new(Kind::Replacements, "Sooavoice — remplacements", "Remplacements", "DICTÉE · CORRECTIONS", 500) else {
        return;
    };
    d.note("Après chaque phrase, la forme mal transcrite (mots entiers, casse ignorée) est remplacée par la bonne forme. Choisir une règle la recopie dans les champs.");
    let list = d.listbox(ID_LIST, 200);
    d.label("Mal transcrit");
    let from = d.edit(ID_EDIT1, "");
    d.label("Bonne forme");
    d.edit(ID_EDIT2, "");
    d.status();
    d.buttons(&[(IDOK, "Ajouter"), (ID_REMOVE, "Supprimer"), (IDCANCEL, "Fermer")]);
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
    let Some(mut d) = Builder::new(Kind::History, "Sooavoice — historique", "Historique des dictées", "DICTÉE · HISTORIQUE", 760) else {
        return;
    };
    d.note(&format!("{} dernières dictées : texte seul, jamais d'audio ; effacées après la durée de rétention.", HISTORY_MAX));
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
    let Some(mut d) = Builder::new(Kind::Hotkeys, "Sooavoice — raccourcis", "Raccourcis clavier", "DICTÉE · RACCOURCIS", 440) else {
        return;
    };
    d.note("Format : Ctrl+Alt+Space, Ctrl+Shift+F9, Win+Alt+D… (attention, Ctrl+Alt = AltGr en AZERTY).");
    d.label("Activer / couper l'écoute");
    let first = d.edit(ID_EDIT1, &current.toggle);
    d.label("Ajouter le texte sélectionné au vocabulaire");
    d.edit(ID_EDIT2, &current.add_selection);
    d.status();
    d.buttons(&[(IDOK, "Enregistrer"), (IDCANCEL, "Annuler")]);
    d.finish(Some(sink), Vec::new(), Some(validate), Some(first));
    select_all(first);
}

/// « Appairer une machine Linux » : commande à lancer sur la machine (avec le code), champs
/// facultatifs (adresse, écran Synergy), ligne d'état mise à jour par la recherche.
pub fn open_pairing(code: &str, paired: &[String], sink: EventSink) {
    if let Some(h) = find(Kind::Pair) {
        activate(h);
        return;
    }
    let Some(mut d) =
        Builder::new(Kind::Pair, "Sooavoice — appairer une machine Linux (relais)", "Appairer une machine Linux", "RELAIS · APPAIRAGE", 580)
    else {
        return;
    };
    d.note(
        "Sur la machine Linux (portable, Ubuntu), après installation du relais (scripts/install-relais-linux.sh), \
         lancez cette commande dans un terminal (bouton «\u{a0}Copier\u{a0}») :",
    );
    d.readonly(ID_EDIT3, &format!("sooavoice-relais appairer {code}"));
    d.note("Le relais est ensuite cherché automatiquement sur le réseau local pendant 3 minutes.");
    d.label("Adresse IP de la machine (facultatif, si elle n'est pas trouvée)");
    d.edit(ID_EDIT1, "");
    d.label("Écran Synergy de la machine (facultatif, ex. ubuntu-2823a28e)");
    d.edit(ID_EDIT2, "");
    if !paired.is_empty() {
        d.note(&format!("Déjà appairés : {}", paired.join(", ")));
    }
    d.status();
    d.buttons(&[(ID_COPY_ALL, "Copier"), (IDOK, "Rechercher"), (IDCANCEL, "Fermer")]);
    d.finish(Some(sink), Vec::new(), None, None);
}

/// Ligne d'état du dialogue d'appairage (s'il est ouvert).
pub fn pairing_status(text: &str) {
    if let Some(h) = find(Kind::Pair) {
        set_status(h, text);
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
}

/// Marge intérieure (px logiques).
const MARGIN: i32 = space::S5;
/// Hauteur d'un champ d'une ligne et des boutons (px logiques).
const FIELD_H: i32 = 36;

/// Mesure d'un texte replié (px logiques, DPI 96).
fn measure(s: &str, width: i32, kind: FontKind, sz: i32) -> i32 {
    unsafe {
        let dc = windows::Win32::Graphics::Gdi::GetDC(None);
        let c = Canvas { dc, dpi: 96, pal: *theme::current() };
        let h = c.measure(s, width, kind, sz);
        windows::Win32::Graphics::Gdi::ReleaseDC(None, dc);
        h
    }
}

impl Builder {
    fn new(kind: Kind, caption: &str, title: &str, sub: &str, width: i32) -> Option<Self> {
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
            let t = wide(caption);
            let hwnd = CreateWindowExW(
                WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT,
                DIALOG_CLASS,
                PCWSTR(t.as_ptr()),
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
                y: HEADER_H + space::S5,
                look: Look { header_title: title.into(), header_sub: sub.into(), dpi, ..Default::default() },
                next_text_id: ID_TEXT_BASE,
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

    fn text(&mut self, text: &str, role: Role, font: (FontKind, i32), gap: i32) {
        let h = measure(text, self.inner_width(), font.0, font.1).max(font.1 + 4);
        self.next_text_id += 1;
        let c = self.control(w!("STATIC"), text, WINDOW_STYLE(SS_NOPREFIX), font, self.row(h), self.next_text_id);
        self.look.roles.push((c, role));
        self.y += h + gap;
    }

    /// Libellé d'un champ (une ligne, juste au-dessus).
    fn label(&mut self, text: &str) {
        self.text(text, Role::Label, (FontKind::Strong, size::SMALL), space::S1 + 2);
    }

    /// Texte explicatif (replié sur plusieurs lignes).
    fn note(&mut self, text: &str) {
        self.text(text, Role::Note, (FontKind::Text, size::SMALL), space::S3);
    }

    /// Champ dans un cadre arrondi ; l'EDIT sans bordure est centré verticalement dedans.
    fn field(&mut self, id: i32, text: &str, style: WINDOW_STYLE, font: (FontKind, i32)) -> HWND {
        let fr = self.row(FIELD_H);
        self.look.frames.push(fr);
        let eh = font.1 + 6;
        let er = RECT { left: fr.left + space::S3, top: fr.top + (FIELD_H - eh) / 2, right: fr.right - space::S3, bottom: fr.top + (FIELD_H - eh) / 2 + eh };
        let c = self.control(w!("EDIT"), text, WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32) | style, font, er, id);
        self.look.roles.push((c, Role::Field));
        self.y += FIELD_H + space::S4;
        c
    }

    fn edit(&mut self, id: i32, text: &str) -> HWND {
        self.field(id, text, WINDOW_STYLE(0), (FontKind::Text, size::BODY))
    }

    /// Champ en lecture seule (sélectionnable, copiable), en chasse fixe (commande).
    fn readonly(&mut self, id: i32, text: &str) -> HWND {
        self.field(id, text, WINDOW_STYLE(ES_READONLY as u32), (FontKind::Mono, size::SMALL))
    }

    /// Contrôle à défilement (liste, texte multiligne) dans un cadre arrondi : retrait de quelques
    /// pixels pour laisser voir les coins.
    fn framed(&mut self, class: PCWSTR, id: i32, text: &str, style: WINDOW_STYLE, font: (FontKind, i32), h: i32) -> HWND {
        let fr = self.row(h);
        self.look.frames.push(fr);
        let i = space::S1;
        let r = RECT { left: fr.left + i, top: fr.top + i, right: fr.right - i, bottom: fr.bottom - i };
        let c = self.control(class, text, WS_TABSTOP | style, font, r, id);
        if theme::current().dark {
            dark_scrollbars(c, true);
        }
        self.look.roles.push((c, Role::Field));
        self.y += h + space::S4;
        c
    }

    fn listbox(&mut self, id: i32, h: i32) -> HWND {
        let style = WS_VSCROLL | WINDOW_STYLE((LBS_NOTIFY | LBS_NOINTEGRALHEIGHT | LBS_OWNERDRAWFIXED | LBS_HASSTRINGS) as u32);
        self.framed(w!("LISTBOX"), id, "", style, (FontKind::Text, size::BODY), h)
    }

    fn multiline(&mut self, id: i32, text: &str, h: i32) -> HWND {
        let style = WS_VSCROLL | WS_HSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | ES_AUTOHSCROLL) as u32);
        self.framed(w!("EDIT"), id, text, style, (FontKind::Mono, size::LABEL), h)
    }

    /// Ligne d'état (messages de validation, confirmations) : deux lignes réservées.
    fn status(&mut self) {
        let h = 2 * (size::SMALL + 5);
        let c = self.control(w!("STATIC"), "", WINDOW_STYLE(SS_NOPREFIX), (FontKind::Text, size::SMALL), self.row(h), ID_STATUS);
        self.look.roles.push((c, Role::Status));
        self.y += h + space::S2;
    }

    /// Rangée de boutons alignée à droite ; `IDOK` = bouton principal (Entrée).
    fn buttons(&mut self, list: &[(i32, &str)]) {
        let bw = 120;
        let gap = space::S2;
        let total = list.len() as i32 * bw + (list.len() as i32 - 1) * gap;
        let mut x = self.width - MARGIN - total;
        for (id, text) in list {
            let style = match *id {
                IDOK => ButtonStyle::Primary,
                ID_REMOVE => ButtonStyle::Danger,
                _ => ButtonStyle::Secondary,
            };
            let r = RECT { left: x, top: self.y, right: x + bw, bottom: self.y + FIELD_H };
            self.control(w!("BUTTON"), text, WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32), (FontKind::Strong, size::SMALL), r, *id);
            self.look.buttons.insert(*id, style);
            x += bw + gap;
        }
        self.y += FIELD_H + MARGIN;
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
        self,
        sink: Option<EventSink>,
        rules: Vec<Replacement>,
        words: Vec<String>,
        validate: Option<HotkeyValidator>,
        focus: Option<HWND>,
    ) {
        unsafe {
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut rc = RECT { left: 0, top: 0, right: self.s(self.width), bottom: self.s(self.y) };
            let _ = AdjustWindowRectEx(&mut rc, style, false, WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT);
            let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
            // Centré sur la zone de travail de l'écran principal.
            let mut work = RECT::default();
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut work as *mut RECT as *mut core::ffi::c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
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

/// Barres de défilement sombres (thème « DarkMode_Explorer », Windows 10 1809+) ou normales.
fn dark_scrollbars(h: HWND, dark: bool) {
    unsafe {
        let _ = if dark { SetWindowTheme(h, w!("DarkMode_Explorer"), PCWSTR::null()) } else { SetWindowTheme(h, PCWSTR::null(), PCWSTR::null()) };
    }
}

// ------------------------------------------------------------------ dessin

thread_local! {
    /// Pinceaux unis par couleur (peu nombreux, gardés pour la durée du processus).
    static BRUSHES: RefCell<HashMap<u32, isize>> = RefCell::new(HashMap::new());
}

fn brush(c: Rgb) -> HBRUSH {
    let key = c.colorref().0;
    BRUSHES.with(|b| {
        let h = *b.borrow_mut().entry(key).or_insert_with(|| unsafe { CreateSolidBrush(c.colorref()) }.0 as isize);
        HBRUSH(h as *mut core::ffi::c_void)
    })
}

fn look_of(h: HWND) -> Option<Look> {
    OPEN.with(|o| o.borrow().iter().find(|e| e.hwnd == h).map(|e| e.look.clone()))
}

/// Fond, en-tête nuit (logo, sur-titre, titre) et cadres des champs.
fn paint_dialog(c: &Canvas, rc: RECT, look: &Look) {
    let pal = c.pal;
    let p = |v: i32| c.px(v);
    c.night_header(RECT { left: 0, top: 0, right: rc.right, bottom: p(HEADER_H) });
    c.wordmark(p(MARGIN), p(16), 16);
    c.text(&look.header_sub, RECT { left: p(MARGIN), top: p(40), right: rc.right - p(MARGIN), bottom: p(56) }, FontKind::Mono, size::LABEL, brand::ON_NIGHT_ACCENT, LINE);
    c.text(&look.header_title, RECT { left: p(MARGIN), top: p(54), right: rc.right - p(MARGIN), bottom: p(HEADER_H - 6) }, FontKind::Strong, size::HEADING, brand::ON_NIGHT, LINE);
    for r in &look.frames {
        let r = RECT { left: p(r.left), top: p(r.top), right: p(r.right), bottom: p(r.bottom) };
        c.round_rect(r, theme::radius::SM, Some(pal.surface), Some(pal.line_strong));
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
        c.button(r, &window_text_of(dis.hwndItem), style, selected);
        if focused {
            c.round_rect(r, theme::radius::SM, None, Some(pal.focus));
        }
    } else if dis.CtlType == ODT_LISTBOX {
        c.fill(r, pal.surface);
        if dis.itemID == u32::MAX {
            return;
        }
        let text = list_text(dis.hwndItem, dis.itemID as usize);
        let (bg, fg) = if selected { (Some(pal.accent_soft), pal.accent_text) } else { (None, pal.text) };
        let inner = RECT { left: r.left + c.px(2), top: r.top + c.px(1), right: r.right - c.px(2), bottom: r.bottom - c.px(1) };
        if let Some(bg) = bg {
            c.round_rect(inner, theme::radius::XS, Some(bg), None);
        }
        let tr = RECT { left: inner.left + c.px(space::S2), top: inner.top, right: inner.right - c.px(space::S2), bottom: inner.bottom };
        c.text(&text, tr, if selected { FontKind::Strong } else { FontKind::Text }, size::BODY, fg, LINE);
    }
}

fn window_text_of(h: HWND) -> String {
    get_text(h)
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

/// Couleurs d'un contrôle texte selon son rôle : (texte, fond).
fn ctl_colors(look: &Look, ctl: HWND, pal: &Palette) -> (Rgb, Rgb) {
    match look.roles.iter().find(|(h, _)| *h == ctl).map(|(_, r)| *r) {
        Some(Role::Label) => (pal.text_2, pal.bg),
        Some(Role::Note) => (pal.text_3, pal.bg),
        Some(Role::Status) => (pal.accent_text, pal.bg),
        Some(Role::Field) => (pal.text, pal.surface),
        None => (pal.text, pal.bg),
    }
}

// ------------------------------------------------------------------ procédure de fenêtre

fn set_status(h: HWND, text: &str) {
    set_text(child(h, ID_STATUS), text);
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
    let Some((sink, rules, words, validate)) = snapshot(h) else { return };
    match (kind, id) {
        (_, IDCANCEL) => close(h),
        (Kind::AddWord, IDOK) => match validate_word(&get_text(child(h, ID_EDIT1))) {
            Ok(word) => {
                set_status(h, &format!("Ajouté : {word}"));
                send(&sink, DialogResult::AddWord(word));
                let e = child(h, ID_EDIT1);
                set_text(e, "");
                unsafe {
                    let _ = SetFocus(Some(e));
                }
            }
            Err(e) => set_status(h, &e),
        },
        (Kind::AddWord, ID_REMOVE) => {
            let sel = unsafe { SendMessageW(child(h, ID_LIST), LB_GETCURSEL, None, None) }.0;
            match usize::try_from(sel).ok().and_then(|i| words.get(i)) {
                Some(w) => {
                    set_status(h, &format!("Retiré : {w}"));
                    send(&sink, DialogResult::RemoveWord(w.clone()));
                }
                None => set_status(h, "Choisissez d'abord un mot dans la liste."),
            }
        }
        (Kind::Replacements, IDOK) => {
            let (fe, te) = (child(h, ID_EDIT1), child(h, ID_EDIT2));
            match validate_replacement(&get_text(fe), &get_text(te), &rules) {
                Ok(r) => {
                    set_status(h, &format!("Ajouté : {}", replacement_line(&r)));
                    send(&sink, DialogResult::AddReplacement(r));
                    set_text(fe, "");
                    set_text(te, "");
                    unsafe {
                        let _ = SetFocus(Some(fe));
                    }
                }
                Err(e) => set_status(h, &e),
            }
        }
        (Kind::Replacements, ID_REMOVE) => {
            let sel = unsafe { SendMessageW(child(h, ID_LIST), LB_GETCURSEL, None, None) }.0;
            match usize::try_from(sel).ok().and_then(|i| rules.get(i)) {
                Some(r) => {
                    set_status(h, &format!("Supprimé : {}", replacement_line(r)));
                    send(&sink, DialogResult::RemoveReplacement { from: r.from.clone() });
                }
                None => set_status(h, "Choisissez d'abord une règle dans la liste."),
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
                Err(e) => set_status(h, &e),
            }
        }
        (Kind::Pair, IDOK) => {
            set_status(h, "Recherche relancée…");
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
            set_status(h, "Commande copiée : collez-la dans un terminal de la machine Linux (Ctrl+Maj+V).");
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
            let pal = *theme::current();
            let look = look_of(hwnd).unwrap_or_default();
            let (fg, bg) = if msg == WM_CTLCOLORLISTBOX {
                (pal.text, pal.surface)
            } else {
                ctl_colors(&look, HWND(lparam.0 as *mut core::ffi::c_void), &pal)
            };
            let dc = HDC(wparam.0 as *mut core::ffi::c_void);
            unsafe {
                SetTextColor(dc, fg.colorref());
                SetBkColor(dc, bg.colorref());
            }
            LRESULT(brush(bg).0 as isize)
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
                        dark_scrollbars(*h, dark);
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
        paint::OFFSCREEN.with(|o| o.set(false));
        let got: Vec<DialogResult> = rx.try_iter().filter_map(|e| if let AppEvent::Dialog(d) = e { Some(d) } else { None }).collect();
        assert_eq!(got, vec![DialogResult::AddWord("Antananarivo".into()), DialogResult::RemoveWord("Nosy Be".into())]);
        assert_eq!(open_count(), 0);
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
                    set_status(h, "Ajouté : so a tek  →  Sooatek");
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

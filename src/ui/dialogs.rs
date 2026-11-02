//! Dialogues Win32 non modaux (thread principal) : ajouter un mot, remplacements, historique, raccourcis.
//!
//! - Fenêtres simples (contrôles `STATIC`, `EDIT`, `LISTBOX`, `BUTTON`), police des messages de Windows.
//! - Un seul exemplaire de chaque dialogue : rouvrir le ramène au premier plan.
//! - Tab / Entrée / Échap via `IsDialogMessageW` (appelé par `msgloop::run` → `is_dialog_message`).
//!   Entrée = bouton d'identifiant `IDOK` (1), Échap = `IDCANCEL` (2).
//! - Les résultats partent vers l'App par `AppEvent::Dialog(DialogResult)` ; le dialogue ne modifie
//!   jamais les fichiers lui-même.
//! - Ces fenêtres prennent le focus, c'est voulu : l'utilisateur les ouvre pour taper.

use crate::types::{AppEvent, DialogResult, EventSink, HistoryEntry, HotkeySettings, Replacement};
use std::cell::RefCell;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_BTNFACE, DeleteObject, HBRUSH, HFONT, HGDIOBJ};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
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

struct Open {
    kind: Kind,
    hwnd: HWND,
    font: HFONT,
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
    let Some(d) = Builder::new(Kind::AddWord, "Sooavoice — vocabulaire", 420) else { return };
    let mut d = d;
    d.label("Mot ou nom propre à faire reconnaître (il sera passé à Whisper comme contexte) :", 32);
    let edit = d.edit(ID_EDIT1, prefill.unwrap_or(""), 0);
    d.label("Votre vocabulaire (le plus récent en premier) :", 0);
    let list = d.listbox(ID_LIST, 160);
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
    let Some(mut d) = Builder::new(Kind::Replacements, "Sooavoice — remplacements", 460) else { return };
    d.label("Après chaque phrase, la forme mal transcrite (mots entiers, casse ignorée) est remplacée :", 32);
    let list = d.listbox(ID_LIST, 190);
    d.label("Mal transcrit :", 0);
    let from = d.edit(ID_EDIT1, "", 0);
    d.label("Bonne forme :", 0);
    d.edit(ID_EDIT2, "", 0);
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
    let Some(mut d) = Builder::new(Kind::History, "Sooavoice — historique", 720) else { return };
    d.label(
        &format!("{} dernières dictées (texte seul, jamais d'audio ; effacées après la durée de rétention) :", HISTORY_MAX),
        0,
    );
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
    let Some(mut d) = Builder::new(Kind::Hotkeys, "Sooavoice — raccourcis", 400) else { return };
    d.label("Format : Ctrl+Alt+Space, Ctrl+Shift+F9, Win+Alt+D… (attention, Ctrl+Alt = AltGr en AZERTY).", 32);
    d.label("Activer / couper l'écoute :", 0);
    let first = d.edit(ID_EDIT1, &current.toggle, 0);
    d.label("Ajouter le texte sélectionné au vocabulaire :", 0);
    d.edit(ID_EDIT2, &current.add_selection, 0);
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
    let Some(mut d) = Builder::new(Kind::Pair, "Sooavoice — appairer une machine Linux (relais)", 560) else { return };
    d.label(
        "Sur la machine Linux (portable, Ubuntu), après installation du relais (scripts/install-relais-linux.sh), \
         lancez cette commande dans un terminal (bouton « Copier ») :",
        34,
    );
    d.readonly(ID_EDIT3, &format!("sooavoice-relais appairer {code}"));
    d.label("Le relais est ensuite cherché automatiquement sur le réseau local pendant 3 minutes.", 0);
    d.label("Adresse IP de la machine (facultatif, si elle n'est pas trouvée) :", 0);
    d.edit(ID_EDIT1, "", 0);
    d.label("Écran Synergy de la machine (facultatif, ex. ubuntu-2823a28e) :", 0);
    d.edit(ID_EDIT2, "", 0);
    if !paired.is_empty() {
        d.label(&format!("Déjà appairés : {}", paired.join(", ")), 0);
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

/// Mise en page verticale simple, en pixels logiques convertis au DPI système.
struct Builder {
    kind: Kind,
    hwnd: HWND,
    font: HFONT,
    dpi: i32,
    width: i32,
    y: i32,
    status_id_used: bool,
}

const MARGIN: i32 = 12;
const ROW: i32 = 24;

impl Builder {
    fn new(kind: Kind, title: &str, width: i32) -> Option<Self> {
        unsafe {
            let hinst = GetModuleHandleW(None).ok()?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(dialog_wndproc),
                hInstance: hinst.into(),
                lpszClassName: DIALOG_CLASS,
                hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as usize as *mut core::ffi::c_void),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let t = wide(title);
            let hwnd = CreateWindowExW(
                WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT,
                DIALOG_CLASS,
                PCWSTR(t.as_ptr()),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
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
            Some(Self {
                kind,
                hwnd,
                font: crate::ui::toast::message_font(),
                dpi: GetDpiForSystem().max(96) as i32,
                width,
                y: MARGIN,
                status_id_used: false,
            })
        }
    }

    fn s(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    #[allow(clippy::too_many_arguments)]
    fn control(&self, class: PCWSTR, text: &str, style: WINDOW_STYLE, ex: WINDOW_EX_STYLE, x: i32, y: i32, w: i32, h: i32, id: i32) -> HWND {
        let t = wide(text);
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let c = CreateWindowExW(
                ex,
                class,
                PCWSTR(t.as_ptr()),
                WS_CHILD | WS_VISIBLE | style,
                self.s(x),
                self.s(y),
                self.s(w),
                self.s(h),
                Some(self.hwnd),
                Some(HMENU(id as isize as *mut core::ffi::c_void)),
                Some(hinst.into()),
                None,
            )
            .unwrap_or_default();
            SendMessageW(c, WM_SETFONT, Some(WPARAM(self.font.0 as usize)), Some(LPARAM(1)));
            c
        }
    }

    fn inner_width(&self) -> i32 {
        self.width - 2 * MARGIN
    }

    /// Étiquette ; `height` 0 = une ligne.
    fn label(&mut self, text: &str, height: i32) {
        let h = if height == 0 { 18 } else { height };
        self.control(w!("STATIC"), text, WINDOW_STYLE(0), WINDOW_EX_STYLE(0), MARGIN, self.y, self.inner_width(), h, -1);
        self.y += h + 4;
    }

    fn edit(&mut self, id: i32, text: &str, _h: i32) -> HWND {
        let c = self.control(
            w!("EDIT"),
            text,
            WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            WS_EX_CLIENTEDGE,
            MARGIN,
            self.y,
            self.inner_width(),
            ROW,
            id,
        );
        self.y += ROW + 8;
        c
    }

    fn listbox(&mut self, id: i32, h: i32) -> HWND {
        let c = self.control(
            w!("LISTBOX"),
            "",
            WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE((LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32),
            WS_EX_CLIENTEDGE,
            MARGIN,
            self.y,
            self.inner_width(),
            h,
            id,
        );
        self.y += h + 8;
        c
    }

    fn multiline(&mut self, id: i32, text: &str, h: i32) -> HWND {
        let c = self.control(
            w!("EDIT"),
            text,
            WS_TABSTOP | WS_BORDER | WS_VSCROLL | WS_HSCROLL
                | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | ES_AUTOHSCROLL) as u32),
            WS_EX_CLIENTEDGE,
            MARGIN,
            self.y,
            self.inner_width(),
            h,
            id,
        );
        self.y += h + 8;
        c
    }

    /// Champ en lecture seule (sélectionnable, copiable).
    fn readonly(&mut self, id: i32, text: &str) -> HWND {
        let c = self.control(
            w!("EDIT"),
            text,
            WS_TABSTOP | WS_BORDER | WINDOW_STYLE((ES_AUTOHSCROLL | ES_READONLY) as u32),
            WS_EX_CLIENTEDGE,
            MARGIN,
            self.y,
            self.inner_width(),
            ROW,
            id,
        );
        self.y += ROW + 8;
        c
    }

    /// Ligne d'état (messages d'erreur de validation).
    fn status(&mut self) {
        self.control(w!("STATIC"), "", WINDOW_STYLE(0), WINDOW_EX_STYLE(0), MARGIN, self.y, self.inner_width(), 34, ID_STATUS);
        self.status_id_used = true;
        self.y += 38;
    }

    /// Rangée de boutons alignée à droite ; le premier `IDOK` est le bouton par défaut.
    fn buttons(&mut self, list: &[(i32, &str)]) {
        let bw = 110;
        let gap = 8;
        let total = list.len() as i32 * bw + (list.len() as i32 - 1) * gap;
        let mut x = self.width - MARGIN - total;
        for (id, text) in list {
            let style = if *id == IDOK { BS_DEFPUSHBUTTON } else { BS_PUSHBUTTON };
            self.control(w!("BUTTON"), text, WS_TABSTOP | WINDOW_STYLE(style as u32), WINDOW_EX_STYLE(0), x, self.y, bw, 28, *id);
            x += bw + gap;
        }
        self.y += 28 + MARGIN;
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
            let _ = SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER);
            OPEN.with(|o| {
                o.borrow_mut().push(Open { kind: self.kind, hwnd: self.hwnd, font: self.font, sink, rules, words, validate })
            });
            let _ = ShowWindow(self.hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(self.hwnd);
            if let Some(f) = focus {
                let _ = SetFocus(Some(f));
            }
        }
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
        (WM_CLOSE, _) => {
            close(hwnd);
            LRESULT(0)
        }
        (WM_DESTROY, _) => {
            let removed = OPEN.with(|o| {
                let mut v = o.borrow_mut();
                let pos = v.iter().position(|e| e.hwnd == hwnd);
                pos.map(|p| v.remove(p))
            });
            if let Some(e) = removed {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(e.font.0));
                }
            }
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
}

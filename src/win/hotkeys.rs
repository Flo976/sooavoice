//! Raccourcis globaux (`global-hotkey`) : analyse d'une description lisible
//! (« Ctrl+Alt+Espace »), refus des combinaisons qui voleraient un caractère AltGr,
//! enregistrement avec retour à l'état précédent en cas d'échec.

use std::collections::HashMap;
use std::sync::{Mutex, Once};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, HKL, MAPVK_VK_TO_VSC_EX, MapVirtualKeyExW, ToUnicodeEx, VK_CONTROL,
    VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RMENU, VK_SHIFT,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::types::{AppEvent, EventSink, HotkeyAction, HotkeySettings};

#[derive(Debug, thiserror::Error)]
pub enum HotkeyError {
    #[error("raccourci invalide : {0}")]
    Parse(String),
    #[error("ce raccourci produit un caractère AltGr sur ce clavier ({0})")]
    AltGrConflict(String),
    #[error("raccourci déjà utilisé par une autre application : {0}")]
    AlreadyRegistered(String),
    /// Déjà pris par un autre raccourci de Sooavoice (un repli peut être essayé).
    #[error("raccourci déjà utilisé par Sooavoice : {0}")]
    UsedBySooavoice(String),
}

// ------------------------------------------------------------------ analyse (pure)

/// Touche principale reconnue : code `global-hotkey`, touche virtuelle Windows, libellés.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeySpec {
    pub code: Code,
    pub vk: u16,
    /// Nom canonique (anglais, celui écrit dans config.toml).
    pub name: &'static str,
    /// Nom affiché en français.
    pub label_fr: &'static str,
}

/// Raccourci analysé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ParsedHotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: KeySpec,
}

impl ParsedHotkey {
    fn mods(&self) -> Modifiers {
        let mut m = Modifiers::empty();
        if self.ctrl {
            m |= Modifiers::CONTROL;
        }
        if self.alt {
            m |= Modifiers::ALT;
        }
        if self.shift {
            m |= Modifiers::SHIFT;
        }
        if self.win {
            m |= Modifiers::META;
        }
        m
    }

    pub fn hotkey(&self) -> HotKey {
        HotKey::new(Some(self.mods()), self.key.code)
    }

    fn join(&self, names: [&str; 4], key: &str) -> String {
        let flags = [self.ctrl, self.alt, self.shift, self.win];
        let mut parts: Vec<&str> = names.iter().zip(flags).filter(|(_, on)| *on).map(|(n, _)| *n).collect();
        parts.push(key);
        parts.join("+")
    }

    /// Forme canonique pour config.toml : "Ctrl+Alt+Space".
    pub fn canonical(&self) -> String {
        self.join(["Ctrl", "Alt", "Shift", "Win"], self.key.name)
    }

    /// Forme affichée : "Ctrl+Alt+Espace".
    pub fn display(&self) -> String {
        self.join(["Ctrl", "Alt", "Maj", "Win"], self.key.label_fr)
    }
}

/// Minuscule sans accents ni espaces, pour comparer les noms de touches.
fn fold(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .map(|c| match c {
            'é' | 'è' | 'ê' | 'É' | 'È' | 'Ê' => 'e',
            'à' | 'â' | 'À' | 'Â' => 'a',
            'ç' | 'Ç' => 'c',
            'ô' | 'Ô' => 'o',
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

macro_rules! keys {
    ($( [$($alias:literal),+] => $code:ident, $vk:expr, $name:literal, $fr:literal; )*) => {
        /// Nom de chaque touche nommée, pour les retrouver par leur code.
        const NAMED_KEYS: &[&str] = &[$($name),*];
        fn named_key(token: &str) -> Option<KeySpec> {
            match token {
                $( $($alias)|+ => Some(KeySpec { code: Code::$code, vk: $vk, name: $name, label_fr: $fr }), )*
                _ => None,
            }
        }
    };
}

keys! {
    ["space", "espace", "spacebar"] => Space, 0x20, "Space", "Espace";
    ["enter", "return", "entree"] => Enter, 0x0D, "Enter", "Entrée";
    ["tab", "tabulation"] => Tab, 0x09, "Tab", "Tab";
    ["esc", "escape", "echap", "echappement"] => Escape, 0x1B, "Escape", "Échap";
    ["backspace", "retourarriere"] => Backspace, 0x08, "Backspace", "Retour arrière";
    ["insert", "ins", "inser", "insertion"] => Insert, 0x2D, "Insert", "Inser";
    ["delete", "del", "suppr", "supprimer"] => Delete, 0x2E, "Delete", "Suppr";
    ["home", "origine", "debut"] => Home, 0x24, "Home", "Origine";
    ["end", "fin"] => End, 0x23, "End", "Fin";
    ["pageup", "pgup", "pageprec", "pageprecedente"] => PageUp, 0x21, "PageUp", "Page préc.";
    ["pagedown", "pgdn", "pagesuiv", "pagesuivante"] => PageDown, 0x22, "PageDown", "Page suiv.";
    ["up", "arrowup", "haut"] => ArrowUp, 0x26, "Up", "Haut";
    ["down", "arrowdown", "bas"] => ArrowDown, 0x28, "Down", "Bas";
    ["left", "arrowleft", "gauche"] => ArrowLeft, 0x25, "Left", "Gauche";
    ["right", "arrowright", "droite"] => ArrowRight, 0x27, "Right", "Droite";
    ["pause"] => Pause, 0x13, "Pause", "Pause";
    ["scrolllock", "arretdefil"] => ScrollLock, 0x91, "ScrollLock", "Arrêt défil";
}

const LETTERS: [Code; 26] = [
    Code::KeyA, Code::KeyB, Code::KeyC, Code::KeyD, Code::KeyE, Code::KeyF, Code::KeyG,
    Code::KeyH, Code::KeyI, Code::KeyJ, Code::KeyK, Code::KeyL, Code::KeyM, Code::KeyN,
    Code::KeyO, Code::KeyP, Code::KeyQ, Code::KeyR, Code::KeyS, Code::KeyT, Code::KeyU,
    Code::KeyV, Code::KeyW, Code::KeyX, Code::KeyY, Code::KeyZ,
];
const DIGITS: [Code; 10] = [
    Code::Digit0, Code::Digit1, Code::Digit2, Code::Digit3, Code::Digit4,
    Code::Digit5, Code::Digit6, Code::Digit7, Code::Digit8, Code::Digit9,
];
const NUMPAD: [Code; 10] = [
    Code::Numpad0, Code::Numpad1, Code::Numpad2, Code::Numpad3, Code::Numpad4,
    Code::Numpad5, Code::Numpad6, Code::Numpad7, Code::Numpad8, Code::Numpad9,
];
const FKEYS: [Code; 24] = [
    Code::F1, Code::F2, Code::F3, Code::F4, Code::F5, Code::F6, Code::F7, Code::F8,
    Code::F9, Code::F10, Code::F11, Code::F12, Code::F13, Code::F14, Code::F15, Code::F16,
    Code::F17, Code::F18, Code::F19, Code::F20, Code::F21, Code::F22, Code::F23, Code::F24,
];
const LETTER_NAMES: [&str; 26] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R",
    "S", "T", "U", "V", "W", "X", "Y", "Z",
];
const DIGIT_NAMES: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
const NUMPAD_NAMES: [&str; 10] =
    ["Num0", "Num1", "Num2", "Num3", "Num4", "Num5", "Num6", "Num7", "Num8", "Num9"];
const FKEY_NAMES: [&str; 24] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14",
    "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24",
];

fn key_spec(token: &str) -> Option<KeySpec> {
    let t = fold(token);
    if let Some(k) = named_key(&t) {
        return Some(k);
    }
    let bytes = t.as_bytes();
    // Lettre : "m" ou "keym".
    let letter = match bytes {
        [c] if c.is_ascii_lowercase() => Some(*c),
        [b'k', b'e', b'y', c] if c.is_ascii_lowercase() => Some(*c),
        _ => None,
    };
    if let Some(c) = letter {
        let i = (c - b'a') as usize;
        return Some(KeySpec { code: LETTERS[i], vk: 0x41 + i as u16, name: LETTER_NAMES[i], label_fr: LETTER_NAMES[i] });
    }
    // Chiffre de la rangée du haut : "5" ou "digit5".
    let digit = match bytes {
        [c] if c.is_ascii_digit() => Some(*c),
        _ => t.strip_prefix("digit").and_then(|r| match r.as_bytes() {
            [c] if c.is_ascii_digit() => Some(*c),
            _ => None,
        }),
    };
    if let Some(c) = digit {
        let i = (c - b'0') as usize;
        return Some(KeySpec { code: DIGITS[i], vk: 0x30 + i as u16, name: DIGIT_NAMES[i], label_fr: DIGIT_NAMES[i] });
    }
    // Pavé numérique : "num5" / "numpad5" / "pavnum5".
    for p in ["numpad", "pavnum", "num"] {
        if let Some(r) = t.strip_prefix(p) {
            if let [c] = r.as_bytes() {
                if c.is_ascii_digit() {
                    let i = (c - b'0') as usize;
                    return Some(KeySpec { code: NUMPAD[i], vk: 0x60 + i as u16, name: NUMPAD_NAMES[i], label_fr: NUMPAD_NAMES[i] });
                }
            }
        }
    }
    // Touches de fonction F1..F24.
    if let Some(n) = t.strip_prefix('f').and_then(|r| r.parse::<usize>().ok()) {
        if (1..=24).contains(&n) && !t[1..].starts_with('0') {
            let i = n - 1;
            return Some(KeySpec { code: FKEYS[i], vk: 0x70 + i as u16, name: FKEY_NAMES[i], label_fr: FKEY_NAMES[i] });
        }
    }
    None
}

/// Analyse "Ctrl+Alt+Espace", "ctrl + maj + F9", "Win+Shift+M"… (casse et accents indifférents).
pub(crate) fn parse_hotkey(spec: &str) -> Result<ParsedHotkey, HotkeyError> {
    let err = |m: &str| HotkeyError::Parse(format!("« {} » : {m}", spec.trim()));
    let (mut ctrl, mut alt, mut shift, mut win) = (false, false, false, false);
    let mut key: Option<KeySpec> = None;
    let tokens: Vec<&str> = spec.split('+').map(str::trim).collect();
    if spec.trim().is_empty() {
        return Err(err("vide"));
    }
    for tok in tokens {
        if tok.is_empty() {
            return Err(err("élément vide (deux « + » de suite ?)"));
        }
        let flag = match fold(tok).as_str() {
            "ctrl" | "control" | "controle" | "ctl" => Some(&mut ctrl),
            "alt" | "menu" | "option" => Some(&mut alt),
            "shift" | "maj" | "majuscule" => Some(&mut shift),
            "win" | "windows" | "super" | "meta" | "cmd" => Some(&mut win),
            "altgr" => return Err(err("AltGr n'est pas utilisable (il sert à taper des caractères)")),
            _ => None,
        };
        match flag {
            Some(f) if *f => return Err(err(&format!("« {tok} » répété"))),
            Some(f) => *f = true,
            None if key.is_some() => return Err(err("une seule touche principale est permise")),
            None => key = Some(key_spec(tok).ok_or_else(|| err(&format!("touche inconnue « {tok} »")))?),
        }
    }
    let key = key.ok_or_else(|| err("il manque la touche principale"))?;
    let p = ParsedHotkey { ctrl, alt, shift, win, key };
    // Sans Ctrl, Alt ni Win, la touche ne pourrait plus être tapée normalement (Maj+M = « M »).
    // Seules F13..F24, absentes des claviers courants, sont admises seules.
    let rare_fkey = (0x7C..=0x87).contains(&key.vk);
    if !(ctrl || alt || win || rare_fkey) {
        return Err(err("il faut au moins Ctrl, Alt ou Win"));
    }
    Ok(p)
}

/// Touches enfoncées ensemble, telles que la page les a vues (`vk` : code virtuel de Windows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Touches {
    pub ctrl: bool,
    pub alt: bool,
    pub maj: bool,
    pub win: bool,
    pub vk: u16,
}

/// Raccourci (forme de config.toml) fait de ces touches.
pub fn depuis_touches(t: Touches) -> Result<String, HotkeyError> {
    let key = NAMED_KEYS
        .iter()
        .chain(&LETTER_NAMES)
        .chain(&DIGIT_NAMES)
        .chain(&NUMPAD_NAMES)
        .chain(&FKEY_NAMES)
        .filter_map(|n| key_spec(n))
        .find(|k| k.vk == t.vk)
        .ok_or_else(|| HotkeyError::Parse("cette touche ne convient pas, essayez-en une autre".into()))?;
    // La relecture applique les mêmes règles qu'à config.toml (au moins Ctrl, Alt ou Win).
    canonical_hotkey(&ParsedHotkey { ctrl: t.ctrl, alt: t.alt, shift: t.maj, win: t.win, key }.canonical())
}

/// Affichage lisible : "Ctrl+Alt+Espace". Une description invalide est rendue telle quelle.
pub fn display_hotkey(spec: &str) -> String {
    parse_hotkey(spec).map(|p| p.display()).unwrap_or_else(|_| spec.trim().to_string())
}

/// Forme canonique à enregistrer dans config.toml ("Ctrl+Alt+Space").
pub fn canonical_hotkey(spec: &str) -> Result<String, HotkeyError> {
    parse_hotkey(spec).map(|p| p.canonical())
}

/// Caractère réellement imprimable (ni contrôle ni blanc) : c'est ce qu'AltGr volerait.
pub(crate) fn is_stolen_char(s: &str) -> bool {
    s.chars().any(|c| !c.is_control() && !c.is_whitespace())
}

// ------------------------------------------------------------------ AltGr (Windows)

/// Disposition de clavier de la fenêtre au premier plan (celle où l'utilisateur tape).
#[cfg(windows)]
fn active_layout() -> HKL {
    // SAFETY : lectures sans effet de bord.
    unsafe {
        let fg = GetForegroundWindow();
        let tid = if fg.is_invalid() { 0 } else { GetWindowThreadProcessId(fg, None) };
        GetKeyboardLayout(tid)
    }
}

/// Caractère produit par la combinaison sur la disposition `hkl`, s'il y en a un.
#[cfg(windows)]
fn altgr_char(p: &ParsedHotkey, hkl: HKL) -> Option<String> {
    if !(p.ctrl && p.alt) || p.win {
        return None;
    }
    let mut state = [0u8; 256];
    for vk in [VK_CONTROL, VK_LCONTROL, VK_MENU, VK_RMENU, VK_LMENU] {
        state[vk.0 as usize] = 0x80;
    }
    if p.shift {
        state[VK_SHIFT.0 as usize] = 0x80;
        state[VK_LSHIFT.0 as usize] = 0x80;
    }
    let mut buf = [0u16; 8];
    // SAFETY : tampons locaux. Drapeau 0x4 : ne modifie pas l'état du clavier
    // (touches mortes) — Windows 10 1607 et suivants.
    let n = unsafe {
        let scan = MapVirtualKeyExW(p.key.vk as u32, MAPVK_VK_TO_VSC_EX, Some(hkl));
        ToUnicodeEx(p.key.vk as u32, scan, &state, &mut buf, 0x4, Some(hkl))
    };
    let s = match n {
        0 => return None,
        // Touche morte (ex. AltGr+é = ` sur certaines dispositions) : on la signale aussi.
        n if n < 0 => String::from_utf16_lossy(&buf[..1]),
        n => String::from_utf16_lossy(&buf[..n as usize]),
    };
    is_stolen_char(&s).then_some(s)
}

#[cfg(windows)]
fn check_altgr(p: &ParsedHotkey) -> Result<(), HotkeyError> {
    match altgr_char(p, active_layout()) {
        Some(c) => Err(HotkeyError::AltGrConflict(format!("{} donne « {c} »", p.display()))),
        None => Ok(()),
    }
}

/// Ctrl+Alt n'y vaut pas AltGr : aucun caractère n'est volé.
#[cfg(not(windows))]
fn check_altgr(_: &ParsedHotkey) -> Result<(), HotkeyError> {
    Ok(())
}

// ------------------------------------------------------------------ enregistrement

/// Destination des événements : partagée car `GlobalHotKeyEvent::set_event_handler`
/// ne peut être posé qu'une fois par processus.
struct Dispatch {
    sink: Option<EventSink>,
    actions: HashMap<u32, HotkeyAction>,
}

static DISPATCH: Mutex<Option<Dispatch>> = Mutex::new(None);
static HANDLER: Once = Once::new();

fn with_dispatch<R>(f: impl FnOnce(&mut Dispatch) -> R) -> R {
    let mut g = DISPATCH.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(|| Dispatch { sink: None, actions: HashMap::new() }))
}

/// Actions de la dictée (gérées par `apply`), par opposition aux autres (réunion, pilote).
fn is_dictation(a: HotkeyAction) -> bool {
    matches!(a, HotkeyAction::ToggleListening | HotkeyAction::AddSelectionToVocab)
}

/// À quoi sert un raccourci (messages d'erreur).
pub fn owner_label(a: HotkeyAction) -> &'static str {
    match a {
        HotkeyAction::ToggleListening | HotkeyAction::AddSelectionToVocab => "à la dictée",
        HotkeyAction::TogglePilot => "au mode pilote",
        HotkeyAction::MeetingToggle | HotkeyAction::MeetingPause => "à la réunion",
    }
}

/// À créer et utiliser sur le thread principal uniquement (celui qui fait tourner la boucle
/// de messages : `WM_HOTKEY` arrive sur la fenêtre cachée créée par `global-hotkey`).
pub struct Hotkeys {
    manager: GlobalHotKeyManager,
    active: HashMap<HotkeyAction, HotKey>,
    /// Rendus à Windows pendant la saisie d'un nouveau raccourci (`active` les garde).
    suspendus: bool,
}

impl Hotkeys {
    /// Installe le gestionnaire GlobalHotKeyEvent → sink.send(AppEvent::Hotkey(..)) (Pressed seulement).
    pub fn new(sink: EventSink) -> anyhow::Result<Self> {
        // `global-hotkey` réussit même sans serveur X, alors que rien n'est enregistré.
        #[cfg(target_os = "linux")]
        if let Some(e) = super::foreground::sans_x11() {
            anyhow::bail!(e);
        }
        let manager = GlobalHotKeyManager::new()
            .map_err(|e| anyhow::anyhow!("création du gestionnaire de raccourcis : {e}"))?;
        with_dispatch(|d| {
            d.sink = Some(sink);
            d.actions.clear();
        });
        HANDLER.call_once(|| {
            GlobalHotKeyEvent::set_event_handler(Some(|ev: GlobalHotKeyEvent| {
                if ev.state != HotKeyState::Pressed {
                    return;
                }
                let target = with_dispatch(|d| d.actions.get(&ev.id).copied().zip(d.sink.clone()));
                if let Some((action, sink)) = target {
                    sink.send(AppEvent::Hotkey(action));
                }
            }));
        });
        Ok(Self { manager, active: HashMap::new(), suspendus: false })
    }

    /// Remplace les deux raccourcis ; en cas d'échec, les précédents restent actifs.
    pub fn apply(&mut self, settings: &HotkeySettings) -> Result<(), HotkeyError> {
        let wanted = [
            (HotkeyAction::ToggleListening, parse_hotkey(&settings.toggle)?),
            (HotkeyAction::AddSelectionToVocab, parse_hotkey(&settings.add_selection)?),
        ];
        if wanted[0].1.hotkey() == wanted[1].1.hotkey() {
            return Err(HotkeyError::Parse(format!(
                "les deux raccourcis sont identiques ({})",
                wanted[0].1.display()
            )));
        }
        self.remplacer(&wanted)
    }

    /// Remplace les raccourcis de ces actions, tous ou aucun : en cas d'échec, les précédents
    /// restent actifs. Les autres actions gardent le leur.
    fn remplacer(&mut self, voulus: &[(HotkeyAction, ParsedHotkey)]) -> Result<(), HotkeyError> {
        self.reprendre();
        for (_, p) in voulus {
            check_altgr(p)?;
        }
        for (i, (_, p)) in voulus.iter().enumerate() {
            let autres = self.active.iter().filter(|(a, _)| !voulus.iter().any(|(v, _)| v == *a)).map(|(a, h)| (*a, *h));
            let avant = voulus[..i].iter().map(|(a, p)| (*a, p.hotkey()));
            if let Some((a, _)) = autres.chain(avant).find(|(_, h)| *h == p.hotkey()) {
                return Err(HotkeyError::UsedBySooavoice(format!("{} sert déjà {}", p.display(), owner_label(a))));
            }
        }
        let anciens: Vec<(HotkeyAction, HotKey)> =
            voulus.iter().filter_map(|(a, _)| self.active.remove(a).map(|h| (*a, h))).collect();
        for (_, h) in &anciens {
            let _ = self.manager.unregister(*h);
        }
        let mut r = Ok(());
        for (action, p) in voulus {
            let hk = p.hotkey();
            if let Err(e) = self.manager.register(hk) {
                r = Err(HotkeyError::AlreadyRegistered(format!("{} ({e})", p.display())));
                break;
            }
            self.active.insert(*action, hk);
        }
        if r.is_err() {
            for (a, _) in voulus {
                if let Some(h) = self.active.remove(a) {
                    let _ = self.manager.unregister(h);
                }
            }
            for (a, h) in anciens {
                if self.manager.register(h).is_ok() {
                    self.active.insert(a, h);
                }
            }
        }
        self.publish();
        r
    }

    /// Remplace plusieurs raccourcis d'un coup (« Remettre les raccourcis d'origine »).
    pub fn set_all(&mut self, voulus: &[(HotkeyAction, &str)]) -> Result<(), HotkeyError> {
        let lus = voulus.iter().map(|(a, s)| Ok((*a, parse_hotkey(s)?))).collect::<Result<Vec<_>, HotkeyError>>()?;
        self.remplacer(&lus)
    }

    /// Rend toutes les combinaisons à Windows, le temps que l'utilisateur en tape une nouvelle :
    /// sinon celles de Sooavoice agiraient au lieu d'arriver dans la page.
    pub fn suspendre(&mut self) {
        if !std::mem::replace(&mut self.suspendus, true) {
            self.rendre(self.active.values().copied());
        }
    }

    /// Rend ces combinaisons au système, tout de suite.
    fn rendre(&self, raccourcis: impl Iterator<Item = HotKey>) {
        for h in raccourcis {
            let _ = self.manager.unregister(h);
            // global-hotkey laisse sa demande dans le tampon de la connexion X11 : elle ne part qu'avec
            // la suivante. Une seconde, sans effet par elle-même, l'emporte.
            #[cfg(target_os = "linux")]
            let _ = self.manager.unregister(h);
        }
    }

    /// Reprend les raccourcis suspendus. Un raccourci pris entre-temps par une autre application
    /// est perdu : ses actions sont rendues.
    pub fn reprendre(&mut self) -> Vec<HotkeyAction> {
        if !std::mem::replace(&mut self.suspendus, false) {
            return Vec::new();
        }
        let perdus: Vec<HotkeyAction> =
            self.active.iter().filter(|(_, h)| self.manager.register(**h).is_err()).map(|(a, _)| *a).collect();
        self.active.retain(|a, _| !perdus.contains(a));
        self.publish();
        perdus
    }

    /// À qui sert déjà ce raccourci, en dehors de `action`.
    pub fn deja_pris(&self, action: HotkeyAction, spec: &str) -> Option<HotkeyAction> {
        let h = parse_hotkey(spec).ok()?.hotkey();
        self.active.iter().find(|(a, x)| **a != action && **x == h).map(|(a, _)| *a)
    }

    /// Enregistre UN seul raccourci (dernier recours quand la paire est impossible) ; l'autre
    /// action reste sans raccourci. Remplace ce qui était actif.
    pub fn apply_single(&mut self, action: HotkeyAction, spec: &str) -> Result<(), HotkeyError> {
        let p = parse_hotkey(spec)?;
        check_altgr(&p)?;
        self.reprendre();
        for hk in self.take_dictation().values() {
            let _ = self.manager.unregister(*hk);
        }
        let hk = p.hotkey();
        let r = self.manager.register(hk).map_err(|e| HotkeyError::AlreadyRegistered(format!("{} ({e})", p.display())));
        if r.is_ok() {
            self.active.insert(action, hk);
        }
        self.publish();
        r
    }

    /// Retire de `active` les raccourcis de la dictée (ceux de la réunion restent).
    fn take_dictation(&mut self) -> HashMap<HotkeyAction, HotKey> {
        let (dict, rest): (HashMap<_, _>, HashMap<_, _>) = std::mem::take(&mut self.active).into_iter().partition(|(a, _)| is_dictation(*a));
        self.active = rest;
        dict
    }

    /// Raccourci d'une seule action. Chaîne vide = aucun raccourci. En cas d'échec, l'ancien reste.
    pub fn set_extra(&mut self, action: HotkeyAction, spec: &str) -> Result<(), HotkeyError> {
        if !spec.trim().is_empty() {
            return self.set_all(&[(action, spec)]);
        }
        self.reprendre();
        let ancien = self.active.remove(&action);
        self.rendre(ancien.into_iter());
        self.publish();
        Ok(())
    }

    /// Actions qui ont réellement un raccourci enregistré.
    pub fn registered(&self) -> Vec<HotkeyAction> {
        self.active.keys().copied().collect()
    }

    /// Validation sans enregistrement (dialogue).
    pub fn validate(spec: &str) -> Result<(), HotkeyError> {
        let p = parse_hotkey(spec)?;
        check_altgr(&p)
    }

    /// Met à jour la table id → action lue par le gestionnaire d'événements.
    fn publish(&self) {
        let map: HashMap<u32, HotkeyAction> = self.active.iter().map(|(a, h)| (h.id(), *a)).collect();
        with_dispatch(|d| d.actions = map);
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        for hk in self.active.values() {
            let _ = self.manager.unregister(*hk);
        }
        with_dispatch(|d| {
            d.actions.clear();
            d.sink = None;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canon(s: &str) -> String {
        parse_hotkey(s).unwrap().canonical()
    }

    #[test]
    fn analyse_formes_courantes() {
        assert_eq!(canon("Ctrl+Alt+Space"), "Ctrl+Alt+Space");
        assert_eq!(canon("ctrl + alt + espace"), "Ctrl+Alt+Space");
        assert_eq!(canon("Alt+Ctrl+M"), "Ctrl+Alt+M");
        assert_eq!(canon("CTRL+MAJ+F9"), "Ctrl+Shift+F9");
        assert_eq!(canon("Win+Shift+keyD"), "Shift+Win+D");
        assert_eq!(canon("Ctrl+Alt+Entrée"), "Ctrl+Alt+Enter");
        assert_eq!(canon("Ctrl+Alt+Échap"), "Ctrl+Alt+Escape");
        assert_eq!(canon("Ctrl+Num5"), "Ctrl+Num5");
        assert_eq!(canon("Ctrl+digit7"), "Ctrl+7");
        assert_eq!(canon("F13"), "F13");
        assert_eq!(canon("Ctrl+F24"), "Ctrl+F24");
    }

    #[test]
    fn touches_et_codes() {
        let p = parse_hotkey("Ctrl+Alt+Space").unwrap();
        assert_eq!((p.key.code, p.key.vk), (Code::Space, 0x20));
        assert_eq!(p.hotkey(), HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space));
        let p = parse_hotkey("Ctrl+Alt+M").unwrap();
        assert_eq!((p.key.code, p.key.vk), (Code::KeyM, 0x4D));
        let p = parse_hotkey("Ctrl+F12").unwrap();
        assert_eq!((p.key.code, p.key.vk), (Code::F12, 0x7B));
        let p = parse_hotkey("Ctrl+9").unwrap();
        assert_eq!((p.key.code, p.key.vk), (Code::Digit9, 0x39));
    }

    #[test]
    fn refus() {
        for bad in [
            "", "Ctrl+", "+M", "Ctrl++M", "Ctrl+Alt", "Ctrl+M+N", "Ctrl+Ctrl+M", "Ctrl+Truc",
            "M", "Shift+M", "F5", "Ctrl+F25", "Ctrl+F0", "Ctrl+F01", "AltGr+E",
        ] {
            assert!(matches!(parse_hotkey(bad), Err(HotkeyError::Parse(_))), "accepté à tort : {bad:?}");
        }
    }

    #[test]
    fn affichage_francais() {
        assert_eq!(display_hotkey("Ctrl+Alt+Space"), "Ctrl+Alt+Espace");
        assert_eq!(display_hotkey("ctrl+shift+delete"), "Ctrl+Maj+Suppr");
        assert_eq!(display_hotkey("n'importe quoi"), "n'importe quoi");
    }

    #[test]
    fn caractere_vole() {
        assert!(is_stolen_char("€"));
        assert!(is_stolen_char("@"));
        assert!(!is_stolen_char(" "));
        assert!(!is_stolen_char("\u{1b}"));
        assert!(!is_stolen_char(""));
    }

    #[cfg(windows)]
    #[test]
    fn altgr_ignore_sans_ctrl_alt() {
        let p = parse_hotkey("Ctrl+Shift+E").unwrap();
        assert_eq!(altgr_char(&p, active_layout()), None);
        let p = parse_hotkey("Win+Ctrl+Alt+E").unwrap();
        assert_eq!(altgr_char(&p, active_layout()), None);
    }

    /// Dépend de la disposition active : vérifié seulement sur un clavier français (0x040C).
    #[cfg(windows)]
    #[test]
    fn altgr_azerty() {
        let hkl = active_layout();
        eprintln!("session 0 : {} ; disposition active : {:#x}", crate::win::in_service_session(), hkl.0 as usize);
        if (hkl.0 as usize & 0xFFFF) != 0x040C {
            eprintln!("disposition {:#x} : test AZERTY ignoré", hkl.0 as usize);
            return;
        }
        let e = parse_hotkey("Ctrl+Alt+E").unwrap();
        assert_eq!(altgr_char(&e, hkl).as_deref(), Some("€"));
        let zero = parse_hotkey("Ctrl+Alt+0").unwrap();
        assert_eq!(altgr_char(&zero, hkl).as_deref(), Some("@"));
        for ok in ["Ctrl+Alt+Space", "Ctrl+Alt+M"] {
            assert_eq!(altgr_char(&parse_hotkey(ok).unwrap(), hkl), None, "{ok}");
        }
    }

    /// F13 à F24 n'ont pas de touche dans un clavier X11 ordinaire : ailleurs que sous Windows, F1 à F10.
    fn rare(s: &str) -> String {
        if cfg!(windows) {
            return s.into();
        }
        let ici = [("F17", "F7"), ("F18", "F8"), ("F19", "F9"), ("F20", "F10"), ("F21", "F1"), ("F22", "F2"), ("F23", "F3"), ("F24", "F4")];
        ici.iter().fold(s.to_string(), |s, (a, b)| s.replace(a, b))
    }

    /// Enregistre de vrais raccourcis système (combinaisons rares, retirées à la fin).
    /// Pas sur Mac, où un programme n'a droit qu'à un gestionnaire : voir `paire_refusee_sur_mac`.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn enregistrement_et_retour_arriere() {
        if crate::win::in_service_session() {
            // Lancé depuis WSL : RegisterHotKey y renvoie « Accès refusé ».
            eprintln!("session 0 (pas de bureau interactif) : test ignoré, voir scripts/test-interactive.ps1");
            return;
        }
        let (tx, _rx) = crossbeam_channel::unbounded();
        let mut a = Hotkeys::new(EventSink::detached(tx.clone())).unwrap();
        let s1 = HotkeySettings { toggle: rare("Ctrl+Alt+Shift+F21"), add_selection: rare("Ctrl+Alt+Shift+F22") };
        a.apply(&s1).unwrap();
        assert_eq!(a.active.len(), 2);

        // Une 2e instance ne peut pas prendre F21 : erreur, et elle garde son état précédent.
        let mut b = Hotkeys::new(EventSink::detached(tx)).unwrap();
        let s_ok = HotkeySettings { toggle: rare("Ctrl+Alt+Shift+F23"), add_selection: rare("Ctrl+Alt+Shift+F24") };
        b.apply(&s_ok).unwrap();
        let s_clash = HotkeySettings { toggle: rare("Ctrl+Alt+Shift+F20"), add_selection: rare("Ctrl+Alt+Shift+F21") };
        let err = b.apply(&s_clash).unwrap_err();
        assert!(matches!(err, HotkeyError::AlreadyRegistered(_)), "{err}");
        let kept: Vec<String> = {
            let mut v: Vec<_> = b.active.values().map(|h| h.into_string()).collect();
            v.sort();
            v
        };
        assert_eq!(kept.len(), 2, "anciens raccourcis non rétablis : {kept:?}");
        assert!(kept.iter().any(|k| k.contains(&rare("F23"))) && kept.iter().any(|k| k.contains(&rare("F24"))));

        // Deux raccourcis identiques : refusés avant tout enregistrement.
        let same = HotkeySettings { toggle: rare("Ctrl+Alt+Shift+F20"), add_selection: rare("Ctrl+Shift+Alt+F20").to_lowercase() };
        assert!(matches!(b.apply(&same), Err(HotkeyError::Parse(_))));
        drop(b);
        drop(a);
    }

    /// Un raccourci refusé (pris, illisible, déjà à Sooavoice) laisse l'ancien en place ; suspendus,
    /// ils sont libres pour une autre application, puis repris.
    #[test]
    fn echec_garde_l_ancien_et_suspension() {
        if crate::win::in_service_session() {
            return;
        }
        #[cfg(target_os = "macos")]
        let _un_seul = UN_SEUL.lock().unwrap_or_else(|e| e.into_inner());
        let (tx, _rx) = crossbeam_channel::unbounded();
        let mut a = Hotkeys::new(EventSink::detached(tx)).unwrap();
        // L'autre application. Sur Mac, le même gestionnaire, sans que `a` note ces raccourcis.
        #[cfg(not(target_os = "macos"))]
        let second = GlobalHotKeyManager::new().unwrap();
        #[cfg(not(target_os = "macos"))]
        macro_rules! autre { () => { second } }
        #[cfg(target_os = "macos")]
        macro_rules! autre { () => { a.manager } }
        let hk = |s: &str| parse_hotkey(s).unwrap().hotkey();
        let [x, y, z, libre] = ["F17", "F18", "F19", "F20"].map(|f| rare(&format!("Ctrl+Shift+Win+{f}")));
        let (x, y, z) = (x.as_str(), y.as_str(), z.as_str());
        a.set_extra(HotkeyAction::MeetingToggle, x).unwrap();
        a.set_extra(HotkeyAction::MeetingPause, y).unwrap();
        autre!().register(hk(z)).unwrap();
        for (mauvais, quoi) in [(z, "pris ailleurs"), ("M", "illisible"), (y, "déjà à Sooavoice")] {
            assert!(a.set_extra(HotkeyAction::MeetingToggle, mauvais).is_err(), "{quoi}");
            assert!(autre!().register(hk(x)).is_err(), "ancien raccourci perdu : {quoi}");
        }
        // Tous ou aucun.
        assert!(a.set_all(&[(HotkeyAction::MeetingToggle, &libre), (HotkeyAction::MeetingPause, z)]).is_err());
        assert_eq!(a.active[&HotkeyAction::MeetingToggle], hk(x));
        // Un échange entre deux actions n'est pas un conflit.
        a.set_all(&[(HotkeyAction::MeetingToggle, y), (HotkeyAction::MeetingPause, x)]).unwrap();
        assert_eq!(a.deja_pris(HotkeyAction::MeetingPause, y), Some(HotkeyAction::MeetingToggle));
        assert_eq!(a.deja_pris(HotkeyAction::MeetingToggle, y), None);

        a.suspendre();
        a.suspendre();
        autre!().register(hk(x)).expect("suspendu, il est libre");
        assert_eq!(a.reprendre(), [HotkeyAction::MeetingPause], "pris entre-temps");
        assert!(a.reprendre().is_empty());
        assert!(autre!().register(hk(y)).is_err(), "repris");
        for s in [x, z] {
            autre!().unregister(hk(s)).unwrap();
        }
    }

    /// macOS refuse un second gestionnaire dans le même programme : ces essais passent un par un.
    #[cfg(target_os = "macos")]
    static UN_SEUL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Mac : une paire dont un raccourci est déjà pris est refusée, et l'ancienne reste.
    #[cfg(target_os = "macos")]
    #[test]
    fn paire_refusee_sur_mac() {
        let _un_seul = UN_SEUL.lock().unwrap_or_else(|e| e.into_inner());
        let (tx, _rx) = crossbeam_channel::unbounded();
        let mut a = Hotkeys::new(EventSink::detached(tx)).unwrap();
        let pris = parse_hotkey("Ctrl+Alt+Shift+F1").unwrap().hotkey();
        a.manager.register(pris).unwrap();
        a.apply(&HotkeySettings { toggle: "Ctrl+Alt+Shift+F3".into(), add_selection: "Ctrl+Alt+Shift+F4".into() }).unwrap();
        let avant = a.active.clone();
        let err = a
            .apply(&HotkeySettings { toggle: "Ctrl+Alt+Shift+F10".into(), add_selection: "Ctrl+Alt+Shift+F1".into() })
            .unwrap_err();
        assert!(matches!(err, HotkeyError::AlreadyRegistered(_)), "{err}");
        assert_eq!(a.active, avant);
        for h in avant.values() {
            assert!(a.manager.register(*h).is_err(), "ancien raccourci perdu");
        }
        let meme = HotkeySettings { toggle: "Ctrl+Alt+Shift+F10".into(), add_selection: "ctrl+shift+alt+f10".into() };
        assert!(matches!(a.apply(&meme), Err(HotkeyError::Parse(_))));
        a.manager.unregister(pris).unwrap();
    }

    #[test]
    fn touches_de_la_page() {
        let t = |ctrl, alt, maj, win, vk| depuis_touches(Touches { ctrl, alt, maj, win, vk });
        assert_eq!(t(true, true, false, false, 0x20).unwrap(), "Ctrl+Alt+Space");
        assert_eq!(t(true, false, true, false, 0x4D).unwrap(), "Ctrl+Shift+M");
        assert_eq!(t(false, false, false, true, 0x31).unwrap(), "Win+1");
        assert_eq!(t(false, false, false, false, 0x7C).unwrap(), "F13");
        assert_eq!(t(true, false, false, false, 0x65).unwrap(), "Ctrl+Num5");
        assert!(t(false, false, true, false, 0x4D).is_err(), "Maj+M taperait un M");
        assert!(t(true, false, false, false, 0x11).is_err(), "Ctrl seul");
        assert!(t(true, false, false, false, 0xBE).is_err(), "touche inconnue");
    }

    /// Un conflit avec le raccourci du pilote nomme le pilote, pas la réunion.
    #[test]
    fn proprietaire_du_raccourci() {
        assert_eq!(owner_label(HotkeyAction::TogglePilot), "au mode pilote");
        assert_eq!(owner_label(HotkeyAction::MeetingToggle), "à la réunion");
        assert_eq!(owner_label(HotkeyAction::MeetingPause), "à la réunion");
        assert_eq!(owner_label(HotkeyAction::ToggleListening), "à la dictée");
        let e = HotkeyError::UsedBySooavoice("Ctrl+Alt+Shift+O sert déjà au mode pilote".into());
        assert!(e.to_string().contains("Sooavoice") && !e.to_string().contains("autre application"));
    }
}

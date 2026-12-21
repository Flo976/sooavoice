//! Onglets de Chrome et d'Edge par UI Automation : lecture (éléments TabItem de la barre
//! d'onglets), sélection (SelectionItemPattern), détachement par le menu de l'onglet
//! (« Déplacer l'onglet vers une nouvelle fenêtre »). JAMAIS de fermeture : l'état de la page
//! (formulaire, connexion, vidéo) est conservé.
//!
//! Repli quand les onglets sont illisibles : recherche d'onglets de Chrome (Ctrl+Maj+A, nom,
//! Entrée), seulement si Chrome est resté au premier plan à chaque étape.

use std::time::{Duration, Instant};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationElement3, IUIAutomationExpandCollapsePattern,
    IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern, IUIAutomationSelectionItemPattern, IUIAutomationTreeWalker,
    UIA_CONTROLTYPE_ID, UIA_DocumentControlTypeId, UIA_ExpandCollapsePatternId, UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId,
    UIA_MenuControlTypeId, UIA_MenuItemControlTypeId, UIA_SelectionItemPatternId, UIA_TabItemControlTypeId,
};
use windows::core::Interface;

use super::{MenuPick, TabInfo, WinInfo, pick_move_item, pick_new_window_item};

/// Profondeur maximale explorée sous une fenêtre de navigateur (la barre d'onglets est à ~6).
const MAX_DEPTH: u32 = 10;
/// Éléments visités au plus par fenêtre (borne de temps : appels inter-processus).
const MAX_NODES: u32 = 1500;
/// Attente de l'ouverture du menu de l'onglet.
const MENU_WAIT: Duration = Duration::from_millis(1500);
/// Attente de la nouvelle fenêtre après « Déplacer l'onglet vers une nouvelle fenêtre ».
const NEW_WINDOW_WAIT: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(100);

/// COM initialisé sur ce fil (défait à la fin si c'est nous qui l'avons fait).
pub(crate) struct Com(bool);

impl Com {
    pub(crate) fn init() -> Self {
        // SAFETY : initialisation COM du fil courant ; S_FALSE (déjà fait) compte aussi un appel.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Com(hr.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY : équilibre l'appel réussi de `init`.
            unsafe { CoUninitialize() };
        }
    }
}

/// Onglet lu, avec son élément UI Automation (pour agir dessus).
pub struct LiveTab {
    pub info: TabInfo,
    pub pid: u32,
    el: IUIAutomationElement,
}

/// Client UI Automation. Ordre des champs : les interfaces sont libérées avant `CoUninitialize`.
pub struct Uia {
    auto: IUIAutomation,
    walker: IUIAutomationTreeWalker,
    _com: Com,
}

fn control_type(el: &IUIAutomationElement) -> Option<UIA_CONTROLTYPE_ID> {
    // SAFETY : appel COM sur un élément valide.
    unsafe { el.CurrentControlType() }.ok()
}

fn name(el: &IUIAutomationElement) -> String {
    // SAFETY : appel COM sur un élément valide.
    unsafe { el.CurrentName() }.map(|b| b.to_string()).unwrap_or_default()
}

impl Uia {
    pub fn open() -> Result<Self, String> {
        let com = Com::init();
        // SAFETY : création d'un objet COM du système.
        let auto: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.map_err(|e| format!("UI Automation indisponible ({e})"))?;
        // SAFETY : appel COM.
        let walker = unsafe { auto.ControlViewWalker() }.map_err(|e| format!("UI Automation indisponible ({e})"))?;
        Ok(Self { auto, walker, _com: com })
    }

    /// Éléments d'un type sous `el` (parcours borné ; ni le contenu des pages, ni l'intérieur des
    /// éléments trouvés).
    fn collect(&self, el: &IUIAutomationElement, want: UIA_CONTROLTYPE_ID, depth: u32, budget: &mut u32, out: &mut Vec<IUIAutomationElement>) {
        // SAFETY : appels COM ; un échec (élément disparu) arrête la branche.
        let mut child = unsafe { self.walker.GetFirstChildElement(el) }.ok();
        while let Some(c) = child {
            if *budget == 0 {
                return;
            }
            *budget -= 1;
            match control_type(&c) {
                Some(t) if t == want => out.push(c.clone()),
                Some(t) if t == UIA_DocumentControlTypeId => {}
                _ if depth < MAX_DEPTH => self.collect(&c, want, depth + 1, budget, out),
                _ => {}
            }
            // SAFETY : voir plus haut.
            child = unsafe { self.walker.GetNextSiblingElement(&c) }.ok();
        }
    }

    /// Onglets des fenêtres de Chrome et d'Edge parmi `wins` (dans leur ordre).
    pub fn tabs(&self, wins: &[WinInfo]) -> Vec<LiveTab> {
        let mut out = Vec::new();
        for w in wins.iter().filter(|w| w.is_browser()) {
            // SAFETY : appel COM ; fenêtre peut-être disparue (erreur ignorée).
            let Ok(root) = (unsafe { self.auto.ElementFromHandle(super::win_handle(w.hwnd)) }) else { continue };
            let mut found = Vec::new();
            let mut budget = MAX_NODES;
            self.collect(&root, UIA_TabItemControlTypeId, 0, &mut budget, &mut found);
            for el in found {
                // SAFETY : appel COM.
                let selected = unsafe { el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId) }
                    .and_then(|p| unsafe { p.CurrentIsSelected() })
                    .is_ok_and(|b| b.as_bool());
                out.push(LiveTab { info: TabInfo { window: w.hwnd, title: name(&el), selected }, pid: w.pid, el });
            }
        }
        out
    }

    /// Sélectionne l'onglet (SelectionItemPattern, sinon action par défaut, sinon Invoke).
    pub fn select(&self, t: &LiveTab) -> Result<(), String> {
        // SAFETY : appels COM sur un élément valide.
        unsafe {
            if let Ok(p) = t.el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                && p.Select().is_ok()
            {
                return Ok(());
            }
            invoke(&t.el)
        }
    }

    /// L'onglet est-il sélectionné MAINTENANT (propriété relue, pas celle de la liste) ? `None` :
    /// illisible.
    pub fn is_selected(&self, t: &LiveTab) -> Option<bool> {
        // SAFETY : appels COM sur un élément valide.
        unsafe { t.el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId).and_then(|p| p.CurrentIsSelected()) }
            .ok()
            .map(|b| b.as_bool())
    }

    /// Menus ouverts du processus `pid` (fenêtres de premier niveau, peu profond).
    fn menus(&self, pid: u32) -> Vec<IUIAutomationElement> {
        let mut out = Vec::new();
        // SAFETY : appels COM.
        let Ok(root) = (unsafe { self.auto.GetRootElement() }) else { return out };
        let mut child = unsafe { self.walker.GetFirstChildElement(&root) }.ok();
        let mut seen = 0;
        while let Some(c) = child {
            seen += 1;
            if seen > 400 {
                break;
            }
            // SAFETY : appel COM.
            if unsafe { c.CurrentProcessId() }.is_ok_and(|p| p as u32 == pid) {
                if control_type(&c) == Some(UIA_MenuControlTypeId) {
                    out.push(c.clone());
                } else {
                    let mut budget = 60;
                    let mut found = Vec::new();
                    self.collect_shallow(&c, &mut budget, &mut found);
                    out.extend(found);
                }
            }
            // SAFETY : appel COM.
            child = unsafe { self.walker.GetNextSiblingElement(&c) }.ok();
        }
        out
    }

    /// Menus à 3 niveaux au plus sous `el` (fenêtre hôte d'un menu de Chrome).
    fn collect_shallow(&self, el: &IUIAutomationElement, budget: &mut u32, out: &mut Vec<IUIAutomationElement>) {
        fn rec(u: &Uia, el: &IUIAutomationElement, depth: u32, budget: &mut u32, out: &mut Vec<IUIAutomationElement>) {
            // SAFETY : appels COM.
            let mut child = unsafe { u.walker.GetFirstChildElement(el) }.ok();
            while let Some(c) = child {
                if *budget == 0 {
                    return;
                }
                *budget -= 1;
                match control_type(&c) {
                    Some(t) if t == UIA_MenuControlTypeId => out.push(c.clone()),
                    Some(t) if t == UIA_DocumentControlTypeId => {}
                    _ if depth < 3 => rec(u, &c, depth + 1, budget, out),
                    _ => {}
                }
                // SAFETY : appel COM.
                child = unsafe { u.walker.GetNextSiblingElement(&c) }.ok();
            }
        }
        rec(self, el, 0, budget, out);
    }

    /// Éléments de menu de tous les menus ouverts du processus.
    fn menu_items(&self, pid: u32) -> Vec<IUIAutomationElement> {
        let mut items = Vec::new();
        for m in self.menus(pid) {
            let mut budget = 200;
            self.collect(&m, UIA_MenuItemControlTypeId, MAX_DEPTH - 3, &mut budget, &mut items);
        }
        items
    }

    /// Attend un élément de menu choisi par `pick` (noms des éléments → indice).
    fn wait_item<T>(&self, pid: u32, pick: impl Fn(&[String]) -> Option<T>) -> Option<(T, Vec<IUIAutomationElement>)> {
        let deadline = Instant::now() + MENU_WAIT;
        loop {
            let items = self.menu_items(pid);
            let names: Vec<String> = items.iter().map(name).collect();
            if let Some(p) = pick(&names) {
                return Some((p, items));
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(POLL);
        }
    }

    /// Détache l'onglet dans une nouvelle fenêtre par son menu (« Déplacer l'onglet vers une
    /// nouvelle fenêtre », ou « … vers une autre fenêtre » → « Nouvelle fenêtre »). Rend la
    /// nouvelle fenêtre.
    pub fn detach(&self, t: &LiveTab) -> Result<isize, String> {
        let exe = super::win::list().into_iter().find(|w| w.hwnd == t.info.window).map(|w| w.exe).unwrap_or_default();
        let before: Vec<isize> = super::win::list().iter().filter(|w| w.exe.eq_ignore_ascii_case(&exe)).map(|w| w.hwnd).collect();
        // SAFETY : appels COM sur un élément valide.
        let el3: IUIAutomationElement3 = t.el.cast().map_err(|_| "menu de l'onglet inaccessible (Windows trop ancien)".to_string())?;
        unsafe { el3.ShowContextMenu() }.map_err(|e| format!("menu de l'onglet non ouvert ({e})"))?;
        let Some((pick, items)) = self.wait_item(t.pid, pick_move_item) else {
            close_menu(&exe);
            return Err("« Déplacer l'onglet vers une nouvelle fenêtre » introuvable dans le menu".into());
        };
        match pick {
            MenuPick::Direct(i) => {
                // SAFETY : élément du menu ouvert.
                unsafe { invoke(&items[i]) }?;
            }
            MenuPick::Submenu(i) => {
                // SAFETY : élément du menu ouvert.
                unsafe {
                    match items[i].GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId) {
                        Ok(p) if p.Expand().is_ok() => {}
                        _ => invoke(&items[i])?,
                    }
                }
                let Some((j, sub)) = self.wait_item(t.pid, pick_new_window_item) else {
                    close_menu(&exe);
                    return Err("« Nouvelle fenêtre » introuvable dans le sous-menu".into());
                };
                // SAFETY : élément du menu ouvert.
                unsafe { invoke(&sub[j]) }?;
            }
        }
        let deadline = Instant::now() + NEW_WINDOW_WAIT;
        loop {
            std::thread::sleep(POLL);
            if let Some(w) = super::win::list()
                .into_iter()
                .find(|w| w.exe.eq_ignore_ascii_case(&exe) && !before.contains(&w.hwnd) && super::useful(w, std::process::id(), true))
            {
                return Ok(w.hwnd);
            }
            if Instant::now() >= deadline {
                return Err("nouvelle fenêtre de l'onglet non apparue".into());
            }
        }
    }
}

/// Action sur un élément : Invoke, sinon l'action par défaut (LegacyIAccessible).
unsafe fn invoke(el: &IUIAutomationElement) -> Result<(), String> {
    // SAFETY : appels COM sur un élément valide (garanti par l'appelant).
    unsafe {
        if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            && p.Invoke().is_ok()
        {
            return Ok(());
        }
        if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
            && p.DoDefaultAction().is_ok()
        {
            return Ok(());
        }
    }
    Err("action refusée par l'élément".into())
}

/// Ferme un menu resté ouvert (Échap), seulement si le navigateur est au premier plan.
fn close_menu(exe: &str) {
    let _guard = crate::win::inject::INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if super::super::quick::visible_foreground().is_some_and(|f| f.exe.eq_ignore_ascii_case(exe)) {
        let _ = super::super::quick::chord(&[super::super::quick::Key::Esc]);
    }
}

/// Attentes de la recherche d'onglets de Chrome.
const SEARCH_OPEN_WAIT: Duration = Duration::from_millis(600);
const SEARCH_TYPE_WAIT: Duration = Duration::from_millis(500);

/// Recherche d'onglets de Chrome : fenêtre au premier plan, Ctrl+Maj+A, le nom, Entrée. Chrome
/// doit être au premier plan avant chaque étape (jamais de frappe ailleurs).
pub fn tab_search(chrome: &WinInfo, query: &str) -> Result<(), String> {
    use crate::win::{foreground, inject};
    use super::super::quick::{Key, chord};
    let front = || foreground::foreground_window().is_some_and(|w| w.pid == chrome.pid);
    super::win::activate(chrome.hwnd);
    if !front() {
        return Err("Chrome n'est pas venu au premier plan : rien tapé".into());
    }
    if !foreground::wait_modifiers_released(Duration::from_millis(1500)) {
        return Err("Ctrl, Alt, Maj ou Windows encore enfoncé".into());
    }
    let _guard = inject::INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if !front() {
        return Err("Chrome n'est plus au premier plan : rien tapé".into());
    }
    chord(&[Key::Ctrl, Key::Shift, Key::Char('A')])?;
    std::thread::sleep(SEARCH_OPEN_WAIT);
    let text: String = query.chars().filter(|c| !c.is_control()).collect();
    for (i, chunk) in inject::plan_chunks_pos(&text, 40).iter().enumerate() {
        if !front() || (i > 0 && foreground::modifiers_down()) {
            return Err("Chrome n'est plus au premier plan : recherche abandonnée".into());
        }
        if inject::send(&chunk.inputs) as usize != chunk.inputs.len() {
            return Err("frappe refusée par Windows".into());
        }
    }
    std::thread::sleep(SEARCH_TYPE_WAIT);
    if !front() {
        return Err("Chrome n'est plus au premier plan : pas d'Entrée".into());
    }
    let enter = inject::enter_inputs();
    if inject::send(&enter) as usize != enter.len() {
        return Err("Entrée refusée par Windows".into());
    }
    Ok(())
}

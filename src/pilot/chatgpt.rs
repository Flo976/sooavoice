//! Saisie vérifiée dans ChatGPT Desktop par UI Automation : la demande est écrite dans la zone de
//! saisie, relue, envoyée par le bouton, et l'envoi n'est annoncé que si la zone s'est vidée. Une
//! fenêtre d'accueil qui couvre la page donne donc un échec (repris par Claude), jamais un faux
//! succès. Les erreurs ne contiennent ni la demande ni le contenu de l'écran : elles vont au journal.

use std::time::{Duration, Instant};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern, IUIAutomationValuePattern, TreeScope_Descendants,
    UIA_ButtonControlTypeId, UIA_CONTROLTYPE_ID, UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_InvokePatternId, UIA_ValuePatternId,
};
use windows::core::BSTR;

/// Attente de la zone de saisie (application tout juste ouverte).
const FIELD_WAIT: Duration = Duration::from_secs(10);
/// Attente du bouton Envoyer, qui n'apparaît qu'avec du texte.
const BUTTON_WAIT: Duration = Duration::from_secs(3);
/// Attente de la preuve d'envoi.
const SENT_WAIT: Duration = Duration::from_secs(6);
const POLL: Duration = Duration::from_millis(150);
/// Classe de l'éditeur de ChatGPT.
const EDITOR_CLASS: &str = "ProseMirror";

/// Texte comparable : l'éditeur ajoute des fins de ligne et des espaces insécables.
fn same_text(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

/// Bouton d'envoi, en français ou en anglais.
fn is_send(name: &str) -> bool {
    let n = crate::voicecmd::normalize(name);
    matches!(n.as_str(), "envoyer" | "envoyer le message" | "envoyer le prompt" | "send" | "send message" | "send prompt")
}

struct Page {
    auto: IUIAutomation,
    hwnd: isize,
}

impl Page {
    fn find(&self, kind: UIA_CONTROLTYPE_ID, pick: impl Fn(&IUIAutomationElement) -> bool) -> Option<IUIAutomationElement> {
        // SAFETY : appels COM ; une fenêtre ou un élément disparu donne une erreur, donc `None`.
        unsafe {
            let root = self.auto.ElementFromHandle(super::arrange::win_handle(self.hwnd)).ok()?;
            let cond = self.auto.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0)).ok()?;
            let all = root.FindAll(TreeScope_Descendants, &cond).ok()?;
            (0..all.Length().ok()?).filter_map(|i| all.GetElement(i).ok()).find(|e| pick(e))
        }
    }

    fn field(&self) -> Option<IUIAutomationValuePattern> {
        // SAFETY : appels COM sur des éléments valides.
        let el = self.find(UIA_EditControlTypeId, |e| unsafe { e.CurrentClassName() }.is_ok_and(|c| c.to_string().contains(EDITOR_CLASS)))?;
        unsafe { el.GetCurrentPatternAs(UIA_ValuePatternId) }.ok()
    }

    /// Contenu de la zone de saisie ; `None` : zone introuvable.
    fn value(&self) -> Option<String> {
        // SAFETY : appel COM sur un élément valide.
        unsafe { self.field()?.CurrentValue() }.ok().map(|b| b.to_string())
    }
}

fn wait<T>(limit: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + limit;
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(POLL);
    }
}

/// Écrit et envoie `text` dans la fenêtre ChatGPT `hwnd`. `Err` : pas envoyé, ou pas de preuve.
pub fn send(hwnd: isize, text: &str) -> Result<(), String> {
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let text = text.trim();
    if text.is_empty() {
        return Err("demande vide".into());
    }
    // Déclaré avant `page` : les interfaces sont libérées avant COM.
    let _com = super::arrange::tabs::Com::init();
    // SAFETY : création d'un objet COM du système.
    let auto: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.map_err(|e| format!("UI Automation indisponible ({e})"))?;
    let page = Page { auto, hwnd };
    let draft = wait(FIELD_WAIT, || page.value())
        .ok_or("zone de saisie de ChatGPT introuvable, sans doute cachée par une autre page ou une fenêtre d'accueil ; rien écrit")?;
    if !draft.trim().is_empty() && !same_text(&draft, text) {
        return Err("un brouillon est déjà dans la zone de saisie de ChatGPT ; rien écrit".into());
    }
    if !same_text(&draft, text) {
        let field = page.field().ok_or("zone de saisie de ChatGPT disparue ; rien écrit")?;
        // SAFETY : appel COM sur un élément valide.
        unsafe { field.SetValue(&BSTR::from(text)) }.map_err(|e| format!("écriture refusée par ChatGPT ({e})"))?;
    }
    wait(BUTTON_WAIT, || page.value().filter(|v| same_text(v, text))).ok_or("la demande n'est pas apparue dans la zone de saisie de ChatGPT ; rien envoyé")?;
    let button = wait(BUTTON_WAIT, || {
        // SAFETY : appels COM sur des éléments valides.
        page.find(UIA_ButtonControlTypeId, |e| unsafe { e.CurrentName().is_ok_and(|n| is_send(&n.to_string())) && e.CurrentIsEnabled().is_ok_and(|b| b.as_bool()) })
    })
    .ok_or("bouton Envoyer de ChatGPT introuvable ; la demande est écrite mais pas envoyée")?;
    // SAFETY : appels COM sur un élément valide.
    unsafe { button.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke()) }
        .map_err(|e| format!("bouton Envoyer de ChatGPT refusé ({e}) ; la demande est écrite mais pas envoyée"))?;
    // Preuve : la zone s'est vidée.
    wait(SENT_WAIT, || page.value().filter(|v| v.trim().is_empty()))
        .map(|_| ())
        .ok_or_else(|| "aucune preuve d'envoi : la zone de saisie de ChatGPT ne s'est pas vidée ; vérifier avant de renvoyer".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texte_relu_et_bouton() {
        assert!(same_text("Bonjour\u{a0}à tous\n", "Bonjour à  tous"));
        assert!(!same_text("Bonjour", "Bonjour à tous"));
        assert!(is_send("Envoyer") && is_send("Send prompt"));
        assert!(!is_send("Dicter") && !is_send("Arrêter") && !is_send("Envoyer des commentaires"));
    }
}

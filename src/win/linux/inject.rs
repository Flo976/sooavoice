//! Frappe sous X11 : vraies touches (XTEST), collage par Ctrl+V avec preuve de lecture. Mêmes garde-fous et
//! même ordre que sous Windows. La crate contrôle en plus, avant chaque touche, la fenêtre, les touches
//! tenues et la disposition : tout le texte lui est donné d'un coup, sans découpage ici.
//!
//! Sous Wayland, par le portail du bureau : la fenêtre est inconnue ([`foreground::de_wayland`]), donc ni fin
//! de ligne ni tabulation, « Alefa » seulement si les terminaux sont autorisés, et jamais d'effacement.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use sooavoice_linux::{AUCUNE_FENETRE, Bureau, MENU_OUVERT, TOUCHE_TENUE, Touche, bureau, presse_papiers, saisies, tapable};

pub use super::commun::{INPUT_LOCK, leave_in_clipboard, terminal_safe};
use super::commun::{effacement_permis, terminal_refusal, use_clipboard};
use super::foreground::{self, TargetDetails};
use crate::types::{ActiveScreen, InjectMode, InjectOutcome, InjectionSettings, NotTyped, NotTypedReason, WindowInfo};

/// Délai maximal d'attente de la lecture du presse-papiers par la cible après Ctrl+V.
const LECTURE: Duration = Duration::from_secs(3);
/// Sous Wayland, le lecteur est inconnu : plus l'attente est longue, plus un gestionnaire de presse-papiers
/// risque d'être pris pour l'application. Dépassée, la phrase reste au presse-papiers.
const LECTURE_WAYLAND: Duration = Duration::from_millis(1500);

fn ms(v: u32) -> Duration {
    Duration::from_millis(v as u64)
}

fn raison(e: String) -> NotTypedReason {
    match e.as_str() {
        TOUCHE_TENUE => NotTypedReason::ModifiersHeld,
        MENU_OUVERT => NotTypedReason::MenuOpen,
        AUCUNE_FENETRE => NotTypedReason::NoWindow,
        _ => NotTypedReason::SendInputRefused(e),
    }
}

/// Le bureau où taper, ou pourquoi il n'y en a pas.
fn clavier() -> Result<&'static dyn Bureau, NotTypedReason> {
    match foreground::empechement() {
        Some(r) => Err(r),
        None => bureau().ok_or(NotTypedReason::NoWindow),
    }
}

/// Garde-fous communs à toute frappe, sauf les terminaux.
fn garde_fous(target: Option<&WindowInfo>, details: Option<&TargetDetails>, settings: &InjectionSettings) -> Result<(), NotTypedReason> {
    clavier()?;
    if !foreground::wait_modifiers_released(ms(settings.modifier_wait_ms)) {
        return Err(NotTypedReason::ModifiersHeld);
    }
    let (Some(w), Some(d)) = (target, details) else {
        return Err(NotTypedReason::NoWindow);
    };
    foreground::refuse_reason(w, d).map_or(Ok(()), Err)
}

pub fn inject_text(text: &str, settings: &InjectionSettings) -> InjectOutcome {
    if text.is_empty() {
        return InjectOutcome::Typed { utf16_units: 0 };
    }
    let Some(target) = foreground::foreground_window() else {
        // Sans X11, aucune fenêtre n'est jamais connue : la vraie raison d'abord.
        return leave_in_clipboard(text, foreground::empechement().unwrap_or(NotTypedReason::NoWindow), 0, 0);
    };
    let details = foreground::target_details(&target);
    inject_into(text, settings, &target, &details)
}

pub fn inject_into(text: &str, settings: &InjectionSettings, target: &WindowInfo, details: &TargetDetails) -> InjectOutcome {
    if text.is_empty() {
        return InjectOutcome::Typed { utf16_units: 0 };
    }
    let refus = garde_fous(Some(target), Some(details), settings).err().or_else(|| refus_terminal(settings, target, details, false));
    if let Some(r) = refus {
        return leave_in_clipboard(text, r, 0, 0);
    }
    // Terminal autorisé : jamais de fin de ligne ni de tabulation.
    let terminal = foreground::is_terminal(&target.process_name, &details.class);
    let text = if terminal { terminal_safe(text) } else { Cow::Borrowed(text) };
    let maj = terminal && !foreground::de_wayland(details);
    // Un caractère sans touche, et plus de touche libre à lui prêter : à coller.
    if use_clipboard(&text, settings) || !tapable(&text) {
        coller(&text, settings, target.hwnd, maj)
    } else {
        taper(&text, target.hwnd)
    }
}

/// [`terminal_refusal`] ; sous Wayland, où n'importe quelle fenêtre peut être un terminal, pour Entrée
/// seulement.
fn refus_terminal(settings: &InjectionSettings, target: &WindowInfo, details: &TargetDetails, entree: bool) -> Option<NotTypedReason> {
    if !foreground::de_wayland(details) {
        return terminal_refusal(settings, target, details);
    }
    (entree && !settings.allow_terminals).then(|| {
        NotTypedReason::SendInputRefused(
            "sous Wayland, impossible de savoir si cette fenêtre est un terminal ; pour permettre Entrée partout : Dictée, Réglages rares, « Dicter aussi dans les fenêtres de commande »".into(),
        )
    })
}

/// Erreur : caractères tapés, et raison.
fn frapper(text: &str, cible: isize) -> Result<(), (usize, NotTypedReason)> {
    clavier().map_err(|r| (0, r))?.frapper(cible as u64, text).map_err(|(n, e)| (n, raison(e)))
}

fn taper(text: &str, cible: isize) -> InjectOutcome {
    if let Err((n, r)) = frapper(text, cible) {
        let reste = text.char_indices().nth(n).map_or("", |(i, _)| &text[i..]);
        return leave_in_clipboard(reste, r, n, text.chars().count());
    }
    let utf16_units = text.chars().filter(|&c| c == '\n' || c == '\t' || !c.is_control()).map(char::len_utf16).sum();
    InjectOutcome::Typed { utf16_units }
}

/// Collage, puis retour du contenu précédent, seulement après la preuve que la cible a lu le texte. Sans
/// preuve, le texte reste dans le presse-papiers. Un contenu qui ne pourrait pas être rendu n'est pas
/// remplacé : le texte est alors tapé, s'il peut l'être.
fn coller(text: &str, settings: &InjectionSettings, cible: isize, maj: bool) -> InjectOutcome {
    let prepare = presse_papiers::sauver().and_then(|s| Ok((s, presse_papiers::offrir(text)?)));
    let (sauvegarde, offre) = match prepare {
        Ok(p) => p,
        Err(e) if tapable(text) => {
            tracing::debug!("collage impossible, texte tapé : {e}");
            return taper(text, cible);
        }
        Err(e) => return leave_in_clipboard(text, NotTypedReason::Clipboard(e), 0, 0),
    };
    let echec = |reason| {
        let in_clipboard = presse_papiers::lire().is_ok_and(|t| t.as_deref() == Some(text));
        InjectOutcome::NotTyped(NotTyped { reason, typed_chars: 0, total_chars: text.chars().count(), in_clipboard })
    };
    if let Err(r) = presser(cible, touche_coller(maj)) {
        return echec(r);
    }
    if !offre.attendre_lecture(Instant::now() + if foreground::sous_wayland() { LECTURE_WAYLAND } else { LECTURE }) {
        return echec(NotTypedReason::PasteUnconfirmed);
    }
    // Des applications lisent plusieurs fois.
    std::thread::sleep(ms(settings.paste_restore_delay_ms));
    if let Err(e) = sauvegarde.rendre(&offre) {
        tracing::warn!("presse-papiers non rendu : {e}");
    }
    InjectOutcome::Pasted
}

/// `maj` : Ctrl+Maj+V, celui des terminaux.
fn touche_coller(maj: bool) -> Touche {
    if maj { Touche::CollerTerminal } else { Touche::Coller }
}

fn presser(cible: isize, t: Touche) -> Result<(), NotTypedReason> {
    clavier()?.touche(cible as u64, t, 1).map_err(|(_, e)| raison(e))
}

/// Ctrl+V du contenu ACTUEL du presse-papiers, sans le lire (Ctrl+Maj+V dans un terminal autorisé).
pub fn paste_shortcut(
    screen: &ActiveScreen,
    target: Option<&WindowInfo>,
    details: Option<&TargetDetails>,
    settings: &InjectionSettings,
) -> Result<(), NotTypedReason> {
    if let ActiveScreen::Remote(name) = screen {
        return Err(NotTypedReason::RemoteNoRelay(name.clone()));
    }
    envoi_unique(target, details, settings, touche_coller)
}

/// Une vraie touche Entrée ; dans un terminal, seulement si `allow_terminals`.
pub fn enter_key(target: Option<&WindowInfo>, details: Option<&TargetDetails>, settings: &InjectionSettings) -> Result<(), NotTypedReason> {
    envoi_unique(target, details, settings, |_| Touche::Entree)
}

/// `touche` : selon que la cible est un terminal.
fn envoi_unique(
    target: Option<&WindowInfo>,
    details: Option<&TargetDetails>,
    settings: &InjectionSettings,
    touche: impl Fn(bool) -> Touche,
) -> Result<(), NotTypedReason> {
    garde_fous(target, details, settings)?;
    let (Some(w), Some(d)) = (target, details) else {
        return Err(NotTypedReason::NoWindow);
    };
    let touche = touche(foreground::is_terminal(&w.process_name, &d.class) && !foreground::de_wayland(d));
    if let Some(r) = refus_terminal(settings, w, d, touche == Touche::Entree) {
        return Err(r);
    }
    presser(w.hwnd, touche)
}

/// Fenêtre inconnue : refusée même si les terminaux sont autorisés.
fn cible_connue(process_name: &str, class: &str) -> Result<(), NotTypedReason> {
    if foreground::inconnue(process_name, class) {
        return Err(NotTypedReason::SendInputRefused("fenêtre inconnue : rien n'y est effacé".into()));
    }
    Ok(())
}

pub fn erase_guards(target: Option<&WindowInfo>, details: Option<&TargetDetails>, settings: &InjectionSettings) -> Result<(), NotTypedReason> {
    garde_fous(target, details, settings)?;
    let (Some(w), Some(d)) = (target, details) else {
        return Err(NotTypedReason::NoWindow);
    };
    cible_connue(&w.process_name, &d.class)
}

/// `n` Retour arrière (`ctrl` : par mots) dans `target`, arrêtés à la première frappe ou au premier clic de
/// l'utilisateur. Erreur : (effacements envoyés, raison).
pub fn send_backspaces(n: usize, ctrl: bool, target: isize, _settings: &InjectionSettings) -> Result<(), (usize, NotTypedReason)> {
    // Relevé une seule fois, avant tout contrôle.
    let vues = saisies::total();
    let avant = |r| (0, r);
    let b = clavier().map_err(avant)?;
    effacement_permis(super::capacites()).map_err(avant)?;
    let w = foreground::foreground_window().filter(|w| w.hwnd == target).ok_or((0, NotTypedReason::NoWindow))?;
    cible_connue(&w.process_name, &foreground::class_name(target)).map_err(avant)?;
    b.effacer(target as u64, ctrl, n, vues).map_err(|(faits, e)| (faits, raison(e)))
}

/// Frappe en direct : sans presse-papiers ni attente. Erreur : (caractères tapés, raison).
pub fn taper_provisoire(text: &str, _settings: &InjectionSettings, target: isize) -> Result<(), (usize, NotTypedReason)> {
    frapper(text, target)
}

pub fn provisoire_possible(settings: &InjectionSettings, target: &WindowInfo, details: &TargetDetails) -> bool {
    settings.mode != InjectMode::Clipboard
        && foreground::empechement().is_none()
        && !foreground::modifiers_down()
        && foreground::refuse_reason(target, details).is_none()
        && !foreground::de_wayland(details)
        && terminal_refusal(settings, target, details).is_none()
}

#[cfg(test)]
#[path = "essais.rs"]
mod essais;

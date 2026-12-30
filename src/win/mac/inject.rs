//! Frappe de macOS : événements CGEvent, collage par Cmd+V. Mêmes garde-fous et même ordre que sous Windows,
//! avec deux de plus : autorisation Accessibilité, et saisie protégée par une application.

use std::borrow::Cow;
use std::sync::Once;
use std::time::{Duration, Instant};

use sooavoice_mac::touches::{self, Geste, Refus};
use sooavoice_mac::{Autorisation, champ, clavier, demander};

pub use super::commun::{INPUT_LOCK, leave_in_clipboard, terminal_safe};
use super::commun::{terminal_refusal, use_clipboard};
use super::foreground::{self, TargetDetails};
use super::clipboard;
use crate::types::{ActiveScreen, InjectMode, InjectOutcome, InjectionSettings, NotTyped, NotTypedReason, WindowInfo};

/// Attente avant de rendre le presse-papiers quand rien ne prouve que l'application l'a lu.
const SANS_PREUVE: Duration = Duration::from_millis(1500);

fn ms(v: u32) -> Duration {
    Duration::from_millis(v as u64)
}

fn raison(r: Refus) -> NotTypedReason {
    match r {
        Refus::Modificateurs => NotTypedReason::ModifiersHeld,
        Refus::EcranVerrouille => NotTypedReason::SecureDesktop,
        Refus::Autorisation => {
            // La demande du système, une fois par lancement ; le message de la bulle dit le reste.
            static DEMANDE: Once = Once::new();
            DEMANDE.call_once(|| demander(Autorisation::Accessibilite));
            NotTypedReason::SendInputRefused(r.explication())
        }
        Refus::FenetreChangee | Refus::SaisieSecurisee | Refus::Evenement(_) => NotTypedReason::SendInputRefused(r.explication()),
    }
}

/// Garde-fous communs à toute frappe, sauf les terminaux.
fn garde_fous(target: Option<&WindowInfo>, details: Option<&TargetDetails>, settings: &InjectionSettings) -> Result<(), NotTypedReason> {
    if let Some(r) = clavier::empechement() {
        return Err(raison(r));
    }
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
        return leave_in_clipboard(text, NotTypedReason::NoWindow, 0, 0);
    };
    let details = foreground::target_details(&target);
    inject_into(text, settings, &target, &details)
}

pub fn inject_into(text: &str, settings: &InjectionSettings, target: &WindowInfo, details: &TargetDetails) -> InjectOutcome {
    if text.is_empty() {
        return InjectOutcome::Typed { utf16_units: 0 };
    }
    let refus = garde_fous(Some(target), Some(details), settings).err().or_else(|| terminal_refusal(settings, target, details));
    if let Some(r) = refus {
        return leave_in_clipboard(text, r, 0, 0);
    }
    // Terminal autorisé : jamais de fin de ligne ni de tabulation.
    let terminal = foreground::is_terminal(&target.process_name, &details.class);
    let text = if terminal { terminal_safe(text) } else { Cow::Borrowed(text) };
    if use_clipboard(&text, settings) {
        return coller(&text, settings, target.hwnd);
    }
    match touches::frapper(&mut clavier::Systeme, &text, target.hwnd, settings.chunk_chars as usize, ms(settings.chunk_delay_ms)) {
        Ok(()) => InjectOutcome::Typed { utf16_units: touches::unites_tapees(&text) },
        Err(a) => leave_in_clipboard(&text[a.debut..], raison(a.raison), a.caracteres, text.chars().count()),
    }
}

/// Collage par Cmd+V, puis retour du contenu précédent. macOS ne dit pas quand l'application a lu : on
/// cherche le texte dans le champ, et à défaut on attend un délai fixe. Une application plus lente encore
/// collerait l'ancien contenu : limite connue de la préversion.
fn coller(text: &str, settings: &InjectionSettings, cible: isize) -> InjectOutcome {
    let echec = |reason, in_clipboard| {
        InjectOutcome::NotTyped(NotTyped { reason, typed_chars: 0, total_chars: text.chars().count(), in_clipboard })
    };
    // Sauvegarde si possible : si elle échoue, on colle quand même, sans rien rendre.
    let sauvegarde = clipboard::backup().map_err(|e| tracing::debug!("presse-papiers non sauvegardé : {e}")).ok();
    let sequence = match clipboard::set_text_private(text) {
        Ok(s) => s,
        Err(e) => return echec(NotTypedReason::Clipboard(format!("{e:#}")), false),
    };
    // Un texte déjà présent avant le collage ne prouverait rien.
    let preuve = touches::preuve_de_collage(text).filter(|p| lu_avant_le_curseur(p) == Some(false));
    if let Err(r) = touches::envoyer_a(&mut clavier::Systeme, cible, &[clavier::coller()]) {
        return echec(raison(r), clipboard::sequence_number() == sequence);
    }
    let fin = Instant::now() + SANS_PREUVE;
    while Instant::now() < fin {
        std::thread::sleep(Duration::from_millis(50));
        if preuve.as_deref().is_some_and(|p| lu_avant_le_curseur(p) == Some(true)) {
            std::thread::sleep(ms(settings.paste_restore_delay_ms));
            break;
        }
    }
    if let Some(s) = sauvegarde
        && let Err(e) = clipboard::restore(s, Some(sequence))
    {
        tracing::warn!("presse-papiers non rendu : {e}");
    }
    InjectOutcome::Pasted
}

/// None : champ illisible.
fn lu_avant_le_curseur(texte: &str) -> Option<bool> {
    champ::avant_curseur(texte.chars().count()).map(|(avant, _)| avant == texte)
}

/// Cmd+V du contenu ACTUEL du presse-papiers, sans le lire.
pub fn paste_shortcut(
    screen: &ActiveScreen,
    target: Option<&WindowInfo>,
    details: Option<&TargetDetails>,
    settings: &InjectionSettings,
) -> Result<(), NotTypedReason> {
    if let ActiveScreen::Remote(name) = screen {
        return Err(NotTypedReason::RemoteNoRelay(name.clone()));
    }
    envoi_unique(target, details, settings, clavier::coller())
}

/// Une vraie touche Entrée ; dans un terminal, seulement si `allow_terminals`.
pub fn enter_key(target: Option<&WindowInfo>, details: Option<&TargetDetails>, settings: &InjectionSettings) -> Result<(), NotTypedReason> {
    envoi_unique(target, details, settings, Geste::Touche(touches::RETOUR))
}

fn envoi_unique(
    target: Option<&WindowInfo>,
    details: Option<&TargetDetails>,
    settings: &InjectionSettings,
    geste: Geste,
) -> Result<(), NotTypedReason> {
    garde_fous(target, details, settings)?;
    let (Some(w), Some(d)) = (target, details) else {
        return Err(NotTypedReason::NoWindow);
    };
    if let Some(r) = terminal_refusal(settings, w, d) {
        return Err(r);
    }
    touches::envoyer_a(&mut clavier::Systeme, w.hwnd, &[geste]).map_err(raison)
}

pub fn erase_guards(target: Option<&WindowInfo>, details: Option<&TargetDetails>, settings: &InjectionSettings) -> Result<(), NotTypedReason> {
    garde_fous(target, details, settings)
}

/// `ctrl` : par mots, donc Option+Effacement sur Mac. Erreur : (effacements envoyés, raison).
pub fn send_backspaces(n: usize, ctrl: bool, target: isize, settings: &InjectionSettings) -> Result<(), (usize, NotTypedReason)> {
    touches::effacer(&mut clavier::Systeme, n, ctrl, target, settings.chunk_chars as usize, ms(settings.chunk_delay_ms))
        .map_err(|(faits, r)| (faits, raison(r)))
}

/// Frappe en direct : sans presse-papiers ni attente. Erreur : (caractères tapés, raison).
pub fn taper_provisoire(text: &str, settings: &InjectionSettings, target: isize) -> Result<(), (usize, NotTypedReason)> {
    touches::frapper(&mut clavier::Systeme, text, target, settings.chunk_chars as usize, ms(settings.chunk_delay_ms))
        .map_err(|a| (a.caracteres, raison(a.raison)))
}

pub fn provisoire_possible(settings: &InjectionSettings, target: &WindowInfo, details: &TargetDetails) -> bool {
    settings.mode != InjectMode::Clipboard
        && clavier::empechement().is_none()
        && !foreground::modifiers_down()
        && foreground::refuse_reason(target, details).is_none()
        && terminal_refusal(settings, target, details).is_none()
}

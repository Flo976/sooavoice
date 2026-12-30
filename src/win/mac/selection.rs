//! Texte sélectionné : lu par l'API AX, sinon par Cmd+C puis retour du presse-papiers.

use anyhow::{Result, bail};
use std::time::{Duration, Instant};

use sooavoice_mac::{champ, clavier};

use super::commun::normalize_selection;
use super::{clipboard, foreground};

const MODIFIER_WAIT: Duration = Duration::from_millis(1500);
/// Après le délai sans copie, surveillance d'une copie tardive à annuler.
const LATE_COPY_WATCH: Duration = Duration::from_millis(1500);

/// Ok(None) : rien de sélectionné.
pub fn capture_selection(timeout: Duration) -> Result<Option<String>> {
    if let Some(t) = champ::selection().and_then(normalize_selection) {
        return Ok(Some(t));
    }
    // Une sélection vide ou illisible n'est pas sûre : beaucoup de pages web ne disent pas la leur.
    if !foreground::wait_modifiers_released(MODIFIER_WAIT) {
        bail!("touches Ctrl, Option, Maj ou Cmd toujours enfoncées");
    }
    if let Some(r) = clavier::empechement() {
        bail!("Cmd+C impossible : {}", r.explication());
    }
    let sauvegarde = clipboard::backup()?;
    let depart = clipboard::sequence_number();
    if let Err(e) = clavier::envoyer(&[clavier::copier()]) {
        bail!("Cmd+C impossible : {e}");
    }
    let fin = Instant::now() + timeout;
    while clipboard::sequence_number() == depart {
        if Instant::now() >= fin {
            // Une application lente peut encore copier : on lui rend alors le contenu d'avant.
            let surveillance = Instant::now() + LATE_COPY_WATCH;
            while Instant::now() < surveillance {
                std::thread::sleep(Duration::from_millis(20));
                if clipboard::sequence_number() != depart {
                    std::thread::sleep(Duration::from_millis(150));
                    let _ = clipboard::restore(sauvegarde, Some(clipboard::sequence_number()));
                    return Ok(None);
                }
            }
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // Vider puis remplir se fait en deux temps : on relit jusqu'à obtenir du texte. Le numéro est relevé
    // AVANT chaque lecture : une écriture plus récente ne sera pas écrasée.
    let fin = fin.max(Instant::now()) + Duration::from_millis(200);
    let (texte, sequence) = loop {
        std::thread::sleep(Duration::from_millis(15));
        let sequence = clipboard::sequence_number();
        match clipboard::get_text() {
            Ok(Some(t)) => break (Some(t), sequence),
            _ if Instant::now() >= fin => break (None, sequence),
            _ => {}
        }
    };
    if let Err(e) = clipboard::restore(sauvegarde, Some(sequence)) {
        tracing::warn!("presse-papiers non rendu : {e}");
    }
    Ok(texte.and_then(normalize_selection))
}

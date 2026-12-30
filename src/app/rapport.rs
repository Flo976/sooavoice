//! « Signaler un problème » : la page montre le rapport, puis le met dans un fichier. Tout se lit et s'écrit
//! sur un autre fil.

use super::fin::Destination;
use super::page::{Reponse, refus};
use super::*;
use crate::rapport;
use crate::ui::principale::{Evenement, pont};

const NON_CREE: &str = if cfg!(target_os = "macos") {
    "Le fichier n'a pas pu être créé. Vérifiez votre dossier personnel."
} else {
    "Le fichier n'a pas pu être créé. Vérifiez votre dossier Documents."
};
const CREE: &str = if cfg!(target_os = "macos") {
    "Le rapport est dans votre dossier personnel, Sooavoice, Rapports. Rien n'est envoyé : envoyez ce fichier à la personne qui vous aide."
} else {
    "Le rapport est dans Documents, Sooavoice, Rapports. Rien n'est envoyé : envoyez ce fichier à la personne qui vous aide."
};
const EN_COURS: &str = "Un rapport est déjà en préparation.";

impl App {
    /// Bouton de la bulle qui suit un plantage. Sans grande fenêtre, le fichier est créé tout de suite :
    /// il peut être ouvert et lu, et rien n'est envoyé.
    pub(super) fn signaler_un_probleme(&mut self) {
        self.aller_a(Destination::Rapport);
        if self.fenetre.is_some() {
            return;
        }
        let Some(travail) = self.rapport.commencer() else { return };
        let moteur = rapport::etat_du_moteur(&self.backend);
        let sink = self.sink.clone();
        let r = std::thread::Builder::new().name("sv-rapport".into()).spawn(move || {
            let r = travail.preparer(&rapport::Sources::de_ce_pc(), &moteur).and_then(|_| travail.creer(&rapport::dossier(), ""));
            let (text, kind) = match r {
                Ok(f) => {
                    montrer(&f);
                    (CREE, ToastKind::Info)
                }
                Err(e) => {
                    warn!("rapport de problème : {e:#}");
                    (NON_CREE, ToastKind::Error)
                }
            };
            sink.send(AppEvent::Notify { text: text.into(), kind });
        });
        if let Err(e) = r {
            warn!("rapport de problème : {e}");
        }
    }

    /// Envoie à la page le texte entier du rapport, puis la réponse.
    pub(super) fn preparer_rapport(&self, id: u64) -> Option<Reponse> {
        let moteur = rapport::etat_du_moteur(&self.backend);
        self.sur_le_rapport(id, ("", "Le rapport n'a pas pu être préparé."), move |travail| {
            travail.preparer(&rapport::Sources::de_ce_pc(), &moteur).map(|t| pont::donnees("rapport", &t))
        })
    }

    pub(super) fn creer_rapport(&self, id: u64, commentaire: String) -> Option<Reponse> {
        self.sur_le_rapport(id, ("Fichier créé", NON_CREE), move |travail| {
            let f = travail.creer(&rapport::dossier(), &commentaire)?;
            info!("rapport de problème créé");
            montrer(&f);
            Ok(pont::donnees("rapport_fichier", &f.file_name().unwrap_or_default().to_string_lossy()))
        })
    }

    fn sur_le_rapport(&self, id: u64, (fini, echec): (&'static str, &'static str), faire: impl FnOnce(&rapport::Travail) -> Result<String> + Send + 'static) -> Option<Reponse> {
        let Some(travail) = self.rapport.commencer() else { return Some(refus(EN_COURS)) };
        let sink = self.sink.clone();
        let r = std::thread::Builder::new().name("sv-rapport".into()).spawn(move || {
            let (ok, texte) = match faire(&travail) {
                Ok(m) => {
                    sink.send(AppEvent::Principale(Evenement::Donnees(m)));
                    (true, fini.to_string())
                }
                Err(e) => {
                    warn!("rapport de problème : {e:#}");
                    (false, echec.to_string())
                }
            };
            // La place est rendue avant la réponse : la page peut aussitôt demander la suite.
            drop(travail);
            sink.send(AppEvent::Principale(Evenement::Reponse { id, ok, texte }));
        });
        if r.is_ok() { None } else { Some(refus(echec)) }
    }
}

fn montrer(f: &std::path::Path) {
    if let Err(e) = rapport::montrer(f) {
        warn!("rapport de problème : {e}");
    }
}

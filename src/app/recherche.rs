//! Recherche dans les réunions, côté App : elle passe les questions au fil de recherche, qui répond
//! directement à la page.

use super::*;
use crate::meeting::recherche::{Demande, Fil};
use crate::ui::principale::{Evenement, pont};

impl App {
    /// Donne un ordre au fil de recherche, lancé au premier besoin et arrêté avec la fenêtre.
    fn ordre_de_recherche(&mut self, ordre: impl Fn(&Fil) -> bool) -> bool {
        if self.fenetre.is_none() {
            return false;
        }
        if self.page.recherche.as_ref().is_some_and(&ordre) {
            return true;
        }
        let sink = self.sink.clone();
        match Fil::lancer(move |r| sink.send(AppEvent::Principale(Evenement::Donnees(pont::donnees("recherche_reunions", r))))) {
            Ok(f) => ordre(self.page.recherche.insert(f)),
            Err(e) => {
                warn!("recherche dans les réunions : {e}");
                false
            }
        }
    }

    /// La liste des réunions est montrée, ou a changé : ce qui est nouveau est lu d'avance.
    pub(super) fn preparer_recherche(&mut self) {
        let racine = self.dossier_reunions();
        self.ordre_de_recherche(|f| f.preparer(racine.clone()));
    }

    pub(super) fn chercher_reunions(&mut self, r: pont::Recherche) -> bool {
        let d = Demande { racine: self.dossier_reunions(), n: r.n, question: r.question, sans: r.sans };
        self.ordre_de_recherche(|f| f.chercher(d.clone()))
    }
}

//! Mise à jour, côté App : quand chercher, quand installer, ce qui est dit. La logique est dans
//! `crate::maj`.

use super::page::{Reponse, fait, refus};
use super::*;
use crate::maj::suivi::{Suivi, Travail, installation_ratee};
use crate::maj::{self, Evenement};
use crate::ui::principale::pont::ActionMaj;

pub(super) const EN_INSTALLATION: &str = "Sooavoice se met à jour et va redémarrer. Réessayez juste après.";

pub(super) fn suivi() -> Suivi {
    let exe = std::env::current_exe().unwrap_or_default();
    let local = config::local_data_dir().ok().and_then(|d| Some(d.parent()?.join(r"Programs\Sooavoice")));
    Suivi::nouveau(installable(&exe, inscrit().as_deref(), local.as_deref()), Instant::now())
}

/// Dossier noté par l'installateur (`AppId` de installer\sooavoice.iss).
#[cfg(windows)]
fn inscrit() -> Option<PathBuf> {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F0C3B0E-52C7-4B58-9E0B-6B1F6C1D8A41}_is1")
        .and_then(|k| k.get_value::<String, _>("InstallLocation"))
        .ok()
        .map(PathBuf::from)
}

/// Pas d'installateur : cette copie ne se remplace pas elle-même.
#[cfg(not(windows))]
fn inscrit() -> Option<PathBuf> {
    None
}

/// L'installateur remplacerait-il bien cette copie ? Oui si elle est dans le dossier qu'il a noté, ou
/// dans son dossier habituel. Une copie de travail (`target\release`) ne se met pas à jour.
fn installable(exe: &std::path::Path, inscrit: Option<&std::path::Path>, habituel: Option<&std::path::Path>) -> bool {
    let meme = |d: &std::path::Path| d.is_absolute() && d.join("sooavoice.exe").as_os_str().eq_ignore_ascii_case(exe.as_os_str());
    inscrit.is_some_and(meme) || habituel.is_some_and(meme)
}

/// Pourquoi la mise à jour doit attendre : une réunion, son compte rendu, ses noms, sa fenêtre de fin,
/// son résumé (l'installation l'abandonnerait).
fn empechement(en_cours: bool, compte_rendu: bool, noms: bool, fenetre_de_fin: bool, resume: bool) -> &'static str {
    match (en_cours, compte_rendu, noms, fenetre_de_fin, resume) {
        (true, ..) => "Une réunion est en cours. Vous pourrez mettre à jour après.",
        (_, true, ..) => "Un compte rendu est en préparation. Vous pourrez mettre à jour après.",
        (_, _, true, ..) => "Validez d'abord les noms de la réunion.",
        (.., true, _) => "Fermez d'abord la fenêtre de fin de réunion.",
        (.., true) => "Un résumé de réunion est en préparation. Vous pourrez mettre à jour après.",
        _ => "",
    }
}

impl App {
    fn envoi_maj(&self) -> maj::Envoi {
        let sink = self.sink.clone();
        Arc::new(move |e| sink.send(AppEvent::Maj(e)))
    }

    /// Au démarrage : résultat de la mise à jour qui vient de finir, et restes de la précédente.
    pub(super) fn demarrer_maj(&mut self) {
        let debut = std::time::SystemTime::now();
        let _ = std::thread::Builder::new().name("sv-maj-restes".into()).spawn(move || {
            // Le relais qui vient de nous relancer finit de s'arrêter.
            std::thread::sleep(Duration::from_secs(20));
            maj::paquet::nettoyer(debut);
        });
        match maj::relais::RETOUR.get().copied() {
            Some(0) => {
                info!("mise à jour installée");
                toast::show(&format!("Sooavoice est à jour : version {}.", env!("CARGO_PKG_VERSION")), ToastKind::Info);
            }
            Some(code) => {
                warn!(code, "mise à jour : l'installateur a échoué");
                self.maj.noter_echec(code);
                toast::show(&installation_ratee(code), ToastKind::Warning);
            }
            None => {}
        }
    }

    pub(super) fn maj_empechee(&self) -> &'static str {
        let m = &self.meeting;
        empechement(m.live.is_some(), m.running_final, m.finished.is_some(), self.fin.is_some(), m.resumes.occupes())
    }

    pub(super) fn tic_maj(&mut self) {
        if win::in_service_session() {
            return;
        }
        let t = self.maj.tic(self.cfg.maj.chercher, Instant::now());
        self.lancer_maj(t);
        self.annoncer_maj();
    }

    fn lancer_maj(&self, t: Option<Travail>) {
        match t {
            Some(Travail::Chercher { op }) => maj::chercher(op, self.envoi_maj()),
            Some(Travail::Telecharger { op, publication, annule }) => {
                info!(version = %publication.version, "mise à jour demandée");
                match std::env::current_exe() {
                    Ok(exe) => maj::telecharger(op, publication, exe, annule, self.envoi_maj()),
                    Err(e) => self.sink.send(AppEvent::Maj(Evenement::Echoue { op, echec: e.into() })),
                }
            }
            None => {}
        }
    }

    pub(super) fn on_maj(&mut self, e: Evenement) {
        match e {
            Evenement::Trouve { op, resultat } => {
                let heure = chrono::Local::now().format("%H:%M").to_string();
                if let Some((id, ok, texte)) = self.maj.trouve(op, resultat, &heure, Instant::now()) {
                    self.montrer_etat();
                    self.repondre(id, (ok, texte));
                }
                self.annoncer_maj();
            }
            Evenement::Progression { op, recu } => self.maj.progression(op, recu),
            // `refresh_ui`, après chaque événement, donne l'ordre d'installer.
            Evenement::Pret { op, relais } => self.maj.prete(op, relais),
            Evenement::Echoue { op, echec } => self.maj.echoue(op, echec),
            Evenement::Fini { op, code } => {
                warn!(code, "l'installateur a fini sans arrêter Sooavoice");
                self.maj.fini(op, code);
            }
            Evenement::Voir => {
                self.maj.montrer();
                self.ouvrir_fenetre();
                if let Some(f) = self.fenetre.as_ref().filter(|_| self.page.prete) {
                    f.donner(&crate::ui::principale::pont::donnees("aller", &serde_json::json!({ "page": "accueil", "nom": "" })));
                }
            }
        }
    }

    /// Bulle, une seule fois par version, jamais pendant une réunion ni session verrouillée.
    fn annoncer_maj(&mut self) {
        if self.locked || !self.maj_empechee().is_empty() {
            return;
        }
        let Some(v) = self.maj.publication().map(|p| p.version.to_string()).filter(|v| *v != self.cfg.maj.annoncee) else { return };
        info!(version = %v, "nouvelle version disponible");
        let sink = self.sink.clone();
        let action = ToastAction { label: "Voir".into(), run: Arc::new(move || sink.send(AppEvent::Maj(Evenement::Voir))) };
        toast::show_action(&format!("Sooavoice {v} est disponible."), ToastKind::Info, action);
        self.cfg.maj.annoncee = v;
        self.save_config();
    }

    /// Donne l'ordre d'installer quand tout est prêt : dernier contrôle, sur le fil qui démarre les
    /// réunions. Une phrase en cours est d'abord finie ; une réunion oblige à redemander.
    pub(super) fn installer_maj(&mut self) {
        if !self.maj.a_installer() {
            return;
        }
        if !self.maj_empechee().is_empty() {
            self.maj.retarder();
            return;
        }
        if self.busy || crate::vad::user_speaking() || matches!(self.pilot_phase, PilotPhase::Task | PilotPhase::Confirm) {
            return;
        }
        if self.maj.installer() {
            info!("mise à jour : installation lancée");
        }
    }

    pub(super) fn regler_maj(&mut self, on: bool) -> bool {
        self.cfg.maj.chercher = on;
        if on {
            self.maj.allumer(Instant::now());
        } else if let Some(id) = self.maj.eteindre() {
            self.repondre(id, fait(""));
        }
        info!(actif = on, "recherche des mises à jour");
        let ok = self.save_config();
        self.tic_maj();
        ok
    }

    /// None : la réponse vient avec le résultat de la recherche.
    pub(super) fn agir_maj(&mut self, id: u64, a: ActionMaj) -> Option<Reponse> {
        Some(match a {
            ActionMaj::Chercher if !self.cfg.maj.chercher => refus("Allumez d'abord « Chercher les mises à jour »."),
            ActionMaj::Chercher => {
                let t = self.maj.chercher(id, Instant::now());
                self.lancer_maj(t);
                if self.maj.demande_en_attente(id) {
                    return None;
                }
                fait("")
            }
            ActionMaj::MettreAJour => match self.maj.mettre_a_jour(self.maj_empechee()) {
                Ok(t) => {
                    self.lancer_maj(t);
                    fait("")
                }
                Err(e) => refus(&e),
            },
            ActionMaj::Annuler if self.maj.annuler() => fait("Mise à jour annulée"),
            ActionMaj::Annuler => refus("L'installation a commencé."),
            ActionMaj::PlusTard => {
                self.maj.plus_tard();
                fait("")
            }
            ActionMaj::Montrer => {
                self.maj.montrer();
                fait("")
            }
            ActionMaj::Page => {
                let Some(page) = self.maj.publication().map(|p| p.page()) else { return Some(refus("Aucune nouvelle version.")) };
                // Par l'explorateur : le navigateur s'ouvre sans les droits d'administrateur.
                match crate::sys::bureau::ouvrir(page.as_ref()) {
                    Ok(_) => fait(""),
                    Err(e) => refus(&format!("Ouverture du navigateur impossible : {e}")),
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use std::path::Path;

    /// Chemins de Windows : ailleurs, aucun installateur ne remplace l'application.
    #[cfg(windows)]
    #[test]
    fn copie_que_l_installateur_remplacerait() {
        let p = Path::new;
        let habituel = Some(p(r"C:\U\AppData\Local\Programs\Sooavoice"));
        assert!(installable(p(r"D:\Sooavoice\sooavoice.exe"), Some(p(r"d:\sooavoice\")), habituel));
        assert!(installable(p(r"C:\U\AppData\Local\Programs\Sooavoice\Sooavoice.exe"), None, habituel));
        for exe in [r"C:\dev\sooavoice\target\release\sooavoice.exe", r"C:\U\AppData\Local\Programs\Sooavoice\copie\sooavoice.exe", ""] {
            assert!(!installable(p(exe), Some(p(r"D:\Sooavoice")), habituel), "{exe}");
        }
        assert!(!installable(p("sooavoice.exe"), Some(p("")), None), "dossier vide dans le registre");
    }

    #[test]
    fn jamais_pendant_ni_juste_apres_une_reunion() {
        assert_eq!(empechement(false, false, false, false, false), "");
        for (i, mot) in ["en cours", "préparation", "noms", "fenêtre", "résumé"].iter().enumerate() {
            assert!(empechement(i == 0, i == 1, i == 2, i == 3, i == 4).contains(mot));
        }
    }
}

//! Grande fenêtre, côté App : ouverture, demandes de la page, état affiché.
//!
//! Les demandes venues de la page n'appellent jamais `restore_foreground_after_menu` (la fenêtre
//! passerait derrière) et répondent dans la page au lieu d'une bulle.

use super::*;
use crate::ui::principale::{
    self, Evenement, Fenetre, etat,
    pont::{Action, Cible, Demande as DemandePage, Moteur as MoteurVoulu, Reglage as ReglagePage},
};

const ENREGISTRE: &str = "Enregistré";
const NON_ENREGISTRE: &str = "Le réglage n'a pas pu être enregistré.";

/// Réponse à la page : réussi ou non, et ce qu'elle affiche (vide : rien).
type Reponse = (bool, String);

fn enregistre(ok: bool) -> Reponse {
    (ok, if ok { ENREGISTRE } else { NON_ENREGISTRE }.into())
}

fn refus(texte: &str) -> Reponse {
    (false, texte.into())
}

fn fait(texte: &str) -> Reponse {
    (true, texte.into())
}

/// Où en est la réunion, pour la page.
fn etat_reunion(en_cours: bool, en_pause: bool, compte_rendu: bool, noms: bool) -> &'static str {
    match (en_cours, en_pause, compte_rendu, noms) {
        (true, false, ..) => "en_cours",
        (true, true, ..) => "pause",
        (_, _, true, _) => "preparation",
        (_, _, _, true) => "noms",
        _ => "aucune",
    }
}

/// Dossier du navigateur, distinct en administrateur : deux navigateurs de droits différents ne
/// peuvent pas partager le même.
fn dossier_navigateur(base: &std::path::Path, eleve: bool) -> PathBuf {
    base.join("interface").join(if eleve { "administrateur" } else { "normal" })
}

impl App {
    /// Ouvre la grande fenêtre, ou l'amène devant. Sans WebView2 : une bulle le dit, et le menu de
    /// l'icône garde ses dialogues.
    pub(super) fn ouvrir_fenetre(&mut self) {
        if let Some(f) = &self.fenetre {
            f.devant();
            return;
        }
        let Some(version) = principale::version_installee() else {
            warn!("WebView2 absent : grande fenêtre indisponible");
            toast::show(
                "La grande fenêtre a besoin de Microsoft Edge WebView2, absent de ce PC. Tous les réglages restent dans le menu de l'icône (clic droit).",
                ToastKind::Warning,
            );
            return;
        };
        let r = config::local_data_dir()
            .map(|d| dossier_navigateur(&d, foreground::current_process_elevated()))
            .and_then(|d| Fenetre::ouvrir(self.cfg.ui.fenetre, &d, self.sink.clone()));
        match r {
            Ok(f) => {
                info!(webview2 = %version, "grande fenêtre ouverte");
                self.fenetre = Some(f);
            }
            Err(e) => self.panne_fenetre(&format!("{e:#}")),
        }
    }

    /// Ferme la fenêtre et son navigateur, et retient sa place.
    pub(super) fn fermer_fenetre(&mut self) {
        let Some(f) = self.fenetre.take() else { return };
        let place = Some(f.place());
        drop(f);
        self.dernieres = Vec::new();
        info!("grande fenêtre fermée");
        if self.cfg.ui.fenetre != place {
            self.cfg.ui.fenetre = place;
            self.save_config();
        }
    }

    fn panne_fenetre(&mut self, pourquoi: &str) {
        error!("grande fenêtre : {pourquoi}");
        self.fermer_fenetre();
        toast::show(
            "La grande fenêtre s'est arrêtée. Rouvrez-la, ou utilisez le menu de l'icône (clic droit) : il garde tous les réglages.",
            ToastKind::Error,
        );
    }

    pub(super) fn on_principale(&mut self, e: Evenement) {
        match e {
            Evenement::Prete => {
                self.refresh_devices();
                self.autre_pc = crate::distant::Distant::nouveau().and_then(|d| d.nom().map(str::to_string));
                self.relire_dictees();
            }
            // Le thème est relu par `refresh_ui`, après chaque événement.
            Evenement::ThemeWindows => {}
            Evenement::Fermee => self.fermer_fenetre(),
            // Fenêtre refermée entre-temps : panne attendue, rien à dire.
            Evenement::Panne(p) if self.fenetre.is_some() => self.panne_fenetre(&p),
            Evenement::Panne(_) => {}
            Evenement::Reponse { id, ok, texte } => self.repondre(id, (ok, texte)),
            Evenement::Demande { id, quoi } => {
                let r = match quoi {
                    DemandePage::Regler(r) => Some(self.regler_depuis_la_page(r)),
                    DemandePage::Agir(a) => self.agir_depuis_la_page(id, a),
                };
                if let Some(r) = r {
                    // L'état d'abord : la réponse fait redessiner la page.
                    self.montrer_etat();
                    self.repondre(id, r);
                }
            }
        }
    }

    fn repondre(&self, id: u64, (ok, texte): Reponse) {
        if let Some(f) = &self.fenetre {
            f.repondre(id, ok, &texte);
        }
    }

    fn regler_depuis_la_page(&mut self, r: ReglagePage) -> Reponse {
        match r {
            ReglagePage::Mode(_) if self.meeting.live.is_some() => refus("La dictée reprendra à la fin de la réunion."),
            ReglagePage::Mode(m) => {
                self.set_mode(m);
                // Refusé : une bulle vient de dire pourquoi.
                if self.mode == m { fait("") } else { refus("Impossible pour le moment.") }
            }
            ReglagePage::CorrectionAuto(on) => enregistre(self.regler_correction_auto(on)),
            ReglagePage::Apparence(a) => {
                self.cfg.ui.apparence = a;
                crate::ui::theme::set_apparence(a);
                principale::prevenir_du_theme();
                enregistre(self.save_config())
            }
            ReglagePage::BoutonVisible(on) => enregistre(self.montrer_bouton(on)),
            ReglagePage::BoutonTaille(n) => {
                self.cfg.ui.float_size = n;
                // La taille est fixée à la création du bouton : il est refait à la même place.
                if let Some(f) = self.float.take() {
                    self.cfg.ui.float_pos = Some(f.position());
                    drop(f);
                    if self.cfg.ui.float_visible {
                        self.ensure_float();
                    }
                }
                enregistre(self.save_config())
            }
            ReglagePage::Demarrage(on) => match self.regler_demarrage(on) {
                Ok(()) => fait(ENREGISTRE),
                Err(e) => refus(&e),
            },
            ReglagePage::Transcrire(m) => {
                let (qualite, processeur) = (self.cfg.engine.gpu_slow_ms == 0, !self.cfg.engine.prefer_gpu);
                let mut ok = true;
                // Un seuil personnel de config.toml n'est remplacé que si le choix l'exige.
                if m != MoteurVoulu::Cpu && qualite != (m == MoteurVoulu::Gpu) {
                    ok &= self.regler_priorite_qualite(m == MoteurVoulu::Gpu);
                }
                if processeur != (m == MoteurVoulu::Cpu) {
                    ok &= self.regler_processeur_seul(m == MoteurVoulu::Cpu);
                }
                enregistre(ok)
            }
            ReglagePage::Micro(d) => {
                if d.as_ref().is_some_and(|d| !self.devices.iter().any(|x| x.id == *d)) {
                    return refus("Ce micro n'est plus branché.");
                }
                enregistre(self.choisir_micro(d))
            }
            ReglagePage::Malgache(on) if on == crate::malgache::wants_malagasy(&self.cfg.engine.dictation_language) => fait(""),
            // Le chargement se voit dans l'état (« Chargement… ») : rien n'est encore enregistré.
            ReglagePage::Malgache(on) => match self.regler_malgache(on) {
                Ok(_) => fait(if self.mg_menu.awaiting_load() { "" } else { ENREGISTRE }),
                Err(e) => refus(e),
            },
        }
    }

    /// None : la réponse viendra d'un autre fil.
    fn agir_depuis_la_page(&mut self, id: u64, a: Action) -> Option<Reponse> {
        Some(match a {
            Action::Reessayer => {
                self.on_menu(MenuAction::RetryGpu);
                fait("Nouvel essai en cours")
            }
            // Déjà en cours (deuxième clic) : on la montre, on ne l'arrête pas.
            Action::DemarrerReunion if self.meeting.live.is_some() => return self.agir_depuis_la_page(id, Action::AfficherReunion),
            Action::DemarrerReunion if self.meeting.finishing() => refus("La réunion précédente n'est pas terminée."),
            Action::DemarrerReunion => {
                self.start_meeting();
                if self.meeting.live.is_some() { fait("") } else { refus("La réunion n'a pas pu démarrer.") }
            }
            Action::AfficherReunion => {
                if self.meeting.finished.is_some() {
                    self.open_naming_screen(None);
                } else if let Some(w) = &self.meeting.window {
                    w.show();
                } else {
                    return Some(refus("Aucune réunion en cours."));
                }
                fait("")
            }
            Action::AjouterMot(m) => match self.ajouter_mot(&m) {
                Ok(AddOutcome::Added) => fait("Ajouté au vocabulaire"),
                Ok(AddOutcome::AlreadyPresent) => fait("Déjà dans le vocabulaire"),
                Err(e) => refus(&e),
            },
            Action::Copier(cle) => {
                let Some(texte) = self.dernieres.iter().find(|e| etat::cle(e) == cle).map(|e| e.text.clone()) else {
                    return Some(refus("Cette dictée n'est plus dans l'historique."));
                };
                let sink = self.sink.clone();
                // Sur un autre fil : un collage en cours tient le presse-papiers et rend l'ancien.
                let r = std::thread::Builder::new().name("sv-copie".into()).spawn(move || {
                    let ok = {
                        let _g = INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                        crate::win::clipboard::set_text_private(&texte).is_ok()
                    };
                    let texte = if ok { "Dictée copiée" } else { "Copie impossible : le presse-papiers est occupé." };
                    sink.send(AppEvent::Principale(Evenement::Reponse { id, ok, texte: texte.into() }));
                });
                if r.is_ok() {
                    return None;
                }
                refus("Copie impossible.")
            }
            Action::Ouvrir(c) => {
                self.on_menu(match c {
                    Cible::Mots => MenuAction::AddWord,
                    Cible::Remplacements => MenuAction::Replacements,
                    Cible::Historique => MenuAction::History,
                    Cible::Raccourcis => MenuAction::Hotkeys,
                    Cible::Linux => MenuAction::PairRelay,
                    Cible::Voix => MenuAction::Voiceprints,
                    Cible::Commandes => MenuAction::LearnCommands,
                    Cible::DossierDonnees => MenuAction::OpenDataDir,
                    Cible::DossierReunions => MenuAction::OpenMeetingsDir,
                });
                fait("")
            }
        })
    }

    /// Dernières dictées de l'Accueil, relues seulement quand la fenêtre est ouverte.
    pub(super) fn relire_dictees(&mut self) {
        if self.fenetre.is_none() || !self.cfg.history.enabled {
            return;
        }
        match self.history.recent(2 * etat::DERNIERES) {
            Ok(d) => self.dernieres = d,
            Err(e) => warn!("historique illisible : {e:#}"),
        }
    }

    pub(super) fn montrer_etat(&self) {
        if let Some(f) = &self.fenetre {
            f.montrer(&self.etat_page());
        }
    }

    fn etat_page(&self) -> etat::Etat {
        let c = &self.cfg;
        let m = &self.meeting;
        let charge = self.mg_menu.awaiting_load();
        let malgache = crate::malgache::wants_malagasy(&c.engine.dictation_language);
        let active = |s: &str| if s.trim().is_empty() { String::new() } else { hotkeys::display_hotkey(s) };
        etat::Etat {
            mode: etat::mode(self.mode),
            sombre: crate::ui::theme::sombre(),
            apparence: etat::apparence(c.ui.apparence),
            moteur: (&self.backend).into(),
            erreur: self.error.clone(),
            micro: etat::Micro::nouveau(c.audio.device.as_ref(), &self.devices),
            malgache: malgache && !charge,
            malgache_charge: malgache && charge,
            correction_auto: c.correcteur.correction_auto,
            reunion: etat::Reunion {
                etat: etat_reunion(m.live.is_some(), m.live.as_ref().is_some_and(|l| l.is_paused()), m.running_final, m.finished.is_some()),
                titre: m.live.as_ref().map(|l| l.title.trim().to_string()).unwrap_or_default(),
            },
            bouton_visible: c.ui.float_visible,
            bouton_taille: c.ui.float_size,
            demarrage: self.autostart,
            transcrire: etat::transcrire(&c.engine),
            raccourcis: etat::Raccourcis {
                dictee: active(&self.active_hotkeys.toggle),
                ajout: active(&self.active_hotkeys.add_selection),
                reunion: m.hotkey_toggle.clone(),
                pause: m.hotkey_pause.clone(),
                pilote: self.pilot_hotkey.clone(),
                touche: self.ptt_key.as_ref().map(|k| k.label.clone()).unwrap_or_default(),
            },
            pilote: etat::Pilote {
                disponible: self.pilot.is_some(),
                // Sans touche utilisable, il écoute tout (`apply_pilot_listen`).
                mains_libres: c.pilot.ecoute == PilotListen::MainsLibres || self.ptt_key.is_none(),
            },
            historique_actif: c.history.enabled,
            dictees: etat::dictees(&self.dernieres, chrono::Local::now().date_naive()),
            mots: self.vocab.words().len(),
            remplacements: self.vocab.replacements().len(),
            a_verifier: etat::AVerifier::default(),
            linux: c.relays.iter().map(|r| r.screen.clone()).collect(),
            distant: self.autre_pc.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etats_de_la_reunion() {
        assert_eq!(etat_reunion(false, false, false, false), "aucune");
        assert_eq!(etat_reunion(true, false, false, false), "en_cours");
        assert_eq!(etat_reunion(true, true, false, false), "pause");
        assert_eq!(etat_reunion(false, false, true, false), "preparation");
        assert_eq!(etat_reunion(false, false, false, true), "noms");
    }

    #[test]
    fn navigateurs_normal_et_administrateur_separes() {
        let b = std::path::Path::new(r"C:\d");
        assert_eq!(dossier_navigateur(b, false), b.join(r"interface\normal"));
        assert_ne!(dossier_navigateur(b, false), dossier_navigateur(b, true));
    }
}

//! Réglages changés depuis le menu de l'icône ou depuis la grande fenêtre : appliqués tout de suite,
//! puis enregistrés. Chaque `regler_…` reçoit la valeur voulue et rend vrai si elle est enregistrée ;
//! les bulles et le premier plan restent à l'appelant.

use super::*;
use crate::correction_auto;
pub(super) use crate::ui::principale::pont::Commande;
use crate::win::hotkeys::HotkeyError;

/// Ouvre un dossier dans l'explorateur.
pub(super) fn ouvrir_dossier(d: &std::path::Path) -> Result<(), String> {
    std::process::Command::new("explorer.exe").arg(d).spawn().map(|_| ()).map_err(|e| format!("Ouverture du dossier impossible : {e}"))
}

/// Pourquoi un raccourci est refusé, en une phrase.
pub(super) fn refus_de_raccourci(e: &HotkeyError) -> &'static str {
    match e {
        HotkeyError::Parse(_) => "Ce raccourci ne convient pas. Essayez-en un autre.",
        HotkeyError::AltGrConflict(_) => "Ces touches servent à taper un caractère. Essayez-en d'autres.",
        HotkeyError::AlreadyRegistered(_) => "Ce raccourci est déjà pris par une autre application.",
        HotkeyError::UsedBySooavoice(_) => "Déjà utilisé par une autre action de Sooavoice.",
    }
}

const SANS_RACCOURCIS: &str = "Les raccourcis ne sont pas disponibles dans cette session.";

impl App {
    pub(super) fn dossier_reunions(&self) -> PathBuf {
        crate::meeting::output::meetings_root(self.cfg.meeting.output_dir.as_deref())
    }

    // ------------------------------------------------------------------ dictée

    pub(super) fn regler_commande(&mut self, c: Commande, on: bool) -> bool {
        let r = &mut self.cfg.commands;
        let (reglage, partage, nom) = match c {
            Commande::Colle => (&mut r.paste_enabled, &self.paste_enabled, "Apetaho"),
            Commande::Efface => (&mut r.clean_enabled, &self.clean_enabled, "Fafao"),
            Commande::EffaceTout => (&mut r.clean_all_enabled, &self.clean_all_enabled, "Fafao daholo"),
            Commande::Entree => (&mut r.enter_enabled, &self.enter_enabled, "Alefa"),
            Commande::Corrige => (&mut r.correct_enabled, &self.correct_enabled, "Amboary"),
        };
        *reglage = on;
        partage.store(on, Ordering::Relaxed);
        info!(actif = on, commande = nom, "commande vocale");
        if c == Commande::Colle && on {
            synergy::start_tracker();
        }
        let ok = self.save_config();
        if c == Commande::Corrige {
            // Son mot-clé entre dans le prompt de Whisper ou en sort.
            self.push_vocab();
        }
        ok
    }

    pub(super) fn regler_mots_effaces(&mut self, n: u32) -> bool {
        let n = n.clamp(1, 10);
        self.cfg.commands.clean_words = n;
        self.clean_words.store(n, Ordering::Relaxed);
        info!(mots = n, "« Fafao » : nombre de mots");
        self.save_config()
    }

    pub(super) fn regler_apercu(&mut self, on: bool) -> bool {
        self.cfg.ui.apercu_direct = on;
        self.apercu.set_actif(on);
        info!(actif = on, "frappe en direct");
        self.save_config()
    }

    pub(super) fn regler_delai_silence(&mut self, n: u32) -> bool {
        let n = n.clamp(correction_auto::DELAI_MIN_S, correction_auto::DELAI_MAX_S);
        self.cfg.correcteur.delai_silence_s = n;
        self.correction_auto.delai_s.store(n, Ordering::Relaxed);
        info!(secondes = n, "correction auto : silence réglé");
        self.save_config()
    }

    /// Change les réglages de saisie : le thread de sortie les relit avant le prochain texte.
    pub(super) fn regler_saisie(&mut self, f: impl FnOnce(&mut InjectionSettings)) -> bool {
        f(&mut self.cfg.injection);
        self.injection.lock().unwrap_or_else(|e| e.into_inner()).clone_from(&self.cfg.injection);
        info!(terminaux = self.cfg.injection.allow_terminals, casse = %self.cfg.injection.continuation_case, "réglages de saisie");
        self.save_config()
    }

    // ------------------------------------------------------------------ historique

    pub(super) fn regler_historique(&mut self, on: bool) -> bool {
        self.cfg.history.enabled = on;
        self.history.set_actif(on);
        info!(actif = on, "historique");
        self.save_config()
    }

    /// Une durée plus courte efface tout de suite ce qui la dépasse.
    pub(super) fn regler_conservation(&mut self, jours: u32) -> bool {
        self.cfg.history.retention_days = jours;
        self.history.set_retention_days(jours);
        let ok = self.save_config();
        self.purger_historique();
        ok
    }

    // ------------------------------------------------------------------ pilote

    pub(super) fn regler_ecoute(&mut self, mains_libres: bool) -> bool {
        self.cfg.pilot.ecoute = if mains_libres { PilotListen::MainsLibres } else { PilotListen::Touche };
        self.apply_pilot_listen();
        info!(ecoute = self.cfg.pilot.ecoute.as_str(), "écoute du pilote");
        self.save_config()
    }

    pub(super) fn regler_touche(&mut self, nom: String) -> bool {
        self.cfg.pilot.touche = nom;
        self.apply_pilot_key();
        self.save_config()
    }

    pub(super) fn regler_voix(&mut self, on: bool) -> bool {
        self.cfg.pilot.voix = on;
        self.apply_voix();
        info!(actif = on, "réponses à voix haute");
        self.save_config()
    }

    /// La voix choisie dit un exemple.
    pub(super) fn regler_voix_nom(&mut self, nom: String) -> bool {
        info!(voix = %nom, "voix du pilote");
        self.cfg.pilot.voix_nom = nom;
        self.essayer_la_voix();
        self.save_config()
    }

    pub(super) fn regler_voix_vitesse(&mut self, v: f64) -> bool {
        info!(vitesse = v, "vitesse de la voix du pilote");
        self.cfg.pilot.voix_vitesse = v;
        self.essayer_la_voix();
        self.save_config()
    }

    fn essayer_la_voix(&mut self) {
        crate::voix::poignee().couper();
        self.apply_voix();
        self.dire(VOIX_EXEMPLE);
    }

    // ------------------------------------------------------------------ réunions

    pub(super) fn regler_reunion_dessus(&mut self, on: bool) -> bool {
        self.cfg.meeting.always_on_top = on;
        if let Some(w) = &self.meeting.window {
            w.set_pinned(on);
        }
        self.save_config()
    }

    // ------------------------------------------------------------------ raccourcis

    /// Rend les raccourcis et la touche du pilote à Windows, le temps d'en taper un nouveau.
    pub(super) fn suspendre_les_raccourcis(&mut self) -> Result<(), &'static str> {
        self.hotkeys.as_mut().ok_or(SANS_RACCOURCIS)?.suspendre();
        self.lacher_la_touche();
        Ok(())
    }

    pub(super) fn reprendre_les_raccourcis(&mut self) {
        let perdus = self.hotkeys.as_mut().map(hotkeys::Hotkeys::reprendre).unwrap_or_default();
        self.apply_pilot_key();
        for a in &perdus {
            warn!("raccourci {a:?} pris par une autre application pendant la saisie");
            self.raccourci_affiche(*a, "");
        }
        if !perdus.is_empty() {
            toast::show("Un raccourci de Sooavoice vient d'être pris par une autre application. Choisissez-en un autre dans Réglages.", ToastKind::Warning);
        }
    }

    /// Note le raccourci réellement actif d'une action (menu, page).
    fn raccourci_affiche(&mut self, a: HotkeyAction, spec: &str) {
        match a {
            HotkeyAction::ToggleListening => self.active_hotkeys.toggle = spec.into(),
            HotkeyAction::AddSelectionToVocab => self.active_hotkeys.add_selection = spec.into(),
            HotkeyAction::MeetingToggle => self.meeting.hotkey_toggle = hotkeys::display_hotkey(spec),
            HotkeyAction::MeetingPause => self.meeting.hotkey_pause = hotkeys::display_hotkey(spec),
            HotkeyAction::TogglePilot => self.pilot_hotkey = hotkeys::display_hotkey(spec),
        }
    }

    /// Enregistre ces raccourcis, tous ou aucun. En cas de refus, les anciens restent actifs.
    pub(super) fn regler_raccourcis(&mut self, voulus: &[(HotkeyAction, String)]) -> Result<bool, String> {
        let hk = self.hotkeys.as_mut().ok_or(SANS_RACCOURCIS)?;
        let refs: Vec<(HotkeyAction, &str)> = voulus.iter().map(|(a, s)| (*a, s.as_str())).collect();
        hk.set_all(&refs).map_err(|e| {
            warn!("raccourci refusé : {e}");
            // Le détail nomme le raccourci en cause, utile quand il y en a plusieurs.
            let lequel = if refs.len() > 1 { detail(&e) } else { String::new() };
            format!("{}{lequel} Rien n'a changé.", refus_de_raccourci(&e))
        })?;
        for (a, s) in voulus {
            *dans_la_config(&mut self.cfg, *a) = s.clone();
            self.raccourci_affiche(*a, s);
        }
        info!(nombre = voulus.len(), "raccourcis changés");
        Ok(self.save_config())
    }
}

/// Le raccourci en cause, sans le message de Windows.
fn detail(e: &HotkeyError) -> String {
    let (HotkeyError::Parse(s) | HotkeyError::AltGrConflict(s) | HotkeyError::AlreadyRegistered(s) | HotkeyError::UsedBySooavoice(s)) = e;
    s.split([' ', '(']).next().filter(|s| s.contains('+')).map(|s| format!(" ({s})")).unwrap_or_default()
}

/// Où ce raccourci est rangé dans config.toml.
pub(super) fn dans_la_config(c: &mut Config, a: HotkeyAction) -> &mut String {
    match a {
        HotkeyAction::ToggleListening => &mut c.hotkeys.toggle,
        HotkeyAction::AddSelectionToVocab => &mut c.hotkeys.add_selection,
        HotkeyAction::MeetingToggle => &mut c.meeting.hotkey_toggle,
        HotkeyAction::MeetingPause => &mut c.meeting.hotkey_pause,
        HotkeyAction::TogglePilot => &mut c.pilot.hotkey,
    }
}

/// Ce qui rend un remplacement risqué ; `None` : rien. Il s'applique à toutes les phrases dictées,
/// et avant la reconnaissance des commandes vocales.
///
/// `est_francais` : le dictionnaire de Windows (lent, à appeler hors du fil principal).
pub(super) fn risque_du_dictionnaire(de: &str, est_francais: &dyn Fn(&str) -> Option<bool>) -> Option<String> {
    let connu = |m: &str| -> Option<bool> {
        match est_francais(m) {
            Some(false) if m.contains(['-', '\'', '’']) => m
                .split(['-', '\'', '’'])
                .filter(|p| !p.is_empty())
                .map(est_francais)
                .try_fold(true, |t, r| r.map(|r| t && r)),
            r => r,
        }
    };
    // En minuscules, comme la comparaison des règles : « Rose » remplace aussi « rose ».
    let mots: Vec<String> =
        de.to_lowercase().split_whitespace().map(|m| m.trim_matches(|c: char| !c.is_alphanumeric()).to_string()).filter(|m| !m.is_empty()).collect();
    let reponses: Vec<Option<bool>> = mots.iter().map(|m| connu(m)).collect();
    if reponses.contains(&Some(false)) {
        None
    } else if reponses.contains(&None) {
        Some(format!("Impossible de vérifier si « {de} » est un mot courant. Si c'en est un, il sera remplacé dans toutes vos dictées. Validez encore pour confirmer."))
    } else {
        let quoi = if mots.len() > 1 { "est fait de mots courants" } else { "est un mot courant" };
        Some(format!("« {de} » {quoi} : il serait remplacé dans toutes vos dictées. Validez encore pour confirmer."))
    }
}

/// Même question, pour ce qui se sait sans dictionnaire.
pub(super) fn risque_immediat(r: &Replacement, regles: &[Replacement], c: &CommandSettings, p: &PilotSettings) -> Option<String> {
    // « daholo » n'est pas une commande à lui seul, mais le remplacer casserait « Fafao daholo ».
    if dit_une_commande(&r.from, c, p) || crate::voicecmd::normalize(&r.from) == "daholo" {
        return Some(format!("« {} » est une commande vocale : elle ne marcherait plus. Validez encore pour confirmer.", r.from));
    }
    if dit_une_commande(&r.to, c, p) {
        return Some(format!("« {} » lancerait la commande vocale « {} ». Validez encore pour confirmer.", r.from, r.to));
    }
    let deja = regles.iter().find(|x| x.from.to_lowercase() == r.from.to_lowercase())?;
    Some(format!("« {} » est déjà remplacé par « {} ». Validez encore pour changer.", r.from, deja.to))
}

/// Dit seul, ce texte est-il une commande, dans l'une des deux langues, ou un mot du pilote ?
fn dit_une_commande(t: &str, c: &CommandSettings, p: &PilotSettings) -> bool {
    use crate::voicecmd::{CleanCommand, CorrectCommand, EnterCommand, PasteCommand, PilotWords};
    PilotWords::from_settings(p).matches(t).is_some()
        || CorrectCommand::from_settings(c).matches(t)
        || [false, true].into_iter().any(|mg| {
            PasteCommand::from_settings(c).matches_in(t, mg)
                || CleanCommand::from_settings(c).matches_in(t, mg).is_some()
                || EnterCommand::from_settings(c).form_in(t, mg).is_some()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regle(de: &str, vers: &str) -> Replacement {
        Replacement { from: de.into(), to: vers.into() }
    }

    #[test]
    fn remplacement_risque_selon_le_dictionnaire() {
        let dico = |m: &str| Some(["rose", "salle", "de", "peut", "être"].contains(&m));
        let r = |de: &str| risque_du_dictionnaire(de, &dico);
        assert!(r("Rose").unwrap().contains("est un mot courant"), "la casse ne protège pas");
        assert!(r("salle de").unwrap().contains("mots courants"));
        assert!(r("peut-être").is_some(), "mot composé de mots courants");
        assert_eq!(r("Kervadeck"), None);
        assert_eq!(r("salle Kervadeck"), None, "un seul mot inconnu suffit");
        // Dictionnaire muet : on le dit, plutôt que de laisser passer.
        assert!(risque_du_dictionnaire("rose", &|_| None).unwrap().contains("Impossible de vérifier"));
    }

    #[test]
    fn remplacement_risque_pour_une_commande_ou_une_regle() {
        let (c, p) = (CommandSettings::default(), PilotSettings::default());
        let deja = [regle("mésonlune", "Maisonlune")];
        let r = |de: &str, vers: &str| risque_immediat(&regle(de, vers), &deja, &c, &p);
        for de in ["Fafao", "fafao daholo", "daholo", "Alefa", "Ajanony", "Eny", "kaola"] {
            assert!(r(de, "Autre").is_some_and(|m| m.contains("ne marcherait plus")), "{de}");
        }
        assert!(r("bidule", "Alefa").unwrap().contains("lancerait"));
        assert!(r("Mésonlune", "Maison Lune").unwrap().contains("déjà remplacé par « Maisonlune »"));
        assert_eq!(r("Kervadeck", "Kervadec"), None);
    }

    #[test]
    fn refus_de_raccourci_lisible() {
        let e = HotkeyError::AlreadyRegistered("Ctrl+Alt+M (HotKey already registered: HotKey { mods })".into());
        assert_eq!(detail(&e), " (Ctrl+Alt+M)");
        assert!(refus_de_raccourci(&e).contains("autre application"));
        assert_eq!(detail(&HotkeyError::Parse("vide".into())), "");
    }

    /// Chaque action a sa propre place dans la configuration.
    #[test]
    fn raccourcis_ranges_dans_la_config() {
        let mut c = Config::default();
        for (i, (_, a)) in crate::ui::principale::pont::RACCOURCIS.iter().enumerate() {
            *dans_la_config(&mut c, *a) = format!("Ctrl+F{}", i + 1);
        }
        let lus = [&c.hotkeys.toggle, &c.hotkeys.add_selection, &c.meeting.hotkey_toggle, &c.meeting.hotkey_pause, &c.pilot.hotkey];
        assert_eq!(lus, ["Ctrl+F1", "Ctrl+F2", "Ctrl+F3", "Ctrl+F4", "Ctrl+F5"]);
    }
}

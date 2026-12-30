//! Messages entre la page et l'application. La page n'est pas crue sur parole : tout ce qui n'est
//! pas exactement attendu (type, longueur, valeur, ordre) est refusé ici, avant d'atteindre l'App.
//!
//! Page → application : `{type:"pret"}`, `{type:"champ", actif}`, `{type:"regler", id, cle, valeur}`,
//! `{type:"action", id, nom, arg}`, `{type:"page", nom}` (page montrée). Un réglage porte la valeur
//! VOULUE, jamais une bascule.
//! Application → page : `{type:"etat", etat}`, `{type:"donnees", nom, valeur}` (listes, voir
//! `donnees`) et `{type:"reponse", id, ok, texte}`.

use crate::meeting::mots::ActionMots;
use crate::types::{Apparence, ConfirmMode, DeviceId, HotkeyAction, Mode, PilotBrain, Replacement};
use crate::win::hotkeys::Touches;
use serde::Deserialize;
use serde_json::Value;

/// Un message plus long n'a pas été écrit par notre page.
pub const MESSAGE_MAX: usize = 4096;
/// Identifiant de micro (chaîne de Windows, une centaine de caractères).
const MICRO_MAX: usize = 512;
/// Tailles proposées pour le bouton flottant (px à 100 %) : petit, moyen, grand.
pub const TAILLES_BOUTON: [u32; 3] = [40, 48, 64];

/// Choix proposés ; une autre valeur, venue de config.toml, est montrée mais jamais envoyée.
const DELAIS_SILENCE: [u64; 5] = [1, 2, 3, 5, 10];
const MOTS_EFFACES: [u64; 4] = [3, 4, 5, 6];
const CONSERVATIONS: [u64; 4] = [1, 7, 14, 30];
const VITESSES: [f64; 6] = [0.7, 0.85, 1.0, 1.15, 1.3, 1.5];
const PERSONNES_MAX: u64 = 5;
const NOM_MAX: usize = 60;
/// Nom d'un dossier de réunion : la date et un titre borné à 80 caractères.
const DOSSIER_MAX: usize = 260;

/// Choix « Transcrire avec ».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moteur {
    Auto,
    /// La carte graphique, même lente.
    Gpu,
    Cpu,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Reglage {
    Mode(Mode),
    CorrectionAuto(bool),
    Apparence(Apparence),
    BoutonVisible(bool),
    BoutonTaille(u32),
    Demarrage(bool),
    Transcrire(Moteur),
    /// None : celui choisi dans Windows.
    Micro(Option<DeviceId>),
    Malgache(bool),
    /// Écrire pendant que je parle.
    ApercuDirect(bool),
    DelaiSilence(u32),
    Commande(Commande, bool),
    MotsEffaces(u32),
    /// Dicter aussi dans les fenêtres de commande.
    Terminaux(bool),
    /// Continuer la phrase sans majuscule.
    SuiteSansMajuscule(bool),
    VerifierMots(bool),
    Resumer(bool),
    MonNom(String),
    /// 0 : automatique.
    PersonnesDistance(u32),
    ReunionDessus(bool),
    PiloteMainsLibres(bool),
    PiloteTouche(String),
    PiloteVoix(bool),
    VoixNom(String),
    VoixVitesse(f64),
    Confirmations(ConfirmMode),
    Cerveau(PilotBrain),
    Connaissance(bool),
    HistoriqueActif(bool),
    HistoriqueJours(u32),
    /// Chercher les mises à jour.
    Maj(bool),
}

/// Les cinq commandes vocales.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Commande {
    Colle,
    Efface,
    EffaceTout,
    Entree,
    Corrige,
}

/// Fenêtres et dossiers ouverts à la demande de la page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cible {
    Linux,
    Commandes,
    DossierDonnees,
    DossierReunions,
    DossierHistorique,
    DossierRapports,
}

/// Page montrée, quand elle affiche une liste à tenir à jour.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Vue {
    #[default]
    Autre,
    Historique,
    Reunions,
    /// Vocabulaire > À vérifier.
    Mots,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Réessaie la carte graphique (ou le moteur en panne).
    Reessayer,
    DemarrerReunion,
    /// Montre la réunion en cours, ou l'écran des noms s'il attend.
    AfficherReunion,
    /// Réunion interrompue (nom de son dossier) : compte rendu, ou enregistrement supprimé.
    ReprendreInterrompue(String),
    OublierInterrompue(String),
    Maj(ActionMaj),
    /// Rapport de problème : son texte pour la page, puis le fichier, avec ce que la personne a écrit.
    PreparerRapport,
    CreerRapport(String),
    /// Un mot du vocabulaire, et le remplacement de sa forme mal écrite s'il est donné.
    AjouterMot { mot: String, regle: Option<Replacement> },
    RetirerMot(String),
    /// Remplacement seul. Risqué, il n'est accepté qu'à la seconde validation.
    Remplacer(Replacement),
    RetirerRemplacement(String),
    /// Copie une dictée (clé donnée par l'état ou par l'historique).
    Copier(String),
    CopierHistorique,
    /// Saisie d'un nouveau raccourci : les raccourcis globaux sont suspendus jusqu'à la fin.
    SaisirRaccourci(HotkeyAction),
    Touches(Touches),
    ValiderRaccourci,
    AnnulerRaccourci,
    RaccourcisOrigine,
    SupprimerVoix(String),
    ChoisirDossierReunions,
    DossierReunionsOrigine,
    /// Compte rendu d'une réunion (nom de son dossier) : lire, copier, ouvrir le dossier.
    LireReunion(String),
    RedigerResume(String),
    CopierResume(String),
    CopierReunion(String),
    OuvrirReunion(String),
    ChercherReunions(Recherche),
    Ouvrir(Cible),
    /// Dans la liste de mots ouverte.
    Mots(ActionMots),
    /// Rouvre la liste de mots d'une réunion (nom de son dossier).
    ReprendreMots(String),
    Fin(ActionFin),
}

/// Question posée dans toutes les réunions.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recherche {
    /// Numéro rendu avec la réponse : la page ignore les réponses dépassées.
    pub n: u32,
    pub question: String,
    /// Filtres compris dans la question et retirés par l'utilisateur.
    pub sans: Vec<String>,
}

/// Mise à jour de Sooavoice. Aucun argument : la page ne choisit ni version, ni adresse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionMaj {
    Chercher,
    MettreAJour,
    Annuler,
    PlusTard,
    /// Montre de nouveau le bandeau (« Voir », dans Réglages).
    Montrer,
    /// Page de la version, dans le navigateur.
    Page,
}

/// Boutons de la fenêtre de fin de réunion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionFin {
    /// « Finir plus tard » ou « Terminer » : dernière étape.
    Terminer,
    Lire,
    OuvrirDossier,
    /// Les mots remis à plus tard, dans la grande fenêtre.
    Restants,
}

/// Raccourcis de la page Réglages, sous le nom que la page leur donne.
pub const RACCOURCIS: [(&str, HotkeyAction); 5] = [
    ("dictee", HotkeyAction::ToggleListening),
    ("ajout", HotkeyAction::AddSelectionToVocab),
    ("reunion", HotkeyAction::MeetingToggle),
    ("pause", HotkeyAction::MeetingPause),
    ("pilote", HotkeyAction::TogglePilot),
];

#[derive(Debug, Clone, PartialEq)]
pub enum Demande {
    Regler(Reglage),
    Agir(Action),
}

/// Message accepté.
#[derive(Debug, Clone, PartialEq)]
pub enum Recu {
    /// La page est chargée : elle attend l'état.
    Pret,
    /// Le curseur est allé dans un champ de texte de la page, ou a bougé dans ce champ ; faux : il n'est
    /// plus dans un champ.
    Champ(bool),
    Vue(Vue),
    Demande { id: u64, quoi: Demande },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Refus {
    /// Illisible, trop long ou répété : ignoré, la page n'attend rien.
    Ignore(&'static str),
    /// Demande lisible mais refusée : la page doit revenir à l'état réel.
    Reponse { id: u64, motif: String },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Brut {
    Pret {},
    Champ { actif: bool },
    Page { nom: String },
    Regler { id: u64, cle: String, valeur: Value },
    Action {
        id: u64,
        nom: String,
        #[serde(default)]
        arg: Value,
    },
}

/// Argument des actions à plusieurs champs.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MotBrut {
    mot: String,
    #[serde(default)]
    remplace: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegleBrute {
    de: String,
    vers: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CorrectionBrute {
    id: u32,
    bon: String,
    toujours: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TouchesBrutes {
    ctrl: bool,
    alt: bool,
    maj: bool,
    win: bool,
    vk: u16,
}

/// Lecture des messages d'une page : retient le dernier numéro servi.
#[derive(Debug, Default)]
pub struct Pont {
    dernier: u64,
}

const REFUSE: &str = "Demande refusée.";

impl Pont {
    pub fn lire(&mut self, json: &str) -> Result<Recu, Refus> {
        if json.len() > MESSAGE_MAX {
            return Err(Refus::Ignore("message trop long"));
        }
        let brut: Brut = serde_json::from_str(json).map_err(|_| Refus::Ignore("message inconnu"))?;
        match brut {
            Brut::Pret {} => {
                // Page (re)chargée : ses numéros repartent de 1.
                self.dernier = 0;
                Ok(Recu::Pret)
            }
            Brut::Champ { actif } => Ok(Recu::Champ(actif)),
            Brut::Page { nom } => Ok(Recu::Vue(match nom.as_str() {
                "historique" => Vue::Historique,
                "reunions" => Vue::Reunions,
                "a_verifier" => Vue::Mots,
                _ => Vue::Autre,
            })),
            Brut::Regler { id, cle, valeur } => {
                self.nouveau(id)?;
                let quoi = reglage(&cle, &valeur).map(Demande::Regler).ok_or_else(|| Refus::Reponse { id, motif: REFUSE.into() })?;
                Ok(Recu::Demande { id, quoi })
            }
            Brut::Action { id, nom, arg } => {
                self.nouveau(id)?;
                let quoi = action(&nom, arg).map(Demande::Agir).map_err(|motif| Refus::Reponse { id, motif })?;
                Ok(Recu::Demande { id, quoi })
            }
        }
    }

    /// Un même envoi reçu deux fois ne doit agir qu'une fois.
    fn nouveau(&mut self, id: u64) -> Result<(), Refus> {
        if id <= self.dernier {
            return Err(Refus::Ignore("message déjà reçu"));
        }
        self.dernier = id;
        Ok(())
    }
}

fn reglage(cle: &str, v: &Value) -> Option<Reglage> {
    Some(match cle {
        "mode" => Reglage::Mode(match v.as_str()? {
            "coupe" => Mode::Coupe,
            "dictee" => Mode::Dictee,
            "pilote" => Mode::Pilote,
            _ => return None,
        }),
        "correction_auto" => Reglage::CorrectionAuto(v.as_bool()?),
        "apparence" => Reglage::Apparence(match v.as_str()? {
            "clair" => Apparence::Clair,
            "sombre" => Apparence::Sombre,
            "windows" => Apparence::Windows,
            _ => return None,
        }),
        "bouton_visible" => Reglage::BoutonVisible(v.as_bool()?),
        "bouton_taille" => {
            let n = u32::try_from(v.as_u64()?).ok()?;
            Reglage::BoutonTaille(TAILLES_BOUTON.contains(&n).then_some(n)?)
        }
        "demarrage" => Reglage::Demarrage(v.as_bool()?),
        "transcrire" => Reglage::Transcrire(match v.as_str()? {
            "auto" => Moteur::Auto,
            "gpu" => Moteur::Gpu,
            "cpu" => Moteur::Cpu,
            _ => return None,
        }),
        "micro" => match v.as_str()? {
            "" => Reglage::Micro(None),
            s if s.len() <= MICRO_MAX => Reglage::Micro(Some(DeviceId(s.to_string()))),
            _ => return None,
        },
        "langue" => Reglage::Malgache(match v.as_str()? {
            "fr" => false,
            "mg" => true,
            _ => return None,
        }),
        "apercu_direct" => Reglage::ApercuDirect(v.as_bool()?),
        "delai_silence" => Reglage::DelaiSilence(parmi(v, &DELAIS_SILENCE)?),
        "commande_colle" => Reglage::Commande(Commande::Colle, v.as_bool()?),
        "commande_efface" => Reglage::Commande(Commande::Efface, v.as_bool()?),
        "commande_efface_tout" => Reglage::Commande(Commande::EffaceTout, v.as_bool()?),
        "commande_entree" => Reglage::Commande(Commande::Entree, v.as_bool()?),
        "commande_corrige" => Reglage::Commande(Commande::Corrige, v.as_bool()?),
        "mots_effaces" => Reglage::MotsEffaces(parmi(v, &MOTS_EFFACES)?),
        "terminaux" => Reglage::Terminaux(v.as_bool()?),
        "suite_sans_majuscule" => Reglage::SuiteSansMajuscule(v.as_bool()?),
        "verifier_mots" => Reglage::VerifierMots(v.as_bool()?),
        "resumer" => Reglage::Resumer(v.as_bool()?),
        "mon_nom" => {
            let n = v.as_str()?.split_whitespace().collect::<Vec<_>>().join(" ");
            let ok = n.chars().count() <= NOM_MAX && !n.chars().any(char::is_control);
            // Vide : le « Moi » d'origine.
            Reglage::MonNom(ok.then(|| if n.is_empty() { crate::types::MeetingSettings::default().self_name } else { n })?)
        }
        "personnes_distance" => Reglage::PersonnesDistance(v.as_u64().filter(|n| *n <= PERSONNES_MAX)? as u32),
        "reunion_dessus" => Reglage::ReunionDessus(v.as_bool()?),
        "pilote_ecoute" => Reglage::PiloteMainsLibres(match v.as_str()? {
            "touche" => false,
            "libre" => true,
            _ => return None,
        }),
        "pilote_touche" => Reglage::PiloteTouche(crate::win::ptt::parse_key(v.as_str()?)?.0),
        "pilote_voix" => Reglage::PiloteVoix(v.as_bool()?),
        "voix_nom" => Reglage::VoixNom(crate::voix::VOIX.iter().find(|n| v.as_str() == Some(**n))?.to_string()),
        "voix_vitesse" => Reglage::VoixVitesse(v.as_f64().filter(|x| VITESSES.contains(x))?),
        "confirmations" => Reglage::Confirmations(match v.as_str()? {
            "voix" => ConfirmMode::Voix,
            "toujours" => ConfirmMode::Toujours,
            // « jamais » reste réservé à config.toml.
            _ => return None,
        }),
        "cerveau" => Reglage::Cerveau(match v.as_str()? {
            "claude" => PilotBrain::Claude,
            "freefall" => PilotBrain::Freefall,
            _ => return None,
        }),
        "connaissance" => Reglage::Connaissance(v.as_bool()?),
        "historique_actif" => Reglage::HistoriqueActif(v.as_bool()?),
        "historique_jours" => Reglage::HistoriqueJours(parmi(v, &CONSERVATIONS)?),
        "maj_active" => Reglage::Maj(v.as_bool()?),
        _ => return None,
    })
}

/// Nombre entier, s'il fait partie des choix.
fn parmi(v: &Value, choix: &[u64]) -> Option<u32> {
    v.as_u64().filter(|n| choix.contains(n)).map(|n| n as u32)
}

fn objet<T: serde::de::DeserializeOwned>(arg: Value) -> Result<T, String> {
    serde_json::from_value(arg).map_err(|_| REFUSE.to_string())
}

/// Texte court venu d'une liste que la page a reçue de nous.
fn court(s: &str, max: usize) -> Result<String, String> {
    if s.trim().is_empty() || s.len() > max || s.chars().any(char::is_control) { Err(REFUSE.into()) } else { Ok(s.into()) }
}

/// Texte libre de « Que faisiez-vous ? » : lignes et tabulations comprises.
fn commentaire(s: &str) -> Result<String, String> {
    if s.encode_utf16().count() > crate::rapport::COMMENTAIRE_MAX { Err(REFUSE.into()) } else { Ok(s.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect()) }
}

fn action(nom: &str, arg: Value) -> Result<Action, String> {
    use crate::ui::dialogs::{validate_replacement, validate_word};
    Ok(match (nom, arg) {
        ("reessayer", Value::Null) => Action::Reessayer,
        ("demarrer_reunion", Value::Null) => Action::DemarrerReunion,
        ("afficher_reunion", Value::Null) => Action::AfficherReunion,
        ("copier_historique", Value::Null) => Action::CopierHistorique,
        ("valider_raccourci", Value::Null) => Action::ValiderRaccourci,
        ("annuler_raccourci", Value::Null) => Action::AnnulerRaccourci,
        ("raccourcis_origine", Value::Null) => Action::RaccourcisOrigine,
        ("mots_tout_ignorer", Value::Null) => Action::Mots(ActionMots::ToutIgnorer),
        ("mots_retenir", Value::Bool(oui)) => Action::Mots(ActionMots::Retenir(oui)),
        ("mot_corriger", arg) => {
            let CorrectionBrute { id, bon, toujours } = objet(arg)?;
            Action::Mots(ActionMots::Corriger { id, bon: validate_word(&bon).map_err(|e| if bon.trim().is_empty() { "Écrivez le bon nom.".into() } else { e })?, toujours })
        }
        ("mot_juste", arg) => Action::Mots(ActionMots::Juste { id: objet(arg)? }),
        ("mot_ignorer", arg) => Action::Mots(ActionMots::Ignorer { id: objet(arg)? }),
        ("mot_ecouter", arg) => Action::Mots(ActionMots::Ecouter { id: objet(arg)? }),
        ("mots_ajouter", Value::String(n)) => Action::Mots(ActionMots::AjouterNom { nom: validate_word(&n)? }),
        ("reprendre_interrompue", Value::String(d)) => Action::ReprendreInterrompue(court(&d, DOSSIER_MAX)?),
        ("oublier_interrompue", Value::String(d)) => Action::OublierInterrompue(court(&d, DOSSIER_MAX)?),
        ("maj_chercher", Value::Null) => Action::Maj(ActionMaj::Chercher),
        ("maj_installer", Value::Null) => Action::Maj(ActionMaj::MettreAJour),
        ("maj_annuler", Value::Null) => Action::Maj(ActionMaj::Annuler),
        ("maj_plus_tard", Value::Null) => Action::Maj(ActionMaj::PlusTard),
        ("maj_montrer", Value::Null) => Action::Maj(ActionMaj::Montrer),
        ("maj_page", Value::Null) => Action::Maj(ActionMaj::Page),
        ("rapport_preparer", Value::Null) => Action::PreparerRapport,
        ("rapport_creer", Value::String(c)) => Action::CreerRapport(commentaire(&c)?),
        ("mots_reprendre", Value::String(d)) => Action::ReprendreMots(court(&d, DOSSIER_MAX)?),
        ("fin_terminer", Value::Null) => Action::Fin(ActionFin::Terminer),
        ("fin_lire", Value::Null) => Action::Fin(ActionFin::Lire),
        ("fin_dossier", Value::Null) => Action::Fin(ActionFin::OuvrirDossier),
        ("fin_restants", Value::Null) => Action::Fin(ActionFin::Restants),
        ("choisir_dossier_reunions", Value::Null) => Action::ChoisirDossierReunions,
        ("dossier_reunions_origine", Value::Null) => Action::DossierReunionsOrigine,
        // Mêmes règles que les dialogues, et leur phrase en cas de refus.
        ("ajouter_mot", arg) => {
            let MotBrut { mot, remplace } = objet(arg)?;
            let mot = validate_word(&mot)?;
            let regle = if remplace.trim().is_empty() { None } else { Some(validate_replacement(&remplace, &mot, &[])?) };
            Action::AjouterMot { mot, regle }
        }
        ("remplacer", arg) => {
            let RegleBrute { de, vers } = objet(arg)?;
            Action::Remplacer(validate_replacement(&de, &vers, &[])?)
        }
        ("touches", arg) => {
            let TouchesBrutes { ctrl, alt, maj, win, vk } = objet(arg)?;
            Action::Touches(Touches { ctrl, alt, maj, win, vk })
        }
        ("retirer_mot", Value::String(m)) => Action::RetirerMot(court(&m, 512)?),
        ("retirer_remplacement", Value::String(m)) => Action::RetirerRemplacement(court(&m, 512)?),
        ("copier", Value::String(c)) if !c.is_empty() && c.len() <= 32 && c.bytes().all(|b| b.is_ascii_digit()) => Action::Copier(c),
        ("saisir_raccourci", Value::String(c)) => {
            Action::SaisirRaccourci(RACCOURCIS.iter().find(|(n, _)| *n == c).ok_or(REFUSE)?.1)
        }
        ("supprimer_voix", Value::String(i)) if !i.is_empty() && i.len() <= 32 && i.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            Action::SupprimerVoix(i)
        }
        ("lire_reunion", Value::String(d)) => Action::LireReunion(court(&d, DOSSIER_MAX)?),
        ("copier_reunion", Value::String(d)) => Action::CopierReunion(court(&d, DOSSIER_MAX)?),
        ("rediger_resume", Value::String(d)) => Action::RedigerResume(court(&d, DOSSIER_MAX)?),
        ("copier_resume", Value::String(d)) => Action::CopierResume(court(&d, DOSSIER_MAX)?),
        ("ouvrir_reunion", Value::String(d)) => Action::OuvrirReunion(court(&d, DOSSIER_MAX)?),
        ("chercher_reunions", arg) => {
            let r: Recherche = objet(arg)?;
            let long = |t: &String| t.chars().count() > crate::meeting::recherche::QUESTION_MAX;
            if long(&r.question) || r.sans.len() > 8 || r.sans.iter().any(long) {
                return Err(REFUSE.into());
            }
            Action::ChercherReunions(r)
        }
        ("ouvrir", Value::String(c)) => Action::Ouvrir(match c.as_str() {
            "linux" => Cible::Linux,
            "commandes" => Cible::Commandes,
            "dossier_donnees" => Cible::DossierDonnees,
            "dossier_reunions" => Cible::DossierReunions,
            "dossier_historique" => Cible::DossierHistorique,
            "dossier_rapports" => Cible::DossierRapports,
            _ => return Err(REFUSE.into()),
        }),
        _ => return Err(REFUSE.into()),
    })
}

/// Liste envoyée à la page (`donnees`).
pub fn donnees(nom: &str, valeur: &impl serde::Serialize) -> String {
    serde_json::json!({ "type": "donnees", "nom": nom, "valeur": valeur }).to_string()
}

/// Réponse à une demande. `texte` : ce que la page affiche (« Enregistré », ou pourquoi non).
pub fn reponse(id: u64, ok: bool, texte: &str) -> String {
    serde_json::json!({ "type": "reponse", "id": id, "ok": ok, "texte": texte }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn regler(cle: &str, v: Value) -> Result<Recu, Refus> {
        Pont::default().lire(&json!({ "type": "regler", "id": 1, "cle": cle, "valeur": v }).to_string())
    }
    fn agir(nom: &str, arg: Value) -> Result<Recu, Refus> {
        Pont::default().lire(&json!({ "type": "action", "id": 1, "nom": nom, "arg": arg }).to_string())
    }
    fn voulu(r: Reglage) -> Result<Recu, Refus> {
        Ok(Recu::Demande { id: 1, quoi: Demande::Regler(r) })
    }
    fn refuse<T: std::fmt::Debug>(r: Result<T, Refus>) -> bool {
        matches!(r, Err(Refus::Reponse { id: 1, .. }))
    }

    #[test]
    fn valeurs_voulues_acceptees() {
        assert_eq!(regler("mode", json!("pilote")), voulu(Reglage::Mode(Mode::Pilote)));
        assert_eq!(regler("correction_auto", json!(true)), voulu(Reglage::CorrectionAuto(true)));
        assert_eq!(regler("apparence", json!("windows")), voulu(Reglage::Apparence(Apparence::Windows)));
        assert_eq!(regler("bouton_taille", json!(64)), voulu(Reglage::BoutonTaille(64)));
        assert_eq!(regler("transcrire", json!("gpu")), voulu(Reglage::Transcrire(Moteur::Gpu)));
        assert_eq!(regler("micro", json!("")), voulu(Reglage::Micro(None)));
        assert_eq!(regler("langue", json!("mg")), voulu(Reglage::Malgache(true)));
        assert_eq!(regler("delai_silence", json!(5)), voulu(Reglage::DelaiSilence(5)));
        assert_eq!(regler("commande_efface_tout", json!(false)), voulu(Reglage::Commande(Commande::EffaceTout, false)));
        assert_eq!(regler("mon_nom", json!("  Odalie   Renn ")), voulu(Reglage::MonNom("Odalie Renn".into())));
        assert_eq!(regler("mon_nom", json!(" ")), voulu(Reglage::MonNom("Moi".into())));
        assert_eq!(regler("pilote_ecoute", json!("libre")), voulu(Reglage::PiloteMainsLibres(true)));
        assert_eq!(regler("voix_vitesse", json!(1)), voulu(Reglage::VoixVitesse(1.0)), "1 et 1.0 sont le même nombre pour la page");
        assert_eq!(regler("voix_vitesse", json!(1.15)), voulu(Reglage::VoixVitesse(1.15)));
        assert_eq!(regler("cerveau", json!("freefall")), voulu(Reglage::Cerveau(PilotBrain::Freefall)));
        for t in crate::win::ptt::noms() {
            assert_eq!(regler("pilote_touche", json!(t)), voulu(Reglage::PiloteTouche(t.clone())));
        }
        for v in crate::voix::VOIX {
            assert_eq!(regler("voix_nom", json!(v)), voulu(Reglage::VoixNom(v.into())));
        }
    }

    #[test]
    fn inconnu_mauvais_type_et_mauvaise_valeur_refuses() {
        assert!(refuse(regler("format_disque", json!(true))));
        assert!(refuse(regler("correction_auto", json!("true"))), "texte au lieu d'un oui ou non");
        assert!(refuse(regler("correction_auto", json!(1))));
        assert!(refuse(regler("mode", json!("Dictee"))));
        assert!(refuse(regler("bouton_taille", json!(5000))));
        assert!(refuse(regler("bouton_taille", json!(48.5))));
        assert!(refuse(regler("bouton_taille", json!(-48))));
        assert!(refuse(regler("micro", json!("x".repeat(MICRO_MAX + 1)))));
        for (cle, v) in [
            ("delai_silence", json!(4)), ("mots_effaces", json!(10)), ("historique_jours", json!(45)), ("historique_jours", json!(0)),
            ("voix_vitesse", json!(9.0)), ("voix_nom", json!("F9")), ("pilote_touche", json!("Entrée")), ("confirmations", json!("jamais")),
            ("personnes_distance", json!(6)), ("personnes_distance", json!(-1)), ("mon_nom", json!("m".repeat(61))),
        ] {
            assert!(refuse(regler(cle, v.clone())), "{cle} {v}");
        }
        assert!(refuse(agir("effacer_tout", Value::Null)));
        assert!(refuse(agir("ouvrir", json!("raccourcis"))), "la page les règle elle-même");
        assert!(refuse(agir("saisir_raccourci", json!("quitter"))));
        assert!(refuse(agir("touches", json!({ "ctrl": true, "alt": true, "maj": false, "win": false, "vk": 70000 }))));
        assert!(refuse(agir("touches", json!({ "ctrl": true }))));
        assert!(refuse(agir("supprimer_voix", json!("../autre"))));
        assert!(refuse(agir("lire_reunion", json!("x".repeat(300)))));
        for a in ["rediger_resume", "copier_resume"] {
            assert!(refuse(agir(a, json!("x".repeat(300)))) && refuse(agir(a, json!(1))), "{a}");
        }
        assert!(refuse(agir("remplacer", json!({ "de": "a", "vers": "b", "force": true }))), "la page ne peut pas passer outre");
        assert!(refuse(agir("ouvrir", json!("C:\\Windows\\System32\\cmd.exe"))));
        assert!(refuse(agir("copier", json!("../../secret"))));
        assert!(refuse(agir("reessayer", json!("argument en trop"))));
        for m in ["", "null", "[]", "\"pret\"", "{}", r#"{"type":"quitter"}"#, r#"{"type":"champ","actif":"oui"}"#,
            r#"{"type":"regler","id":-1,"cle":"mode","valeur":"coupe"}"#, r#"{"type":"champ","actif":true,"de_plus":1}"#]
        {
            assert!(matches!(Pont::default().lire(m), Err(Refus::Ignore(_))), "{m}");
        }
    }

    /// Le plus long texte que la page laisse écrire passe, même tout en accents ou en caractères échappés.
    #[test]
    fn rapport_de_probleme() {
        assert_eq!(agir("rapport_preparer", Value::Null), Ok(Recu::Demande { id: 1, quoi: Demande::Agir(Action::PreparerRapport) }));
        assert_eq!(
            agir("rapport_creer", json!("Je dictais.\nPuis\u{7} plus rien.")),
            Ok(Recu::Demande { id: 1, quoi: Demande::Agir(Action::CreerRapport("Je dictais.\nPuis plus rien.".into())) })
        );
        let max = crate::rapport::COMMENTAIRE_MAX;
        for c in ["é", "\"", "\n", "語"] {
            assert!(agir("rapport_creer", json!(c.repeat(max))).is_ok(), "{c}");
        }
        assert!(refuse(agir("rapport_creer", json!("a".repeat(max + 1)))));
        assert!(refuse(agir("rapport_creer", Value::Null)));
        let html = String::from_utf8_lossy(&super::super::fichiers::fichier("app.js", super::super::Genre::Principale, false).unwrap().0).into_owned();
        assert!(html.contains(&format!("maxlength: \"{max}\"")), "la page et l'application ont la même limite");
    }

    #[test]
    fn message_trop_long_ignore() {
        let m = json!({ "type": "action", "id": 1, "nom": "ajouter_mot", "arg": { "mot": "a".repeat(MESSAGE_MAX) } }).to_string();
        assert_eq!(Pont::default().lire(&m), Err(Refus::Ignore("message trop long")));
    }

    /// Un même envoi reçu deux fois n'agit qu'une fois, même si le premier a été refusé.
    #[test]
    fn double_envoi_ignore() {
        let mut p = Pont::default();
        let m = |id: u64| json!({ "type": "action", "id": id, "nom": "demarrer_reunion" }).to_string();
        assert!(p.lire(&m(4)).is_ok());
        assert_eq!(p.lire(&m(4)), Err(Refus::Ignore("message déjà reçu")));
        assert_eq!(p.lire(&m(3)), Err(Refus::Ignore("message déjà reçu")));
        assert!(p.lire(&m(5)).is_ok());
        // Page rechargée : ses numéros repartent de 1.
        assert_eq!(p.lire(r#"{"type":"pret"}"#), Ok(Recu::Pret));
        assert!(p.lire(&m(1)).is_ok());
    }

    #[test]
    fn mots_et_remplacements_verifies() {
        let ok = |a: Action| Ok(Recu::Demande { id: 1, quoi: Demande::Agir(a) });
        let motif = |m: &str| Err(Refus::Reponse { id: 1, motif: m.into() });
        let regle = |de: &str, vers: &str| Replacement { from: de.into(), to: vers.into() };
        assert_eq!(agir("ajouter_mot", json!({ "mot": "  Kerguelen " })), ok(Action::AjouterMot { mot: "Kerguelen".into(), regle: None }));
        assert_eq!(
            agir("ajouter_mot", json!({ "mot": "Ikopa", "remplace": " i  copa " })),
            ok(Action::AjouterMot { mot: "Ikopa".into(), regle: Some(regle("i copa", "Ikopa")) })
        );
        assert_eq!(agir("ajouter_mot", json!({ "mot": "   " })), motif("Saisissez un mot ou un nom."));
        assert!(refuse(agir("ajouter_mot", json!({ "mot": "m".repeat(500) }))));
        assert!(refuse(agir("ajouter_mot", Value::Null)) && refuse(agir("ajouter_mot", json!("Kerguelen"))));
        assert_eq!(agir("remplacer", json!({ "de": "tsiori", "vers": "Tsiory" })), ok(Action::Remplacer(regle("tsiori", "Tsiory"))));
        assert_eq!(agir("remplacer", json!({ "de": "tsiori", "vers": " " })), motif("Remplissez les deux champs."));
        assert_eq!(agir("remplacer", json!({ "de": "a", "vers": "a" })), motif("Les deux formes sont identiques."));
    }

    #[test]
    fn mots_a_verifier_valides() {
        let ok = |a: ActionMots| Ok(Recu::Demande { id: 1, quoi: Demande::Agir(Action::Mots(a)) });
        assert_eq!(
            agir("mot_corriger", json!({ "id": 2, "bon": " Kervadec ", "toujours": true })),
            ok(ActionMots::Corriger { id: 2, bon: "Kervadec".into(), toujours: true })
        );
        assert_eq!(agir("mot_corriger", json!({ "id": 2, "bon": " ", "toujours": false })), Err(Refus::Reponse { id: 1, motif: "Écrivez le bon nom.".into() }));
        assert_eq!(agir("mot_juste", json!(3)), ok(ActionMots::Juste { id: 3 }));
        assert_eq!(agir("mots_retenir", json!(false)), ok(ActionMots::Retenir(false)));
        assert_eq!(agir("mots_ajouter", json!("Odalie")), ok(ActionMots::AjouterNom { nom: "Odalie".into() }));
        assert!(refuse(agir("mot_corriger", json!({ "id": 2, "bon": "a" }))) && refuse(agir("mot_ignorer", json!(-1))) && refuse(agir("mot_ecouter", json!("1"))));
        assert!(refuse(agir("mots_reprendre", json!(""))) && refuse(agir("fin_lire", json!("ailleurs"))));
    }

    #[test]
    fn recherche_validee() {
        let q = |question: &str, sans: Vec<&str>| json!({ "n": 3, "question": question, "sans": sans });
        assert_eq!(
            agir("chercher_reunions", q("le devis ?", vec!["Hier"])),
            Ok(Recu::Demande { id: 1, quoi: Demande::Agir(Action::ChercherReunions(Recherche { n: 3, question: "le devis ?".into(), sans: vec!["Hier".into()] })) })
        );
        assert!(agir("chercher_reunions", q(&"é".repeat(200), vec![])).is_ok());
        assert!(refuse(agir("chercher_reunions", q(&"é".repeat(201), vec![]))));
        assert!(refuse(agir("chercher_reunions", q("a", vec!["b"; 9]))));
        assert!(refuse(agir("chercher_reunions", json!("devis"))) && refuse(agir("chercher_reunions", json!({ "n": -1, "question": "a", "sans": [] }))));
    }

    #[test]
    fn mise_a_jour_sans_argument() {
        assert_eq!(agir("maj_installer", Value::Null), Ok(Recu::Demande { id: 1, quoi: Demande::Agir(Action::Maj(ActionMaj::MettreAJour)) }));
        assert!(refuse(agir("maj_installer", json!("https://exemple.invalid/a.exe"))) && refuse(agir("maj_page", json!("9.2.0"))));
        assert_eq!(regler("maj_active", json!(false)), voulu(Reglage::Maj(false)));
        assert!(refuse(regler("maj_active", json!("non"))));
    }

    #[test]
    fn page_montree() {
        let lu = |n: &str| Pont::default().lire(&json!({ "type": "page", "nom": n }).to_string());
        assert_eq!(lu("historique"), Ok(Recu::Vue(Vue::Historique)));
        assert_eq!(lu("a_verifier"), Ok(Recu::Vue(Vue::Mots)));
        assert_eq!(lu("n'importe quoi"), Ok(Recu::Vue(Vue::Autre)));
    }
}

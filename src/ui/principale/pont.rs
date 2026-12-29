//! Messages entre la page et l'application. La page n'est pas crue sur parole : tout ce qui n'est
//! pas exactement attendu (type, longueur, valeur, ordre) est refusé ici, avant d'atteindre l'App.
//!
//! Page → application : `{type:"pret"}`, `{type:"champ", actif}`, `{type:"regler", id, cle, valeur}`,
//! `{type:"action", id, nom, arg}`. Un réglage porte la valeur VOULUE, jamais une bascule.
//! Application → page : `{type:"etat", etat}` et `{type:"reponse", id, ok, texte}`.

use crate::types::{Apparence, DeviceId, Mode};
use serde::Deserialize;
use serde_json::Value;

/// Un message plus long n'a pas été écrit par notre page.
pub const MESSAGE_MAX: usize = 4096;
/// Identifiant de micro (chaîne de Windows, une centaine de caractères).
const MICRO_MAX: usize = 512;
/// Tailles proposées pour le bouton flottant (px à 100 %) : petit, moyen, grand.
pub const TAILLES_BOUTON: [u32; 3] = [40, 48, 64];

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
}

/// Fenêtres et dossiers ouverts à la demande de la page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cible {
    Mots,
    Remplacements,
    Historique,
    Raccourcis,
    Linux,
    Voix,
    Commandes,
    DossierDonnees,
    DossierReunions,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Réessaie la carte graphique (ou le moteur en panne).
    Reessayer,
    DemarrerReunion,
    /// Montre la réunion en cours, ou l'écran des noms s'il attend.
    AfficherReunion,
    AjouterMot(String),
    /// Copie une des dernières dictées (clé donnée par l'état).
    Copier(String),
    Ouvrir(Cible),
}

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
    /// Un champ de texte de la page a le curseur (ou ne l'a plus).
    Champ(bool),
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
    Regler { id: u64, cle: String, valeur: Value },
    Action {
        id: u64,
        nom: String,
        #[serde(default)]
        arg: Option<String>,
    },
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
            Brut::Regler { id, cle, valeur } => {
                self.nouveau(id)?;
                let quoi = reglage(&cle, &valeur).map(Demande::Regler).ok_or_else(|| Refus::Reponse { id, motif: REFUSE.into() })?;
                Ok(Recu::Demande { id, quoi })
            }
            Brut::Action { id, nom, arg } => {
                self.nouveau(id)?;
                let quoi = action(&nom, arg.as_deref()).map(Demande::Agir).map_err(|motif| Refus::Reponse { id, motif })?;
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
        _ => return None,
    })
}

fn action(nom: &str, arg: Option<&str>) -> Result<Action, String> {
    Ok(match (nom, arg) {
        ("reessayer", None) => Action::Reessayer,
        ("demarrer_reunion", None) => Action::DemarrerReunion,
        ("afficher_reunion", None) => Action::AfficherReunion,
        // Mêmes règles que le dialogue « Ajouter un mot », et sa phrase en cas de refus.
        ("ajouter_mot", Some(m)) => Action::AjouterMot(crate::ui::dialogs::validate_word(m)?),
        ("copier", Some(c)) if !c.is_empty() && c.len() <= 32 && c.bytes().all(|b| b.is_ascii_digit()) => Action::Copier(c.into()),
        ("ouvrir", Some(c)) => Action::Ouvrir(match c {
            "mots" => Cible::Mots,
            "remplacements" => Cible::Remplacements,
            "historique" => Cible::Historique,
            "raccourcis" => Cible::Raccourcis,
            "linux" => Cible::Linux,
            "voix" => Cible::Voix,
            "commandes" => Cible::Commandes,
            "dossier_donnees" => Cible::DossierDonnees,
            "dossier_reunions" => Cible::DossierReunions,
            _ => return Err(REFUSE.into()),
        }),
        _ => return Err(REFUSE.into()),
    })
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
        assert!(refuse(agir("effacer_tout", Value::Null)));
        assert!(refuse(agir("ouvrir", json!("C:\\Windows\\System32\\cmd.exe"))));
        assert!(refuse(agir("copier", json!("../../secret"))));
        assert!(refuse(agir("reessayer", json!("argument en trop"))));
        for m in ["", "null", "[]", "\"pret\"", "{}", r#"{"type":"quitter"}"#, r#"{"type":"champ","actif":"oui"}"#,
            r#"{"type":"regler","id":-1,"cle":"mode","valeur":"coupe"}"#, r#"{"type":"champ","actif":true,"de_plus":1}"#]
        {
            assert!(matches!(Pont::default().lire(m), Err(Refus::Ignore(_))), "{m}");
        }
    }

    #[test]
    fn message_trop_long_ignore() {
        let m = json!({ "type": "action", "id": 1, "nom": "ajouter_mot", "arg": "a".repeat(MESSAGE_MAX) }).to_string();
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
    fn mot_a_ajouter_verifie() {
        assert_eq!(agir("ajouter_mot", json!("  Kerguelen ")), Ok(Recu::Demande { id: 1, quoi: Demande::Agir(Action::AjouterMot("Kerguelen".into())) }));
        assert_eq!(agir("ajouter_mot", json!("   ")), Err(Refus::Reponse { id: 1, motif: "Saisissez un mot ou un nom.".into() }));
        assert!(refuse(agir("ajouter_mot", json!("m".repeat(500)))));
        assert!(refuse(agir("ajouter_mot", Value::Null)));
    }
}

//! Formulaires du mode réunion, sous Linux et macOS : « Qui parlait ? » dans sa fenêtre, le titre dans celle
//! de la réunion, les voix mémorisées dans la grande fenêtre.
//!
//! Tout ce qui est tapé est gardé ici, pas dans la page : un navigateur qui s'arrête ne fait rien perdre,
//! et « Nommer les intervenants » rouvre l'écran avec les noms déjà saisis.

pub use super::commun::{FormResult, NamingData, NamingResult, NamingSpeaker, VoiceprintRow};
use super::commun::REGROUP_CHOICES;
use super::principale::aller_a;
use super::principale::navigateur::{Contenu, Hote, Message, Options, Page, lire, place_centree};
use super::{meeting_window, msgloop};
use crate::types::{AppEvent, EventSink, ToastKind};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use tao::event::WindowEvent;
use tracing::error;

/// Même taille que la suite, qui s'ouvre à la même place.
const TAILLE: (i32, i32) = (760, 700);
const MINIMUM: (i32, i32) = (600, 480);
/// Longueur d'un nom ou d'un titre, comme sous Windows.
const TEXTE_MAX: usize = 120;

struct Saisie {
    d: NamingData,
    titre: String,
    /// Nom et accord de chaque personne, dans l'ordre de `d.speakers`.
    personnes: Vec<(String, bool)>,
    /// Change à chaque nouveau regroupement : la page repart de ces valeurs.
    serie: u64,
}

struct Noms {
    sink: EventSink,
    saisie: RefCell<Saisie>,
    hote: RefCell<Option<Rc<Hote>>>,
    dernier: Cell<u64>,
}

thread_local! {
    static NOMS: RefCell<Option<Rc<Noms>>> = const { RefCell::new(None) };
}

impl Saisie {
    fn neuve(d: &NamingData, serie: u64) -> Self {
        // La case de l'accord n'est jamais cochée d'avance.
        let personnes = d.speakers.iter().map(|s| (s.name.clone(), false)).collect();
        Self { d: d.clone(), titre: d.title.clone(), personnes, serie }
    }

    fn message(&self) -> String {
        let choix: Vec<usize> = if self.d.can_regroup && !self.d.speakers.is_empty() { std::iter::once(0).chain(REGROUP_CHOICES).collect() } else { Vec::new() };
        let personnes: Vec<Value> = self
            .d
            .speakers
            .iter()
            .zip(&self.personnes)
            .map(|(s, (nom, accord))| {
                json!({
                    "id": s.id, "label": s.label, "couleur": (s.color_index.max(1) - 1) % 8 + 1, "nom": nom, "accord": accord,
                    "reconnue": s.matched.is_some(), "ecoutable": s.can_listen, "empreinte": s.has_embedding,
                    "temps": duree(s.speech_seconds), "extrait": s.excerpt,
                })
            })
            .collect();
        json!({
            "type": "noms", "serie": self.serie, "titre": self.titre, "resume": self.d.summary, "choix": choix,
            "distance": self.d.remote.unwrap_or(0), "personnes": personnes,
        })
        .to_string()
    }

    /// Note un champ. Faux : champ ou valeur inattendus.
    fn noter(&mut self, champ: &str, valeur: &Value) -> bool {
        let texte = || valeur.as_str().filter(|t| t.chars().count() <= TEXTE_MAX).map(str::to_string);
        let rang = |id: &str| self.d.speakers.iter().position(|s| s.id == id);
        match champ.split_once(':') {
            None if champ == "titre" => texte().map(|t| self.titre = t).is_some(),
            Some(("nom", id)) => rang(id).zip(texte()).map(|(i, t)| self.personnes[i].0 = t).is_some(),
            Some(("accord", id)) => rang(id).filter(|i| self.d.speakers[*i].has_embedding).zip(valeur.as_bool()).map(|(i, v)| self.personnes[i].1 = v).is_some(),
            _ => false,
        }
    }

    fn resultat(&self, suite: Option<(i32, i32, i32, i32)>) -> NamingResult {
        NamingResult {
            title: self.titre.trim().to_string(),
            entries: self.d.speakers.iter().zip(&self.personnes).map(|(s, (nom, accord))| (s.id.clone(), nom.trim().to_string(), *accord)).collect(),
            suite,
        }
    }
}

/// « 9 min », « 45 s ».
fn duree(secondes: f64) -> String {
    let s = secondes.max(0.0).round() as u64;
    if s >= 60 { format!("{} min", (s + 30) / 60) } else { format!("{s} s") }
}

impl Noms {
    /// Ouvre la fenêtre si elle ne l'est pas. Faux : elle n'a pas pu s'ouvrir.
    fn ouvrir(self: &Rc<Self>, devant: bool) -> bool {
        if let Some(h) = &*self.hote.borrow() {
            h.montrer(devant);
            return true;
        }
        let page: Rc<dyn Page> = self.clone();
        let o = Options {
            contenu: Contenu::Noms,
            titre: "Fin de réunion",
            place: place_centree(None, TAILLE, MINIMUM),
            minimum: MINIMUM,
            devant,
            clavier: true,
            au_dessus: false,
        };
        match Hote::ouvrir(&o, Rc::downgrade(&page)) {
            Ok(h) => {
                h.montrer(devant);
                *self.hote.borrow_mut() = Some(h);
                true
            }
            Err(e) => {
                error!("écran des noms : {e:#}");
                self.dire_ferme();
                false
            }
        }
    }

    fn dire_ferme(&self) {
        let text = "La fenêtre des noms n'a pas pu s'afficher. Le texte est déjà enregistré. Pour réessayer : « Nommer les intervenants ».";
        self.sink.send(AppEvent::Notify { text: text.into(), kind: ToastKind::Error });
    }

    fn envoyer(&self) {
        if let Some(h) = &*self.hote.borrow() {
            h.poster(&self.saisie.borrow().message());
        }
    }

    /// Envoie ce qui est saisi, puis ferme. `bouton` : la suite s'ouvre à la même place.
    fn finir(&self, bouton: bool) {
        // Un second clic, déjà en route, ne trouve plus rien.
        let Some(moi) = NOMS.with(|n| n.borrow_mut().take()) else { return };
        let suite = self.hote.borrow().as_ref().filter(|_| bouton).map(|h| h.place());
        self.sink.send(AppEvent::Form(FormResult::Named(self.saisie.borrow().resultat(suite))));
        // Pas ici : c'est peut-être la page elle-même qui appelle.
        msgloop::plus_tard(move || drop(moi));
    }

    fn action(&self, nom: &str, arg: &Value) -> bool {
        match nom {
            "valider" => self.finir(true),
            "fermer" => self.finir(false),
            "ecouter" => {
                let s = self.saisie.borrow();
                let Some(p) = s.d.speakers.iter().find(|p| p.can_listen && Some(p.id.as_str()) == arg.as_str()) else { return false };
                self.sink.send(AppEvent::Form(FormResult::Listen(p.id.clone())));
            }
            "distance" => {
                let s = self.saisie.borrow();
                let Some(n) = arg.as_u64().map(|n| n as usize).filter(|n| s.d.can_regroup && (*n == 0 || REGROUP_CHOICES.contains(n))) else { return false };
                let remote = (n > 0).then_some(n);
                if remote != s.d.remote {
                    self.sink.send(AppEvent::Form(FormResult::Regroup { remote, title: s.titre.trim().to_string() }));
                }
            }
            _ => return false,
        }
        true
    }
}

impl Page for Noms {
    fn message(&self, json: &str) {
        let compris = match lire(json, &self.dernier) {
            Some(Message::Pret {}) => {
                if let Some(h) = &*self.hote.borrow() {
                    h.marquer_prete();
                }
                self.envoyer();
                true
            }
            Some(Message::Champ { actif }) => {
                if let Some(h) = &*self.hote.borrow() {
                    h.champ(actif);
                }
                true
            }
            Some(Message::Saisie { champ, valeur }) => self.saisie.borrow_mut().noter(&champ, &valeur),
            Some(Message::Action { nom, arg, .. }) => self.action(&nom, &arg),
            None => true,
        };
        if !compris {
            tracing::warn!("écran des noms : message refusé");
        }
    }

    fn fenetre(&self, e: &WindowEvent) {
        if matches!(e, WindowEvent::CloseRequested) {
            // Fermer, c'est garder ce qui est saisi, comme sous Windows.
            self.finir(false);
        }
    }

    fn panne(&self, pourquoi: &str) {
        error!("écran des noms : {pourquoi}");
        self.dire_ferme();
        // La saisie reste ici : « Nommer les intervenants » rouvre l'écran avec elle.
        let vieux = self.hote.borrow_mut().take();
        msgloop::plus_tard(move || drop(vieux));
    }
}

/// Montre l'écran des noms, avec ce qui y est déjà saisi. Faux : il n'y en a pas.
pub fn montrer_nommage() -> bool {
    match NOMS.with(|n| n.borrow().clone()) {
        Some(n) => {
            n.ouvrir(true);
            true
        }
        None => false,
    }
}

/// Ouvre l'écran sans prendre le clavier, ou le garde s'il est là (nouveau regroupement).
pub fn open_naming(d: &NamingData, sink: EventSink) {
    let deja = NOMS.with(|n| n.borrow().clone());
    let n = match deja {
        Some(n) => {
            let serie = n.saisie.borrow().serie + 1;
            *n.saisie.borrow_mut() = Saisie::neuve(d, serie);
            n
        }
        None => {
            let n = Rc::new(Noms { sink, saisie: RefCell::new(Saisie::neuve(d, 1)), hote: RefCell::new(None), dernier: Cell::new(0) });
            NOMS.with(|x| *x.borrow_mut() = Some(n.clone()));
            n
        }
    };
    if n.hote.borrow().is_some() {
        return n.envoyer();
    }
    n.ouvrir(false);
}

/// Nouveau titre de la réunion en cours, demandé dans sa fenêtre.
pub fn open_title(current: &str, _sink: EventSink) {
    if !meeting_window::demander_titre(current) {
        tracing::warn!("titre : la fenêtre de la réunion n'est pas ouverte");
    }
}

pub fn open_voiceprints(_rows: &[VoiceprintRow], _folder: &str, sink: EventSink) {
    aller_a("reunions", "Voix mémorisées", None, Some(&sink));
}

pub fn close_all() {
    drop(NOMS.with(|n| n.borrow_mut().take()));
}

#[cfg(test)]
pub(super) fn essai() -> Option<Rc<Hote>> {
    NOMS.with(|n| n.borrow().as_ref().and_then(|n| n.hote.borrow().clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn personne(i: usize, nom: &str, empreinte: bool) -> NamingSpeaker {
        NamingSpeaker {
            id: format!("s{i}"),
            label: format!("Intervenant {i}"),
            color_index: i,
            name: nom.into(),
            matched: (!nom.is_empty()).then(|| (nom.into(), 0.8)),
            best_score: None,
            has_embedding: empreinte,
            excerpt: "Bonjour.".into(),
            can_listen: true,
            speech_seconds: 540.0,
        }
    }

    fn donnees() -> NamingData {
        NamingData { title: "Réunion".into(), summary: "1 min".into(), speakers: vec![personne(1, "Marc", true), personne(2, "", false)], remote: None, can_regroup: true }
    }

    #[test]
    fn saisie_gardee_et_rendue() {
        let mut s = Saisie::neuve(&donnees(), 1);
        assert_eq!(s.resultat(None).entries, [("s1".into(), "Marc".into(), false), ("s2".into(), "".into(), false)], "accord jamais coché d'avance");
        assert!(s.noter("titre", &json!(" Point budget ")) && s.noter("nom:s2", &json!("Léa")) && s.noter("accord:s1", &json!(true)));
        // Sans empreinte, pas de mémorisation ; champs et valeurs étrangers refusés.
        for (c, v) in [("accord:s2", json!(true)), ("nom:s9", json!("x")), ("nom:s1", json!(3)), ("titre", json!("x".repeat(121))), ("autre", json!("x"))] {
            assert!(!s.noter(c, &v), "{c}");
        }
        let r = s.resultat(Some((1, 2, 3, 4)));
        assert_eq!((r.title.as_str(), r.suite), ("Point budget", Some((1, 2, 3, 4))));
        assert_eq!(r.entries, [("s1".into(), "Marc".into(), true), ("s2".into(), "Léa".into(), false)]);
        // Une page relancée retrouve ce qui était tapé.
        let m: Value = serde_json::from_str(&s.message()).unwrap();
        assert_eq!((m["personnes"][1]["nom"].as_str(), m["personnes"][0]["accord"].as_bool()), (Some("Léa"), Some(true)));
        assert_eq!((m["choix"].as_array().unwrap().len(), m["personnes"][0]["temps"].as_str()), (5, Some("9 min")));
    }

    #[test]
    fn personne_entendue_pas_de_regroupement() {
        let mut d = donnees();
        d.speakers.clear();
        let m: Value = serde_json::from_str(&Saisie::neuve(&d, 1).message()).unwrap();
        assert!(m["choix"].as_array().unwrap().is_empty() && m["personnes"].as_array().unwrap().is_empty());
    }
}

//! Fenêtre latérale de la réunion en direct, sous Linux et macOS. Elle ne prend pas le clavier, sauf pour
//! renommer la réunion.
//!
//! La réunion ne dépend pas d'elle : ses lignes sont gardées ici, pas dans la page. Fermée pendant la
//! réunion, elle se réduit ; arrêtée ou refusée par le système, elle se rouvre avec tout son texte par
//! « Afficher la réunion ».

pub use super::commun::{LiveSpeaker, MeetingUiAction, Phase};
use super::commun::FormResult;
use super::msgloop;
use super::principale::Place;
use super::principale::navigateur::{Contenu, Hote, Message, Options, Page, lire, place_a_droite};
use crate::types::{AppEvent, EventSink, ToastKind};
use anyhow::Result;
use chrono::{DateTime, Local};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};
use tao::event::WindowEvent;
use tracing::error;

const LARGEUR: i32 = 400;
const MINIMUM: (i32, i32) = (300, 260);
/// Deux phrases du même intervenant à moins de 20 s : même paragraphe.
const MEME_TOUR_S: i64 = 20;
/// La place est retenue quand la fenêtre ne bouge plus.
const POSEE: Duration = Duration::from_millis(600);
const DISTANCE_MAX: u64 = 5;
const TITRE_MAX: usize = 120;

#[derive(Debug, Clone, PartialEq)]
enum Ligne {
    /// `a` : début du paragraphe (affiché) ; `fin` : dernière phrase ajoutée.
    Phrase { a: DateTime<Local>, fin: DateTime<Local>, qui: LiveSpeaker, texte: String },
    Pause { de: String, a: Option<String> },
    Avis(String),
}

impl Ligne {
    fn json(&self) -> Value {
        match self {
            Ligne::Phrase { a, qui, texte, .. } => {
                let couleur = if qui.index == 0 { 0 } else { (qui.index - 1) % 8 + 1 };
                json!({ "genre": "phrase", "heure": a.format("%H:%M").to_string(), "qui": qui.label, "couleur": couleur, "texte": texte })
            }
            Ligne::Pause { de, a: Some(a) } => json!({ "genre": "pause", "texte": format!("En pause de {de} à {a}") }),
            Ligne::Pause { de, a: None } => json!({ "genre": "pause", "texte": format!("En pause depuis {de}") }),
            Ligne::Avis(t) => json!({ "genre": "avis", "texte": t }),
        }
    }
}

/// Ajoute une phrase et rend le numéro de sa ligne.
fn ajouter(lignes: &mut Vec<Ligne>, at: DateTime<Local>, qui: LiveSpeaker, texte: &str) -> usize {
    if let Some(Ligne::Phrase { fin, qui: q, texte: t, .. }) = lignes.last_mut()
        && *q == qui
        && (at - *fin).num_seconds() < MEME_TOUR_S
    {
        t.push(' ');
        t.push_str(texte);
        *fin = at;
    } else {
        lignes.push(Ligne::Phrase { a: at, fin: at, qui, texte: texte.to_string() });
    }
    lignes.len() - 1
}

/// Durée de la réunion, pauses déduites.
struct Chrono {
    debut: Instant,
    pauses: Duration,
    arret: Option<Instant>,
}

impl Chrono {
    fn suivre(&mut self, avant: &Phase, apres: &Phase, ici: Instant) {
        match (avant, apres) {
            (Phase::Paused, Phase::Recording) => {
                if let Some(t) = self.arret.take() {
                    self.pauses += ici - t;
                }
            }
            (_, Phase::Recording) => {}
            // Pause ou fin : le chronomètre s'arrête.
            _ => self.arret = self.arret.or(Some(ici)),
        }
    }

    fn duree(&self, ici: Instant) -> Duration {
        self.arret.unwrap_or(ici).saturating_duration_since(self.debut).saturating_sub(self.pauses)
    }
}

struct Etat {
    titre: String,
    phase: Phase,
    epingle: bool,
    distance: Option<usize>,
    chrono: Chrono,
    lignes: Vec<Ligne>,
    /// Titre en cours de saisie dans le dialogue « Renommer », s'il est ouvert.
    renomme: Option<String>,
}

impl Etat {
    /// Fermée, la fenêtre se réduit : la réunion n'est pas finie.
    fn retenue(&self) -> bool {
        !matches!(self.phase, Phase::Done(_) | Phase::Failed(_))
    }

    fn en_tete(&self) -> String {
        let (phase, bande) = match &self.phase {
            Phase::Recording => ("enregistrement", String::new()),
            Phase::Paused => ("pause", String::new()),
            Phase::Finalizing(t) => ("preparation", format!("Préparation du compte rendu : {t}")),
            Phase::Naming => ("noms", "Le texte est prêt. Donnez un nom à chaque personne dans la fenêtre « Fin de réunion ».".into()),
            Phase::Done(d) => ("fini", format!("Compte rendu enregistré dans {}", d.display())),
            Phase::Failed(e) => ("echec", format!("Le compte rendu n'a pas pu être fait : {e}")),
        };
        let titre = if self.titre.trim().is_empty() { "Réunion" } else { self.titre.trim() };
        json!({
            "type": "reunion", "titre": titre, "phase": phase, "bande": bande, "epingle": self.epingle, "distance": self.distance.unwrap_or(0),
            "ms": self.chrono.duree(Instant::now()).as_millis() as u64, "tourne": self.chrono.arret.is_none(), "renomme": self.renomme,
        })
        .to_string()
    }
}

struct Interne {
    sink: EventSink,
    etat: RefCell<Etat>,
    hote: RefCell<Option<Rc<Hote>>>,
    dernier: Cell<u64>,
    /// Dernière place connue, envoyée à l'App.
    place: Cell<Place>,
    /// Numéro du dernier déplacement : seul le dernier est retenu.
    mouvement: Cell<u64>,
    moi: Weak<Interne>,
}

thread_local! {
    static OUVERTE: RefCell<Weak<Interne>> = const { RefCell::new(Weak::new()) };
}

pub struct MeetingWindow(Rc<Interne>);

impl MeetingWindow {
    /// Crée et affiche la fenêtre SANS l'activer. Si elle ne peut pas s'ouvrir, la réunion continue et
    /// [`MeetingWindow::show`] réessaie.
    pub fn create(title: &str, place: Option<Place>, pinned: bool, sink: EventSink) -> Result<Self> {
        let i = Rc::new_cyclic(|moi| Interne {
            sink,
            etat: RefCell::new(Etat {
                titre: title.to_string(),
                phase: Phase::Recording,
                epingle: pinned,
                distance: None,
                chrono: Chrono { debut: Instant::now(), pauses: Duration::ZERO, arret: None },
                lignes: Vec::new(),
                renomme: None,
            }),
            hote: RefCell::new(None),
            dernier: Cell::new(0),
            place: Cell::new(place_a_droite(place, LARGEUR, MINIMUM)),
            mouvement: Cell::new(0),
            moi: moi.clone(),
        });
        i.ouvrir();
        OUVERTE.with(|o| *o.borrow_mut() = Rc::downgrade(&i));
        Ok(Self(i))
    }

    /// Change l'en-tête, et le montre.
    fn avec(&self, f: impl FnOnce(&mut Etat)) {
        f(&mut self.0.etat.borrow_mut());
        self.0.en_tete();
    }

    pub fn set_title(&self, t: &str) {
        self.avec(|e| e.titre = t.to_string());
    }

    pub fn set_phase(&self, p: Phase) {
        let finie = !matches!(p, Phase::Recording | Phase::Paused);
        self.avec(|e| {
            e.chrono.suivre(&e.phase, &p, Instant::now());
            e.phase = p;
        });
        if finie {
            self.0.fin_du_titre();
        }
    }

    pub fn set_remote(&self, n: Option<usize>) {
        self.avec(|e| e.distance = n);
    }

    pub fn set_pinned(&self, on: bool) {
        self.avec(|e| e.epingle = on);
        if let Some(h) = &*self.0.hote.borrow() {
            h.au_dessus(on);
        }
    }

    pub fn push_entry(&self, at: DateTime<Local>, speaker: LiveSpeaker, text: &str) {
        let i = ajouter(&mut self.0.etat.borrow_mut().lignes, at, speaker, text);
        self.0.ligne(i);
    }

    /// Intervenant renommé (voix reconnue en cours de route) : met à jour les lignes affichées.
    pub fn relabel(&self, index: usize, label: &str) {
        for l in &mut self.0.etat.borrow_mut().lignes {
            if let Ligne::Phrase { qui, .. } = l
                && qui.index == index
            {
                qui.label = label.to_string();
            }
        }
        self.0.lignes();
    }

    pub fn push_pause_start(&self, from: &str) {
        self.0.nouvelle(Ligne::Pause { de: from.into(), a: None });
    }

    pub fn push_pause_end(&self, to: &str) {
        let i = {
            let mut e = self.0.etat.borrow_mut();
            let Some(i) = e.lignes.iter().rposition(|l| matches!(l, Ligne::Pause { a: None, .. })) else { return };
            if let Ligne::Pause { a, .. } = &mut e.lignes[i] {
                *a = Some(to.into());
            }
            i
        };
        self.0.ligne(i);
    }

    pub fn push_notice(&self, text: &str) {
        self.0.nouvelle(Ligne::Avis(text.into()));
    }

    /// Place à retenir.
    pub fn placement(&self) -> Place {
        self.0.hote.borrow().as_ref().map_or(self.0.place.get(), |h| h.place())
    }

    /// Ramène la fenêtre (réduite, cachée derrière une autre, ou arrêtée) sans l'activer.
    pub fn show(&self) {
        if let Some(h) = &*self.0.hote.borrow() {
            return h.montrer(false);
        }
        self.0.ouvrir();
    }
}

impl Interne {
    fn ouvrir(&self) {
        let Some(moi) = self.moi.upgrade() else { return };
        let epingle = self.etat.borrow().epingle;
        let page: Rc<dyn Page> = moi;
        let o = Options {
            contenu: Contenu::Reunion,
            titre: "Réunion",
            place: place_a_droite(Some(self.place.get()), LARGEUR, MINIMUM),
            minimum: MINIMUM,
            devant: false,
            clavier: false,
            au_dessus: epingle,
        };
        match Hote::ouvrir(&o, Rc::downgrade(&page)) {
            Ok(h) => {
                h.montrer(false);
                // Le dialogue du titre était ouvert quand la page s'est arrêtée : il revient, prêt à écrire.
                if self.etat.borrow().renomme.is_some() {
                    h.clavier(true);
                }
                *self.hote.borrow_mut() = Some(h);
            }
            Err(e) => {
                error!("fenêtre de la réunion : {e:#}");
                self.dire_ferme();
            }
        }
    }

    fn dire_ferme(&self) {
        let text = "La fenêtre de la réunion n'a pas pu s'afficher. La réunion continue. Pour la revoir : « Afficher la réunion ».";
        self.sink.send(AppEvent::Notify { text: text.into(), kind: ToastKind::Warning });
    }

    fn poster(&self, m: &str) {
        if let Some(h) = &*self.hote.borrow() {
            h.poster(m);
        }
    }

    fn en_tete(&self) {
        let m = self.etat.borrow().en_tete();
        self.poster(&m);
    }

    fn lignes(&self) {
        let l: Vec<Value> = self.etat.borrow().lignes.iter().map(Ligne::json).collect();
        self.poster(&json!({ "type": "lignes", "lignes": l }).to_string());
    }

    fn ligne(&self, i: usize) {
        let l = self.etat.borrow().lignes[i].json();
        self.poster(&json!({ "type": "ligne", "i": i, "ligne": l }).to_string());
    }

    fn nouvelle(&self, l: Ligne) {
        let i = {
            let mut e = self.etat.borrow_mut();
            e.lignes.push(l);
            e.lignes.len() - 1
        };
        self.ligne(i);
    }

    fn agir(&self, a: MeetingUiAction) {
        self.sink.send(AppEvent::MeetingUi(a));
    }

    /// Ferme le dialogue du titre et rend le clavier aux autres applications.
    fn fin_du_titre(&self) {
        if self.etat.borrow_mut().renomme.take().is_none() {
            return;
        }
        self.en_tete();
        if let Some(h) = &*self.hote.borrow() {
            h.champ(false);
            h.clavier(false);
        }
    }

    /// Croix de la fenêtre, ou « Fermer ».
    fn fermer(&self) {
        if self.etat.borrow().retenue() {
            if let Some(h) = &*self.hote.borrow() {
                h.reduire();
            }
        } else {
            self.agir(MeetingUiAction::Closed);
        }
    }

    fn action(&self, nom: &str, arg: &Value) -> bool {
        self.agir(match nom {
            "pause" => MeetingUiAction::Pause,
            "reprendre" => MeetingUiAction::Resume,
            "arreter" => MeetingUiAction::Stop,
            "renommer" => MeetingUiAction::EditTitle,
            "epingler" => MeetingUiAction::TogglePin,
            "ouvrir" => MeetingUiAction::OpenFolder,
            "distance" => match arg.as_u64() {
                Some(n) if n <= DISTANCE_MAX => MeetingUiAction::Remote((n > 0).then_some(n as usize)),
                _ => return false,
            },
            "fermer" => {
                self.fermer();
                return true;
            }
            "annuler_titre" => {
                self.fin_du_titre();
                return true;
            }
            "titre" => match arg.as_str().filter(|t| t.chars().count() <= TITRE_MAX) {
                Some(t) if self.etat.borrow().renomme.is_some() => {
                    self.sink.send(AppEvent::Form(FormResult::Title(t.trim().to_string())));
                    self.fin_du_titre();
                    return true;
                }
                _ => return false,
            },
            _ => return false,
        });
        true
    }

    /// La fenêtre bouge : sa place est envoyée quand elle s'arrête.
    fn bouge(&self) {
        let n = self.mouvement.get() + 1;
        self.mouvement.set(n);
        let moi = self.moi.clone();
        msgloop::dans(POSEE, move || {
            let Some(i) = moi.upgrade().filter(|i| i.mouvement.get() == n) else { return };
            let Some(p) = i.hote.borrow().as_ref().map(|h| h.place()) else { return };
            if i.place.replace(p) != p {
                i.agir(MeetingUiAction::Placed(p.0, p.1, p.2, p.3));
            }
        });
    }
}

impl Page for Interne {
    fn message(&self, json: &str) {
        let compris = match lire(json, &self.dernier) {
            Some(Message::Pret {}) => {
                if let Some(h) = &*self.hote.borrow() {
                    h.marquer_prete();
                }
                self.en_tete();
                self.lignes();
                true
            }
            Some(Message::Champ { actif }) => {
                if let Some(h) = &*self.hote.borrow() {
                    h.champ(actif);
                }
                true
            }
            Some(Message::Action { nom, arg, .. }) => self.action(&nom, &arg),
            // Gardé ici : une page relancée retrouve le titre commencé.
            Some(Message::Saisie { champ, valeur }) => {
                let mut e = self.etat.borrow_mut();
                match (e.renomme.as_mut(), valeur.as_str().filter(|t| champ == "titre" && t.chars().count() <= TITRE_MAX)) {
                    (Some(r), Some(t)) => {
                        *r = t.to_string();
                        true
                    }
                    // Dernière frappe, arrivée après « Enregistrer ».
                    (None, Some(_)) => true,
                    _ => false,
                }
            }
            None => true,
        };
        if !compris {
            tracing::warn!("fenêtre de la réunion : message refusé");
        }
    }

    fn fenetre(&self, e: &WindowEvent) {
        match e {
            WindowEvent::CloseRequested => self.fermer(),
            WindowEvent::Moved(_) | WindowEvent::Resized(_) => self.bouge(),
            _ => {}
        }
    }

    fn panne(&self, pourquoi: &str) {
        error!("fenêtre de la réunion : {pourquoi}");
        if let Some(h) = &*self.hote.borrow() {
            self.place.set(h.place());
        }
        let vieux = self.hote.borrow_mut().take();
        msgloop::plus_tard(move || drop(vieux));
        if self.etat.borrow().retenue() {
            self.dire_ferme();
        } else {
            self.agir(MeetingUiAction::Closed);
        }
    }
}

/// Demande un nouveau titre dans la fenêtre de la réunion. Faux : elle n'est pas ouverte.
pub(super) fn demander_titre(actuel: &str) -> bool {
    let Some(i) = OUVERTE.with(|o| o.borrow().upgrade()) else { return false };
    if i.hote.borrow().is_none() {
        return false;
    }
    i.etat.borrow_mut().renomme = Some(actuel.to_string());
    if let Some(h) = &*i.hote.borrow() {
        h.clavier(true);
    }
    i.en_tete();
    true
}

#[cfg(test)]
impl MeetingWindow {
    pub(super) fn essai(&self) -> Option<Rc<Hote>> {
        self.0.hote.borrow().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(h: u32, m: u32, s: u32) -> DateTime<Local> {
        Local::now().date_naive().and_hms_opt(h, m, s).unwrap().and_local_timezone(Local).unwrap()
    }

    fn qui(index: usize, label: &str) -> LiveSpeaker {
        LiveSpeaker { index, label: label.into() }
    }

    #[test]
    fn phrases_du_meme_tour_reunies() {
        let mut l = Vec::new();
        assert_eq!(ajouter(&mut l, a(10, 0, 0), qui(0, "Moi"), "Bonjour."), 0);
        assert_eq!(ajouter(&mut l, a(10, 0, 19), qui(0, "Moi"), "On commence."), 0);
        assert_eq!(ajouter(&mut l, a(10, 0, 39), qui(0, "Moi"), "Plus tard."), 1, "20 s après");
        assert_eq!(ajouter(&mut l, a(10, 0, 40), qui(1, "Intervenant 1"), "Oui."), 2);
        assert_eq!((l[0].json()["texte"].as_str(), l[0].json()["heure"].as_str()), (Some("Bonjour. On commence."), Some("10:00")));
        assert_eq!(ajouter(&mut l, a(10, 0, 41), qui(9, "Intervenant 9"), "Non."), 3);
        assert_eq!((l[0].json()["couleur"].as_u64(), l[2].json()["couleur"].as_u64(), l[3].json()["couleur"].as_u64()), (Some(0), Some(1), Some(1)));
    }

    #[test]
    fn chronometre_sans_les_pauses() {
        let t = Instant::now();
        let s = Duration::from_secs;
        let mut c = Chrono { debut: t, pauses: Duration::ZERO, arret: None };
        c.suivre(&Phase::Recording, &Phase::Paused, t + s(10));
        assert_eq!(c.duree(t + s(60)), s(10));
        c.suivre(&Phase::Paused, &Phase::Recording, t + s(70));
        assert_eq!(c.duree(t + s(75)), s(15));
        c.suivre(&Phase::Recording, &Phase::Finalizing("x".into()), t + s(80));
        c.suivre(&Phase::Finalizing("x".into()), &Phase::Naming, t + s(90));
        assert_eq!(c.duree(t + s(500)), s(20));
        // Arrêtée pendant une pause : elle ne compte pas.
        let mut c = Chrono { debut: t, pauses: Duration::ZERO, arret: None };
        c.suivre(&Phase::Recording, &Phase::Paused, t + s(10));
        c.suivre(&Phase::Paused, &Phase::Naming, t + s(50));
        assert_eq!(c.duree(t + s(60)), s(10));
    }

    /// Couleurs de la page : celles des autres systèmes.
    #[test]
    fn memes_couleurs_que_les_autres_fenetres() {
        let css = include_str!("../../../assets/interface/autres.css");
        for (i, (clair, sombre)) in crate::ui::theme::SPEAKERS.iter().enumerate() {
            for (prefixe, c) in [("", clair), ("[data-theme=sombre] ", sombre)] {
                let regle = format!("{prefixe}.q{}{{color:#{:02x}{:02x}{:02x}}}", i + 1, c.0, c.1, c.2);
                assert!(css.contains(&regle), "{regle}");
            }
        }
    }
}

//! La grande fenêtre et celle de fin de réunion, sous Linux et macOS : la même page que sous Windows, dans
//! [`Hote`]. Elles ne font qu'envoyer des [`Evenement`] ; l'App répond par l'état.

use super::cadre::Place;
use super::etat::{self, Etat};
use super::navigateur::{Contenu, Hote, Options, Page, place_centree, suivre_le_theme};
use super::pont::{self, Pont, Recu, Refus};
use super::{Evenement, Genre};
use crate::types::{AppEvent, EventSink, MenuAction};
use anyhow::Result;
use std::cell::{Cell, OnceCell, RefCell};
use std::path::Path;
use std::rc::{Rc, Weak};
use tao::event::WindowEvent;
use tracing::{info, warn};

struct Interne {
    genre: Genre,
    sink: EventSink,
    hote: OnceCell<Rc<Hote>>,
    pont: RefCell<Pont>,
    dernier_etat: RefCell<String>,
    /// La page montre un état : elle peut aller à une rubrique.
    dessinee: Cell<bool>,
}

thread_local! {
    static PRINCIPALE: RefCell<Weak<Interne>> = const { RefCell::new(Weak::new()) };
    /// Endroit à montrer dès que la grande fenêtre sera prête.
    static DESTINATION: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// La fermer, c'est l'abandonner.
pub struct Fenetre(Rc<Interne>);

impl Fenetre {
    /// `dossier` : sans objet, le navigateur ne garde rien sur le disque.
    pub fn ouvrir(genre: Genre, place: Option<Place>, _dossier: &Path, sink: EventSink) -> Result<Self> {
        let i = Rc::new(Interne {
            genre,
            sink,
            hote: OnceCell::new(),
            pont: RefCell::default(),
            dernier_etat: RefCell::default(),
            dessinee: Cell::new(false),
        });
        let page: Rc<dyn Page> = i.clone();
        let hote = Hote::ouvrir(
            &Options {
                contenu: Contenu::Commune(genre),
                titre: if genre == Genre::Fin { "Fin de réunion" } else { "Sooavoice" },
                place: place_centree(place, genre.taille(), genre.minimum()),
                minimum: genre.minimum(),
                devant: true,
                clavier: true,
                au_dessus: false,
            },
            Rc::downgrade(&page),
        )?;
        hote.montrer(true);
        let _ = i.hote.set(hote);
        if genre == Genre::Principale {
            PRINCIPALE.with(|p| *p.borrow_mut() = Rc::downgrade(&i));
        }
        Ok(Self(i))
    }

    fn hote(&self) -> &Hote {
        self.0.hote.get().expect("posé par ouvrir")
    }

    pub fn devant(&self) {
        self.hote().montrer(true);
    }

    pub fn place(&self) -> Place {
        self.hote().place()
    }

    /// Envoie l'état s'il a changé depuis le dernier envoi.
    pub fn montrer(&self, e: &Etat) {
        if !self.hote().prete() {
            return;
        }
        let m = etat::message(e);
        if *self.0.dernier_etat.borrow() != m {
            self.hote().poster(&m);
            *self.0.dernier_etat.borrow_mut() = m;
        }
        self.0.dessinee.set(true);
        if self.0.genre == Genre::Principale
            && let Some(m) = DESTINATION.take()
        {
            self.hote().poster(&m);
        }
    }

    pub fn repondre(&self, id: u64, ok: bool, texte: &str) {
        self.hote().poster(&pont::reponse(id, ok, texte));
    }

    pub fn donner(&self, message: &str) {
        self.hote().poster(message);
    }

    /// Fenêtre propriétaire d'un dialogue du système.
    pub fn id(&self) -> isize {
        self.hote().id()
    }

    #[cfg(test)]
    pub(super) fn vue(&self) -> &wry::WebView {
        self.hote().vue()
    }
}

impl Interne {
    fn envoyer(&self, e: Evenement) {
        self.sink.send(self.genre.evenement(e));
    }
}

impl Page for Interne {
    fn message(&self, json: &str) {
        let Some(hote) = self.hote.get() else { return };
        let lu = self.pont.borrow_mut().lire(json);
        match lu {
            Ok(Recu::Pret) => {
                info!("grande fenêtre : page prête");
                hote.marquer_prete();
                self.dernier_etat.borrow_mut().clear();
                self.dessinee.set(false);
                self.envoyer(Evenement::Prete);
            }
            Ok(Recu::Champ(actif)) => hote.champ(actif),
            Ok(Recu::Vue(v)) => self.envoyer(Evenement::Vue(v)),
            Ok(Recu::Demande { id, quoi }) => self.envoyer(Evenement::Demande { id, quoi }),
            Err(Refus::Ignore(motif)) => warn!("grande fenêtre : {motif}"),
            Err(Refus::Reponse { id, motif }) => hote.poster(&pont::reponse(id, false, &motif)),
        }
    }

    fn fenetre(&self, e: &WindowEvent) {
        match e {
            WindowEvent::CloseRequested => self.envoyer(Evenement::Fermee),
            WindowEvent::ThemeChanged(_) => suivre_le_theme(),
            _ => {}
        }
    }

    fn panne(&self, pourquoi: &str) {
        self.envoyer(Evenement::Panne(pourquoi.into()));
    }

    fn theme(&self) {
        self.envoyer(Evenement::ThemeWindows);
    }
}

/// Montre `page` dans la grande fenêtre, qui s'ouvre s'il le faut, puis le réglage `nom`. `mot` : à écrire
/// dans le champ du vocabulaire ; vide, le curseur y va seulement.
pub(in crate::ui) fn aller_a(page: &str, nom: &str, mot: Option<&str>, sink: Option<&EventSink>) {
    let m = pont::donnees("aller", &serde_json::json!({ "page": page, "nom": nom, "mot": mot }));
    let ouverte = PRINCIPALE.with(|p| p.borrow().upgrade());
    if let Some(i) = &ouverte
        && let Some(h) = i.hote.get()
    {
        if i.dessinee.get() && h.prete() {
            h.poster(&m);
        } else {
            DESTINATION.set(Some(m));
        }
        return h.montrer(true);
    }
    DESTINATION.set(Some(m));
    match sink {
        Some(s) => s.send(AppEvent::Menu(MenuAction::OuvrirFenetre)),
        None => warn!("grande fenêtre fermée : rien à montrer"),
    }
}

/// Demande à l'App de fermer la grande fenêtre.
#[cfg(target_os = "macos")]
pub(super) fn fermer() {
    if let Some(i) = PRINCIPALE.with(|p| p.borrow().upgrade()) {
        i.envoyer(Evenement::Fermee);
    }
}

/// Le réglage « Thème » a changé : toutes les fenêtres suivent.
pub fn prevenir_du_theme() {
    suivre_le_theme();
}

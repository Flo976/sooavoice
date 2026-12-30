//! Verrouillage de l'écran et fin de session, par logind (D-Bus du système) et par l'économiseur
//! d'écran du bureau (D-Bus de la session), que certains bureaux sont seuls à renseigner.

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use zbus::export::futures_core::Stream;
use zbus::{Connection, MatchRule, Message, MessageStream, OwnedFd, OwnedObjectPath, OwnedVariant};

const LOGIND: &str = "org.freedesktop.login1";
const GESTIONNAIRE: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
const PROPRIETES: &str = "org.freedesktop.DBus.Properties";

/// Ce qui rend l'écran inaccessible. Verrouillé dès qu'une source le dit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Verrous {
    logind: bool,
    /// Session d'un autre utilisateur à l'écran.
    ailleurs: bool,
    economiseur: bool,
}

impl Verrous {
    fn verrouille(self) -> bool {
        self.logind || self.ailleurs || self.economiseur
    }
}

struct Suivi {
    etat: Mutex<Verrous>,
    verrou: Mutex<Box<dyn Fn(bool) + Send>>,
}

impl Suivi {
    /// Appelle `verrou` seulement si le résultat change.
    fn changer(&self, f: impl FnOnce(&mut Verrous)) {
        let verrou = self.verrou.lock().unwrap_or_else(|e| e.into_inner());
        let (avant, apres) = {
            let mut e = self.etat.lock().unwrap_or_else(|e| e.into_inner());
            let avant = e.verrouille();
            f(&mut e);
            (avant, e.verrouille())
        };
        if avant != apres {
            verrou(apres);
        }
    }
}

/// `verrou` : écran verrouillé (vrai) ou rouvert. `fin` : la session se ferme.
///
/// `verrou` n'est appelé qu'aux changements ; s'il ne l'a pas été au retour de cette fonction, l'écran est
/// ouvert. `fin` est appelé une fois ; l'arrêt du poste attend son retour (cinq secondes d'ordinaire).
/// Tous deux tournent sur des fils à part. Erreur : l'état de l'écran est inconnu, à dire à
/// l'utilisateur et à ne pas prendre pour un écran ouvert.
pub fn suivre(verrou: Box<dyn Fn(bool) + Send>, fin: Box<dyn Fn() + Send>) -> Result<(), String> {
    let suivi = Arc::new(Suivi { etat: Mutex::default(), verrou: Mutex::new(verrou) });
    let (pret, attente) = mpsc::channel();
    let s = suivi.clone();
    let lancer = |nom: &str, f: Box<dyn FnOnce() + Send>| {
        std::thread::Builder::new().name(nom.into()).spawn(f).map(drop).map_err(|e| format!("suivi de la session : {e}"))
    };
    lancer(
        "sv-session",
        Box::new(move || {
            pollster::block_on(async {
                let l = match Logind::ouvrir(&s).await {
                    Ok(l) => l,
                    Err(e) => return drop(pret.send(Err(e))),
                };
                let _ = pret.send(Ok(()));
                l.suivre(&s, fin).await;
                // logind ne répond plus : l'état de l'écran n'est plus connu.
                s.changer(|e| e.logind = true);
            });
        }),
    )?;
    attente.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|_| Err("logind ne répond pas".into())).map_err(|e| format!("état de l'écran illisible : {e}"))?;
    // En plus : son absence ne rend pas l'état inconnu.
    let (pret, attente) = mpsc::channel();
    lancer("sv-economiseur", Box::new(move || pollster::block_on(economiseur(&suivi, pret))))?;
    let _ = attente.recv_timeout(Duration::from_secs(5));
    Ok(())
}

struct Logind {
    bus: Connection,
    id: String,
    chemin: OwnedObjectPath,
    /// Demande d'attendre avant l'arrêt ; levée en la fermant.
    delai: Option<OwnedFd>,
    messages: Vec<MessageStream>,
}

fn texte(e: zbus::Error) -> String {
    e.to_string()
}

fn signal(expediteur: Option<&'static str>, interface: &'static str, membre: &'static str, chemin: Option<&str>) -> Result<zbus::OwnedMatchRule, String> {
    let mut r = MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(interface).member(membre);
    if let Some(e) = expediteur {
        r = r.sender(e);
    }
    if let Some(c) = chemin {
        r = r.path(c.to_owned());
    }
    Ok(r.build().map_err(texte)?.into())
}

/// Prochain message de l'un des flux ; None quand l'un d'eux est fini (bus perdu).
async fn prochain(flux: &mut [MessageStream]) -> Option<Message> {
    poll_fn(|cx| {
        for f in flux.iter_mut() {
            match Pin::new(f).poll_next(cx) {
                std::task::Poll::Ready(Some(Ok(m))) => return std::task::Poll::Ready(Some(m)),
                std::task::Poll::Ready(_) => return std::task::Poll::Ready(None),
                std::task::Poll::Pending => {}
            }
        }
        std::task::Poll::Pending
    })
    .await
}

impl Logind {
    async fn ouvrir(s: &Suivi) -> Result<Self, String> {
        let bus = zbus::connection::Builder::system().method_timeout(Duration::from_secs(3)).build().await.map_err(texte)?;
        let (id, chemin) = trouver_session(&bus).await?;
        let mut messages = Vec::new();
        for r in [
            signal(Some(LOGIND), PROPRIETES, "PropertiesChanged", Some(chemin.as_str()))?,
            signal(Some(LOGIND), GESTIONNAIRE, "PrepareForShutdown", None)?,
            signal(Some(LOGIND), GESTIONNAIRE, "SessionRemoved", None)?,
        ] {
            messages.push(MessageStream::for_match_rule(r, &bus, None).await.map_err(texte)?);
        }
        // L'écoute d'abord, la lecture ensuite : aucun changement n'est manqué entre les deux.
        let mut l = Self { bus, id, chemin, delai: None, messages };
        let (verrouille, active) = l.etat().await?;
        s.changer(|e| (e.logind, e.ailleurs) = (verrouille, !active));
        // Refusé : la fin de session est annoncée quand même, sans attente.
        let demande = ("shutdown", "Sooavoice", "Enregistrement en cours", "delay");
        if let Ok(r) = l.bus.call_method(Some(LOGIND), "/org/freedesktop/login1", Some(GESTIONNAIRE), "Inhibit", &demande).await {
            l.delai = r.body().deserialize::<OwnedFd>().ok();
        }
        Ok(l)
    }

    async fn propriete(&self, nom: &str) -> Result<bool, String> {
        let r = self.bus.call_method(Some(LOGIND), self.chemin.as_ref(), Some(PROPRIETES), "Get", &(SESSION, nom)).await.map_err(texte)?;
        let v: OwnedVariant = r.body().deserialize().map_err(texte)?;
        bool::try_from(v).map_err(|_| format!("{nom} illisible"))
    }

    /// (verrouillée, à l'écran).
    async fn etat(&self) -> Result<(bool, bool), String> {
        Ok((self.propriete("LockedHint").await?, self.propriete("Active").await?))
    }

    async fn suivre(mut self, s: &Suivi, fin: Box<dyn Fn() + Send>) {
        let mut finie = false;
        while let Some(m) = prochain(&mut self.messages).await {
            let h = m.header();
            let notre_fin = match h.member().map(|n| n.as_str()) {
                Some("PropertiesChanged") => {
                    // Relu plutôt que tiré du message, où la valeur peut manquer.
                    let Ok((verrouille, active)) = self.etat().await else { break };
                    s.changer(|e| (e.logind, e.ailleurs) = (verrouille, !active));
                    false
                }
                Some("PrepareForShutdown") => m.body().deserialize::<bool>().unwrap_or(false),
                Some("SessionRemoved") => m.body().deserialize::<(String, OwnedObjectPath)>().is_ok_and(|(id, _)| id == self.id),
                _ => false,
            };
            if notre_fin && !finie {
                finie = true;
                fin();
                self.delai = None;
            }
        }
    }
}

/// Session graphique de ce processus : celle qu'annonce l'environnement, sinon celle où il tourne, sinon
/// (lancé par systemd --user) la session graphique de l'utilisateur.
async fn trouver_session(bus: &Connection) -> Result<(String, OwnedObjectPath), String> {
    let gestionnaire = "/org/freedesktop/login1";
    if let Some(id) = std::env::var("XDG_SESSION_ID").ok().filter(|v| !v.is_empty()) {
        if let Ok(r) = bus.call_method(Some(LOGIND), gestionnaire, Some(GESTIONNAIRE), "GetSession", &(id.as_str(),)).await {
            return Ok((id, r.body().deserialize().map_err(texte)?));
        }
    }
    if let Ok(r) = bus.call_method(Some(LOGIND), gestionnaire, Some(GESTIONNAIRE), "GetSessionByPID", &(std::process::id(),)).await {
        let chemin: OwnedObjectPath = r.body().deserialize().map_err(texte)?;
        let r = bus.call_method(Some(LOGIND), chemin.as_ref(), Some(PROPRIETES), "Get", &(SESSION, "Id")).await.map_err(texte)?;
        let id: OwnedVariant = r.body().deserialize().map_err(texte)?;
        return Ok((String::try_from(id).map_err(|e| e.to_string())?, chemin));
    }
    // SAFETY : sans effet ni échec possible.
    let uid = unsafe { libc::getuid() };
    let r = bus.call_method(Some(LOGIND), gestionnaire, Some(GESTIONNAIRE), "GetUser", &(uid,)).await.map_err(texte)?;
    let utilisateur: OwnedObjectPath = r.body().deserialize().map_err(texte)?;
    let demande = ("org.freedesktop.login1.User", "Display");
    let r = bus.call_method(Some(LOGIND), utilisateur.as_ref(), Some(PROPRIETES), "Get", &demande).await.map_err(texte)?;
    let v: OwnedVariant = r.body().deserialize().map_err(texte)?;
    let (id, chemin) = <(String, OwnedObjectPath)>::try_from(v).map_err(|e| e.to_string())?;
    if id.is_empty() { Err("aucune session graphique connue de logind".into()) } else { Ok((id, chemin)) }
}

/// Bureaux qui n'informent pas logind : leur économiseur d'écran annonce qu'il couvre l'écran.
async fn economiseur(s: &Suivi, pret: mpsc::Sender<()>) {
    let interfaces = [
        "org.freedesktop.ScreenSaver",
        "org.gnome.ScreenSaver",
        "org.cinnamon.ScreenSaver",
        "org.mate.ScreenSaver",
        "org.xfce.ScreenSaver",
    ];
    let Ok(bus) = zbus::connection::Builder::session().method_timeout(Duration::from_secs(2)).build().await else { return };
    let mut flux = Vec::new();
    for i in interfaces {
        let Ok(r) = signal(None, i, "ActiveChanged", None) else { continue };
        if let Ok(f) = MessageStream::for_match_rule(r, &bus, None).await {
            flux.push(f);
        }
    }
    let _ = pret.send(());
    while let Some(m) = prochain(&mut flux).await {
        if let Ok(actif) = m.body().deserialize::<bool>() {
            s.changer(|e| e.economiseur = actif);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_seule_source_suffit_et_seuls_les_changements_sont_dits() {
        let (tx, rx) = mpsc::channel();
        let s = Suivi { etat: Mutex::default(), verrou: Mutex::new(Box::new(move |v| tx.send(v).unwrap())) };
        s.changer(|e| e.logind = false);
        s.changer(|e| e.economiseur = true);
        s.changer(|e| e.logind = true);
        s.changer(|e| e.economiseur = false);
        s.changer(|e| e.logind = false);
        s.changer(|e| e.ailleurs = true);
        drop(s);
        assert_eq!(rx.iter().collect::<Vec<_>>(), [true, false, true]);
    }
}

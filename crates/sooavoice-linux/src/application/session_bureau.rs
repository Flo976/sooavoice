//! Verrouillage de l'écran et fin de session, par logind (D-Bus du système) et par l'économiseur
//! d'écran du bureau (D-Bus de la session), que certains bureaux sont seuls à renseigner.

use std::collections::HashSet;
use std::future::{poll_fn, Future};
use std::pin::Pin;
use std::sync::{mpsc, Arc, Mutex};
use std::task::Poll;
use std::time::{Duration, Instant};

use zbus::export::futures_core::Stream;
use zbus::{Connection, MatchRule, Message, MessageStream, OwnedFd, OwnedObjectPath, OwnedVariant};

const BUS: &str = "org.freedesktop.DBus";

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
/// l'utilisateur et à ne pas prendre pour un écran ouvert. Ensuite, un logind muet ou disparu vaut un écran
/// verrouillé, jusqu'à ce qu'il réponde de nouveau.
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
                let mut l = match Logind::ouvrir(&s).await {
                    Ok(l) => l,
                    Err(e) => return drop(pret.send(Err(e))),
                };
                let _ = pret.send(Ok(()));
                let mut fin = Some(fin);
                loop {
                    l.suivre(&s, &mut fin).await;
                    // Bus perdu : l'état de l'écran n'est plus connu.
                    s.changer(|e| e.logind = true);
                    let mut essais = Essais::default();
                    l = loop {
                        pause(essais.suivant()).await;
                        if let Ok(l) = Logind::ouvrir(&s).await {
                            break l;
                        }
                    };
                }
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

/// Une seconde, puis deux, quatre… jusqu'à trente.
#[derive(Default)]
struct Essais(u32);

impl Essais {
    fn suivant(&mut self) -> Duration {
        self.0 += 1;
        Duration::from_secs(1 << (self.0 - 1).min(5)).min(Duration::from_secs(30))
    }
}

/// Attente sans bloquer le fil : un message la devance.
fn pause(d: Duration) -> impl Future<Output = ()> + Send {
    let fin = Instant::now() + d;
    let mut lance = false;
    poll_fn(move |cx| {
        if Instant::now() >= fin {
            return Poll::Ready(());
        }
        if !std::mem::replace(&mut lance, true) {
            let reveil = cx.waker().clone();
            let _ = std::thread::Builder::new().name("sv-pause".into()).spawn(move || {
                std::thread::sleep(fin.saturating_duration_since(Instant::now()));
                reveil.wake();
            });
        }
        Poll::Pending
    })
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
fn message(flux: &mut [MessageStream], cx: &mut std::task::Context) -> Poll<Option<Message>> {
    for f in flux.iter_mut() {
        match Pin::new(f).poll_next(cx) {
            Poll::Ready(Some(Ok(m))) => return Poll::Ready(Some(m)),
            Poll::Ready(_) => return Poll::Ready(None),
            Poll::Pending => {}
        }
    }
    Poll::Pending
}

/// Un nom du bus change de main : ce nom, et s'il est encore à quelqu'un.
fn main_changee(m: &Message) -> Option<(String, bool)> {
    m.body().deserialize::<(String, String, String)>().ok().map(|(nom, _, nouveau)| (nom, !nouveau.is_empty()))
}

fn nom_suivi(nom: &'static str) -> Result<zbus::OwnedMatchRule, String> {
    let r = MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(BUS).interface(BUS).member("NameOwnerChanged").arg(0, nom);
    Ok(r.build().map_err(texte)?.into())
}

/// (verrouillée, à l'écran).
type Lu = Result<(bool, bool), String>;

/// Lecture de l'état, après une attente : elle n'arrête pas la réception des messages.
fn lecture(bus: &Connection, chemin: &OwnedObjectPath, apres: Duration) -> Pin<Box<dyn Future<Output = Lu> + Send>> {
    let (bus, chemin) = (bus.clone(), chemin.clone());
    Box::pin(async move {
        if !apres.is_zero() {
            pause(apres).await;
        }
        Ok((propriete(&bus, &chemin, "LockedHint").await?, propriete(&bus, &chemin, "Active").await?))
    })
}

async fn propriete(bus: &Connection, chemin: &OwnedObjectPath, nom: &str) -> Result<bool, String> {
    let r = bus.call_method(Some(LOGIND), chemin.as_ref(), Some(PROPRIETES), "Get", &(SESSION, nom)).await.map_err(texte)?;
    let v: OwnedVariant = r.body().deserialize().map_err(texte)?;
    bool::try_from(v).map_err(|_| format!("{nom} illisible"))
}

enum Arrive {
    Message(Option<Message>),
    Lu(Lu),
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
            nom_suivi(LOGIND)?,
        ] {
            messages.push(MessageStream::for_match_rule(r, &bus, None).await.map_err(texte)?);
        }
        // L'écoute d'abord, la lecture ensuite : aucun changement n'est manqué entre les deux.
        let mut l = Self { bus, id, chemin, delai: None, messages };
        let (verrouille, active) = lecture(&l.bus, &l.chemin, Duration::ZERO).await?;
        s.changer(|e| (e.logind, e.ailleurs) = (verrouille, !active));
        l.retenir().await;
        Ok(l)
    }

    /// Refusé : la fin de session est annoncée quand même, sans attente.
    async fn retenir(&mut self) {
        let demande = ("shutdown", "Sooavoice", "Enregistrement en cours", "delay");
        if let Ok(r) = self.bus.call_method(Some(LOGIND), "/org/freedesktop/login1", Some(GESTIONNAIRE), "Inhibit", &demande).await {
            self.delai = r.body().deserialize::<OwnedFd>().ok();
        }
    }

    /// Jusqu'à la perte du bus. `fin` est vidé quand il a servi.
    async fn suivre(&mut self, s: &Suivi, fin: &mut Option<Box<dyn Fn() + Send>>) {
        let mut en_cours: Option<Pin<Box<dyn Future<Output = Lu> + Send>>> = None;
        let mut essais = Essais::default();
        loop {
            // Les messages d'abord : une fin de session n'attend pas une lecture lente.
            let arrive = poll_fn(|cx| {
                if let Poll::Ready(m) = message(&mut self.messages, cx) {
                    return Poll::Ready(Arrive::Message(m));
                }
                match en_cours.as_mut().map(|l| l.as_mut().poll(cx)) {
                    Some(Poll::Ready(r)) => Poll::Ready(Arrive::Lu(r)),
                    _ => Poll::Pending,
                }
            })
            .await;
            let m = match arrive {
                Arrive::Message(Some(m)) => m,
                Arrive::Message(None) => return,
                Arrive::Lu(Ok((verrouille, active))) => {
                    (en_cours, essais) = (None, Essais::default());
                    s.changer(|e| (e.logind, e.ailleurs) = (verrouille, !active));
                    // logind relancé : sa demande de délai est à refaire.
                    if self.delai.is_none() && fin.is_some() {
                        self.retenir().await;
                    }
                    continue;
                }
                Arrive::Lu(Err(_)) => {
                    // État inconnu : verrouillé, jusqu'à la prochaine réponse.
                    s.changer(|e| e.logind = true);
                    en_cours = Some(lecture(&self.bus, &self.chemin, essais.suivant()));
                    continue;
                }
            };
            let h = m.header();
            let notre_fin = match h.member().map(|n| n.as_str()) {
                Some("PropertiesChanged") => {
                    // Relu plutôt que tiré du message, où la valeur peut manquer.
                    en_cours = Some(lecture(&self.bus, &self.chemin, Duration::ZERO));
                    false
                }
                Some("NameOwnerChanged") => {
                    self.delai = None;
                    en_cours = main_changee(&m).filter(|(_, present)| *present).map(|_| lecture(&self.bus, &self.chemin, Duration::ZERO));
                    if en_cours.is_none() {
                        s.changer(|e| e.logind = true);
                    }
                    false
                }
                Some("PrepareForShutdown") => m.body().deserialize::<bool>().unwrap_or(false),
                Some("SessionRemoved") => m.body().deserialize::<(String, OwnedObjectPath)>().is_ok_and(|(id, _)| id == self.id),
                _ => false,
            };
            if notre_fin {
                if let Some(f) = fin.take() {
                    f();
                    self.delai = None;
                }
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
    // Nom sur le bus, qui est aussi celui de l'interface, et objet.
    let economiseurs = [
        ("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver"),
        ("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver"),
        ("org.cinnamon.ScreenSaver", "/org/cinnamon/ScreenSaver"),
        ("org.mate.ScreenSaver", "/org/mate/ScreenSaver"),
        ("org.xfce.ScreenSaver", "/org/xfce/ScreenSaver"),
    ];
    let Ok(bus) = zbus::connection::Builder::session().method_timeout(Duration::from_secs(2)).build().await else { return };
    let mut flux = Vec::new();
    for (nom, _) in economiseurs {
        for r in [signal(None, nom, "ActiveChanged", None), nom_suivi(nom)].into_iter().flatten() {
            if let Ok(f) = MessageStream::for_match_rule(r, &bus, None).await {
                flux.push(f);
            }
        }
    }
    // Noms des économiseurs qui couvrent l'écran.
    let mut actifs: HashSet<String> = HashSet::new();
    // Déjà actif ? Demandé aux seuls économiseurs présents, sans en démarrer.
    for (nom, objet) in economiseurs {
        let Ok(r) = bus.call_method(Some(BUS), "/org/freedesktop/DBus", Some(BUS), "GetNameOwner", &(nom,)).await else { continue };
        let Ok(qui) = r.body().deserialize::<String>() else { continue };
        if let Ok(r) = bus.call_method(Some(qui.as_str()), objet, Some(nom), "GetActive", &()).await {
            if r.body().deserialize::<bool>().unwrap_or(false) {
                actifs.insert(nom.into());
            }
        }
    }
    s.changer(|e| e.economiseur = !actifs.is_empty());
    let _ = pret.send(());
    while let Some(m) = poll_fn(|cx| message(&mut flux, cx)).await {
        let h = m.header();
        if h.member().is_some_and(|n| n.as_str() == "NameOwnerChanged") {
            // Économiseur arrêté : il ne couvre plus rien.
            if let Some((nom, _)) = main_changee(&m) {
                actifs.remove(&nom);
            }
        } else if let (Some(nom), Ok(actif)) = (h.interface(), m.body().deserialize::<bool>()) {
            if actif {
                actifs.insert(nom.to_string());
            } else {
                actifs.remove(nom.as_str());
            }
        }
        s.changer(|e| e.economiseur = !actifs.is_empty());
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

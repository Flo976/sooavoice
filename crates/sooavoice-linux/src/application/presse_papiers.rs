//! Presse-papiers X11 (sélection CLIPBOARD) et texte surligné (PRIMARY).
//!
//! Sous X11, le presse-papiers n'est gardé nulle part : le programme qui l'a rempli répond à chaque
//! lecture. Un fil le fait ici, tant que Sooavoice tourne et que personne d'autre n'a copié. C'est aussi la
//! preuve de collage : on voit la lecture par l'application visée. Les gestionnaires de presse-papiers, qui
//! lisent tout dès la copie, ne comptent pas.
//!
//! Sous Wayland, par le protocole « data control » si le bureau l'a (KDE), sinon par XWayland, que GNOME
//! relie au reste. On n'y voit pas qui lit : l'indice est une lecture après la demande de collage, une fois
//! les gestionnaires servis. Un gestionnaire qui lirait plus tard, sans que l'application colle, le fausserait.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, Property, SelectionNotifyEvent,
    SelectionRequestEvent, Window, WindowClass, SELECTION_NOTIFY_EVENT,
};
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME, NONE};

use super::serveur::{latin1, Panne, Rep, Serveur};
use super::wayland::{self, Client};
use super::{session, Session};

/// Au-delà, le contenu est donné ou reçu par morceaux.
const MORCEAU: usize = 256 * 1024;
/// Contenu le plus gros que l'on accepte de garder.
pub(super) const LIMITE: usize = 64 * 1024 * 1024;
/// Réponse attendue d'un programme qui tient le presse-papiers.
const REPONSE: Duration = Duration::from_millis(1000);
/// Sans aucune lecture pendant ce temps, les gestionnaires de presse-papiers ont fini.
const CALME: Duration = Duration::from_millis(300);
const CALME_MAX: Duration = Duration::from_millis(900);

/// Un contenu dans une de ses formes.
#[derive(Clone)]
struct Forme {
    cible: Atom,
    genre: Atom,
    /// 8, 16 ou 32 bits par élément.
    format: u8,
    octets: Arc<[u8]>,
}

/// Donné par morceaux à un programme, à mesure qu'il efface le précédent.
struct Envoi {
    fenetre: Window,
    propriete: Atom,
    forme: Forme,
    fait: usize,
    /// Offre dont la fin de lecture est une preuve.
    preuve: Option<u64>,
    debut: Instant,
}

/// Dont la lecture prouve le collage.
#[derive(Clone, Copy)]
enum Visee {
    Fenetre(Window),
    /// Fenêtre inconnue (Wayland) : c'est le bureau qui lit pour elle.
    Quiconque,
}

#[derive(Default)]
struct Etat {
    /// None : le presse-papiers est à un autre programme.
    contenu: Option<Vec<Forme>>,
    /// Numéro de la dernière offre.
    offre: u64,
    /// Fenêtre où un collage de cette offre vient d'être demandé.
    visee: Option<Visee>,
    /// Dernière offre lue par l'application visée.
    lue: u64,
    /// Offre, ou dernière lecture.
    remuee: Option<Instant>,
}

struct Service {
    s: Serveur,
    fenetre: Window,
    etat: Mutex<Etat>,
    change: Condvar,
}

/// Le texte offert reste au presse-papiers après la disparition de cette valeur.
pub struct Offre(u64);

/// Le bureau Wayland, quand il donne lui-même le presse-papiers.
fn direct() -> Option<&'static Client> {
    matches!(session(), Session::Portail).then(wayland::client).flatten().filter(|c| c.presse_papiers())
}

/// Ce qu'il reste à attendre avant d'armer un collage que n'importe qui peut prouver.
pub(super) fn a_attendre(remuee: Option<Instant>, debut: Instant) -> Option<Duration> {
    let calme = CALME.saturating_sub(remuee?.elapsed());
    let reste = calme.min(CALME_MAX.saturating_sub(debut.elapsed()));
    (!reste.is_zero()).then_some(reste)
}

fn service() -> Result<&'static Service, String> {
    static SERVICE: OnceLock<Result<Service, String>> = OnceLock::new();
    if let Session::Aucune(e) = session() {
        return Err(format!("presse-papiers : {e}"));
    }
    let s = SERVICE.get_or_init(|| Service::ouvrir().map_err(|p| p.0)).as_ref().map_err(Clone::clone)?;
    static FIL: OnceLock<Result<(), String>> = OnceLock::new();
    FIL.get_or_init(|| {
        let fil = std::thread::Builder::new().name("sv-copie".into()).spawn(move || {
            let _ = s.servir();
            // Serveur perdu : plus personne ne répond.
            s.etat().contenu = None;
            s.change.notify_all();
        });
        fil.map(drop).map_err(|e| format!("presse-papiers : {e}"))
    })
    .clone()?;
    Ok(s)
}

/// Remplace le contenu du presse-papiers. Le texte est marqué confidentiel : les gestionnaires de
/// presse-papiers qui respectent cette marque ne le gardent pas.
pub fn offrir(texte: &str) -> Result<Offre, String> {
    if let Some(c) = direct() {
        let octets: Arc<[u8]> = texte.as_bytes().into();
        let noms = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"];
        let mut formes: Vec<wayland::Forme> = noms.iter().map(|n| (n.to_string(), octets.clone())).collect();
        formes.push(("x-kde-passwordManagerHint".into(), b"secret".as_slice().into()));
        return c.offrir(formes).map(Offre);
    }
    let s = service()?;
    let a = &s.s.a;
    let forme = |cible, genre, octets: &[u8]| Forme { cible, genre, format: 8, octets: octets.into() };
    let utf8 = forme(a.UTF8_STRING, a.UTF8_STRING, texte.as_bytes());
    let mut formes = vec![Forme { cible: a.TEXTE_UTF8, genre: a.TEXTE_UTF8, ..utf8.clone() }, Forme { cible: a.TEXT, ..utf8.clone() }, utf8];
    // Anciens programmes : seulement si rien n'est perdu.
    if let Some(l) = texte.chars().map(|c| u8::try_from(c as u32).ok()).collect::<Option<Vec<u8>>>() {
        formes.push(forme(AtomEnum::STRING.into(), AtomEnum::STRING.into(), &l));
    }
    formes.push(forme(a.CONFIDENTIEL, a.CONFIDENTIEL, b"secret"));
    s.prendre(&mut s.etat(), formes).map_err(|p| p.0)
}

impl Offre {
    /// Vrai dès que l'application où `touche(Coller)` a été envoyée a lu le texte ; faux si `fin` passe
    /// avant, ou si un autre contenu a remplacé celui-ci.
    pub fn attendre_lecture(&self, fin: Instant) -> bool {
        if let Some(c) = direct() {
            return c.attendre_lecture(self.0, fin);
        }
        let Ok(s) = service() else { return false };
        let mut e = s.etat();
        loop {
            if e.lue == self.0 {
                return true;
            }
            let reste = fin.saturating_duration_since(Instant::now());
            if reste.is_zero() || e.offre != self.0 || e.contenu.is_none() {
                return false;
            }
            e = s.change.wait_timeout(e, reste).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

/// Un collage part vers cette fenêtre : sa prochaine lecture prouve le collage.
pub(super) fn armer(cible: Window) {
    if let Ok(s) = service() {
        let mut e = s.etat();
        if e.contenu.is_some() {
            e.visee = Some(Visee::Fenetre(cible));
        }
    }
}

/// Un collage part vers une fenêtre inconnue. Attend un instant que les gestionnaires aient lu.
pub(super) fn armer_pour_quiconque() {
    if let Some(c) = direct() {
        return c.armer();
    }
    let Ok(s) = service() else { return };
    let (mut e, debut) = (s.etat(), Instant::now());
    while let Some(reste) = a_attendre(e.remuee, debut).filter(|_| e.contenu.is_some()) {
        e = s.change.wait_timeout(e, reste).unwrap_or_else(|e| e.into_inner()).0;
    }
    if e.contenu.is_some() {
        e.visee = Some(Visee::Quiconque);
    }
}

/// Ok(None) : pas de texte.
pub fn lire() -> Result<Option<String>, String> {
    if let Some(c) = direct() {
        return c.texte();
    }
    let s = service()?;
    if let Some(formes) = s.a_nous(&s.etat()).map_err(|p| p.0)? {
        return Ok(texte_de(&s.s, formes));
    }
    let l = Lecture::ouvrir(s.s.a.CLIPBOARD).map_err(|p| p.0)?;
    l.texte().map_err(|p| p.0)
}

/// Texte surligné (PRIMARY) dans la fenêtre au premier plan. Ok(None) : rien, ou surligné ailleurs :
/// PRIMARY garde la dernière sélection, même d'une fenêtre que l'on ne regarde plus.
pub fn selection_primaire() -> Result<Option<String>, String> {
    match session() {
        Session::X11 => {}
        Session::Portail => return Err("texte surligné illisible sous Wayland".into()),
        Session::Aucune(e) => return Err(e.clone()),
    }
    let l = Lecture::ouvrir(AtomEnum::PRIMARY.into()).map_err(|p| p.0)?;
    l.texte_du_premier_plan().map_err(|p| p.0)
}

/// Contenu mis de côté avant un collage, dans toutes ses formes utiles (texte, image, fichiers).
pub struct Sauvegarde(Formes);

enum Formes {
    X11(Vec<Forme>),
    Wayland(Vec<wayland::Forme>),
}

/// Erreur : le contenu ne pourrait pas être rendu (illisible, trop gros). Un collage le perdrait.
pub fn sauver() -> Result<Sauvegarde, String> {
    if let Some(c) = direct() {
        return c.tout().map(|f| Sauvegarde(Formes::Wayland(f)));
    }
    let s = service()?;
    if let Some(formes) = s.a_nous(&s.etat()).map_err(|p| p.0)? {
        return Ok(Sauvegarde(Formes::X11(formes.to_vec())));
    }
    let l = Lecture::ouvrir(s.s.a.CLIPBOARD).map_err(|p| p.0)?;
    l.tout().map(|f| Sauvegarde(Formes::X11(f))).map_err(|p| p.0)
}

impl Sauvegarde {
    /// Remet ce contenu à la place de `offre`. Faux, sans rien toucher : le presse-papiers a changé
    /// depuis, et ce nouveau contenu est à l'utilisateur.
    pub fn rendre(self, offre: &Offre) -> Result<bool, String> {
        let formes = match self.0 {
            Formes::X11(f) => f,
            Formes::Wayland(f) => return direct().ok_or("bureau Wayland perdu")?.remplacer(offre.0, f),
        };
        let s = service()?;
        let mut e = s.etat();
        if e.offre != offre.0 || s.a_nous(&e).map_err(|p| p.0)?.is_none() {
            return Ok(false);
        }
        let r = if formes.is_empty() { s.lacher(&mut e) } else { s.prendre(&mut e, formes).map(drop) };
        r.map(|_| true).map_err(|p| p.0)
    }
}

fn texte_de(s: &Serveur, formes: &[Forme]) -> Option<String> {
    let f = |cible: Atom| formes.iter().find(|f| f.cible == cible);
    let utf8 = f(s.a.UTF8_STRING).or_else(|| f(s.a.TEXTE_UTF8)).map(|f| String::from_utf8_lossy(&f.octets).into_owned());
    utf8.or_else(|| f(AtomEnum::STRING.into()).map(|f| latin1(&f.octets)))
}

fn petite_fenetre(s: &Serveur) -> Rep<Window> {
    let f = s.c.generate_id()?;
    let aux = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
    s.c.create_window(COPY_DEPTH_FROM_PARENT, f, s.racine, -10, -10, 1, 1, 0, WindowClass::INPUT_OUTPUT, COPY_FROM_PARENT, &aux)?.check()?;
    Ok(f)
}

impl Service {
    fn ouvrir() -> Rep<Self> {
        let s = Serveur::ouvrir()?;
        let fenetre = petite_fenetre(&s)?;
        Ok(Self { s, fenetre, etat: Mutex::default(), change: Condvar::new() })
    }

    fn etat(&self) -> MutexGuard<'_, Etat> {
        self.etat.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Notre contenu, si le presse-papiers est encore à nous selon le serveur : il a pu être donné à un
    /// autre programme sans que notre fil l'ait déjà vu.
    fn a_nous<'e>(&self, e: &'e Etat) -> Rep<Option<&'e [Forme]>> {
        let Some(formes) = &e.contenu else { return Ok(None) };
        let nous = self.s.c.get_selection_owner(self.s.a.CLIPBOARD)?.reply()?.owner == self.fenetre;
        Ok(nous.then_some(formes))
    }

    fn prendre(&self, e: &mut Etat, formes: Vec<Forme>) -> Rep<Offre> {
        self.s.c.set_selection_owner(self.fenetre, self.s.a.CLIPBOARD, CURRENT_TIME)?;
        if self.s.c.get_selection_owner(self.s.a.CLIPBOARD)?.reply()?.owner != self.fenetre {
            return Err(Panne("le presse-papiers a été refusé par le serveur X".into()));
        }
        e.offre += 1;
        (e.visee, e.remuee) = (None, Some(Instant::now()));
        e.contenu = Some(formes);
        self.change.notify_all();
        Ok(Offre(e.offre))
    }

    fn lacher(&self, e: &mut Etat) -> Rep<()> {
        self.s.c.set_selection_owner(NONE, self.s.a.CLIPBOARD, CURRENT_TIME)?;
        self.s.c.sync()?;
        e.contenu = None;
        self.change.notify_all();
        Ok(())
    }

    fn servir(&self) -> Rep<()> {
        let mut envois: Vec<Envoi> = Vec::new();
        loop {
            match self.s.c.wait_for_event()? {
                Event::SelectionRequest(r) => {
                    // Une demande ratée (fenêtre disparue) n'arrête pas le service.
                    if let Some(e) = self.repondre(&r)? {
                        envois.retain(|v| (v.fenetre, v.propriete) != (e.fenetre, e.propriete) && v.debut.elapsed() < Duration::from_secs(60));
                        envois.push(e);
                    }
                }
                Event::SelectionClear(c) if c.selection == self.s.a.CLIPBOARD => {
                    let mut e = self.etat();
                    // Repris par nous entre-temps : l'événement est ancien.
                    if self.s.c.get_selection_owner(self.s.a.CLIPBOARD)?.reply()?.owner != self.fenetre {
                        e.contenu = None;
                        self.change.notify_all();
                    }
                }
                Event::PropertyNotify(p) if p.state == Property::DELETE => {
                    if let Some(i) = envois.iter().position(|v| (v.fenetre, v.propriete) == (p.window, p.atom)) {
                        if self.continuer(&mut envois[i])? {
                            envois.remove(i);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Répond à une lecture. Rend l'envoi à poursuivre si le contenu est gros.
    fn repondre(&self, r: &SelectionRequestEvent) -> Rep<Option<Envoi>> {
        let a = &self.s.a;
        let mut e = self.etat();
        let formes = e.contenu.as_deref().filter(|_| r.selection == a.CLIPBOARD).unwrap_or_default();
        // Vieux programmes : pas de propriété donnée, la forme en tient lieu.
        let propriete = if r.property == NONE { r.target } else { r.property };
        let mut envoi = None;
        let mut donne = true;
        if r.target == a.TARGETS && !formes.is_empty() {
            let mut cibles = vec![a.TARGETS];
            cibles.extend(formes.iter().map(|f| f.cible));
            self.s.c.change_property32(PropMode::REPLACE, r.requestor, propriete, AtomEnum::ATOM, &cibles)?;
        } else if let Some(f) = formes.iter().find(|f| f.cible == r.target).cloned() {
            let texte = [a.UTF8_STRING, a.TEXTE_UTF8, a.TEXT, AtomEnum::STRING.into()].contains(&f.cible);
            let prouve = texte
                && match e.visee {
                    Some(Visee::Fenetre(v)) => self.meme_programme(r.requestor, v),
                    Some(Visee::Quiconque) => true,
                    None => false,
                };
            e.remuee = Some(Instant::now());
            let offre = e.offre;
            if f.octets.len() <= MORCEAU {
                self.ecrire(r.requestor, propriete, PropMode::REPLACE, &f, &f.octets)?;
                if prouve {
                    e.lue = offre;
                }
            } else {
                self.s.c.change_window_attributes(r.requestor, &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE))?;
                self.s.c.change_property32(PropMode::REPLACE, r.requestor, propriete, a.INCR, &[f.octets.len() as u32])?;
                envoi = Some(Envoi { fenetre: r.requestor, propriete, forme: f, fait: 0, preuve: prouve.then_some(offre), debut: Instant::now() });
            }
        } else {
            donne = false;
        }
        let reponse = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: r.time,
            requestor: r.requestor,
            selection: r.selection,
            target: r.target,
            property: if donne { propriete } else { NONE },
        };
        self.s.c.send_event(false, r.requestor, EventMask::NO_EVENT, reponse)?;
        self.s.c.flush()?;
        self.change.notify_all();
        Ok(envoi)
    }

    /// Morceau suivant ; un morceau vide dit la fin. Vrai : terminé.
    fn continuer(&self, v: &mut Envoi) -> Rep<bool> {
        let fin = (v.fait + MORCEAU).min(v.forme.octets.len());
        self.ecrire(v.fenetre, v.propriete, PropMode::REPLACE, &v.forme, &v.forme.octets[v.fait..fin])?;
        self.s.c.flush()?;
        let vide = v.fait == fin;
        v.fait = fin;
        if vide {
            let mut e = self.etat();
            if let Some(offre) = v.preuve.filter(|o| *o == e.offre) {
                e.lue = offre;
                self.change.notify_all();
            }
        }
        Ok(vide)
    }

    fn ecrire(&self, fenetre: Window, propriete: Atom, mode: PropMode, f: &Forme, octets: &[u8]) -> Rep<()> {
        let n = octets.len() / usize::from(f.format / 8);
        self.s.c.change_property(mode, fenetre, propriete, f.genre, f.format, n as u32, octets)?;
        Ok(())
    }

    /// Même connexion, ou même processus (LibreOffice lit par une seconde connexion).
    fn meme_programme(&self, a: Window, b: Window) -> bool {
        self.s.meme_client(a, b) || self.s.pid(a).is_some_and(|p| self.s.pid(b) == Some(p))
    }
}

/// Forme calculée d'après l'image elle-même par GTK, Qt ou un navigateur, et par ceux qui la collent. Les
/// autres (dessin vectoriel, forme propre à un logiciel) peuvent dire plus, et sont toujours gardées.
pub(super) fn conversion_d_image(nom: &str) -> bool {
    const FORMATS: [&str; 38] = [
        "png", "bmp", "x-bmp", "x-ms-bmp", "x-win-bitmap", "jpeg", "jpg", "pjpeg", "tiff", "tif", "ico", "icon", "x-ico", "x-icon", "vnd.microsoft.icon",
        "cur", "icns", "webp", "avif", "heic", "heif", "jxl", "jp2", "jpeg2000", "gif", "pcx", "tga", "sgi", "wbmp", "bw", "rgb", "rgba", "xbm", "xpm",
        "x-xpixmap", "x-qt-image", "x-tga", "x-pcx",
    ];
    let n = nom.to_ascii_lowercase();
    n.strip_prefix("image/").is_some_and(|f| FORMATS.contains(&f) || ["pbm", "pgm", "ppm", "pnm"].iter().any(|p| f.ends_with(p)))
        || n == "application/ico"
        || n == "text/ico"
}

/// Une image est proposée dans une dizaine de formats, tous calculés à la demande : un seul suffit. Le PNG,
/// qui ne perd rien ; sinon le premier annoncé, d'ordinaire l'original.
pub(super) fn image_gardee(noms: &[String]) -> Option<usize> {
    noms.iter().position(|n| n == "image/png").or_else(|| noms.iter().position(|n| conversion_d_image(n)))
}

/// Lecture d'une sélection tenue par un autre programme, sur une connexion à part.
struct Lecture {
    s: Serveur,
    fenetre: Window,
    selection: Atom,
    fin: Instant,
}

impl Lecture {
    fn ouvrir(selection: Atom) -> Rep<Self> {
        let s = Serveur::ouvrir()?;
        let fenetre = petite_fenetre(&s)?;
        Ok(Self { s, fenetre, selection, fin: Instant::now() + REPONSE })
    }

    fn proprietaire(&self) -> Rep<Window> {
        Ok(self.s.c.get_selection_owner(self.selection)?.reply()?.owner)
    }

    fn texte_du_premier_plan(&self) -> Rep<Option<String>> {
        let (p, Some(f)) = (self.proprietaire()?, self.s.active()?) else { return Ok(None) };
        if p == NONE || !(self.s.meme_client(p, f) || self.s.pid(p).is_some_and(|n| self.s.pid(f) == Some(n))) {
            return Ok(None);
        }
        self.texte()
    }

    fn texte(&self) -> Rep<Option<String>> {
        if self.proprietaire()? == NONE {
            return Ok(None);
        }
        let a = &self.s.a;
        for cible in [a.UTF8_STRING, a.TEXTE_UTF8] {
            if let Some(f) = self.convertir(cible)? {
                return Ok(Some(String::from_utf8_lossy(&f.octets).into_owned()));
            }
        }
        Ok(self.convertir(AtomEnum::STRING.into())?.map(|f| latin1(&f.octets)))
    }

    /// Toutes les formes utiles. Vide : rien au presse-papiers.
    fn tout(mut self) -> Rep<Vec<Forme>> {
        if self.proprietaire()? == NONE {
            return Ok(Vec::new());
        }
        let a = self.s.a;
        let Some(cibles) = self.convertir(a.TARGETS)? else {
            // Vieux programme : texte seul.
            return self.convertir(AtomEnum::STRING.into())?.map(|f| vec![f]).ok_or_else(|| Panne("presse-papiers illisible".into()));
        };
        let cibles: Vec<Atom> = cibles.octets.chunks_exact(4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]])).collect();
        let mut noms = Vec::new();
        for c in &cibles {
            noms.push(self.s.c.get_atom_name(*c)?);
        }
        let noms: Vec<String> = noms.into_iter().map(|n| n.reply().map(|n| latin1(&n.name)).unwrap_or_default()).collect();
        let image = image_gardee(&noms);
        let services = [a.TARGETS, a.MULTIPLE, a.TIMESTAMP, a.SAVE_TARGETS, a.DELETE, a.INSERT_SELECTION, a.INSERT_PROPERTY, a.INCR];
        let mut formes: Vec<Forme> = Vec::new();
        let mut taille = 0;
        for (i, cible) in cibles.iter().enumerate() {
            let autre_image = conversion_d_image(&noms[i]) && image != Some(i);
            if services.contains(cible) || autre_image || formes.iter().any(|f| f.cible == *cible) {
                continue;
            }
            self.fin = Instant::now() + REPONSE;
            if let Some(f) = self.convertir(*cible)? {
                taille += f.octets.len();
                if taille > LIMITE {
                    return Err(Panne("contenu du presse-papiers trop gros pour être mis de côté".into()));
                }
                formes.push(f);
            }
        }
        if formes.is_empty() {
            return Err(Panne("contenu du presse-papiers illisible".into()));
        }
        Ok(formes)
    }

    /// None : le programme n'a pas cette forme. Erreur : il ne répond pas.
    fn convertir(&self, cible: Atom) -> Rep<Option<Forme>> {
        let (c, p) = (&self.s.c, self.s.a.SOOAVOICE_LECTURE);
        c.delete_property(self.fenetre, p)?;
        c.convert_selection(self.fenetre, self.selection, cible, p, CURRENT_TIME)?;
        c.flush()?;
        let muet = || Panne("le programme qui tient le presse-papiers ne répond pas".into());
        loop {
            match self.s.attendre(self.fin)?.ok_or_else(muet)? {
                Event::SelectionNotify(n) if n.requestor == self.fenetre && n.target == cible => {
                    if n.property == NONE {
                        return Ok(None);
                    }
                    break;
                }
                _ => {}
            }
        }
        // Les changements de propriété déjà arrivés parlent de la réponse elle-même.
        self.s.vider();
        let lue = c.get_property(true, self.fenetre, p, AtomEnum::ANY, 0, u32::MAX / 4)?.reply()?;
        if lue.type_ != self.s.a.INCR {
            return Ok(Some(Forme { cible, genre: lue.type_, format: lue.format.max(8), octets: lue.value.into() }));
        }
        // Par morceaux : chacun est effacé pour demander le suivant, le dernier est vide.
        let mut octets = Vec::new();
        let mut fin = Instant::now() + REPONSE;
        loop {
            match self.s.attendre(fin)?.ok_or_else(muet)? {
                Event::PropertyNotify(n) if n.window == self.fenetre && n.atom == p && n.state == Property::NEW_VALUE => {
                    let m = c.get_property(true, self.fenetre, p, AtomEnum::ANY, 0, u32::MAX / 4)?.reply()?;
                    if m.type_ == NONE {
                        continue;
                    }
                    if m.value.is_empty() {
                        return Ok(Some(Forme { cible, genre: m.type_, format: m.format.max(8), octets: octets.into() }));
                    }
                    octets.extend_from_slice(&m.value);
                    if octets.len() > LIMITE {
                        return Err(Panne("contenu du presse-papiers trop gros".into()));
                    }
                    fin = Instant::now() + REPONSE;
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attente_des_gestionnaires() {
        let t = Instant::now();
        let il_y_a = |ms| t.checked_sub(Duration::from_millis(ms));
        assert_eq!(a_attendre(None, t), None);
        assert!(a_attendre(il_y_a(0), t).is_some_and(|d| d <= CALME && d > CALME / 2));
        assert!(a_attendre(il_y_a(150), t).is_some(), "un gestionnaire peut lire un peu après la copie");
        assert_eq!(a_attendre(il_y_a(400), t), None);
        assert_eq!(a_attendre(il_y_a(0), il_y_a(1000).unwrap()), None, "lectures sans fin : on n'attend plus");
    }

    #[test]
    fn seules_les_conversions_d_image_sont_ecartees() {
        for n in ["image/png", "image/bmp", "image/x-MS-bmp", "image/jpeg", "image/ppm", "text/ico"] {
            assert!(conversion_d_image(n), "{n}");
        }
        for n in ["image/svg+xml", "image/x-inkscape-svg", "image/x-xcf", "image/vnd.adobe.photoshop", "text/html", "UTF8_STRING", ""] {
            assert!(!conversion_d_image(n), "{n}");
        }
        let g = |l: &[&str]| image_gardee(&l.iter().map(|n| n.to_string()).collect::<Vec<_>>());
        assert_eq!(g(&["image/bmp", "image/x-inkscape-svg", "image/png"]), Some(2));
        assert_eq!(g(&["TARGETS", "image/svg+xml", "image/webp", "image/bmp"]), Some(2));
        assert_eq!(g(&["image/svg+xml", "text/html"]), None);
    }
}

//! Frappe sous X11, par XTEST.
//!
//! Un caractère présent sur le clavier est tapé par sa vraie touche, avec Maj ou AltGr s'il le faut. Un
//! caractère absent (ê, œ, ✓…) est posé le temps de la phrase sur une touche libre, que [`Pret`] rend
//! ensuite, même après une erreur. Avant chaque caractère, d'un seul tenant avec lui : même fenêtre, même
//! disposition, aucune touche de modification tenue.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xkb::{self, ConnectionExt as _, KeySymMap, KeyType};
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt as _, EventMask, Keycode, ModMask, Window, KEY_PRESS_EVENT, KEY_RELEASE_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;

use super::serveur::{Exclusif, Panne, Rep, Serveur};
use super::{presse_papiers, saisies, Bureau, Fenetre, Touche, AUCUNE_FENETRE, MENU_OUVERT, TOUCHE_TENUE};
use crate::keymap::{keysym_to_char, XK_RETURN, XK_TAB};
use crate::portal::{XK_BACKSPACE, XK_CONTROL_L, XK_SHIFT_L};

const XK_SHIFT_R: u32 = 0xffe2;
const XK_NUM_LOCK: u32 = 0xff7f;
const XK_ALTGR: u32 = 0xfe03; // ISO_Level3_Shift

const MAJ: u16 = 1;
const VERR_MAJ: u16 = 2;
const CTRL: u16 = 4;

const AUTRE_FENETRE: &str = "la fenêtre active a changé";

/// Entre deux touches : en dessous, des applications perdent ou inversent des caractères (relais).
const DELAI: Duration = Duration::from_millis(8);
/// Attente de l'application, une fois les touches libres posées puis avant de les reprendre.
const ATTENTE: Duration = Duration::from_secs(2);
/// La même attente, quand l'application ne sait pas répondre.
const ATTENTE_MUETTE: Duration = Duration::from_millis(300);

/// Un menu qui se ferme ou un changement de fenêtre laissent un instant sans fenêtre connue.
const SANS_FENETRE_MAX: Duration = Duration::from_millis(50);
/// Verr. Maj enfoncée pendant la frappe : le temps que l'utilisateur la relâche.
const VERR_MAJ_MAX: Duration = Duration::from_secs(1);

/// Une touche, et les modificateurs à tenir pour ce caractère.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Appui {
    code: Keycode,
    mods: u16,
}

/// Disposition active.
#[derive(Debug, Clone, Default)]
struct Clavier {
    groupe: u8,
    caracteres: HashMap<char, Appui>,
    /// Entrée, Tab, Retour arrière.
    fixes: HashMap<u32, Keycode>,
    libres: Vec<Keycode>,
    /// Modificateur, et la touche qui l'active.
    maj: Option<Keycode>,
    ctrl: Option<Keycode>,
    altgr: Option<(u16, Keycode)>,
    /// Touche de la lettre V, C : dans un autre groupe si l'actif n'est pas latin.
    lettres: HashMap<char, Keycode>,
}

/// Modificateurs tenus par `code`, d'après la table « huit modificateurs, `par` touches chacun ».
fn mods_de(table: &[Keycode], par: usize, code: Keycode) -> u16 {
    table.chunks(par.max(1)).enumerate().filter(|(_, t)| t.contains(&code)).fold(0, |m, (i, _)| m | 1 << i)
}

/// Rang du groupe `actif` pour une touche qui en a peut-être moins (règle XKB). None : touche vide.
fn groupe_de(info: u8, actif: u8) -> Option<usize> {
    let n = info & 0x0f;
    if n == 0 {
        return None;
    }
    Some(usize::from(match info & 0xc0 {
        _ if actif < n => actif,
        0x40 => n - 1,
        0x80 => Some((info >> 4) & 3).filter(|g| *g < n).unwrap_or(0),
        _ => actif % n,
    }))
}

/// Modificateurs qui mènent au niveau `niveau`, parmi Maj et AltGr seulement.
fn mods_du_niveau(genre: &KeyType, niveau: u8, altgr: u16) -> Option<u16> {
    let permis = MAJ | altgr;
    // Un bit que le type ne regarde pas ne change rien ; absent de la table, un état mène au niveau 0.
    let niveau_de = |mods: u16| {
        let vus = mods & u16::from(genre.mods_mask);
        genre.map.iter().find(|e| e.active && u16::from(e.mods_mask) == vus).map_or(0, |e| e.level)
    };
    [0, MAJ, altgr, permis].into_iter().find(|m| niveau_de(*m) == niveau)
}

impl Clavier {
    fn lire(s: &Serveur) -> Rep<Self> {
        let clavier = xkb::ID::USE_CORE_KBD.into();
        let etat = s.c.xkb_get_state(clavier)?;
        let voulu = xkb::MapPart::KEY_TYPES | xkb::MapPart::KEY_SYMS;
        let carte = s.c.xkb_get_map(clavier, voulu, 0u16.into(), 0, 0, 0, 0, 0, 0, 0, 0, 0u16.into(), 0, 0, 0, 0, 0, 0)?;
        let mods = s.c.get_modifier_mapping()?;
        let (etat, carte, mods) = (etat.reply()?, carte.reply()?, mods.reply()?);
        let illisible = || Panne("disposition du clavier illisible".into());
        let types = carte.map.types_rtrn.ok_or_else(illisible)?;
        let touches = carte.map.syms_rtrn.ok_or_else(illisible)?;
        Ok(Self::nouveau(etat.group.into(), carte.first_key_sym, &touches, carte.first_type, &types, &mods.keycodes, mods.keycodes_per_modifier().into()))
    }

    fn nouveau(groupe: u8, premiere: Keycode, touches: &[KeySymMap], premier_type: u8, types: &[KeyType], mods: &[Keycode], par: usize) -> Self {
        let mut k = Self { groupe, ..Default::default() };
        let code = |i: usize| premiere.wrapping_add(i as u8);
        // Les touches de modification d'abord : les niveaux en dépendent.
        for (i, t) in touches.iter().enumerate() {
            let m = mods_de(mods, par, code(i));
            match t.syms.first() {
                Some(&(XK_SHIFT_L | XK_SHIFT_R)) if m & MAJ != 0 => k.maj = k.maj.or(Some(code(i))),
                Some(&XK_CONTROL_L) if m & CTRL != 0 => k.ctrl = k.ctrl.or(Some(code(i))),
                Some(&XK_ALTGR) if m & !0xff == 0 && m.count_ones() == 1 && m > CTRL => k.altgr = k.altgr.or(Some((m, code(i)))),
                _ => {}
            }
        }
        let altgr = k.altgr.map_or(0, |a| a.0);
        for (i, t) in touches.iter().enumerate() {
            let code = code(i);
            if t.syms.iter().all(|s| *s == 0) {
                if mods_de(mods, par, code) == 0 {
                    k.libres.push(code);
                }
                continue;
            }
            let largeur = usize::from(t.width);
            for syms in t.syms.chunks(largeur.max(1)) {
                if let Some(c) = syms.first().and_then(|s| keysym_to_char(*s)).filter(char::is_ascii_lowercase) {
                    k.lettres.entry(c).or_insert(code);
                }
            }
            let Some(g) = groupe_de(t.group_info, groupe) else { continue };
            let Some(genre) = types.get(usize::from(t.kt_index[g]).wrapping_sub(premier_type.into())) else { continue };
            for niveau in 0..largeur {
                let Some(&sym) = t.syms.get(g * largeur + niveau) else { break };
                let Some(m) = mods_du_niveau(genre, niveau as u8, altgr) else { continue };
                if m == 0 && matches!(sym, XK_RETURN | XK_TAB | XK_BACKSPACE) {
                    k.fixes.entry(sym).or_insert(code);
                }
                let Some(c) = keysym_to_char(sym) else { continue };
                // La touche la plus simple : sans modificateur, puis Maj, puis AltGr.
                let nouveau = Appui { code, mods: m };
                let a = k.caracteres.entry(c).or_insert(nouveau);
                if nouveau.mods < a.mods {
                    *a = nouveau;
                }
            }
        }
        // La lettre de la disposition active l'emporte (AZERTY : V est au même endroit, A non).
        for (c, a) in &k.caracteres {
            if c.is_ascii_lowercase() && a.mods == 0 {
                k.lettres.insert(*c, a.code);
            }
        }
        k
    }

    /// Caractères du texte sans touche, une fois chacun.
    fn absents(&self, texte: &str) -> Vec<char> {
        let mut v: Vec<char> = Vec::new();
        for c in texte.chars() {
            if !c.is_control() && !self.caracteres.contains_key(&c) && !v.contains(&c) {
                v.push(c);
            }
        }
        v
    }

    fn codes(&self, mods: u16) -> Vec<Keycode> {
        let mut v = Vec::new();
        v.extend(self.ctrl.filter(|_| mods & CTRL != 0));
        v.extend(self.maj.filter(|_| mods & MAJ != 0));
        v.extend(self.altgr.filter(|a| mods & a.0 != 0).map(|a| a.1));
        v
    }
}

/// Symboles tapables quel que soit le groupe actif (« fr » et « us », par exemple), sans modificateur ou avec
/// Maj. Sous Wayland, le groupe actif n'est pas connu : XWayland ne l'apprend que si sa fenêtre est devant.
pub(super) fn symboles_de_tous_les_groupes(s: &Serveur) -> Rep<Vec<u32>> {
    s.c.xkb_use_extension(1, 0)?.reply()?;
    // XWayland ne recopie la disposition du bureau sur le clavier principal qu'à sa première touche : avant,
    // celui-ci est encore « us ». Celle de son propre appareil est toujours la bonne ; il n'existe pas tant
    // que le bureau n'a aucun clavier.
    s.c.xinput_xi_query_version(2, 2)?.reply()?;
    let appareils = s.c.xinput_xi_query_device(xinput::Device::ALL)?.reply()?.infos;
    let clavier = appareils.iter().find(|d| d.type_ == xinput::DeviceType::SLAVE_KEYBOARD && d.name.starts_with(b"xwayland-keyboard"));
    let clavier = clavier.ok_or_else(|| Panne("aucun clavier".into()))?.deviceid;
    let voulu = xkb::MapPart::KEY_TYPES | xkb::MapPart::KEY_SYMS;
    let carte = s.c.xkb_get_map(clavier, voulu, 0u16.into(), 0, 0, 0, 0, 0, 0, 0, 0, 0u16.into(), 0, 0, 0, 0, 0, 0)?.reply()?;
    let illisible = || Panne("disposition du clavier illisible".into());
    let types = carte.map.types_rtrn.ok_or_else(illisible)?;
    Ok(communs(&carte.map.syms_rtrn.ok_or_else(illisible)?, carte.first_type, &types))
}

fn communs(touches: &[KeySymMap], premier_type: u8, types: &[KeyType]) -> Vec<u32> {
    let groupes = touches.iter().map(|t| t.group_info & 0x0f).max().unwrap_or(0);
    let du_groupe = |actif| {
        let mut v = std::collections::BTreeSet::new();
        for t in touches {
            let Some(g) = groupe_de(t.group_info, actif) else { continue };
            let Some(genre) = types.get(usize::from(t.kt_index[g]).wrapping_sub(premier_type.into())) else { continue };
            let largeur = usize::from(t.width);
            for niveau in 0..largeur {
                if mods_du_niveau(genre, niveau as u8, 0).is_some() {
                    v.extend(t.syms.get(g * largeur + niveau).filter(|s| **s != 0));
                }
            }
        }
        v
    };
    (0..groupes).map(du_groupe).reduce(|a, b| &a & &b).unwrap_or_default().into_iter().collect()
}

fn symbole(c: char) -> u32 {
    match c as u32 {
        n @ (0x20..=0x7e | 0xa0..=0xff) => n,
        n => 0x0100_0000 | n,
    }
}

/// Touches libres prêtées à des caractères absents du clavier ; rendues à la fin, quoi qu'il arrive.
struct Pret {
    s: Serveur,
    cible: Window,
    touches: Vec<(Keycode, u32)>,
    tours: u32,
}

impl Pret {
    /// `absents` et `libres` : autant de touches que de caractères au moins, vérifié par l'appelant.
    fn poser(cible: Window, absents: &[char], libres: &[Keycode]) -> Rep<Self> {
        let s = Serveur::ouvrir()?;
        // Les réponses des applications arrivent à la fenêtre racine.
        s.c.change_window_attributes(s.racine, &ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY))?;
        let mut p = Self { s, cible, touches: Vec::new(), tours: 0 };
        // Les dernières d'abord : les premières servent parfois à des touches spéciales.
        for (c, code) in absents.iter().zip(libres.iter().rev()) {
            let sym = symbole(*c);
            // Inscrite avant d'être posée : une panne ici est défaite aussi.
            p.touches.push((*code, sym));
            p.s.c.change_keyboard_mapping(1, *code, 2, &[sym, sym])?;
        }
        p.s.c.sync()?;
        p.laisser_lire();
        Ok(p)
    }

    /// Attend que l'application ait traité tout ce qui lui a été envoyé : elle lit la disposition au
    /// moment où elle traite une touche, pas au moment où elle la reçoit.
    fn laisser_lire(&mut self) {
        self.tours += 1;
        let debut = Instant::now();
        if self.ping(debut + ATTENTE).unwrap_or(false) {
            // D'autres programmes (méthode de saisie) suivent la même disposition.
            std::thread::sleep(Duration::from_millis(20));
        } else {
            std::thread::sleep((debut + ATTENTE_MUETTE).saturating_duration_since(Instant::now()));
        }
    }

    /// Faux : l'application ne sait pas répondre, ou ne l'a pas fait à temps.
    fn ping(&self, fin: Instant) -> Rep<bool> {
        let (s, a) = (&self.s, &self.s.a);
        let r = s.c.get_property(false, self.cible, a.WM_PROTOCOLS, x11rb::protocol::xproto::AtomEnum::ATOM, 0, 32)?.reply()?;
        if !r.value32().is_some_and(|mut v| v.any(|p| p == a._NET_WM_PING)) {
            return Ok(false);
        }
        // Reconnaissable : le gestionnaire de fenêtres envoie aussi les siens.
        let numero = 0x5356_0000 | self.tours;
        let m = ClientMessageEvent::new(32, self.cible, a.WM_PROTOCOLS, [a._NET_WM_PING, numero, self.cible, 0, 0]);
        s.c.send_event(false, self.cible, EventMask::NO_EVENT, m)?;
        s.c.flush()?;
        while let Some(e) = s.attendre(fin)? {
            if let Event::ClientMessage(m) = e {
                let d = m.data.as_data32();
                if m.window == s.racine && d[0] == a._NET_WM_PING && d[1] == numero && d[2] == self.cible {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn rendre(&self) -> Rep<()> {
        for &(code, sym) in &self.touches {
            // La disposition a pu être changée entre-temps : seul notre caractère est retiré.
            let r = self.s.c.get_keyboard_mapping(code, 1)?.reply()?;
            if r.keysyms.first() == Some(&sym) {
                let vides = vec![0; usize::from(r.keysyms_per_keycode)];
                self.s.c.change_keyboard_mapping(1, code, r.keysyms_per_keycode, &vides)?;
            }
        }
        self.s.c.sync()?;
        Ok(())
    }
}

impl Drop for Pret {
    fn drop(&mut self) {
        self.laisser_lire();
        let _ = self.rendre();
    }
}

/// Verr. Maj, levé le temps de la frappe : il changerait la casse. À la fin, il est remis comme
/// l'utilisateur l'a laissé, y compris s'il a pressé la touche entre-temps.
struct SansVerrMaj<'a>(&'a Serveur, Cell<bool>);

impl<'a> SansVerrMaj<'a> {
    fn lever(s: &'a Serveur, mods_verrouilles: ModMask) -> Rep<Self> {
        let mis = u16::from(mods_verrouilles) & VERR_MAJ != 0;
        if mis {
            verrouiller(s, false)?;
        }
        Ok(Self(s, Cell::new(mis)))
    }

    /// L'utilisateur vient de presser Verr. Maj, que nous avions levé : son choix s'inverse.
    fn relever(&self) -> Rep<()> {
        verrouiller(self.0, false)?;
        self.1.set(!self.1.get());
        Ok(())
    }
}

impl Drop for SansVerrMaj<'_> {
    fn drop(&mut self) {
        if self.1.get() {
            let _ = verrouiller(self.0, true);
        }
    }
}

fn verrouiller(s: &Serveur, mis: bool) -> Rep<()> {
    let m = if mis { VERR_MAJ } else { 0 };
    s.c.xkb_latch_lock_state(xkb::ID::USE_CORE_KBD.into(), VERR_MAJ.into(), m.into(), false, 0.into(), 0u16.into(), false, 0)?;
    s.c.sync()?;
    Ok(())
}

pub struct X11 {
    s: Serveur,
    /// Une seule frappe à la fois.
    frappe: Mutex<()>,
}

/// Connexion de tout le processus. Erreur : pas d'écran X, ou trop pauvre pour taper.
pub fn x11() -> &'static Result<X11, String> {
    static X: OnceLock<Result<X11, String>> = OnceLock::new();
    X.get_or_init(|| X11::ouvrir().map_err(|p| p.0))
}

/// Raisons d'arrêt, vérifiées avant chaque touche.
struct Garde<'a> {
    cible: Window,
    groupe: u8,
    speciaux: u16,
    /// Présent quand la casse compte.
    verr: Option<&'a SansVerrMaj<'a>>,
}

/// Ce qui passe tout seul en un instant.
enum Attente {
    SansFenetre,
    VerrMaj,
}

impl X11 {
    fn ouvrir() -> Rep<Self> {
        let s = Serveur::ouvrir()?;
        s.c.xtest_get_version(2, 2)?.reply().map_err(|_| Panne("extension XTEST absente : frappe impossible".into()))?;
        if !s.c.xkb_use_extension(1, 0)?.reply().is_ok_and(|r| r.supported) {
            return Err(Panne("extension XKB absente : disposition du clavier illisible".into()));
        }
        Ok(Self { s, frappe: Mutex::new(()) })
    }

    fn seul(&self) -> MutexGuard<'_, ()> {
        self.frappe.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn tapable(&self, texte: &str) -> bool {
        Clavier::lire(&self.s).is_ok_and(|k| k.absents(texte).len() <= k.libres.len())
    }

    pub fn menu_ouvert(&self) -> Option<bool> {
        self.s.menu_ouvert().ok()
    }

    pub fn est_du_bureau(&self, id: u64) -> Option<bool> {
        self.s.est_du_bureau(id.try_into().ok()?).ok()
    }

    pub fn fenetres(&self) -> Vec<Fenetre> {
        let active = self.s.active().ok().flatten();
        let liste = self.s.liste().unwrap_or_default();
        let ordre = active.into_iter().chain(liste.into_iter().filter(|f| Some(*f) != active));
        ordre.filter_map(|f| self.s.decrire(f).ok()).collect()
    }

    /// Bits de Ctrl, Alt, Maj, Super et AltGr : tous sauf ceux de Verr. Maj et Verr. Num.
    fn speciaux(&self) -> Rep<u16> {
        let mods = self.s.c.get_modifier_mapping()?.reply()?;
        let setup = self.s.c.setup();
        let t = self.s.c.get_keyboard_mapping(setup.min_keycode, setup.max_keycode - setup.min_keycode + 1)?.reply()?;
        let par = usize::from(t.keysyms_per_keycode).max(1);
        let num = t
            .keysyms
            .chunks(par)
            .enumerate()
            .filter(|(_, s)| s.contains(&XK_NUM_LOCK))
            .fold(0, |m, (i, _)| m | mods_de(&mods.keycodes, mods.keycodes_per_modifier().into(), setup.min_keycode + i as u8));
        Ok(0xff & !VERR_MAJ & !num)
    }

    fn garde(&self, cible: Window, clavier: &Clavier) -> Rep<Garde<'static>> {
        Ok(Garde { cible, groupe: clavier.groupe, speciaux: self.speciaux()?, verr: None })
    }

    /// La fenêtre contrôlée par l'appelant est toujours au premier plan.
    fn cible(&self, voulue: u64) -> Result<Window, String> {
        match self.s.active().map_err(|p| p.0)? {
            None => Err(AUCUNE_FENETRE.into()),
            Some(f) if u64::from(f) != voulue => Err(AUTRE_FENETRE.into()),
            Some(f) => Ok(f),
        }
    }

    /// None : la touche peut partir.
    fn verifier(&self, g: &Garde) -> Result<Option<Attente>, String> {
        let etat = self.s.c.xkb_get_state(xkb::ID::USE_CORE_KBD.into()).map_err(|e| Panne::from(e).0)?;
        let active = self.s.active_maintenant().map_err(|p| p.0)?;
        let etat = etat.reply().map_err(|e| Panne::from(e).0)?;
        let mods = u16::from(etat.mods);
        if active.is_some_and(|a| a.0 != g.cible) {
            return Err(AUTRE_FENETRE.into());
        }
        if mods & g.speciaux != 0 {
            return Err(TOUCHE_TENUE.into());
        }
        if u8::from(etat.group) != g.groupe {
            return Err("la disposition du clavier a changé".into());
        }
        if active.is_none() {
            return Ok(Some(Attente::SansFenetre));
        }
        if let Some(v) = g.verr.filter(|_| mods & VERR_MAJ != 0) {
            if u16::from(etat.locked_mods) & VERR_MAJ != 0 {
                v.relever().map_err(|p| p.0)?;
            }
            // Tant qu'elle est enfoncée, la touche agit encore.
            if u16::from(etat.base_mods) & VERR_MAJ != 0 {
                return Ok(Some(Attente::VerrMaj));
            }
        }
        Ok(None)
    }

    fn refuser_menu(&self) -> Result<(), String> {
        if self.s.menu_ouvert().map_err(|p| p.0)? { Err(MENU_OUVERT.into()) } else { Ok(()) }
    }

    fn evenement(&self, genre: u8, code: Keycode) -> Rep<()> {
        self.s.c.xtest_fake_input(genre, code, 0, self.s.racine, 0, 0, 0)?;
        Ok(())
    }

    /// Vérifie et appuie sans que rien ne bouge entre les deux, puis contrôle l'état du moment même de
    /// l'appui. Erreur : la touche n'est pas partie, ou un Ctrl pris à l'instant en a fait un raccourci.
    fn appuyer(&self, k: &Clavier, g: &Garde, a: Appui) -> Result<(), String> {
        let debut = Instant::now();
        loop {
            let seul = Exclusif::prendre(&self.s).map_err(|p| p.0)?;
            let (delai, raison) = match self.verifier(g)? {
                None => {
                    let mods = self.envoyer(k, a).map_err(|p| p.0)?;
                    return if mods & g.speciaux & !a.mods != 0 { Err(TOUCHE_TENUE.into()) } else { Ok(()) };
                }
                Some(Attente::SansFenetre) => (SANS_FENETRE_MAX, AUTRE_FENETRE),
                Some(Attente::VerrMaj) => (VERR_MAJ_MAX, "la touche Verr. Maj est tenue"),
            };
            drop(seul);
            if debut.elapsed() > delai {
                return Err(raison.into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Modificateurs, touche, puis tout relâché, d'un seul envoi. Rend les modificateurs tenus pendant l'appui.
    fn envoyer(&self, k: &Clavier, a: Appui) -> Rep<u16> {
        let mut codes = k.codes(a.mods);
        codes.push(a.code);
        saisies::annoncer(&codes);
        // Chaque appui a son relâchement, même si l'un des envois échoue.
        let appuis = codes.iter().try_for_each(|c| self.evenement(KEY_PRESS_EVENT, *c));
        let etat = self.s.c.xkb_get_state(xkb::ID::USE_CORE_KBD.into());
        let relaches = codes.iter().rev().map(|c| self.evenement(KEY_RELEASE_EVENT, *c)).fold(Ok(()), Rep::and);
        self.s.c.sync()?;
        appuis.and(relaches)?;
        Ok(etat?.reply()?.mods.into())
    }

    fn taper(&self, voulue: u64, texte: &str, tapes: &mut usize) -> Result<(), String> {
        let en_texte = |p: Panne| p.0;
        self.s.vider();
        let cible = self.cible(voulue)?;
        let k = Clavier::lire(&self.s).map_err(en_texte)?;
        let mut garde = self.garde(cible, &k).map_err(en_texte)?;
        self.verifier(&garde)?;
        self.refuser_menu()?;
        // Dernière protection : jamais de fin de ligne ni de tabulation dans un terminal.
        let f = self.s.decrire(cible).map_err(en_texte)?;
        let processus = std::fs::read_to_string(format!("/proc/{}/comm", f.pid)).unwrap_or_default();
        let noms = [f.classe.as_str(), processus.trim()];
        // Programme sans nom : dans le doute, un terminal.
        let terminal = super::est_terminal(&noms) || noms.iter().all(|n| n.is_empty());

        let absents = k.absents(texte);
        if absents.len() > k.libres.len() {
            return Err(format!("« {} » n'est pas sur le clavier et il n'y a plus de touche libre", absents[k.libres.len()]));
        }
        let verrouilles = self.s.c.xkb_get_state(xkb::ID::USE_CORE_KBD.into()).map_err(|e| Panne::from(e).0)?.reply().map_err(|e| Panne::from(e).0)?;
        let verr = SansVerrMaj::lever(&self.s, verrouilles.locked_mods).map_err(en_texte)?;
        garde.verr = Some(&verr);
        let pret = if absents.is_empty() { None } else { Some(Pret::poser(cible, &absents, &k.libres).map_err(en_texte)?) };
        let prete = |c: char| pret.as_ref().and_then(|p| p.touches.iter().find(|t| t.1 == symbole(c))).map(|t| t.0);

        let mut suivant = texte.chars().peekable();
        let mut n = 0usize;
        while let Some(c) = suivant.next() {
            let fixe = |sym| k.fixes.get(&sym).map(|code| Appui { code: *code, mods: 0 }).ok_or("touche absente du clavier");
            let espace = || k.caracteres.get(&' ').copied().ok_or("touche absente du clavier");
            let appui = match c {
                '\r' if suivant.peek() == Some(&'\n') => None,
                '\n' | '\r' | '\t' if terminal => Some(espace()?),
                '\n' => Some(fixe(XK_RETURN)?),
                '\t' => Some(fixe(XK_TAB)?),
                c if c.is_control() => None,
                c => match prete(c) {
                    Some(code) => Some(Appui { code, mods: 0 }),
                    None => Some(*k.caracteres.get(&c).ok_or("caractère sans touche")?),
                },
            };
            if let Some(a) = appui {
                if n > 0 {
                    std::thread::sleep(DELAI);
                }
                // Parcourir les fenêtres coûte plus cher : de temps en temps seulement.
                if n % 16 == 15 {
                    self.refuser_menu()?;
                }
                self.appuyer(&k, &garde, a)?;
                n += 1;
            }
            *tapes += 1;
        }
        Ok(())
    }

    fn presser(&self, voulue: u64, t: Geste, n: usize, faits: &mut usize) -> Result<(), String> {
        let en_texte = |p: Panne| p.0;
        self.s.vider();
        let cible = self.cible(voulue)?;
        let k = Clavier::lire(&self.s).map_err(en_texte)?;
        let fixe = |sym, mods| k.fixes.get(&sym).map(|code| Appui { code: *code, mods }).ok_or("touche absente du clavier");
        let lettre = |c, mods| k.lettres.get(&c).map(|code| Appui { code: *code, mods }).ok_or("touche absente du clavier");
        let appui = match t {
            Geste::Touche(Touche::Entree) => fixe(XK_RETURN, 0)?,
            Geste::Touche(Touche::Coller) => lettre('v', CTRL)?,
            Geste::Touche(Touche::CollerTerminal) => lettre('v', CTRL | MAJ)?,
            Geste::Touche(Touche::Copier) => lettre('c', CTRL)?,
            Geste::Effacer { mots, .. } => fixe(XK_BACKSPACE, if mots { CTRL } else { 0 })?,
        };
        if k.codes(appui.mods).len() != appui.mods.count_ones() as usize {
            return Err("touche Ctrl ou Maj absente du clavier".into());
        }
        let garde = self.garde(cible, &k).map_err(en_texte)?;
        self.verifier(&garde)?;
        self.refuser_menu()?;
        if matches!(t, Geste::Effacer { .. }) && !saisies::demarrer() {
            return Err("frappes de l'utilisateur non suivies : rien n'est effacé".into());
        }
        for i in 0..n {
            if i > 0 {
                std::thread::sleep(DELAI);
                if i % 16 == 0 {
                    self.refuser_menu()?;
                }
            }
            match t {
                Geste::Effacer { vues, .. } if saisies::total() != vues => return Err("frappe ou clic depuis la décision d'effacer".into()),
                Geste::Touche(Touche::Coller | Touche::CollerTerminal) => presse_papiers::armer(cible),
                _ => {}
            }
            self.appuyer(&k, &garde, appui)?;
            *faits += 1;
        }
        Ok(())
    }

    fn gestes(&self, cible: u64, t: Geste, n: usize) -> Result<(), (usize, String)> {
        let _seul = self.seul();
        let mut faits = 0;
        self.presser(cible, t, n, &mut faits).map_err(|e| (faits, e))
    }
}

#[derive(Clone, Copy)]
enum Geste {
    Touche(Touche),
    Effacer { mots: bool, vues: u64 },
}

impl Bureau for X11 {
    fn fenetre(&self) -> Option<Fenetre> {
        self.s.vider();
        let f = self.s.active().ok()??;
        self.s.decrire(f).ok()
    }

    fn modificateurs(&self) -> Option<bool> {
        let speciaux = self.speciaux().ok()?;
        let etat = self.s.c.xkb_get_state(xkb::ID::USE_CORE_KBD.into()).ok()?.reply().ok()?;
        Some(u16::from(etat.mods) & speciaux != 0)
    }

    fn frapper(&self, cible: u64, texte: &str) -> Result<(), (usize, String)> {
        let _seul = self.seul();
        let mut tapes = 0;
        self.taper(cible, texte, &mut tapes).map_err(|e| (tapes, e))
    }

    fn touche(&self, cible: u64, t: Touche, n: usize) -> Result<(), (usize, String)> {
        self.gestes(cible, Geste::Touche(t), n)
    }

    fn effacer(&self, cible: u64, mots: bool, n: usize, vues: u64) -> Result<(), (usize, String)> {
        self.gestes(cible, Geste::Effacer { mots, vues }, n)
    }

    fn inactif_depuis(&self) -> Option<Duration> {
        crate::x11::idle_ms().map(|ms| Duration::from_millis(ms.into()))
    }
}

/// Touche qui ne tape rien seule : Maj, Ctrl, Alt, Super, AltGr, verrouillages.
pub fn est_modificateur(sym: u32) -> bool {
    matches!(sym, XK_SHIFT_L..=0xffee | 0xfe01..=0xfe13 | XK_NUM_LOCK | 0xff7e)
}

/// Ctrl, Alt, Meta, Super, Hyper : la touche suivante est un raccourci.
pub fn ouvre_un_raccourci(sym: u32) -> bool {
    est_modificateur(sym) && matches!(sym, XK_CONTROL_L | 0xffe4 | 0xffe7..=0xffee)
}

#[cfg(test)]
mod tests {
    use super::*;
    use x11rb::protocol::xkb::KTMapEntry;

    fn entree(mods: u16, level: u8) -> KTMapEntry {
        KTMapEntry { active: true, mods_mask: mods.into(), level, mods_mods: 0u16.into(), mods_vmods: 0u16.into() }
    }

    /// Types usuels : une lettre à deux niveaux, une touche à quatre (AltGr = Mod5, 128).
    fn types() -> Vec<KeyType> {
        let t = |mask: u16, map: Vec<KTMapEntry>| KeyType {
            mods_mask: mask.into(),
            mods_mods: 0u16.into(),
            mods_vmods: 0u16.into(),
            num_levels: 4,
            has_preserve: false,
            map,
            preserve: Vec::new(),
        };
        vec![
            t(0, vec![]),
            t(MAJ | VERR_MAJ, vec![entree(MAJ, 1), entree(VERR_MAJ, 1)]),
            t(MAJ | 128, vec![entree(MAJ, 1), entree(128, 2), entree(MAJ | 128, 3)]),
        ]
    }

    fn touche(genre: u8, groupes: u8, largeur: u8, syms: &[u32]) -> KeySymMap {
        KeySymMap { kt_index: [genre; 4], group_info: groupes, width: largeur, syms: syms.to_vec() }
    }

    fn essai(groupe: u8) -> Clavier {
        let c = |c: char| c as u32;
        let touches = [
            touche(0, 1, 1, &[XK_SHIFT_L]),                                        // 8
            touche(0, 1, 1, &[XK_CONTROL_L]),                                      // 9
            touche(0, 1, 1, &[XK_ALTGR]),                                          // 10
            touche(1, 1, 2, &[c('v'), c('V')]),                                    // 11
            touche(2, 1, 4, &[c('e'), c('E'), 0x20ac, 0xa2]),                      // 12
            touche(1, 2, 2, &[c('a'), c('A'), 0x6c6, 0x6e6]),                      // 13 : latin puis cyrillique
            touche(0, 0, 0, &[]),                                                  // 14 : libre
            touche(1, 1, 2, &[0, 0]),                                              // 15 : libre
            touche(0, 1, 1, &[XK_RETURN]),                                         // 16
            touche(0, 1, 1, &[c(' ')]),                                            // 17
            touche(0, 0, 0, &[]),                                                  // 18 : vide, mais modificateur
        ];
        let mut mods = [0u8; 16];
        (mods[0], mods[4], mods[14], mods[15]) = (8, 9, 10, 18);
        Clavier::nouveau(groupe, 8, &touches, 0, &types(), &mods, 2)
    }

    #[test]
    fn caracteres_et_leurs_modificateurs() {
        let k = essai(0);
        let a = |c| k.caracteres.get(&c).copied();
        assert_eq!(a('e'), Some(Appui { code: 12, mods: 0 }));
        assert_eq!(a('E'), Some(Appui { code: 12, mods: MAJ }));
        assert_eq!(a('€'), Some(Appui { code: 12, mods: 128 }));
        assert_eq!(a('¢'), Some(Appui { code: 12, mods: MAJ | 128 }));
        assert_eq!(k.codes(MAJ | 128), [8, 10]);
        assert_eq!(k.fixes.get(&XK_RETURN), Some(&16));
        assert_eq!(k.libres, [14, 15], "une touche de modification n'est jamais prêtée");
        assert_eq!(k.absents("Ee ✓ê✓\n"), ['✓', 'ê']);
    }

    #[test]
    fn disposition_non_latine() {
        let k = essai(1);
        // « a » n'est plus tapable telle quelle, mais Ctrl+A garde sa touche.
        assert_eq!(k.absents("av"), ['a']);
        assert_eq!(k.lettres.get(&'a'), Some(&13));
        assert_eq!(k.lettres.get(&'v'), Some(&11), "une touche à un seul groupe vaut pour tous");
    }

    #[test]
    fn symboles_communs_aux_groupes() {
        let c = |c: char| c as u32;
        let e = touche(2, 1, 4, &[c('e'), c('E'), 0x20ac, 0xa2]);
        let v = communs(std::slice::from_ref(&e), 0, &types());
        assert_eq!(v, [c('E'), c('e')], "sans les niveaux d'AltGr");
        // « q » et « a » échangent leur place entre les deux groupes ; « é » n'est que dans le premier.
        let deux = |s: [char; 4]| touche(1, 2, 2, &s.map(|x| x as u32));
        let v = communs(&[e, deux(['a', 'A', 'q', 'Q']), deux(['q', 'Q', 'a', 'A']), deux(['é', '2', '2', '@'])], 0, &types());
        assert_eq!(v, ['2', 'A', 'E', 'Q', 'a', 'e', 'q'].map(c));
        assert!(communs(&[], 0, &types()).is_empty());
    }

    #[test]
    fn groupes_d_une_touche() {
        assert_eq!(groupe_de(0, 0), None);
        assert_eq!(groupe_de(2, 1), Some(1));
        assert_eq!(groupe_de(2, 2), Some(0), "retour au premier");
        assert_eq!(groupe_de(0x42, 3), Some(1), "le dernier");
        assert_eq!(groupe_de(0x92, 3), Some(1), "celui que la touche désigne");
    }

    #[test]
    fn symboles_unicode() {
        assert_eq!(symbole('é'), 0xe9);
        assert_eq!(symbole('✓'), 0x0100_2713);
        for c in ['é', '✓', '😀', 'œ'] {
            assert_eq!(keysym_to_char(symbole(c)), Some(c));
        }
    }

    #[test]
    fn modificateurs_et_raccourcis() {
        for s in [XK_SHIFT_L, 0xffe5, XK_ALTGR, XK_NUM_LOCK] {
            assert!(est_modificateur(s) && !ouvre_un_raccourci(s), "{s:#x}");
        }
        for s in [XK_CONTROL_L, 0xffe9, 0xffeb] {
            assert!(est_modificateur(s) && ouvre_un_raccourci(s), "{s:#x}");
        }
        for s in [0x61, XK_RETURN, XK_BACKSPACE, 0xff51] {
            assert!(!est_modificateur(s), "{s:#x}");
        }
    }
}

//! Frappes et clics de l'utilisateur, par les événements bruts de XInput2. Rien n'est enregistré : seuls des
//! compteurs avancent.
//!
//! Ne comptent pas : les touches de modification seules, la molette, les clics sur les fenêtres de
//! Sooavoice, et ce que Sooavoice tape lui-même. Le reste compte même s'il est simulé : sur un poste
//! commandé par Synergy ou par un bureau à distance, c'est ainsi qu'arrivent les vraies frappes.
//!
//! Sous Wayland, rien de tout cela n'est visible : seul le temps d'inactivité dit, pour l'espace entre deux
//! phrases, si l'utilisateur a fait quelque chose.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::xinput::{self, ConnectionExt as _, XIEventMask};
use x11rb::protocol::xproto::{ConnectionExt as _, Keycode};
use x11rb::protocol::Event;

use super::clavier::{est_modificateur, ouvre_un_raccourci};
use super::serveur::{Panne, Rep, Serveur};

static TOUCHES: AtomicU64 = AtomicU64::new(0);
static SIMPLES: AtomicU64 = AtomicU64::new(0);
static CLICS: AtomicU64 = AtomicU64::new(0);
static ACTIF: AtomicBool = AtomicBool::new(false);

/// Appuis de Sooavoice pas encore revenus par le serveur.
static ANNONCES: Mutex<VecDeque<(Keycode, Instant)>> = Mutex::new(VecDeque::new());
/// Un appui annoncé qui n'est jamais parti (panne) ne doit pas cacher longtemps une vraie frappe.
const PEREMPTION: Duration = Duration::from_secs(2);

/// Lance le suivi au premier appel ; rend ensuite l'état du moment. Faux : les frappes ne sont pas
/// suivies, donc rien n'est jamais effacé.
pub fn demarrer() -> bool {
    static LANCE: OnceLock<()> = OnceLock::new();
    LANCE.get_or_init(|| {
        if super::x11_entier().is_none() {
            return;
        }
        let (pret, attente) = mpsc::channel();
        let fil = std::thread::Builder::new().name("sv-input".into()).spawn(move || {
            if let Ok(e) = Ecoute::ouvrir() {
                ACTIF.store(true, Ordering::Release);
                let _ = pret.send(());
                let _ = e.suivre();
                // Serveur perdu : plus rien n'est vu.
                ACTIF.store(false, Ordering::Release);
            }
        });
        if fil.is_ok() {
            // Un fil qui échoue ferme le canal : pas d'attente.
            let _ = attente.recv_timeout(Duration::from_secs(3));
        }
    });
    ACTIF.load(Ordering::Acquire)
}

/// Toutes les frappes, raccourcis compris : tant que ce nombre et [`clics`] ne changent pas, le curseur n'a
/// pas bougé.
pub fn touches() -> u64 {
    TOUCHES.load(Ordering::Acquire)
}

/// Les seules frappes sans Ctrl, Alt ni Super (pour l'espace de jonction : un raccourci de Sooavoice
/// ne la casse pas).
pub fn touches_simples() -> u64 {
    SIMPLES.load(Ordering::Acquire)
}

pub fn clics() -> u64 {
    CLICS.load(Ordering::Acquire)
}

/// Frappes et clics : ce que [`super::Bureau::effacer`] compare.
pub fn total() -> u64 {
    touches() + clics()
}

/// Tant que ce nombre ne change pas, la phrase suivante peut se joindre à la précédente. Sous Wayland, tout
/// geste compte, même un mouvement de la souris ; inactivité illisible : il change à chaque lecture.
pub fn jonction() -> u64 {
    if *super::session() != super::Session::Portail {
        return touches_simples() + clics();
    }
    let geste = super::bureau().and_then(|b| b.inactif_depuis()).and_then(|d| Instant::now().checked_sub(d));
    GESTES.lock().unwrap_or_else(|e| e.into_inner()).relever(geste)
}

/// Le bureau compte nos propres touches comme des gestes.
pub(super) fn fin_de_frappe() {
    GESTES.lock().unwrap_or_else(|e| e.into_inner()).ignore = Some(Instant::now());
}

static GESTES: Mutex<Gestes> = Mutex::new(Gestes { nombre: 0, ignore: None });

struct Gestes {
    nombre: u64,
    /// Rien de nouveau avant cet instant : fin de notre frappe, ou dernier geste compté.
    ignore: Option<Instant>,
}

impl Gestes {
    /// Le bureau reçoit nos touches un peu après leur envoi.
    const MARGE: Duration = Duration::from_millis(400);

    fn relever(&mut self, dernier: Option<Instant>) -> u64 {
        let nouveau = match (dernier, self.ignore) {
            (Some(g), Some(t)) => g > t + Self::MARGE,
            _ => true,
        };
        if nouveau {
            self.nombre += 1;
            self.ignore = dernier;
        }
        self.nombre
    }
}

/// À appeler juste avant d'envoyer ces appuis.
pub(super) fn annoncer(codes: &[Keycode]) {
    if ACTIF.load(Ordering::Acquire) {
        let maintenant = Instant::now();
        annonces().extend(codes.iter().map(|c| (*c, maintenant)));
    }
}

fn annonces() -> std::sync::MutexGuard<'static, VecDeque<(Keycode, Instant)>> {
    ANNONCES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Vrai si cet appui est de Sooavoice ; il est alors retiré de la liste.
fn est_de_nous(liste: &mut VecDeque<(Keycode, Instant)>, code: Keycode, maintenant: Instant) -> bool {
    while liste.front().is_some_and(|(_, t)| maintenant.saturating_duration_since(*t) > PEREMPTION) {
        liste.pop_front();
    }
    let place = liste.iter().position(|(c, _)| *c == code);
    place.is_some_and(|i| liste.remove(i).is_some())
}

/// Effet d'un appui sur les compteurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Effet {
    Rien,
    Raccourci,
    Simple,
}

#[derive(Default)]
struct Tenues {
    /// Symboles de chaque touche.
    symboles: HashMap<Keycode, Vec<u32>>,
    raccourci: HashSet<Keycode>,
}

impl Tenues {
    fn appui(&mut self, code: Keycode) -> Effet {
        let premier = self.symboles.get(&code).and_then(|s| s.first()).copied().unwrap_or(0);
        if est_modificateur(premier) {
            if ouvre_un_raccourci(premier) {
                self.raccourci.insert(code);
            }
            Effet::Rien
        } else if self.raccourci.is_empty() {
            Effet::Simple
        } else {
            Effet::Raccourci
        }
    }
}

struct Ecoute {
    s: Serveur,
    /// Appareils des frappes simulées.
    simules: HashSet<u16>,
    tenues: Tenues,
}

impl Ecoute {
    fn ouvrir() -> Rep<Self> {
        let s = Serveur::ouvrir()?;
        // 2.1 au moins : les événements bruts arrivent même quand un menu ou un autre programme tient le clavier.
        let v = s.c.xinput_xi_query_version(2, 2)?.reply()?;
        if (v.major_version, v.minor_version) < (2, 1) {
            return Err(Panne("extension XInput trop ancienne".into()));
        }
        let mut masque = XIEventMask::RAW_KEY_PRESS | XIEventMask::RAW_KEY_RELEASE | XIEventMask::RAW_BUTTON_PRESS;
        if (v.major_version, v.minor_version) >= (2, 2) {
            masque |= XIEventMask::RAW_TOUCH_BEGIN;
        }
        let tous = |mask| xinput::EventMask { deviceid: xinput::Device::ALL_MASTER.into(), mask: vec![mask] };
        // La hiérarchie des appareils ne s'écoute que sur « tous ».
        let ecoutes = [
            tous(masque),
            xinput::EventMask { deviceid: xinput::Device::ALL.into(), mask: vec![XIEventMask::HIERARCHY] },
        ];
        s.c.xinput_xi_select_events(s.racine, &ecoutes)?.check()?;
        let mut e = Self { s, simules: HashSet::new(), tenues: Tenues::default() };
        e.lire_appareils()?;
        e.lire_clavier()?;
        // Touches déjà tenues au départ.
        let tenues = e.s.c.query_keymap()?.reply()?.keys;
        for code in 8..=255u8 {
            if tenues[usize::from(code / 8)] >> (code % 8) & 1 == 1 {
                e.tenues.appui(code);
            }
        }
        Ok(e)
    }

    fn lire_appareils(&mut self) -> Rep<()> {
        let r = self.s.c.xinput_xi_query_device(xinput::Device::ALL)?.reply()?;
        self.simules = r.infos.iter().filter(|d| d.name.windows(5).any(|m| m == b"XTEST")).map(|d| d.deviceid).collect();
        Ok(())
    }

    fn lire_clavier(&mut self) -> Rep<()> {
        let setup = self.s.c.setup();
        let premiere = setup.min_keycode;
        let r = self.s.c.get_keyboard_mapping(premiere, setup.max_keycode - premiere + 1)?.reply()?;
        let par = usize::from(r.keysyms_per_keycode).max(1);
        self.tenues.symboles = r.keysyms.chunks(par).enumerate().map(|(i, s)| (premiere + i as u8, s.to_vec())).collect();
        Ok(())
    }

    fn suivre(mut self) -> Rep<()> {
        loop {
            match self.s.c.wait_for_event()? {
                Event::XinputRawKeyPress(e) => {
                    let Ok(code) = Keycode::try_from(e.detail) else { continue };
                    if self.simules.contains(&e.sourceid) && est_de_nous(&mut annonces(), code, Instant::now()) {
                        continue;
                    }
                    let effet = self.tenues.appui(code);
                    if effet == Effet::Simple {
                        SIMPLES.fetch_add(1, Ordering::AcqRel);
                    }
                    if effet != Effet::Rien {
                        TOUCHES.fetch_add(1, Ordering::AcqRel);
                    }
                }
                Event::XinputRawKeyRelease(e) => {
                    if let Ok(code) = Keycode::try_from(e.detail) {
                        self.tenues.raccourci.remove(&code);
                    }
                }
                // 1 à 3 : les boutons ; 4 à 7 : la molette ; 8 et 9 : précédent et suivant.
                Event::XinputRawButtonPress(e) if !(4..=7).contains(&e.detail) => self.clic(),
                Event::XinputRawTouchBegin(_) => self.clic(),
                Event::XinputHierarchy(_) => self.lire_appareils()?,
                Event::MappingNotify(_) => self.lire_clavier()?,
                _ => {}
            }
        }
    }

    fn clic(&self) {
        // Dans le doute, le clic compte.
        if !self.chez_nous().unwrap_or(false) {
            CLICS.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Le pointeur est sur une fenêtre de Sooavoice.
    fn chez_nous(&self) -> Rep<bool> {
        let mut f = self.s.racine;
        for _ in 0..32 {
            let fille = self.s.c.query_pointer(f)?.reply()?.child;
            if fille == 0 {
                break;
            }
            f = fille;
        }
        Ok(f != self.s.racine && self.s.pid(f) == Some(std::process::id()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seuls_nos_appuis_sont_ignores() {
        let t = Instant::now();
        let mut l = VecDeque::from([(50, t), (38, t), (22, t)]);
        assert!(est_de_nous(&mut l, 50, t));
        assert!(!est_de_nous(&mut l, 24, t), "touche de l'utilisateur au milieu des nôtres");
        assert!(est_de_nous(&mut l, 38, t));
        assert!(est_de_nous(&mut l, 22, t));
        assert!(!est_de_nous(&mut l, 22, t), "une annonce ne sert qu'une fois");
        l.push_back((22, t));
        assert!(!est_de_nous(&mut l, 22, t + PEREMPTION * 2), "annonce périmée");
        assert!(l.is_empty());
    }

    #[test]
    fn gestes_d_apres_l_inactivite() {
        let t = Instant::now();
        let a = |ms| Some(t + Duration::from_millis(ms));
        let mut g = Gestes { nombre: 0, ignore: a(0) };
        assert_eq!(g.relever(a(50)), 0, "nos touches");
        assert_eq!(g.relever(a(3000)), 1);
        assert_eq!(g.relever(a(3000)), 1, "le même geste, relu");
        g.ignore = a(5000);
        assert_eq!(g.relever(a(5010)), 1);
        assert_eq!((g.relever(None), g.relever(None)), (2, 3), "illisible : jamais de jonction");
    }

    #[test]
    fn effet_des_appuis() {
        let symboles = HashMap::from([(37, vec![0xffe3]), (50, vec![0xffe1]), (108, vec![0xfe03]), (38, vec![0x61, 0x41]), (22, vec![0xff08])]);
        let mut t = Tenues { symboles, ..Default::default() };
        assert_eq!(t.appui(50), Effet::Rien);
        assert_eq!(t.appui(38), Effet::Simple, "Maj+A tape une lettre");
        assert_eq!(t.appui(108), Effet::Rien);
        assert_eq!(t.appui(22), Effet::Simple);
        assert_eq!(t.appui(37), Effet::Rien);
        assert_eq!(t.appui(38), Effet::Raccourci, "Ctrl+A");
        t.raccourci.remove(&37);
        assert_eq!(t.appui(38), Effet::Simple);
        assert_eq!(t.appui(200), Effet::Simple, "touche inconnue : comptée");
    }
}

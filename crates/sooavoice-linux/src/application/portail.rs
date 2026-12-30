//! Frappe sous Wayland, par le portail RemoteDesktop. La fenêtre active, les touches tenues, les menus et les
//! frappes de l'utilisateur y sont inconnus. Donc : ni fin de ligne ni tabulation dans un texte, et jamais
//! d'effacement.
//!
//! Seule exception : une fenêtre de Sooavoice, que XWayland fait reconnaître.

use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use super::clavier::symboles_de_tous_les_groupes;
use super::serveur::Serveur;
use super::{presse_papiers, wayland, Bureau, Fenetre, Touche};
use crate::keymap::{Typable, XK_RETURN, XK_TAB};
use crate::portal::{self, Jeton, KeyEvent, XK_CONTROL_L};

/// Classe donnée à la fenêtre active quand elle n'est pas de Sooavoice. Son numéro et son nom ne disent rien.
pub const FENETRE_INCONNUE: &str = "fenetre-inconnue";
/// Aucune fenêtre X11 n'a un numéro aussi grand.
const INCONNUE: u64 = 1 << 32;

/// Entre deux touches, comme sous X11.
const DELAI: Duration = Duration::from_millis(8);
/// Une session déjà permise s'ouvre bien plus vite ; au-delà, le bureau pose sa question.
const OUVERTURE: Duration = Duration::from_secs(3);

pub const ACCORD_ATTENDU: &str = "votre bureau demande si Sooavoice peut taper : répondez à sa fenêtre, puis redites la phrase";
const FENETRE_CHANGEE: &str = "la fenêtre active a changé";

static JETON: OnceLock<Jeton> = OnceLock::new();

fn jeton() -> &'static Jeton {
    JETON.get_or_init(|| Jeton { dossier: Err("dossier du jeton inconnu".into()), journal: |_| {} })
}

/// Au lancement : demande l'autorisation de taper, ou reprend celle qui est gardée dans `dossier`. Ne bloque
/// pas. Sans effet hors de Wayland.
pub fn preparer(dossier: Result<PathBuf, String>, journal: fn(&str)) {
    if *super::session() != super::Session::Portail {
        return;
    }
    let _ = JETON.set(Jeton { dossier, journal });
    match ouvrir(Duration::ZERO) {
        Err(e) if e != ACCORD_ATTENDU => (jeton().journal)(&format!("frappe sous Wayland : {e}")),
        _ => {}
    }
}

/// Ouverture sur un fil à part, qui attend la réponse de l'utilisateur aussi longtemps qu'il faut.
#[derive(Default)]
struct Ouverture {
    en_cours: bool,
    resultat: Option<Result<(), String>>,
}

static EN_COURS: Mutex<Ouverture> = Mutex::new(Ouverture { en_cours: false, resultat: None });
static CHANGE: Condvar = Condvar::new();

fn en_cours() -> MutexGuard<'static, Ouverture> {
    EN_COURS.lock().unwrap_or_else(|e| e.into_inner())
}

/// La session est ouverte au retour, sinon la raison. Attend au plus `max`.
fn ouvrir(max: Duration) -> Result<(), String> {
    let mut o = en_cours();
    if !o.en_cours {
        if portal::ouverte() {
            return Ok(());
        }
        *o = Ouverture { en_cours: true, resultat: None };
        let fil = std::thread::Builder::new().name("sv-portail".into()).spawn(|| {
            let r = portal::prepare(jeton());
            if let Err(e) = &r {
                (jeton().journal)(&format!("portail RemoteDesktop : {e}"));
            }
            *en_cours() = Ouverture { en_cours: false, resultat: Some(r) };
            CHANGE.notify_all();
        });
        if let Err(e) = fil {
            o.en_cours = false;
            return Err(format!("portail : {e}"));
        }
    }
    let fin = Instant::now() + max;
    while o.en_cours {
        let reste = fin.saturating_duration_since(Instant::now());
        if reste.is_zero() {
            return Err(ACCORD_ATTENDU.into());
        }
        o = CHANGE.wait_timeout(o, reste).unwrap_or_else(|e| e.into_inner()).0;
    }
    o.resultat.clone().unwrap_or(Ok(()))
}

/// Erreur : événements partis, et raison.
fn envoyer(evenements: &[KeyEvent], delai: Duration) -> Result<(), (usize, String)> {
    let avant = |e| (0, e);
    ouvrir(OUVERTURE).map_err(avant)?;
    let r = match portal::send_open(evenements, delai) {
        // Arrêtée depuis le témoin du bureau, ou portail relancé : rien n'est parti, une autre session.
        Err(a) if a.envoyes == 0 => ouvrir(OUVERTURE).map_err(avant).and_then(|()| portal::send_open(evenements, delai).map_err(|a| (a.envoyes, a.raison))),
        r => r.map_err(|a| (a.envoyes, a.raison)),
    };
    super::saisies::fin_de_frappe();
    r.map_err(|(n, e)| if n > 0 { (n, format!("le bureau a arrêté la frappe : {e}")) } else { (n, e) })
}

/// Touches d'un texte : symbole, et caractères faits une fois qu'elle est pressée. Erreur : caractère absent du
/// clavier. `lignes` faux : les fins de ligne et les tabulations deviennent des espaces.
fn touches(texte: &str, clavier: &Typable, lignes: bool) -> Result<Vec<(u32, usize)>, char> {
    let mut v = Vec::new();
    let mut suivant = texte.chars().enumerate().peekable();
    while let Some((i, c)) = suivant.next() {
        let symbole = match c {
            '\r' if suivant.peek().is_some_and(|s| s.1 == '\n') => continue,
            '\n' | '\r' if lignes => XK_RETURN,
            '\t' if lignes => XK_TAB,
            '\n' | '\r' | '\t' => clavier.keysym(' ').ok_or(' ')?,
            c if c.is_control() => continue,
            c => clavier.keysym(c).ok_or(c)?,
        };
        v.push((symbole, i + 1));
    }
    Ok(v)
}

/// Caractères faits après `envoyes` événements (un appui, un relâchement par touche).
fn faits(touches: &[(u32, usize)], envoyes: usize) -> usize {
    envoyes.div_ceil(2).checked_sub(1).and_then(|i| touches.get(i)).map_or(0, |t| t.1)
}

/// Un voyant « Verr. Maj » allumé : le bureau changerait la casse des touches.
fn verr_maj(voyants: &Path) -> bool {
    let Ok(v) = std::fs::read_dir(voyants) else { return false };
    v.flatten().any(|d| {
        d.file_name().to_string_lossy().ends_with("::capslock")
            && std::fs::read_to_string(d.path().join("brightness")).is_ok_and(|t| t.trim() != "0")
    })
}

fn clavier() -> Result<Typable, String> {
    let s = Serveur::ouvrir().map_err(|p| p.0)?;
    symboles_de_tous_les_groupes(&s).map(Typable::from_keysyms).map_err(|p| p.0)
}

pub fn tapable(texte: &str) -> bool {
    !verr_maj(Path::new("/sys/class/leds")) && clavier().is_ok_and(|k| k.first_missing(texte).is_none())
}

pub struct Portail;

/// La fenêtre active, si elle est de Sooavoice. Quand une fenêtre Wayland est devant, le bureau dit à
/// XWayland qu'aucune des siennes ne l'est.
fn a_nous() -> Option<Fenetre> {
    let s = Serveur::ouvrir().ok()?;
    let f = s.active_maintenant().ok()??.0;
    if s.pid(f) != Some(std::process::id()) {
        return None;
    }
    s.decrire(f).ok()
}

fn verifier(cible: u64) -> Result<(), (usize, String)> {
    let devant = a_nous().map_or(INCONNUE, |f| f.id);
    if devant == cible { Ok(()) } else { Err((0, FENETRE_CHANGEE.into())) }
}

impl Bureau for Portail {
    fn fenetre(&self) -> Option<Fenetre> {
        Some(a_nous().unwrap_or_else(|| Fenetre { id: INCONNUE, pid: 0, classe: FENETRE_INCONNUE.into(), titre: String::new() }))
    }

    fn modificateurs(&self) -> Option<bool> {
        None
    }

    fn frapper(&self, cible: u64, texte: &str) -> Result<(), (usize, String)> {
        verifier(cible)?;
        let k = clavier().map_err(|e| (0, e))?;
        let t = touches(texte, &k, cible != INCONNUE).map_err(|c| (0, format!("« {c} » n'est pas sur le clavier")))?;
        let evenements = portal::taps(&t.iter().map(|t| t.0).collect::<Vec<_>>());
        envoyer(&evenements, DELAI).map_err(|(n, e)| (faits(&t, n), e))
    }

    fn touche(&self, cible: u64, t: Touche, n: usize) -> Result<(), (usize, String)> {
        verifier(cible)?;
        let combinaison = match t {
            Touche::Entree => "Return",
            Touche::Coller => "ctrl+v",
            Touche::CollerTerminal => "ctrl+shift+v",
            Touche::Copier => "ctrl+c",
        };
        let evenements = portal::combo_events(combinaison).ok_or((0, "combinaison inconnue".to_string()))?;
        if evenements.iter().any(|e| e.0 == XK_CONTROL_L) {
            // Le bureau ignorerait la lettre, mais pas Ctrl. Disposition illisible : on essaie, la lecture du
            // presse-papiers dira si le collage a eu lieu.
            let k = clavier().ok();
            let absente = |c: &char| evenements.iter().any(|e| e.0 == *c as u32) && k.as_ref().is_some_and(|k| k.keysym(*c).is_none());
            if let Some(c) = ['v', 'c'].into_iter().find(absente) {
                return Err((0, format!("la lettre {} n'est pas sur le clavier actif", c.to_ascii_uppercase())));
            }
        }
        for i in 0..n {
            if matches!(t, Touche::Coller | Touche::CollerTerminal) {
                // L'autorisation d'abord : sa question ferait lire le presse-papiers à une autre fenêtre.
                ouvrir(OUVERTURE).map_err(|e| (i, e))?;
                presse_papiers::armer_pour_quiconque();
            }
            envoyer(&evenements, Duration::ZERO).map_err(|(_, e)| (i, e))?;
        }
        Ok(())
    }

    fn effacer(&self, _cible: u64, _mots: bool, _n: usize, _vues: u64) -> Result<(), (usize, String)> {
        Err((0, "sous Wayland, la place du curseur est inconnue : rien n'est effacé".into()))
    }

    fn inactif_depuis(&self) -> Option<Duration> {
        wayland::client().and_then(|c| c.inactif_depuis()).or_else(|| portal::idle_ms().map(|ms| Duration::from_millis(ms.into())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k() -> Typable {
        Typable::from_keysyms("abé '".chars().map(|c| c as u32))
    }

    #[test]
    fn fenetre_inconnue_sans_entree_ni_tabulation() {
        let t = |s: &str, lignes| touches(s, &k(), lignes).map(|v| v.iter().map(|t| t.0).collect::<Vec<_>>());
        assert_eq!(t("a\r\nb\té\n", false), Ok("a b é ".chars().map(|c| c as u32).collect()));
        assert_eq!(t("a\r\nb\t", true), Ok(vec![0x61, XK_RETURN, 0x62, XK_TAB]));
        assert_eq!(t("a\u{7}b", false), Ok(vec![0x61, 0x62]));
        assert_eq!(t("aê", false), Err('ê'));
    }

    #[test]
    fn caracteres_deja_tapes() {
        let t = touches("a\r\nb", &k(), false).unwrap();
        // Appuis et relâchements : a, a, espace, espace, b, b.
        assert_eq!([0, 1, 2, 3, 4, 5, 6].map(|n| faits(&t, n)), [0, 1, 1, 3, 3, 4, 4]);
        assert_eq!(faits(&[], 0), 0);
    }

    #[test]
    fn voyant_verr_maj() {
        let d = std::env::temp_dir().join(format!("sooavoice-voyants-{}", std::process::id()));
        assert!(!verr_maj(&d));
        for (nom, v) in [("input3::numlock", "1\n"), ("input3::capslock", "0\n")] {
            std::fs::create_dir_all(d.join(nom)).unwrap();
            std::fs::write(d.join(nom).join("brightness"), v).unwrap();
        }
        assert!(!verr_maj(&d));
        std::fs::write(d.join("input3::capslock/brightness"), "1\n").unwrap();
        assert!(verr_maj(&d));
        std::fs::remove_dir_all(&d).unwrap();
    }
}

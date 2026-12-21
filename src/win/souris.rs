//! Gestes de souris réels (`SendInput`) : clic, double clic, clic droit, survol, molette.
//!
//! Tiré de l'ancien `clic_souris` de `pilote-ui pointer` et rendu général pour `pilote-souris`
//! (contrat `docs/superpowers/specs/2026-12-21-pilote-souris-voix-design.md`, « Les gestes ») :
//! - un seul `SendInput` par geste : déplacement absolu sur le bureau virtuel, puis appuis et
//!   relâchements (le double clic envoie ses deux paires dans le même lot) ;
//! - boutons échangés pour un gaucher (`SM_SWAPBUTTON`) respectés : le clic est celui du bouton
//!   principal, le clic droit celui du bouton secondaire ;
//! - relâchement de secours si le lot ne part qu'en partie : jamais un bouton laissé enfoncé ;
//! - curseur remis où il était, toujours, sauf après un survol (le menu doit rester ouvert) : soit
//!   60 ms après le geste (`remettre_curseur`), soit quand l'appelant a fini son constat
//!   (`Envoye::remettre`, ou à la destruction de `Envoye`, même en cas d'erreur ou de panic) ;
//! - une souris à la fois : mutex nommé `Local\sooavoice-souris`, gardé jusqu'au retour du curseur,
//!   pris par `geste` (`pilote-souris`) ; `geste_sans_verrou` garde `pilote-ui pointer` tel
//!   qu'avant (ni mutex, ni contrôle des touches Ctrl, Alt, Maj, Win) ;
//! - `geste` refuse aussi quand une touche Ctrl, Alt, Maj ou Win est enfoncée : le clic deviendrait
//!   un Ctrl+clic ou un Maj+clic, hors v1.
//!
//! Ce module ne juge rien : fenêtre, élément sous le point, verrou des gestes et accord sont
//! vérifiés par l'appelant avant (`pilote-ui pointer`, `pilote-souris`).

use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::PCWSTR;

/// Nom du mutex partagé par toutes les commandes souris de la session.
pub const MUTEX_SOURIS: &str = r"Local\sooavoice-souris";

/// Attente après un survol, pour qu'un menu ou une infobulle apparaisse (choix).
pub const ATTENTE_SURVOL: Duration = Duration::from_millis(400);

/// Délai avant de remettre le curseur quand l'appelant n'a pas de constat à faire (`pointer`).
const ATTENTE_RETOUR: Duration = Duration::from_millis(60);

/// Bornes de la molette, en crans (un cran = 120, `WHEEL_DELTA`).
pub const CRANS_MAX: i32 = 15;

// Drapeaux MOUSEEVENTF_* utiles ici (valeurs de winuser.h).
const LEFTDOWN: u32 = 0x0002;
const LEFTUP: u32 = 0x0004;
const RIGHTDOWN: u32 = 0x0008;
const RIGHTUP: u32 = 0x0010;
const WHEEL: u32 = 0x0800;
const WHEEL_DELTA: i32 = 120;

/// Le geste à faire au point visé.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Geste {
    /// Clic du bouton principal.
    Clic,
    /// Deux clics du bouton principal dans le même lot (bien sous `GetDoubleClickTime`).
    Double,
    /// Clic du bouton secondaire.
    Droit,
    /// Déplacement seul, puis attente de `ATTENTE_SURVOL` ; le curseur reste sur le point.
    Survol,
    /// Molette verticale de n crans : positif vers le bas, négatif vers le haut (de −15 à 15,
    /// sans zéro).
    Molette(i32),
}

impl Geste {
    /// Nom du geste dans les messages (« le clic », « le double clic »…).
    pub fn nom(self) -> &'static str {
        match self {
            Geste::Clic => "le clic",
            Geste::Double => "le double clic",
            Geste::Droit => "le clic droit",
            Geste::Survol => "le survol",
            Geste::Molette(_) => "la molette",
        }
    }

    /// Vrai si le curseur est remis à sa place après ce geste (tous sauf le survol, décision de
    /// Florent du 21/12/2026).
    pub fn remet_le_curseur(self) -> bool {
        !matches!(self, Geste::Survol)
    }
}

/// Un morceau du lot envoyé à `SendInput`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Piece {
    /// Déplacement absolu (`MOVE | ABSOLUTE | VIRTUALDESK`) vers le point visé.
    Deplacer,
    /// Appui d'un bouton (drapeau MOUSEEVENTF_*DOWN).
    Appui(u32),
    /// Relâchement d'un bouton (drapeau MOUSEEVENTF_*UP).
    Relache(u32),
    /// Molette : `mouseData` signé (positif = vers le haut, convention de Windows).
    Molette(i32),
}

/// Coordonnée absolue de SendInput (0 à 65535 sur le bureau virtuel) du pixel `v`, pour un bureau
/// qui commence à `origine` et mesure `taille` pixels.
pub fn absolu(v: i32, origine: i32, taille: i32) -> i32 {
    let taille = i64::from(taille.max(2));
    ((i64::from(v) - i64::from(origine)) * 65535 / (taille - 1)).clamp(0, 65535) as i32
}

/// Drapeaux (appui, relâchement) du bouton PRINCIPAL : Windows échange aussi les boutons des clics
/// injectés quand la souris est réglée pour un gaucher.
pub fn bouton_principal(inverse: bool) -> (u32, u32) {
    if inverse { (RIGHTDOWN, RIGHTUP) } else { (LEFTDOWN, LEFTUP) }
}

/// Drapeaux (appui, relâchement) du bouton SECONDAIRE (celui du menu contextuel).
pub fn bouton_secondaire(inverse: bool) -> (u32, u32) {
    bouton_principal(!inverse)
}

/// `mouseData` de la molette pour n crans (positif = vers le bas pour l'appelant ; Windows compte
/// positif vers le haut). Erreur hors de −15..=15 ou pour zéro : rien n'est envoyé.
pub fn donnee_molette(crans: i32) -> Result<i32, String> {
    if crans == 0 || crans.abs() > CRANS_MAX {
        return Err(format!("nombre de crans invalide ({crans}) : de -{CRANS_MAX} à {CRANS_MAX}, sans zéro"));
    }
    Ok(-crans * WHEEL_DELTA)
}

/// Le lot d'un geste, dans l'ordre d'envoi.
fn pieces(geste: Geste, inverse: bool) -> Result<Vec<Piece>, String> {
    let (pa, pr) = bouton_principal(inverse);
    let (sa, sr) = bouton_secondaire(inverse);
    Ok(match geste {
        Geste::Clic => vec![Piece::Deplacer, Piece::Appui(pa), Piece::Relache(pr)],
        Geste::Double => vec![Piece::Deplacer, Piece::Appui(pa), Piece::Relache(pr), Piece::Appui(pa), Piece::Relache(pr)],
        Geste::Droit => vec![Piece::Deplacer, Piece::Appui(sa), Piece::Relache(sr)],
        Geste::Survol => vec![Piece::Deplacer],
        Geste::Molette(n) => vec![Piece::Deplacer, Piece::Molette(donnee_molette(n)?)],
    })
}

/// Relâchements à renvoyer quand seuls les `envoyes` premiers morceaux du lot sont partis : un
/// appui parti sans son relâchement laisserait le bouton enfoncé.
fn secours(lot: &[Piece], envoyes: usize) -> Vec<Piece> {
    let partis = &lot[..envoyes.min(lot.len())];
    let mut enfonces: Vec<u32> = Vec::new();
    for p in partis {
        match *p {
            Piece::Appui(a) => enfonces.push(a),
            Piece::Relache(r) => enfonces.retain(|a| relachement_de(*a) != r),
            _ => {}
        }
    }
    enfonces.into_iter().map(|a| Piece::Relache(relachement_de(a))).collect()
}

/// Drapeau de relâchement qui correspond à un drapeau d'appui.
fn relachement_de(appui: u32) -> u32 {
    // MOUSEEVENTF_xUP vaut toujours le double de MOUSEEVENTF_xDOWN (gauche, droit, milieu).
    appui << 1
}

/// Touches qui changeraient le sens d'un clic (codes VK_*), avec leur nom dans le message.
const MODIFICATEURS: [(i32, &str); 5] = [(0x11, "Ctrl"), (0x12, "Alt"), (0x10, "Maj"), (0x5B, "Win"), (0x5C, "Win")];

/// Nom de la première touche Ctrl, Alt, Maj ou Win enfoncée selon `enfoncee(vk)`, s'il y en a une.
fn modificateur_enfonce(enfoncee: impl Fn(i32) -> bool) -> Option<&'static str> {
    MODIFICATEURS.iter().find(|(vk, _)| enfoncee(*vk)).map(|(_, nom)| *nom)
}

/// Message quand Windows ne laisse pas partir tout le lot (texte de `pilote-ui pointer` inchangé
/// pour le clic).
fn refus_de_windows(geste: Geste) -> String {
    format!("Windows a refusé {} (fenêtre protégée ou saisie bloquée)", geste.nom())
}

/// Issue de l'attente du mutex : à nous (libre, ou abandonné par une commande morte), tenu par une
/// autre commande, ou attente en échec.
fn issue_attente(r: WAIT_EVENT) -> Result<(), String> {
    if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
        Ok(())
    } else if r == WAIT_TIMEOUT {
        Err("une autre commande souris est en cours".into())
    } else {
        Err(format!("mutex de la souris indisponible (attente en échec, code {:#x})", r.0))
    }
}

/// Vrai si le curseur lu après le geste est sur le point visé, à 2 px près.
fn sur_le_point(ici: (i32, i32), vise: (i32, i32)) -> bool {
    (ici.0 - vise.0).abs() <= 2 && (ici.1 - vise.1).abs() <= 2
}

/// Mutex `Local\sooavoice-souris` tenu : une seule commande souris à la fois dans la session.
/// Le même fil peut le reprendre (mutex Windows récursif) : `pilote-souris` le prend pour toute la
/// commande, et `geste` le reprend sans se bloquer.
pub struct Verrou(HANDLE);

impl Verrou {
    /// Prend le mutex sans attendre. Erreur s'il est tenu par une autre commande.
    pub fn prendre() -> Result<Verrou, String> {
        Self::prendre_nomme(MUTEX_SOURIS)
    }

    /// Comme `prendre`, pour un mutex de nom donné (les tests n'utilisent pas celui de la session).
    fn prendre_nomme(nom: &str) -> Result<Verrou, String> {
        let nom = super::wide(nom);
        // SAFETY : nom terminé par zéro ; handle fermé au Drop ou ci-dessous.
        unsafe {
            let h = CreateMutexW(None, false, PCWSTR(nom.as_ptr())).map_err(|e| format!("mutex de la souris indisponible ({})", e.message()))?;
            // Abandonné : la commande précédente est morte en le tenant ; il est à nous maintenant.
            match issue_attente(WaitForSingleObject(h, 0)) {
                Ok(()) => Ok(Verrou(h)),
                Err(e) => {
                    let _ = CloseHandle(h);
                    Err(e)
                }
            }
        }
    }
}

impl Drop for Verrou {
    fn drop(&mut self) {
        // SAFETY : handle obtenu par CreateMutexW et possédé par ce fil ; relâché et fermé une fois.
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// Un geste parti. Tant qu'il vit, le mutex de la souris est tenu (`geste`) ; à sa destruction
/// (ou par `remettre`), le curseur revient où il était avant le geste, sauf après un survol.
#[must_use = "le curseur est remis à sa place quand Envoye est détruit : le garder jusqu'à la fin du constat"]
pub struct Envoye {
    /// Le curseur était sur le point visé (à 2 px près) juste après le geste.
    pub sur_le_point: bool,
    /// Le geste est un survol : le curseur est laissé sur la cible.
    survol: bool,
    /// Position où remettre le curseur (None : déjà remis, inconnue, ou survol).
    retour: Option<(i32, i32)>,
    /// Pose du curseur (`SetCursorPos` ; remplaçable dans les tests).
    poser: fn(i32, i32),
    // Déclaré en dernier : relâché après le retour du curseur (Drop de Envoye d'abord).
    _verrou: Option<Verrou>,
}

/// Pose réelle du curseur.
fn poser_curseur(x: i32, y: i32) {
    // SAFETY : simple appel Win32 sans pointeur.
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::SetCursorPos(x, y) };
}

impl Envoye {
    /// Arme le retour du curseur vers `avant` (position lue avant le geste, si connue), sauf survol.
    fn arme(geste: Geste, avant: Option<(i32, i32)>, poser: fn(i32, i32), verrou: Option<Verrou>) -> Envoye {
        Envoye {
            sur_le_point: false,
            survol: geste == Geste::Survol,
            retour: avant.filter(|_| geste.remet_le_curseur()),
            poser,
            _verrou: verrou,
        }
    }

    /// Vrai si le curseur a été laissé sur la cible (survol) ; faux pour les autres gestes, dont le
    /// curseur est remis (ou le sera à la destruction).
    pub fn curseur_laisse(&self) -> bool {
        self.survol
    }

    /// Remet le curseur à sa place maintenant (après le constat) et rend la souris.
    pub fn remettre(mut self) {
        self.revenir();
    }

    fn revenir(&mut self) {
        if let Some((x, y)) = self.retour.take() {
            (self.poser)(x, y);
        }
    }
}

impl Drop for Envoye {
    fn drop(&mut self) {
        self.revenir();
    }
}

/// Fait le geste au pixel physique (x, y) du bureau virtuel.
///
/// `remettre_curseur` : vrai, le curseur est remis 60 ms après le geste (`pointer`, sans
/// constat qui dépende de la souris) ; faux, il est remis quand `Envoye` est détruit ou par
/// `Envoye::remettre`, après le constat. Le survol laisse toujours le curseur sur le point.
///
/// Erreur (rien n'est parti, ou le lot a été refusé, relâchement de secours fait et curseur remis,
/// survol compris) : un bouton de souris ou une touche Ctrl, Alt, Maj, Win déjà enfoncés, une
/// autre commande souris en cours, des crans invalides, ou Windows qui refuse l'entrée (fenêtre
/// protégée, saisie bloquée).
pub fn geste(x: i32, y: i32, geste: Geste, remettre_curseur: bool) -> Result<Envoye, ErreurGeste> {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let verrou = Verrou::prendre()?;
    // SAFETY : simple lecture d'état de touche, sans pointeur.
    if let Some(t) = modificateur_enfonce(|vk| unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000 != 0) {
        return Err(format!("la touche {t} est enfoncée (geste de l'utilisateur en cours)").into());
    }
    envoyer(x, y, geste, remettre_curseur, Some(verrou))
}

/// Comme `geste`, sans le mutex de la souris ni le contrôle des touches Ctrl, Alt, Maj, Win :
/// `pilote-ui pointer` garde exactement son comportement d'avant (contrat, lot 1).
pub fn geste_sans_verrou(x: i32, y: i32, geste: Geste, remettre_curseur: bool) -> Result<Envoye, String> {
    envoyer(x, y, geste, remettre_curseur, None).map_err(|e| e.message)
}

/// Échec d'un geste : le message, et si un appui de bouton est parti avant le refus de Windows
/// (le relâchement de secours l'a complété : un clic a pu agir, il ne faut pas le dire « non fait »).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErreurGeste {
    pub message: String,
    pub appui_parti: bool,
}

impl From<String> for ErreurGeste {
    fn from(message: String) -> Self {
        ErreurGeste { message, appui_parti: false }
    }
}

impl std::fmt::Display for ErreurGeste {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Un appui de bouton fait partie des `envoyes` premières pièces du lot (pur, testé).
fn appui_parti(lot: &[Piece], envoyes: usize) -> bool {
    lot[..envoyes.min(lot.len())].iter().any(|p| matches!(p, Piece::Appui(_)))
}

fn envoyer(x: i32, y: i32, geste: Geste, remettre_curseur: bool, verrou: Option<Verrou>) -> Result<Envoye, ErreurGeste> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT, SendInput,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_SWAPBUTTON, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };
    // SAFETY : appels Win32 sans pointeur gardé ; tableaux valides, taille de structure exacte.
    unsafe {
        // Boutons gauche, droit et milieu (1, 2, 4) : un glisser en cours serait déposé ici.
        if [1, 2, 4].iter().any(|b| GetAsyncKeyState(*b) as u16 & 0x8000 != 0) {
            return Err(String::from("un bouton de la souris est enfoncé (geste de l'utilisateur en cours)").into());
        }
        let lot = pieces(geste, GetSystemMetrics(SM_SWAPBUTTON) != 0)?;
        let mut avant = POINT::default();
        let connu = GetCursorPos(&mut avant).is_ok();
        let ax = absolu(x, GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN));
        let ay = absolu(y, GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
        let entree = |p: &Piece| {
            let (dx, dy, donnee, drapeaux) = match *p {
                Piece::Deplacer => (ax, ay, 0, (MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK).0),
                Piece::Appui(f) | Piece::Relache(f) => (0, 0, 0, f),
                // mouseData est un u32 qui porte un entier signé.
                Piece::Molette(d) => (0, 0, d as u32, WHEEL),
            };
            INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: donnee, dwFlags: MOUSE_EVENT_FLAGS(drapeaux), time: 0, dwExtraInfo: 0 } },
            }
        };
        let bloc: Vec<INPUT> = lot.iter().map(entree).collect();
        // Le retour du curseur est armé avant l'envoi : il a lieu même si la suite échoue.
        let avant = connu.then_some((avant.x, avant.y));
        let mut envoye = Envoye::arme(geste, avant, poser_curseur, verrou);
        let envoyes = SendInput(&bloc, size_of::<INPUT>() as i32) as usize;
        let reste: Vec<INPUT> = secours(&lot, envoyes).iter().map(entree).collect();
        if !reste.is_empty() {
            let _ = SendInput(&reste, size_of::<INPUT>() as i32);
        }
        let mut ici = POINT::default();
        envoye.sur_le_point = GetCursorPos(&mut ici).is_ok() && sur_le_point((ici.x, ici.y), (x, y));
        if envoyes != lot.len() {
            // Curseur remis aussi après un survol parti en partie : rien ne reste du geste refusé.
            envoye.retour = avant;
            if remettre_curseur {
                // Même délai qu'avant pour `pointer`.
                std::thread::sleep(ATTENTE_RETOUR);
            }
            // Envoye détruit ici : curseur remis.
            return Err(ErreurGeste { message: refus_de_windows(geste), appui_parti: appui_parti(&lot, envoyes) });
        }
        if geste == Geste::Survol {
            std::thread::sleep(ATTENTE_SURVOL);
        } else if remettre_curseur {
            std::thread::sleep(ATTENTE_RETOUR);
            envoye.revenir();
        }
        Ok(envoye)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolu_sur_le_bureau_virtuel() {
        // Bureau virtuel de deux écrans, le premier à gauche de l'origine.
        assert_eq!(absolu(-2560, -2560, 5120), 0);
        assert_eq!(absolu(2559, -2560, 5120), 65535);
        assert!((32760..=32775).contains(&absolu(0, -2560, 5120)));
        // Un seul écran : bords exacts, hors du bureau borné.
        assert_eq!(absolu(0, 0, 2560), 0);
        assert_eq!(absolu(2559, 0, 2560), 65535);
        assert_eq!(absolu(-50, 0, 2560), 0);
        assert_eq!(absolu(99999, 0, 1920), 65535);
        // Taille absurde : pas de division par zéro.
        assert_eq!(absolu(5, 0, 0), 65535);
        assert_eq!(absolu(0, 0, 1), 0);
        // Écran au-dessus de l'origine.
        assert_eq!(absolu(-1440, -1440, 2880), 0);
    }

    #[test]
    fn boutons_principal_et_secondaire() {
        assert_eq!(bouton_principal(false), (0x0002, 0x0004));
        // Souris de gaucher : le bouton principal est le droit, le secondaire le gauche.
        assert_eq!(bouton_principal(true), (0x0008, 0x0010));
        assert_eq!(bouton_secondaire(false), (0x0008, 0x0010));
        assert_eq!(bouton_secondaire(true), (0x0002, 0x0004));
        for a in [0x0002, 0x0008, 0x0020] {
            assert_eq!(relachement_de(a), a * 2);
        }
    }

    #[test]
    fn appui_parti_en_partie() {
        use Piece::*;
        let clic = [Deplacer, Appui(2), Relache(4)];
        assert!(!appui_parti(&clic, 0));
        assert!(!appui_parti(&clic, 1), "seul le déplacement est parti");
        assert!(appui_parti(&clic, 2));
        assert!(appui_parti(&clic, 99));
        assert!(!appui_parti(&[Deplacer, Molette(-120)], 2));
    }

    #[test]
    fn lots_des_gestes() {
        use Piece::*;
        assert_eq!(pieces(Geste::Clic, false).unwrap(), vec![Deplacer, Appui(2), Relache(4)]);
        assert_eq!(pieces(Geste::Clic, true).unwrap(), vec![Deplacer, Appui(8), Relache(0x10)]);
        assert_eq!(pieces(Geste::Double, false).unwrap(), vec![Deplacer, Appui(2), Relache(4), Appui(2), Relache(4)]);
        assert_eq!(pieces(Geste::Droit, false).unwrap(), vec![Deplacer, Appui(8), Relache(0x10)]);
        assert_eq!(pieces(Geste::Droit, true).unwrap(), vec![Deplacer, Appui(2), Relache(4)]);
        assert_eq!(pieces(Geste::Survol, false).unwrap(), vec![Deplacer]);
        // Molette : positif vers le bas pour l'appelant, donc négatif pour Windows.
        assert_eq!(pieces(Geste::Molette(3), false).unwrap(), vec![Deplacer, Molette(-360)]);
        assert_eq!(pieces(Geste::Molette(-1), true).unwrap(), vec![Deplacer, Molette(120)]);
        // Chaque lot commence par le déplacement et ne laisse aucun bouton enfoncé.
        for g in [Geste::Clic, Geste::Double, Geste::Droit, Geste::Survol, Geste::Molette(15)] {
            for inv in [false, true] {
                let l = pieces(g, inv).unwrap();
                assert_eq!(l[0], Deplacer, "{g:?}");
                assert!(secours(&l, l.len()).is_empty(), "{g:?}");
            }
        }
    }

    #[test]
    fn crans_de_la_molette() {
        assert_eq!(donnee_molette(1), Ok(-120));
        assert_eq!(donnee_molette(-15), Ok(1800));
        assert_eq!(donnee_molette(15), Ok(-1800));
        for n in [0, 16, -16, i32::MAX, i32::MIN + 1] {
            assert!(donnee_molette(n).is_err(), "{n}");
            assert!(pieces(Geste::Molette(n), false).is_err(), "{n}");
        }
        assert!(donnee_molette(0).unwrap_err().contains("sans zéro"));
    }

    #[test]
    fn relachement_de_secours() {
        use Piece::*;
        let clic = pieces(Geste::Clic, false).unwrap();
        // Rien de parti, ou seulement le déplacement : rien à relâcher.
        assert!(secours(&clic, 0).is_empty());
        assert!(secours(&clic, 1).is_empty());
        // Appui parti sans son relâchement.
        assert_eq!(secours(&clic, 2), vec![Relache(4)]);
        let double = pieces(Geste::Double, false).unwrap();
        assert_eq!(secours(&double, 2), vec![Relache(4)]);
        assert!(secours(&double, 3).is_empty());
        assert_eq!(secours(&double, 4), vec![Relache(4)]);
        assert!(secours(&double, 5).is_empty());
        // Gaucher, clic droit : c'est le bouton gauche qui reste à relâcher.
        let droit = pieces(Geste::Droit, true).unwrap();
        assert_eq!(secours(&droit, 2), vec![Relache(4)]);
        // Un nombre envoyé plus grand que le lot (impossible) ne déborde pas.
        assert!(secours(&clic, 99).is_empty());
    }

    #[test]
    fn curseur_et_point() {
        assert!(sur_le_point((100, 100), (100, 100)));
        assert!(sur_le_point((102, 98), (100, 100)));
        assert!(!sur_le_point((103, 100), (100, 100)));
        assert!(!sur_le_point((100, 97), (100, 100)));
        // Le curseur revient après chaque geste, sauf le survol (décision de Florent).
        for g in [Geste::Clic, Geste::Double, Geste::Droit, Geste::Molette(2)] {
            assert!(g.remet_le_curseur(), "{g:?}");
        }
        assert!(!Geste::Survol.remet_le_curseur());
        // Message de refus de pilote-ui pointer inchangé.
        assert_eq!(refus_de_windows(Geste::Clic), "Windows a refusé le clic (fenêtre protégée ou saisie bloquée)");
        assert_eq!(refus_de_windows(Geste::Molette(3)), "Windows a refusé la molette (fenêtre protégée ou saisie bloquée)");
    }

    #[test]
    fn une_souris_a_la_fois() {
        // Aucun geste : seul le mutex est pris. Le même fil le reprend (pilote-souris puis geste),
        // un autre fil est refusé tant qu'il est tenu, puis l'obtient une fois rendu.
        // Nom propre au test : une vraie commande souris en cours n'est ni gênée ni refusée.
        let nom = format!(r"Local\sooavoice-souris-test-{}", std::process::id());
        let a = Verrou::prendre_nomme(&nom).expect("premier");
        let b = Verrou::prendre_nomme(&nom).expect("même fil");
        let autre = || {
            let n = nom.clone();
            std::thread::spawn(move || Verrou::prendre_nomme(&n).map(drop)).join().unwrap()
        };
        assert_eq!(autre(), Err("une autre commande souris est en cours".to_string()));
        drop(b);
        assert!(autre().is_err(), "encore tenu une fois");
        drop(a);
        assert_eq!(autre(), Ok(()));
    }

    #[test]
    fn attente_du_mutex() {
        use windows::Win32::Foundation::WAIT_FAILED;
        assert_eq!(issue_attente(WAIT_OBJECT_0), Ok(()));
        assert_eq!(issue_attente(WAIT_ABANDONED), Ok(()));
        assert_eq!(issue_attente(WAIT_TIMEOUT), Err("une autre commande souris est en cours".to_string()));
        // Une attente en échec n'est pas annoncée comme une commande en cours.
        let e = issue_attente(WAIT_FAILED).unwrap_err();
        assert!(e.starts_with("mutex de la souris indisponible"), "{e}");
    }

    #[test]
    fn touches_qui_changent_le_clic() {
        assert_eq!(modificateur_enfonce(|_| false), None);
        for (vk, nom) in [(0x11, "Ctrl"), (0x12, "Alt"), (0x10, "Maj"), (0x5B, "Win"), (0x5C, "Win")] {
            assert_eq!(modificateur_enfonce(|k| k == vk), Some(nom), "{vk:#x}");
        }
        // Les boutons de la souris (1, 2, 4) et une lettre ne comptent pas ici.
        assert_eq!(modificateur_enfonce(|k| matches!(k, 1 | 2 | 4 | 0x41)), None);
    }

    std::thread_local! {
        static POSES: std::cell::RefCell<Vec<(i32, i32)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    fn faux_poser(x: i32, y: i32) {
        POSES.with(|p| p.borrow_mut().push((x, y)));
    }

    fn poses() -> Vec<(i32, i32)> {
        POSES.with(|p| std::mem::take(&mut *p.borrow_mut()))
    }

    #[test]
    fn retour_du_curseur() {
        poses();
        // Clic : retour à la destruction, une seule fois.
        let e = Envoye::arme(Geste::Clic, Some((10, 20)), faux_poser, None);
        assert!(!e.curseur_laisse());
        drop(e);
        assert_eq!(poses(), vec![(10, 20)]);
        // Retour fait tout de suite (pointer), puis destruction : pas de second retour.
        let mut e = Envoye::arme(Geste::Double, Some((1, 2)), faux_poser, None);
        e.revenir();
        assert!(!e.curseur_laisse(), "curseur remis, pas laissé");
        drop(e);
        assert_eq!(poses(), vec![(1, 2)]);
        // Remis par l'appelant après son constat.
        Envoye::arme(Geste::Molette(2), Some((3, 4)), faux_poser, None).remettre();
        assert_eq!(poses(), vec![(3, 4)]);
        // Survol : curseur laissé sur la cible.
        let e = Envoye::arme(Geste::Survol, Some((5, 6)), faux_poser, None);
        assert!(e.curseur_laisse());
        drop(e);
        assert!(poses().is_empty());
        // Position d'avant inconnue : rien à remettre, et ce n'est pas un curseur « laissé ».
        let e = Envoye::arme(Geste::Droit, None, faux_poser, None);
        assert!(!e.curseur_laisse());
        drop(e);
        assert!(poses().is_empty());
        // Retour même sur un panic pendant le constat.
        let r = std::panic::catch_unwind(|| {
            let _e = Envoye::arme(Geste::Clic, Some((7, 8)), faux_poser, None);
            panic!("constat");
        });
        assert!(r.is_err());
        assert_eq!(poses(), vec![(7, 8)]);
    }
}

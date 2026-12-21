//! `pilote-souris`, partie pure des numéros de capture (lot 5) : fiche d'une capture
//! `pilote-ecran --reperes`, conversion image → écran, validité dans le temps (âge, fiche
//! consommée, fenêtre vivante et immobile), élément relu au point d'un numéro, choix des éléments
//! numérotés et place de leurs étiquettes ; pour `--point` (lot 6) : réduction à deux bornes,
//! grille d'empreintes, comparaison des pixels autour du point, preuve par les pixels. Testé sans
//! fenêtre.
//!
//! La fiche `ecran-<horodatage>.json` est écrite à côté du PNG ; son empreinte SHA-256 et l'instant
//! du dernier geste par fenêtre sont gardés dans `%LOCALAPPDATA%\Sooavoice\pilote\captures`, dossier
//! protégé par le verrou : une fiche écrite ou modifiée par la conversation ne sert à rien, et une
//! fiche consommée ne se « rajeunit » pas en effaçant un fichier.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::super::super::arrange::Rect;
use super::super::ecran::{self, Image};
use super::super::ui::Role;
use super::cherche::{self, Lu, Maillon};
use crate::voicecmd::normalize;

/// Version de la fiche (une autre version est refusée ; 2 : grille d'empreintes, lot 6).
pub const VERSION: u32 = 2;
/// Âge au-delà duquel une capture ne sert plus à viser (choix du contrat).
pub const AGE_MAX_MS: i64 = 60_000;
/// Fenêtre immobile : rectangle et zone à 2 px près.
pub const TOLERANCE_FENETRE_PX: i32 = 2;
/// Élément relu au point d'un numéro : rectangle à 8 px près.
pub const TOLERANCE_ELEMENT_PX: i32 = 8;
/// Numéros de capture au plus.
pub const NUMEROS_MAX: usize = 150;
/// Ordre de lecture : deux éléments dont les hauts sont à 8 px au plus sont de la même rangée.
pub const RANGEE_PX: i32 = 8;
/// Côté au plus d'un « petit » élément (pixels physiques, choix) : servi d'abord.
pub const PETIT_PX: i32 = 48;
/// Part de la zone de l'image au-delà de laquelle un élément est un conteneur, pas une cible.
pub const PART_MAX_DE_LA_ZONE: f64 = 0.25;
/// Instants des derniers gestes gardés au plus (au-delà, une fiche est de toute façon trop vieille).
const GESTES_GARDES_MS: i64 = 10 * 60_000;
/// Fichier des derniers gestes, dans le dossier des empreintes.
pub const FICHIER_GESTES: &str = "gestes.json";

// ------------------------------------------------------------------ fiche

/// Rectangle de la fiche (pixels physiques du bureau virtuel).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rectangle {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl From<Rect> for Rectangle {
    fn from(r: Rect) -> Self {
        Self { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }
}

impl Rectangle {
    pub fn rect(&self) -> Rect {
        Rect::new(self.left, self.top, self.right, self.bottom)
    }
}

/// Partie de l'écran que montre l'image, avant réduction : origine et taille en pixels physiques.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Zone {
    pub left: i32,
    pub top: i32,
    pub largeur: i32,
    pub hauteur: i32,
}

/// Méthode de capture : l'écran (fenêtre devant), le dessin de la fenêtre (`PrintWindow`), ou
/// l'écran en repli (la fenêtre ne s'est pas dessinée seule, ou elle est mise à l'échelle par Windows).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Methode {
    Ecran,
    Dessin,
    EcranRepli,
}

impl Methode {
    pub fn nom(self) -> &'static str {
        match self {
            Methode::Ecran => "ecran",
            Methode::Dessin => "dessin",
            Methode::EcranRepli => "ecran-repli",
        }
    }
}

/// Un numéro de capture.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Numero {
    pub k: usize,
    /// Rectangle de l'élément à l'écran.
    pub rect: Rectangle,
    /// Point qui touche vraiment l'élément (vérifié à la capture), visé par `--numero`.
    pub point: (i32, i32),
    /// Le même point, en pixels de l'image (après réduction).
    pub point_image: (i64, i64),
    /// Type de contrôle UI Automation.
    pub type_id: i32,
    pub nom: String,
    /// Identifiant d'exécution UI Automation, s'il a pu être lu.
    pub runtime_id: Option<Vec<i32>>,
}

/// Fiche d'une capture `--reperes`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Fiche {
    pub version: u32,
    /// Nom du PNG (`ecran-<horodatage>.png`).
    pub id: String,
    /// Instant de la capture, en millisecondes depuis 1970.
    pub instant_ms: i64,
    pub hwnd: i64,
    pub pid: u32,
    pub programme: String,
    pub titre: String,
    /// GetWindowRect.
    pub rect: Rectangle,
    /// Partie visible (cadre DWM).
    pub visible: Rectangle,
    pub zone: Zone,
    /// Taille de l'image avant et après réduction.
    pub image_avant: (usize, usize),
    pub image_apres: (usize, usize),
    pub methode: Methode,
    /// Numéro de l'écran de la fenêtre (1 = le principal).
    pub ecran: Option<usize>,
    pub dpi_ecran: u32,
    pub dpi_fenetre: u32,
    /// La fenêtre est « DPI par écran » (sinon Windows l'agrandit à l'affichage).
    pub fenetre_par_ecran: bool,
    /// Viser un point de cette image est interdit (fenêtre mise à l'échelle par Windows, capturée
    /// derrière une autre).
    pub point_interdit: bool,
    /// Surgissantes lues (menus, listes du même processus).
    pub surgissantes: Vec<i64>,
    pub numeros: Vec<Numero>,
    /// Grille d'empreintes de l'image physique non réduite et non annotée (`--point`).
    pub grille: Grille,
}

// ------------------------------------------------------------------ conversion

/// Point de l'image (pixels de l'image, après réduction) vers l'écran (pixels physiques) :
/// `X = zone.left + floor((xi + 0,5) × zone.largeur / image.largeur)`, de même pour Y. Sans
/// réduction, X = left + xi ; `floor` et non `round` : l'erreur garde son sens avec une origine
/// négative. `None` : point hors de l'image.
pub fn image_vers_ecran(zone: &Zone, image: (usize, usize), (xi, yi): (i64, i64)) -> Option<(i32, i32)> {
    let (w, h) = (image.0 as i64, image.1 as i64);
    if w <= 0 || h <= 0 || zone.largeur <= 0 || zone.hauteur <= 0 || xi < 0 || yi < 0 || xi >= w || yi >= h {
        return None;
    }
    let axe = |origine: i32, taille: i32, v: i64, n: i64| -> i32 { (i64::from(origine) + ((2 * v + 1) * i64::from(taille)).div_euclid(2 * n)) as i32 };
    Some((axe(zone.left, zone.largeur, xi, w), axe(zone.top, zone.hauteur, yi, h)))
}

/// Point de l'écran vers l'image (pour dessiner) : `floor((X − left) × image / zone)`. Peut tomber hors de
/// l'image (l'appelant borne).
pub fn ecran_vers_image(zone: &Zone, image: (usize, usize), (x, y): (i32, i32)) -> (i64, i64) {
    let axe = |origine: i32, taille: i32, v: i32, n: usize| -> i64 {
        if taille <= 0 {
            return 0;
        }
        (i64::from(v - origine) * n as i64).div_euclid(i64::from(taille))
    };
    (axe(zone.left, zone.largeur, x, image.0), axe(zone.top, zone.hauteur, y, image.1))
}

/// Rectangle de l'écran vers l'image (bords droit et bas exclus, au moins 1 px).
pub fn rect_vers_image(zone: &Zone, image: (usize, usize), r: &Rect) -> Rect {
    let (l, t) = ecran_vers_image(zone, image, (r.left, r.top));
    let (rr, b) = ecran_vers_image(zone, image, (r.right, r.bottom));
    let c = |v: i64| v.clamp(i64::from(i32::MIN / 2), i64::from(i32::MAX / 2)) as i32;
    Rect::new(c(l), c(t), c(rr).max(c(l) + 1), c(b).max(c(t) + 1))
}

/// Méthode de capture et interdiction de viser un point (pure, testée) : fenêtre devant, l'écran ;
/// fenêtre sans DPI par écran sur un écran mis à l'échelle (son dessin par `PrintWindow` serait à sa
/// taille logique, alors que les rectangles UI Automation sont physiques), l'écran en repli, et
/// aucun point visé ; sinon, le dessin de la fenêtre.
pub fn decider_methode(premier_plan: bool, fenetre_par_ecran: bool, dpi_ecran: u32) -> (Methode, bool) {
    if premier_plan {
        return (Methode::Ecran, false);
    }
    if !fenetre_par_ecran && dpi_ecran != 96 {
        return (Methode::EcranRepli, true);
    }
    (Methode::Dessin, false)
}

/// La fenêtre est devant : au premier plan, elle ou une de ses surgissantes (menu ouvert par un clic
/// droit, liste déroulante, qui tient alors le premier plan) (pur, testé).
pub fn devant(premier_plan: Option<isize>, hwnd: isize, surgissantes: &[isize]) -> bool {
    premier_plan.is_some_and(|p| p == hwnd || surgissantes.contains(&p))
}

/// Les surgissantes figurent dans l'image (et leurs entrées peuvent être numérotées) : seulement
/// pour une capture de l'écran ; le dessin de la fenêtre (`PrintWindow`) ne montre qu'elle (pur).
pub fn surgissantes_dans_l_image(m: Methode) -> bool {
    !matches!(m, Methode::Dessin)
}


// ------------------------------------------------------------------ réduction pour le modèle

/// Niveau de résolution des images du modèle qui lira la capture (documentation des images de
/// l'API) : standard (1 568 px de côté, 1 568 cases de 28×28 px) ou haute résolution (modèles 4.7
/// et suivants : 2 576 px, 4 784 cases).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Niveau {
    Standard,
    #[cfg_attr(not(test), allow(dead_code))] // réglage à reprendre après l'essai 4
    HauteResolution,
}

impl Niveau {
    /// (côté au plus, cases au plus).
    pub fn bornes(self) -> (usize, usize) {
        match self {
            Niveau::Standard => (1568, 1568),
            Niveau::HauteResolution => (2576, 4784),
        }
    }
}

/// Niveau retenu pour `--reperes` (choix le plus sûr, contrat lot 6) : le cerveau ne force aucun
/// modèle, le maillon le plus strict de la chaîne est donc le niveau standard. Une image à sa
/// taille n'est réduite ni par l'outil `Read` ni par l'API, et les coordonnées que Claude y lit
/// sont celles de l'image. À revoir après l'essai 4.
pub const NIVEAU: Niveau = Niveau::Standard;

/// Taille d'une capture `--reperes` après réduction (pure) : les deux bornes du niveau retenu.
pub fn taille_pour_le_modele(largeur: usize, hauteur: usize) -> (usize, usize) {
    let (cote, cases) = NIVEAU.bornes();
    ecran::taille_reduite_deux_bornes(largeur, hauteur, cote, cases)
}

// ------------------------------------------------------------------ grille d'empreintes

/// Côté d'un bloc de la grille d'empreintes, en pixels physiques de l'image non réduite.
pub const BLOC_PX: usize = 16;
/// Demi-côté de la zone comparée autour d'un point visé (64×64 px physiques).
pub const DEMI_ZONE_PX: i64 = 32;
/// Zone inchangée (choix, à régler par l'essai 2) : écart moyen de luminance au plus 6 sur 255…
pub const ECART_MOYEN_MAX: f64 = 6.0;
/// … et aucun bloc au-delà de 24.
pub const ECART_BLOC_MAX: u8 = 24;

/// Grille d'empreintes : luminance moyenne de chaque bloc de 16×16 px physiques, sur toute l'image
/// non réduite et non annotée (bloc partiel au bord droit et en bas).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct Grille {
    pub colonnes: usize,
    pub rangees: usize,
    /// Luminances de 0 à 255, rangée par rangée, deux chiffres hexadécimaux par bloc.
    pub luminances: String,
}

/// Blocs d'une grille, de `(x0, y0)` compris à `(x1, y1)` exclu (indices de blocs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blocs {
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
}

impl Blocs {
    /// Pixels couverts, relatifs à l'origine de la zone, bornés à l'image (`taille`).
    pub fn pixels(&self, taille: (usize, usize)) -> Rect {
        let c = |v: usize| v.min(i32::MAX as usize) as i32;
        Rect::new(c(self.x0 * BLOC_PX), c(self.y0 * BLOC_PX), c((self.x1 * BLOC_PX).min(taille.0)), c((self.y1 * BLOC_PX).min(taille.1)))
    }
}

impl Grille {
    /// Grille de l'image entière (pure, testée).
    pub fn de(img: &Image) -> Grille {
        let (colonnes, rangees) = (img.largeur.div_ceil(BLOC_PX), img.hauteur.div_ceil(BLOC_PX));
        let tous = Blocs { x0: 0, y0: 0, x1: colonnes, y1: rangees };
        let v = luminances_des_blocs(img, (0, 0), &tous, (img.largeur, img.hauteur)).unwrap_or_default();
        Grille { colonnes, rangees, luminances: v.iter().map(|b| format!("{b:02x}")).collect() }
    }

    /// Luminances gardées des blocs `b`, rangée par rangée ; `None` : hors de la grille, ou grille
    /// abîmée.
    pub fn extraire(&self, b: &Blocs) -> Option<Vec<u8>> {
        let o = self.luminances.as_bytes();
        if b.x1 > self.colonnes || b.y1 > self.rangees || o.len() != 2 * self.colonnes * self.rangees {
            return None;
        }
        let mut v = Vec::with_capacity((b.x1 - b.x0) * (b.y1 - b.y0));
        for by in b.y0..b.y1 {
            for bx in b.x0..b.x1 {
                let i = 2 * (by * self.colonnes + bx);
                v.push(u8::from_str_radix(std::str::from_utf8(&o[i..i + 2]).ok()?, 16).ok()?);
            }
        }
        Some(v)
    }
}

/// Blocs qui couvrent les 64×64 px physiques autour du point (relatif à l'origine de la zone),
/// bornés à l'image (pure, testée) : 4 ou 5 blocs par axe selon l'alignement du point, moins au
/// bord. `None` : point hors de l'image.
pub fn blocs_autour(taille: (usize, usize), (x, y): (i64, i64)) -> Option<Blocs> {
    let (w, h) = (taille.0 as i64, taille.1 as i64);
    if w <= 0 || h <= 0 || x < 0 || y < 0 || x >= w || y >= h {
        return None;
    }
    let b = BLOC_PX as i64;
    let axe = |v: i64, n: i64| ((v - DEMI_ZONE_PX).max(0) / b, (v + DEMI_ZONE_PX - 1).min(n - 1) / b + 1);
    let ((x0, x1), (y0, y1)) = (axe(x, w), axe(y, h));
    Some(Blocs { x0: x0 as usize, y0: y0 as usize, x1: x1 as usize, y1: y1 as usize })
}

/// Luminance moyenne (0,299 R + 0,587 V + 0,114 B, arrondie) de chaque bloc `b`, rangée par rangée
/// (pure, testée). `img` est une partie de l'image de la zone dont le premier pixel est à
/// `origine` (relatif à la zone) ; `taille` est celle de l'image entière (bloc partiel au bord).
/// `None` : un bloc sort de `img`.
pub fn luminances_des_blocs(img: &Image, origine: (usize, usize), b: &Blocs, taille: (usize, usize)) -> Option<Vec<u8>> {
    if img.rvb.len() != img.largeur * img.hauteur * 3 {
        return None;
    }
    let mut v = Vec::with_capacity(b.x1.saturating_sub(b.x0) * b.y1.saturating_sub(b.y0));
    for by in b.y0..b.y1 {
        for bx in b.x0..b.x1 {
            let (xa, xb) = (bx * BLOC_PX, ((bx + 1) * BLOC_PX).min(taille.0));
            let (ya, yb) = (by * BLOC_PX, ((by + 1) * BLOC_PX).min(taille.1));
            if xa >= xb || ya >= yb || xa < origine.0 || ya < origine.1 || xb - origine.0 > img.largeur || yb - origine.1 > img.hauteur {
                return None;
            }
            let mut somme = 0u64;
            for y in ya..yb {
                let ligne = (y - origine.1) * img.largeur;
                for p in img.rvb[(ligne + xa - origine.0) * 3..(ligne + xb - origine.0) * 3].chunks_exact(3) {
                    somme += 299 * u64::from(p[0]) + 587 * u64::from(p[1]) + 114 * u64::from(p[2]);
                }
            }
            let n = ((xb - xa) * (yb - ya)) as u64 * 1000;
            v.push(((somme + n / 2) / n).min(255) as u8);
        }
    }
    Some(v)
}

/// Deux relevés des mêmes blocs se ressemblent (pure, testée) : écart moyen au plus 6 et aucun
/// bloc au-delà de 24. Longueurs différentes ou relevé vide : non.
pub fn zone_semblable(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let ecarts: Vec<u8> = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).collect();
    let moyen = ecarts.iter().map(|e| u32::from(*e)).sum::<u32>() as f64 / ecarts.len() as f64;
    moyen <= ECART_MOYEN_MAX && ecarts.iter().all(|e| *e <= ECART_BLOC_MAX)
}

/// Luminances des blocs autour du point de l'écran, relues par `relire` (rectangle en pixels
/// relatifs à la zone de la fiche → image de ce rectangle) ; `None` : point hors de la zone ou
/// image incomplète. `Err` : capture refusée par Windows.
pub fn luminances_autour(f: &Fiche, m: Methode, point: (i32, i32), relire: impl FnOnce(&Reprise) -> Result<Image, String>) -> Result<Option<(Blocs, Vec<u8>)>, String> {
    let taille = (f.zone.largeur.max(0) as usize, f.zone.hauteur.max(0) as usize);
    let rel = (i64::from(point.0) - i64::from(f.zone.left), i64::from(point.1) - i64::from(f.zone.top));
    let Some(b) = blocs_autour(taille, rel) else { return Ok(None) };
    let px = b.pixels(taille);
    let img = relire(&reprise(f, m, px))?;
    Ok(luminances_des_blocs(&img, (px.left.max(0) as usize, px.top.max(0) as usize), &b, taille).map(|v| (b, v)))
}

/// Décalage de la partie visible (cadre DWM) dans le dessin d'une fenêtre pris sur `rect`
/// (`PrintWindow` dessine tout le rectangle de `GetWindowRect`) : rognage commun à la capture
/// (`reperes.rs`) et à la recapture (pur, testé).
pub fn decalage_du_dessin(rect: Rect, visible: Rect) -> (usize, usize) {
    ((visible.left - rect.left).max(0) as usize, (visible.top - rect.top).max(0) as usize)
}

/// Où reprendre maintenant une partie de la zone d'une capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Dessin de la fenêtre (`PrintWindow`) pris sur `fenetre`, puis rogné : (x, y, largeur, hauteur).
    Dessin { fenetre: Rect, rognage: (usize, usize, usize, usize) },
    /// L'écran, sur ce rectangle (pixels physiques).
    Ecran(Rect),
}

/// Une partie de la zone d'une capture à reprendre : `relatif` à la zone, et sa source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reprise {
    pub relatif: Rect,
    pub source: Source,
}

/// Comment reprendre la partie `r` (relative à la zone) d'une capture par la méthode `m` (pur,
/// testé) : le dessin de la fenêtre, rogné comme à la capture, ou l'écran.
pub fn reprise(f: &Fiche, m: Methode, r: Rect) -> Reprise {
    let source = match m {
        Methode::Dessin => {
            let fenetre = f.rect.rect();
            let (dx, dy) = decalage_du_dessin(fenetre, f.visible.rect());
            Source::Dessin { fenetre, rognage: (dx + r.left.max(0) as usize, dy + r.top.max(0) as usize, r.width().max(0) as usize, r.height().max(0) as usize) }
        }
        Methode::Ecran | Methode::EcranRepli => Source::Ecran(Rect::new(f.zone.left + r.left, f.zone.top + r.top, f.zone.left + r.right, f.zone.top + r.bottom)),
    };
    Reprise { relatif: r, source }
}

/// Contenu inchangé autour d'un point visé (pure, testée) : la zone de blocs 16×16 qui couvre
/// 64×64 px physiques autour du point, recapturée par la même méthode que la fiche (`relire`),
/// ressemble à la grille de la fiche. `Err` : la raison courte et la ligne de sortie (code 1).
pub fn zone_inchangee(f: &Fiche, point: (i32, i32), relire: impl FnOnce(&Reprise) -> Result<Image, String>, dite: &str) -> Result<(), (&'static str, String)> {
    let changee = || ("la zone a changé", format!("échec : la zone a changé depuis la capture : {} ; rien n'a été fait", refais(dite)));
    let taille = (f.zone.largeur.max(0) as usize, f.zone.hauteur.max(0) as usize);
    if f.grille.colonnes != taille.0.div_ceil(BLOC_PX) || f.grille.rangees != taille.1.div_ceil(BLOC_PX) {
        return Err(changee());
    }
    // Toujours la méthode de la fiche : un dessin comparé à l'écran (ou l'inverse) ne prouve rien.
    let relues = luminances_autour(f, f.methode, point, relire).map_err(|e| ("zone illisible", format!("échec : zone de la capture illisible maintenant ({}) ; rien n'a été fait", super::tronque(&e, 120))))?;
    let Some((b, relues)) = relues else { return Err(changee()) };
    match f.grille.extraire(&b) {
        Some(gardees) if zone_semblable(&gardees, &relues) => Ok(()),
        _ => Err(changee()),
    }
}

/// Preuve par les pixels (pure, testée), pour un point sans élément nommé : la zone du point était
/// stable entre les deux témoins et juste avant le geste, puis elle a changé au premier regard.
pub fn preuve_par_les_pixels(temoin1: &[u8], temoin2: &[u8], avant: &[u8], apres: &[u8]) -> bool {
    zone_semblable(temoin1, temoin2) && zone_semblable(temoin2, avant) && avant.len() == apres.len() && !avant.is_empty() && !zone_semblable(avant, apres)
}

// ------------------------------------------------------------------ point visé

/// `--point x,y` (pur, testé) : deux entiers séparés par une virgule (espaces tolérés).
pub fn lire_point(s: &str) -> Result<(i64, i64), String> {
    let mauvais = || format!("--point attend x,y en pixels de l'image de la capture (par exemple --point 812,344), pas « {} »", super::tronque(s, 40));
    let (x, y) = s.split_once(',').ok_or_else(mauvais)?;
    let n = |t: &str| t.trim().parse::<i64>().map_err(|_| mauvais());
    Ok((n(x)?, n(y)?))
}

/// Refus d'un point de capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointRefuse {
    /// Viser un point de cette capture est interdit (fenêtre mise à l'échelle par Windows) : code 1.
    Interdit(String),
    /// Point hors de l'image : code 2.
    HorsImage(String),
}

/// Point de l'écran visé par `--point` sur la capture (pur, testé).
pub fn point_vise(f: &Fiche, p: (i64, i64), dite: &str) -> Result<(i32, i32), PointRefuse> {
    if f.point_interdit {
        return Err(PointRefuse::Interdit(format!(
            "échec : fenêtre mise à l'échelle par Windows : passe-la devant et refais la capture ({}) ; --point est refusé pour cette capture, --numero reste possible ; rien n'a été fait",
            refais(dite)
        )));
    }
    let (w, h) = f.image_apres;
    image_vers_ecran(&f.zone, f.image_apres, p).ok_or_else(|| {
        PointRefuse::HorsImage(format!(
            "point hors de l'image : ({}, {}) ; coordonnées en pixels de cette image ({w}×{h}), de (0, 0) à ({}, {}) ; rien n'a été fait",
            p.0,
            p.1,
            w.saturating_sub(1),
            h.saturating_sub(1)
        ))
    })
}

/// Ligne « cible : » d'un point de capture (pure).
pub fn ligne_cible_point(f: &Fiche, p: (i64, i64), ecran: (i32, i32)) -> String {
    format!("cible : point ({}, {}) de {} (image {}×{}), écran ({}, {})", p.0, p.1, f.id, f.image_apres.0, f.image_apres.1, ecran.0, ecran.1)
}

// ------------------------------------------------------------------ fichiers

/// Nom d'une capture : `ecran-AAAAMMJJ-HHMMSS-mmm.png` (pur, testé).
pub fn nom_de_capture_valide(nom: &str) -> bool {
    let Some(milieu) = nom.strip_prefix("ecran-").and_then(|n| n.strip_suffix(".png")) else { return false };
    let o = milieu.as_bytes();
    o.len() == 19 && o.iter().enumerate().all(|(i, c)| if i == 8 || i == 15 { *c == b'-' } else { c.is_ascii_digit() })
}

/// Dossier des empreintes des fiches et des instants des gestes :
/// `%LOCALAPPDATA%\Sooavoice\pilote\captures` (protégé par le verrou, en écriture comme en lecture).
/// Le dossier est pris par `SHGetKnownFolderPath` (LocalAppData), jamais par la variable
/// `%LOCALAPPDATA%` : une commande lancée avec `LOCALAPPDATA=…` ne désigne pas un dossier choisi par
/// la conversation, où une fiche et son empreinte forgées deviendraient valables et les gestes
/// notés seraient oubliés.
pub fn dossier_des_empreintes() -> Result<PathBuf, String> {
    local_app_data().map(|d| d.join(crate::config::APP_DIR_NAME).join("pilote").join("captures"))
}

/// LocalAppData de l'utilisateur, par Windows (dossier connu), sans variable d'environnement.
fn local_app_data() -> Result<PathBuf, String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath};
    // SAFETY : la chaîne renvoyée est copiée puis libérée par CoTaskMemFree.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KNOWN_FOLDER_FLAG(0), None).map_err(|e| format!("dossier de données introuvable ({e})"))?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s.map(PathBuf::from).map_err(|e| format!("dossier de données illisible ({e})"))
    }
}

/// Juste avant qu'un geste parte (tout geste de `pilote-souris` et de `pilote-ui` : `cliquer`,
/// `pointer`, `ecrire`) : Sooavoice est prévenu (voir [`prevenir_l_application`]), PUIS l'instant
/// du geste est noté pour la fenêtre `hwnd`, ce qui consomme ses captures numérotées faites avant.
/// Un préavis refusé ne consomme donc rien : la même commande, refaite, vaut encore. `Err` : aucun
/// geste ne doit partir (code 1).
pub fn noter_geste_maintenant(hwnd: isize) -> Result<(), String> {
    prevenir_l_application(None)?;
    dossier_des_empreintes().and_then(|d| noter_geste(&d, hwnd as i64, chrono::Utc::now().timestamp_millis()))
}

/// Préavis acceptés par Sooavoice dans ce processus : autant de fins lui seront dites (voir
/// [`fin_des_gestes`]). Un compte et non un drapeau : `pilote-souris defiler` peut annoncer deux
/// fois (accessibilité refusée, puis molette), et Sooavoice compte chaque préavis.
static GESTES_ANNONCES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Délai du client pour un préavis : plus long que l'attente de l'application (2,5 s, verrou des
/// saisies) et l'ouverture du tube (1 s au plus) réunies, pour ne jamais abandonner un préavis que
/// l'application accepte ensuite (il resterait sans fin).
const DELAI_PREAVIS: std::time::Duration = std::time::Duration::from_secs(4);

/// Préavis d'un ordre de `pilote-ordre`, qui agit dans ce processus (frappes injectées dans
/// ChatGPT, raccourcis, tâche de Freefall) : Sooavoice est prévenu comme d'un geste (voir
/// [`prevenir_l_application`]) une fois l'ordre reconnu, avant qu'il agisse (un ordre non reconnu
/// n'invalide rien) ; le préavis est renouvelé toutes les [`RENOUVELLEMENT_ORDRE`] tant qu'il vit
/// (une tâche de Freefall dure plus que l'échéance de l'application), puis les fins sont dites
/// quand il est lâché.
pub struct PreavisDOrdre<'a> {
    stop: Option<crossbeam_channel::Sender<()>>,
    fil: Option<std::thread::JoinHandle<()>>,
    finir: Option<Box<dyn FnOnce() + 'a>>,
}

impl Drop for PreavisDOrdre<'_> {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(t) = self.fil.take() {
            let _ = t.join();
        }
        if let Some(f) = self.finir.take() {
            f();
        }
    }
}

/// Préavis d'un ordre de ce processus auprès de Sooavoice. Ses renouvellements portent
/// l'identifiant de l'ordre : Sooavoice ne les compte sans attendre le verrou des saisies que
/// pour cet ordre-là (voir `Gestes::annoncer`).
pub fn preavis_d_ordre() -> Result<PreavisDOrdre<'static>, String> {
    let id = format!("{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default());
    preavis_d_ordre_par(move || prevenir_l_application(Some(&id)), fin_des_gestes, RENOUVELLEMENT_ORDRE, REESSAI_RENOUVELLEMENT)
}

/// [`preavis_d_ordre`], le préavis, les fins et les délais donnés (tests).
pub(crate) fn preavis_d_ordre_par<'a>(
    prevenir: impl Fn() -> Result<(), String> + Send + 'static,
    finir: impl FnOnce() + 'a,
    periode: std::time::Duration,
    reessai: std::time::Duration,
) -> Result<PreavisDOrdre<'a>, String> {
    prevenir()?;
    let (stop_tx, stop_rx) = crossbeam_channel::bounded::<()>(0);
    let fil = std::thread::Builder::new()
        .name("sv-preavis-ordre".into())
        .spawn(move || {
            // Un renouvellement refusé est retenté vite. Sooavoice compte le renouvellement d'un
            // ordre en cours sans attendre le verrou des saisies (voir `Gestes::annoncer`) :
            // l'échéance ne tombe pas pendant l'ordre, même pendant une longue phrase.
            let mut attente = periode;
            while let Err(crossbeam_channel::RecvTimeoutError::Timeout) = stop_rx.recv_timeout(attente) {
                attente = if prevenir().is_ok() { periode } else { reessai };
            }
        })
        .ok();
    Ok(PreavisDOrdre { stop: Some(stop_tx), fil, finir: Some(Box::new(finir)) })
}

/// L'ordre `agir` sous un préavis donné par [`preavis_d_ordre_par`] (tests). `Err` : préavis
/// refusé, rien n'est fait.
#[cfg(test)]
pub(crate) fn pendant_un_ordre_par<T>(
    prevenir: impl Fn() -> Result<(), String> + Send + 'static,
    finir: impl FnOnce(),
    periode: std::time::Duration,
    reessai: std::time::Duration,
    agir: impl FnOnce() -> T,
) -> Result<T, String> {
    let _preavis = preavis_d_ordre_par(prevenir, finir, periode, reessai)?;
    Ok(agir())
}

/// Renouvellement du préavis d'un ordre qui dure : le tiers de l'échéance de l'application
/// (`DUREE_MAX_GESTE`, 15 s), pour que deux essais manqués de suite ne la laissent pas tomber.
const RENOUVELLEMENT_ORDRE: std::time::Duration = std::time::Duration::from_secs(5);
/// Nouvel essai d'un renouvellement refusé.
const REESSAI_RENOUVELLEMENT: std::time::Duration = std::time::Duration::from_secs(1);

/// Prévient Sooavoice (canal du pilote, requête `geste`) qu'un geste injecté va partir : ce qui a
/// été dicté avant, et jusqu'à la fin des gestes, n'est plus effaçable par « Fafao » ni corrigeable
/// par « Amboary » (un clic injecté ne compte pas comme saisie de l'utilisateur, un `SetValue`
/// n'est pas une saisie du tout : sans cela, le tampon croirait encore le curseur au bout de la
/// dernière dictée). Voir [`issue_du_preavis`].
fn prevenir_l_application(ordre: Option<&str>) -> Result<(), String> {
    // Les tests ne parlent jamais à l'application qui tourne peut-être sur ce poste.
    if cfg!(test) {
        return Ok(());
    }
    // À l'application en service, quel que soit son programme (un build d'un autre dossier peut
    // la prévenir) : un préavis ne donne aucun droit, il ne fait qu'invalider le tampon. Seul
    // l'accord d'un geste verrouillé exige le même programme (`demander_a_l_application`).
    prevenir_par(&crate::pilot::canal::demander, crate::win::instance::is_running, &GESTES_ANNONCES, ordre)
}

/// Requête au canal du pilote (`canal::demander`, ou un canal factice dans les tests).
pub(crate) type Demande<'a> = &'a dyn Fn(&serde_json::Value, std::time::Duration) -> Result<serde_json::Value, String>;

/// Un préavis par `demander` ; accepté, il est compté dans `compte` (une fin lui sera dite).
/// `ordre` : identifiant de l'ordre de `pilote-ordre` qui le renouvelle (None : un geste).
pub(crate) fn prevenir_par(demander: Demande, lancee: impl Fn() -> bool, compte: &std::sync::atomic::AtomicUsize, ordre: Option<&str>) -> Result<(), String> {
    let mut req = serde_json::json!({ "type": "geste" });
    if let Some(o) = ordre {
        req["ordre"] = o.into();
    }
    let r = demander(&req, DELAI_PREAVIS);
    if issue_du_preavis(r, lancee)? {
        compte.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    Ok(())
}

/// Attente conseillée avant de refaire un geste refusé pendant le démarrage de Sooavoice.
pub const REESSAI_DEMARRAGE_S: u64 = 10;

/// Issue d'un préavis : `Ok(true)` annoncé, `Ok(false)` Sooavoice absent (rien à prévenir), `Err` :
/// aucun geste. Tube absent alors que Sooavoice tourne (`lancee` : sa fenêtre de messages existe ;
/// canal non démarré, pilote en panne) : aucun geste non plus, sinon il partirait sans que le tampon
/// soit invalidé.
fn issue_du_preavis(r: Result<serde_json::Value, String>, lancee: impl Fn() -> bool) -> Result<bool, String> {
    use crate::pilot::canal;
    match r {
        Ok(v) => match v.get("erreur").and_then(serde_json::Value::as_str) {
            None => Ok(true),
            Some(e) if e.contains("type de requête inconnu") => {
                Err("le Sooavoice en service est d'une version qui ne connaît pas le préavis de geste : demande à l'utilisateur de le redémarrer".into())
            }
            Some(e) => Err(format!("Sooavoice n'a pas pu être prévenu du geste ({e})")),
        },
        Err(e) if canal::absent(&e) && !lancee() => Ok(false),
        Err(e) if canal::absent(&e) => Err(format!(
            "Sooavoice tourne mais son canal du pilote n'est pas ouvert (démarrage en cours, ou pilote indisponible) : il ne peut pas être prévenu du geste ; refais le geste dans {REESSAI_DEMARRAGE_S} s, et si le refus dure, demande à l'utilisateur de redémarrer Sooavoice"
        )),
        Err(e) => Err(format!("Sooavoice n'a pas pu être prévenu du geste ({e})")),
    }
}

/// À la sortie de `pilote-souris`, de `pilote-ui` et de `pilote-ordre` : dit à Sooavoice que les
/// gestes annoncés sont finis, une fin par préavis accepté (sinon il les attend jusqu'à 15 s, sans
/// rien rendre effaçable entre-temps). Sans réponse, rien de plus : l'attente expire d'elle-même.
pub fn fin_des_gestes() {
    if cfg!(test) {
        return;
    }
    fins_par(&crate::pilot::canal::demander, &GESTES_ANNONCES);
}

/// Une fin par préavis compté. Toutes sont tentées : une fin en erreur (délai du client dépassé,
/// alors que l'application l'a peut-être traitée) n'arrête pas les suivantes ; seul un canal
/// absent arrête (plus personne à prévenir).
pub(crate) fn fins_par(demander: Demande, compte: &std::sync::atomic::AtomicUsize) {
    for _ in 0..compte.swap(0, std::sync::atomic::Ordering::SeqCst) {
        if let Err(e) = demander(&serde_json::json!({ "type": "geste", "fin": true }), std::time::Duration::from_secs(2)) {
            if crate::pilot::canal::absent(&e) {
                break;
            }
        }
    }
}

/// Empreinte SHA-256 du contenu, en hexadécimal.
pub fn empreinte(octets: &[u8]) -> String {
    Sha256::digest(octets).iter().map(|b| format!("{b:02x}")).collect()
}

/// Fichier de l'empreinte d'une fiche dans le dossier des empreintes.
fn fichier_empreinte(empreintes: &Path, id: &str) -> PathBuf {
    empreintes.join(format!("{}.sha256", id.trim_end_matches(".png")))
}

/// Garde l'empreinte de la fiche `id` (dossier créé au besoin).
pub fn noter_empreinte(empreintes: &Path, id: &str, octets: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(empreintes).and_then(|_| std::fs::write(fichier_empreinte(empreintes, id), empreinte(octets))).map_err(|e| format!("empreinte de la fiche non écrite ({e})"))
}

/// Conseil donné quand la capture ne peut pas servir (pur).
pub fn refais(fenetre: &str) -> String {
    format!("refais pilote-ecran --reperes --fenetre {}", super::argument_dit(fenetre))
}

/// Fiche d'une capture désignée par `--capture` (code 2 sinon) : chemin rendu canonique, dans le
/// dossier des captures, nom `ecran-<horodatage>.png`, fiche sœur présente, empreinte gardée par
/// Sooavoice identique, version et identifiant attendus.
pub fn charger_fiche(png: &Path, dossier: &Path, empreintes: &Path, fenetre: &str) -> Result<Fiche, String> {
    let nom = png.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let Ok(chemin) = png.canonicalize() else {
        return Err(format!("capture introuvable : {} ; {}", super::tronque(&png.display().to_string(), 200), refais(fenetre)));
    };
    let dans_le_dossier = dossier.canonicalize().is_ok_and(|d| chemin.parent() == Some(d.as_path()));
    if !dans_le_dossier {
        return Err(format!("cette image n'est pas une capture de pilote-ecran (dossier des captures de Sooavoice seulement) ; {}", refais(fenetre)));
    }
    if !nom_de_capture_valide(&nom) {
        return Err(format!("nom de capture inattendu ({}) ; {}", super::tronque(&nom, 80), refais(fenetre)));
    }
    let octets = match std::fs::read(chemin.with_extension("json")) {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(format!("capture sans fiche : {}", refais(fenetre))),
        Err(e) => return Err(format!("fiche de capture illisible ({e}) ; {}", refais(fenetre))),
    };
    let gardee = std::fs::read_to_string(fichier_empreinte(empreintes, &nom)).unwrap_or_default();
    if gardee.trim() != empreinte(&octets) {
        return Err(format!("fiche de capture non reconnue (empreinte de Sooavoice absente ou différente) ; {}", refais(fenetre)));
    }
    let f: Fiche = serde_json::from_slice(&octets).map_err(|e| format!("fiche de capture illisible ({e}) ; {}", refais(fenetre)))?;
    if f.version != VERSION || f.id != nom {
        return Err(format!("fiche de capture d'une autre version ; {}", refais(fenetre)));
    }
    Ok(f)
}

/// Derniers gestes par fenêtre (hwnd en texte → instant en ms).
pub type Gestes = BTreeMap<String, i64>;

/// Instant du dernier geste de `pilote-souris` dans la fenêtre `hwnd` ; fichier absent : aucun.
/// Illisible : `Err` (la fiche ne peut pas être dite non consommée).
pub fn dernier_geste(empreintes: &Path, hwnd: i64) -> Result<Option<i64>, String> {
    match std::fs::read(empreintes.join(FICHIER_GESTES)) {
        Ok(o) => serde_json::from_slice::<Gestes>(&o).map(|g| g.get(&hwnd.to_string()).copied()).map_err(|e| format!("instants des gestes illisibles ({e})")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("instants des gestes illisibles ({e})")),
    }
}

/// Note l'instant d'un geste dans la fenêtre `hwnd` (juste avant qu'il parte : un geste tenté consomme
/// aussi la fiche). Les instants de plus de 10 minutes sont oubliés ; un fichier illisible est
/// remplacé (il ne pourrait que faire refuser une fiche).
pub fn noter_geste(empreintes: &Path, hwnd: i64, maintenant_ms: i64) -> Result<(), String> {
    let f = empreintes.join(FICHIER_GESTES);
    let mut g: Gestes = std::fs::read(&f).ok().and_then(|o| serde_json::from_slice(&o).ok()).unwrap_or_default();
    g.retain(|_, t| maintenant_ms - *t < GESTES_GARDES_MS);
    g.insert(hwnd.to_string(), maintenant_ms);
    let texte = serde_json::to_vec(&g).map_err(|e| format!("instant du geste non noté ({e})"))?;
    let tmp = empreintes.join(format!("{FICHIER_GESTES}.{}.tmp", std::process::id()));
    std::fs::create_dir_all(empreintes)
        .and_then(|_| std::fs::write(&tmp, texte))
        .and_then(|_| std::fs::rename(&tmp, &f))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("instant du geste non noté ({e})")
        })
}

// ------------------------------------------------------------------ validité

/// La fenêtre de la fiche telle qu'elle est maintenant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FenetreMaintenant {
    pub pid: u32,
    pub rect: Rect,
    pub visible: Rect,
}

/// Validité de la fiche avant tout geste, avant la mise au premier plan (pure, testée) : âge
/// (60 s), fiche consommée par un geste fait depuis dans cette fenêtre, fenêtre vivante (même
/// `hwnd` et même `pid`), fenêtre immobile (rectangle et zone à 2 px près). `Err` : la raison
/// courte (ligne « geste : non fait ») et la ligne de sortie (code 1).
pub fn validite(f: &Fiche, maintenant_ms: i64, dernier_geste_ms: Option<i64>, fenetre: Option<FenetreMaintenant>, dite: &str) -> Result<(), (&'static str, String)> {
    let age = maintenant_ms - f.instant_ms;
    if age > AGE_MAX_MS {
        return Err(("capture trop ancienne", format!("échec : capture trop ancienne ({} s, {} au plus) : {} ; rien n'a été fait", age / 1000, AGE_MAX_MS / 1000, refais(dite))));
    }
    if age < -2000 {
        return Err(("capture datée dans le futur", format!("échec : capture datée dans le futur (horloge changée ?) : {} ; rien n'a été fait", refais(dite))));
    }
    if dernier_geste_ms.is_some_and(|g| g >= f.instant_ms) {
        return Err(("capture consommée", format!("échec : un geste a eu lieu depuis la capture : {} ; rien n'a été fait", refais(dite))));
    }
    let Some(w) = fenetre.filter(|w| w.pid == f.pid) else {
        return Err(("fenêtre disparue", format!("échec : la fenêtre de la capture n'existe plus : {} ; rien n'a été fait", refais(dite))));
    };
    let (z, v) = (&f.zone, w.visible);
    let zone_ok = (z.left - v.left).abs() <= TOLERANCE_FENETRE_PX && (z.top - v.top).abs() <= TOLERANCE_FENETRE_PX;
    if !w.rect.near(&f.rect.rect(), TOLERANCE_FENETRE_PX) || !v.near(&f.visible.rect(), TOLERANCE_FENETRE_PX) || !zone_ok {
        return Err(("la fenêtre a bougé", format!("échec : la fenêtre a bougé depuis la capture : {} ; rien n'a été fait", refais(dite))));
    }
    Ok(())
}

/// Le maillon relu est l'élément du numéro : même rôle (type), même nom, rectangle à 8 px près,
/// même identifiant d'exécution UI Automation si la fiche en a un.
pub fn est_l_element(m: &Maillon, id: Option<&Vec<i32>>, n: &Numero) -> bool {
    m.type_id == n.type_id && normalize(&m.nom) == normalize(&n.nom) && m.rect.near(&n.rect.rect(), TOLERANCE_ELEMENT_PX) && n.runtime_id.as_ref().is_none_or(|r| id == Some(r))
}

/// Rang, dans la chaîne relue au point du numéro (l'élément vu, puis ses parents), de l'élément du
/// numéro, s'il est l'élément vu ou un de ses parents au-dessus de descendants inertes (règle du
/// contrôle 7) ; `None` : « la page a changé à cet endroit » (pure, testée).
pub fn rang_du_numero(chaine: &[Maillon], ids: &[Option<Vec<i32>>], n: &Numero) -> Option<usize> {
    for (k, m) in chaine.iter().enumerate() {
        if est_l_element(m, ids.get(k).and_then(Option::as_ref), n) {
            return Some(k);
        }
        if !cherche::inerte_pour_la_souris(m) {
            return None;
        }
    }
    None
}

/// Ligne « cible : » d'un numéro de capture (pure).
pub fn ligne_cible(f: &Fiche, n: &Numero) -> String {
    format!("cible : numéro de capture [{}] de {}, ({}, {}) dans l'image, écran ({}, {})", n.k, f.id, n.point_image.0, n.point_image.1, n.point.0, n.point.1)
}

// ------------------------------------------------------------------ choix des éléments numérotés

/// Éléments de la lecture à plat qui reçoivent un numéro, dans l'ordre de priorité (pur, testé) :
/// visibles (`est_visible`), centre dans la zone de l'image, non décoratifs, ni fenêtre ni document
/// ni grand conteneur (plus du quart de la zone) ; deux éléments au même rectangle : un seul. Un
/// texte, une image ou un élément personnalisé sans motif d'action contenu dans un actionnable reste
/// dans la liste : il ne s'efface devant son porteur que si celui-ci reçoit un numéro
/// (`porteurs_des_inertes`, `chercher_les_points`). Priorité aux éléments sans nom et petits,
/// puis aux actionnables, puis aux autres ; à priorité égale, le plus petit d'abord.
pub fn numerotables(lus: &[Lu], zone: &Rect, est_visible: &dyn Fn(&Lu) -> bool) -> Vec<usize> {
    let aire_zone = f64::from(zone.width().max(0)) * f64::from(zone.height().max(0));
    let aire = |r: &Rect| i64::from(r.width().max(0)) * i64::from(r.height().max(0));
    let mut v: Vec<usize> = (0..lus.len())
        .filter(|i| {
            let l = &lus[*i];
            !matches!(l.noeud.role, Role::Decor | Role::Fenetre | Role::Document)
                && est_visible(l)
                && cherche::contient(zone, l.centre())
                && (aire(&l.rect) as f64) <= aire_zone * PART_MAX_DE_LA_ZONE
        })
        .collect();
    let classe = |l: &Lu| -> u8 {
        if l.noeud.nom.trim().is_empty() && l.rect.width() <= PETIT_PX && l.rect.height() <= PETIT_PX {
            0
        } else if l.noeud.actionnable {
            1
        } else {
            2
        }
    };
    v.sort_by_key(|i| (classe(&lus[*i]), aire(&lus[*i].rect), lus[*i].rect.top, lus[*i].rect.left));
    let mut gardes: Vec<usize> = Vec::new();
    for i in v {
        if gardes.iter().any(|g| lus[*g].rect.near(&lus[i].rect, 1)) {
            continue;
        }
        gardes.push(i);
    }
    gardes
}

/// Un texte, une image ou un élément personnalisé sans motif d'action : il s'efface devant son
/// porteur numéroté.
fn inerte_numerotable(l: &Lu) -> bool {
    !l.noeud.actionnable && matches!(l.type_id, 50020 | 50006 | 50025)
}

/// Porteurs de chaque élément de `ordre` (pur, testé) : pour un élément inerte, les actionnables de
/// `ordre` qui le contiennent (rectangle différent) ; vide pour les autres. L'inerte n'est écarté que
/// si un de ses porteurs reçoit un numéro (`chercher_les_points`) : un porteur sans point valable,
/// ou coupé par le plafond, ne fait pas disparaître ses enfants.
pub fn porteurs_des_inertes(lus: &[Lu], ordre: &[usize]) -> Vec<Vec<usize>> {
    let dedans = |a: &Rect, b: &Rect| a.left >= b.left && a.top >= b.top && a.right <= b.right && a.bottom <= b.bottom;
    ordre
        .iter()
        .map(|&i| {
            let l = &lus[i];
            if !inerte_numerotable(l) {
                return Vec::new();
            }
            ordre.iter().copied().filter(|&p| p != i && lus[p].noeud.actionnable && lus[p].rect != l.rect && dedans(&l.rect, &lus[p].rect)).collect()
        })
        .collect()
}

/// Premier point d'essai du rectangle accepté par `accepte` (le point touche vraiment l'élément,
/// aucune fenêtre ne le cache) ; `None` : l'élément n'a aucun point valable (pur).
pub fn premier_point(r: &Rect, mut accepte: impl FnMut((i32, i32)) -> bool) -> Option<(i32, i32)> {
    points_d_essai(r).into_iter().find(|p| accepte(*p))
}

/// Issue de la recherche des points.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Recherche {
    /// Éléments numérotables et leur point, dans l'ordre où ils ont été trouvés.
    pub trouves: Vec<(usize, (i32, i32))>,
    /// Des éléments n'ont pas été essayés (plafond atteint ou temps dépassé) : « numérotés en partie ».
    pub en_partie: bool,
}

/// Recherche d'un point valable pour chaque élément de `ordre` (ordre de priorité), `max` au plus
/// (pure, testée). Les porteurs d'un inerte (`porteurs`, parallèle à `ordre`) sont essayés avant
/// lui ; il n'est essayé que si aucun n'a reçu de point. `temps_depasse` est consulté avant chaque
/// essai ; `point` cherche le point d'un élément (`None` : sans point valable, non numéroté).
pub fn chercher_les_points(ordre: &[usize], porteurs: &[Vec<usize>], max: usize, mut temps_depasse: impl FnMut() -> bool, mut point: impl FnMut(usize) -> Option<(i32, i32)>) -> Recherche {
    use std::collections::HashMap;
    let mut decides: HashMap<usize, Option<(i32, i32)>> = HashMap::new();
    let mut r = Recherche::default();
    // Essaie l'élément i (s'il ne l'est pas déjà) ; `false` : la recherche s'arrête.
    let mut essayer = |i: usize, decides: &mut HashMap<usize, Option<(i32, i32)>>, r: &mut Recherche| -> bool {
        if decides.contains_key(&i) {
            return true;
        }
        if r.trouves.len() >= max || temps_depasse() {
            r.en_partie = true;
            return false;
        }
        let p = point(i);
        decides.insert(i, p);
        if let Some(p) = p {
            r.trouves.push((i, p));
        }
        true
    };
    for (j, &i) in ordre.iter().enumerate() {
        if decides.contains_key(&i) {
            continue;
        }
        let siens = porteurs.get(j).map(Vec::as_slice).unwrap_or_default();
        for &p in siens {
            if !essayer(p, &mut decides, &mut r) {
                return r;
            }
        }
        if siens.iter().any(|p| decides.get(p).is_some_and(Option::is_some)) {
            // Le porteur est numéroté : on le vise, l'inerte s'efface.
            decides.insert(i, None);
            continue;
        }
        if !essayer(i, &mut decides, &mut r) {
            return r;
        }
    }
    r
}

/// Numéros et places de leurs étiquettes (pur, testé) : numérotation dans l'ordre de lecture, puis
/// étiquettes placées (`cadre` : le cadre du numéro dans l'image) ; un numéro sans place est retiré
/// et les autres renumérotés, jusqu'à ce que tous aient une place. Rend (cadre, étiquette, k) et le
/// nombre de numéros retirés.
pub fn poser_les_numeros<T>(numeros: &mut Vec<(Numero, T)>, image: (usize, usize), cadre: impl Fn(&Numero) -> Rect) -> (Vec<(Rect, Rect, usize)>, usize) {
    let mut sans_place = 0;
    loop {
        numeroter(numeros);
        let cadres: Vec<(Rect, usize)> = numeros.iter().map(|(n, _)| (cadre(n), n.k)).collect();
        let places = placer_etiquettes(&cadres, image);
        if places.iter().all(Option::is_some) {
            return (cadres.iter().zip(places).map(|((c, k), p)| (*c, p.unwrap_or_default(), *k)).collect(), sans_place);
        }
        let avant = numeros.len();
        let mut garde = places.iter().map(Option::is_some);
        numeros.retain(|_| garde.next().unwrap_or(false));
        sans_place += avant - numeros.len();
    }
}

/// Points d'essai d'un élément, dans l'ordre : le centre, puis des points de son rectangle (pur).
pub fn points_d_essai(r: &Rect) -> Vec<(i32, i32)> {
    let (w, h) = (r.width(), r.height());
    let p = |fx: i32, fy: i32| (r.left + w * fx / 4, r.top + h * fy / 4);
    let mut v = vec![cherche::centre(r)];
    for q in [p(1, 1), p(3, 1), p(1, 3), p(3, 3), p(2, 1), p(2, 3), p(1, 2), p(3, 2)] {
        if !v.contains(&q) && cherche::contient(r, q) {
            v.push(q);
        }
    }
    v
}

/// Numéros dans l'ordre de lecture (de haut en bas, puis de gauche à droite, à 8 px près sur la
/// hauteur), de 1 à n, chacun avec ce qui l'accompagne (pur, testé).
pub fn numeroter<T>(v: &mut [(Numero, T)]) {
    // Rangées : un élément est de la rangée de la première si son haut en est à 8 px au plus
    // (écart au premier élément de la rangée, et non tranches fixes : 103 et 104 sont de la même).
    v.sort_by_key(|(n, _)| (n.rect.top, n.rect.left));
    let mut rangee = 0usize;
    let mut haut_de_la_rangee = None;
    let mut rangees = Vec::with_capacity(v.len());
    for (n, _) in v.iter() {
        match haut_de_la_rangee {
            Some(h) if n.rect.top - h <= RANGEE_PX => {}
            Some(_) => {
                rangee += 1;
                haut_de_la_rangee = Some(n.rect.top);
            }
            None => haut_de_la_rangee = Some(n.rect.top),
        }
        rangees.push(rangee);
    }
    for ((n, _), r) in v.iter_mut().zip(&rangees) {
        n.k = *r;
    }
    v.sort_by_key(|(n, _)| (n.k, n.rect.left, n.rect.top));
    for (i, (n, _)) in v.iter_mut().enumerate() {
        n.k = i + 1;
    }
}

// ------------------------------------------------------------------ étiquettes

/// Chiffres tracés à la main, 3×5 (une ligne par rangée, bit de poids fort à gauche).
pub const CHIFFRES: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];
/// Agrandissement des chiffres (3×5 → 6×10 pixels de l'image).
pub const ECHELLE: i32 = 2;
/// Marge intérieure de l'étiquette (bord noir compris).
pub const MARGE: i32 = 2;
/// Écart entre deux chiffres.
pub const ESPACE: i32 = 2;
/// Écart entre l'étiquette et le cadre de son élément (le trait le franchit).
pub const ECART: i32 = 3;

/// Taille de l'étiquette du numéro `k` (largeur, hauteur), en pixels de l'image.
pub fn taille_etiquette(k: usize) -> (i32, i32) {
    let n = k.max(1).to_string().len() as i32;
    (2 * MARGE + n * 3 * ECHELLE + (n - 1) * ESPACE, 2 * MARGE + 5 * ECHELLE)
}

fn se_touchent(a: &Rect, b: &Rect) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

fn agrandi(r: &Rect, d: i32) -> Rect {
    Rect::new(r.left - d, r.top - d, r.right + d, r.bottom + d)
}

/// Place des étiquettes (pure, testée), une par cadre (pixels de l'image), dans l'ordre : hors du
/// cadre, au-dessus, sinon à gauche, à droite, en dessous (ramenée dans l'image au bord), sans
/// toucher son cadre ni une autre étiquette ; à défaut, dans le coin d'un grand cadre. Une place
/// qui ne couvre aucun autre cadre (hormis ceux qui contiennent le sien : un conteneur n'est pas
/// caché par l'étiquette d'un de ses éléments) est préférée ; couvrir un autre cadre n'est accepté
/// qu'en dernier recours. `None` : aucune place (l'élément n'est pas numéroté plutôt que de porter
/// un numéro illisible).
pub fn placer_etiquettes(cadres: &[(Rect, usize)], image: (usize, usize)) -> Vec<Option<Rect>> {
    let (iw, ih) = (image.0 as i32, image.1 as i32);
    let mut posees: Vec<Rect> = Vec::new();
    let mut out = Vec::with_capacity(cadres.len());
    let contient = |a: &Rect, b: &Rect| a.left <= b.left && a.top <= b.top && a.right >= b.right && a.bottom >= b.bottom;
    for (j, (c, k)) in cadres.iter().enumerate() {
        let autres: Vec<Rect> = cadres.iter().enumerate().filter(|(i, (o, _))| *i != j && !contient(o, c)).map(|(_, (o, _))| *o).collect();
        let (lw, lh) = taille_etiquette(*k);
        let mut essais = vec![
            (c.left, c.top - ECART - lh),
            (c.right - lw, c.top - ECART - lh),
            (c.left - ECART - lw, c.top),
            (c.right + ECART, c.top),
            (c.left, c.bottom + ECART),
            (c.right - lw, c.bottom + ECART),
        ];
        let interieur = c.width() >= lw + 4 && c.height() >= 2 * lh;
        if interieur {
            essais.push((c.left + 1, c.top + 1));
        }
        let mut place = None;
        'passes: for eviter_les_autres in [true, false] {
            for (i, (x, y)) in essais.iter().copied().enumerate() {
                if lw > iw || lh > ih {
                    break 'passes;
                }
                let (x, y) = (x.clamp(0, iw - lw), y.clamp(0, ih - lh));
                let r = Rect::new(x, y, x + lw, y + lh);
                let dans_le_coin = interieur && i == 6;
                if (!dans_le_coin && se_touchent(&r, &agrandi(c, 1))) || posees.iter().any(|p| se_touchent(&r, &agrandi(p, 1))) {
                    continue;
                }
                if eviter_les_autres && autres.iter().any(|o| se_touchent(&r, o)) {
                    continue;
                }
                place = Some(r);
                break 'passes;
            }
        }
        if let Some(r) = place {
            posees.push(r);
        }
        out.push(place);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Contre-relecture V3 : tube absent alors que Sooavoice tourne (pilote en panne, canal non
    /// démarré) : aucun geste ; Sooavoice absent : le geste part sans préavis.
    #[test]
    fn preavis_refuse_si_l_application_tourne_sans_canal() {
        use crate::pilot::canal::ABSENT;
        assert_eq!(issue_du_preavis(Ok(serde_json::json!({})), || true), Ok(true));
        assert!(issue_du_preavis(Ok(serde_json::json!({"erreur": "occupé"})), || true).is_err());
        assert_eq!(issue_du_preavis(Err(ABSENT.into()), || false), Ok(false));
        assert!(issue_du_preavis(Err(ABSENT.into()), || true).is_err());
        assert!(issue_du_preavis(Err("délai dépassé".into()), || false).is_err());
        // Relecture souris (B4) : pendant le démarrage, le message dit quand refaire le geste ; une
        // application d'avant le préavis est nommée comme telle.
        let demarrage = issue_du_preavis(Err(ABSENT.into()), || true).unwrap_err();
        assert!(demarrage.contains(&format!("refais le geste dans {REESSAI_DEMARRAGE_S} s")), "{demarrage}");
        let ancienne = issue_du_preavis(Ok(serde_json::json!({"erreur": "type de requête inconnu"})), || true).unwrap_err();
        assert!(ancienne.contains("redémarrer"), "{ancienne}");
    }

    /// Relecture souris : le préavis part avant la note du geste (un refus ne consomme pas les
    /// captures), vers l'application en service quel que soit son programme (pas
    /// `demander_a_l_application`, réservé aux accords), avec un délai plus long que l'attente de
    /// l'application ; chaque préavis accepté est compté et autant de fins sont dites.
    #[test]
    fn preavis_avant_la_note_et_compte_juste() {
        let source = include_str!("capture.rs");
        let corps = |nom: &str| {
            let d = source.find(&format!("fn {nom}(")).unwrap_or_else(|| panic!("{nom}"));
            let f = source[d..].find("\n}\n").map_or(source.len(), |i| d + i);
            source[d..f].to_string()
        };
        let n = corps("noter_geste_maintenant");
        assert!(n.find("prevenir_l_application(None)").unwrap() < n.find("noter_geste(").unwrap());
        let p = corps("prevenir_l_application");
        assert!(p.contains("canal::demander,") && !p.contains("demander_a_l_application("));
        assert!(DELAI_PREAVIS > std::time::Duration::from_millis(2500 + 1000));
    }

    /// Relecture souris (B3) : `pilote-ordre` (hors `--sans-action`) passe par le préavis ; le
    /// renouvellement reste sous l'échéance de l'application (15 s).
    #[test]
    fn pilote_ordre_previent_sooavoice() {
        let pilote = include_str!("../../mod.rs");
        let d = pilote.find("fn dire(phrase").expect("dire");
        let corps = &pilote[d..d + pilote[d..].find("\n}\n").unwrap()];
        assert!(corps.contains("admettre_ordre(&d, freefall, || if sans_action { Ok(None) } else { capture::preavis_d_ordre().map(Some) })"));
        assert!(preavis_d_ordre().is_ok());
        // Deux renouvellements manqués de suite (refus au bout de 2,5 s, nouvel essai 1 s plus
        // tard) tiennent encore sous l'échéance de 15 s.
        let manque = std::time::Duration::from_millis(2500) + REESSAI_RENOUVELLEMENT;
        assert!(RENOUVELLEMENT_ORDRE + manque * 2 < std::time::Duration::from_secs(15));
    }

    /// Relecture M4 : le préavis d'un ordre ne part qu'une fois l'ordre reconnu (un ordre non
    /// reconnu rend 2 sans invalider le tampon) : il n'enveloppe plus `pilot::ordre` dans main.rs
    /// (voir aussi `pilot::tests::ordre_admis_avant_le_preavis`).
    #[test]
    fn preavis_apres_reconnaissance_de_l_ordre() {
        let main = include_str!("../../../main.rs");
        assert!(!main.contains("pendant_un_ordre(|| pilot::ordre("), "préavis avant la reconnaissance de l'ordre");
        assert!(!main.contains("preavis_d_ordre("));
    }

    /// Quatrième relecture (V2) : toutes les fins sont tentées, même après une fin en erreur ;
    /// seul un canal absent arrête.
    #[test]
    fn toutes_les_fins_sont_tentees() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let essais = AtomicUsize::new(0);
        let lente = |_: &serde_json::Value, _: std::time::Duration| -> Result<serde_json::Value, String> {
            if essais.fetch_add(1, Ordering::SeqCst) == 0 { Err("délai dépassé".into()) } else { Ok(serde_json::json!({})) }
        };
        let compte = AtomicUsize::new(4);
        fins_par(&lente, &compte);
        assert_eq!((essais.load(Ordering::SeqCst), compte.load(Ordering::SeqCst)), (4, 0));
        let absents = AtomicUsize::new(0);
        let absent = |_: &serde_json::Value, _: std::time::Duration| -> Result<serde_json::Value, String> {
            absents.fetch_add(1, Ordering::SeqCst);
            Err(crate::pilot::canal::ABSENT.into())
        };
        let compte = AtomicUsize::new(3);
        fins_par(&absent, &compte);
        assert_eq!((absents.load(Ordering::SeqCst), compte.load(Ordering::SeqCst)), (1, 0));
    }

    /// Quatrième relecture (V4) : `pendant_un_ordre_par` renouvelle le préavis tant que l'ordre
    /// dure, retente vite un renouvellement refusé, dit les fins une fois l'ordre fini ; un préavis
    /// refusé d'abord : rien n'est fait.
    #[test]
    fn ordre_renouvelle_et_finit() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let appels = Arc::new(AtomicUsize::new(0));
        let a = appels.clone();
        let fini = AtomicUsize::new(0);
        let ms = std::time::Duration::from_millis;
        let prevenir = move || if a.fetch_add(1, Ordering::SeqCst) == 2 { Err("occupé".to_string()) } else { Ok(()) };
        let r = pendant_un_ordre_par(prevenir, || { fini.fetch_add(1, Ordering::SeqCst); }, ms(40), ms(5), || {
            std::thread::sleep(ms(300));
            appels.load(Ordering::SeqCst)
        });
        let pendant = r.unwrap();
        assert!(pendant >= 4, "renouvellements : {pendant}");
        assert_eq!(fini.load(Ordering::SeqCst), 1);
        // Plus aucun renouvellement après l'ordre.
        let apres = appels.load(Ordering::SeqCst);
        std::thread::sleep(ms(120));
        assert_eq!(appels.load(Ordering::SeqCst), apres);
        let mut fait = false;
        let r = pendant_un_ordre_par(|| Err("refusé".to_string()), || {}, ms(40), ms(5), || fait = true);
        assert!(r.is_err() && !fait);
    }
    use crate::pilot::outils::ui::Noeud;

    fn zone(left: i32, top: i32, largeur: i32, hauteur: i32) -> Zone {
        Zone { left, top, largeur, hauteur }
    }

    #[test]
    fn conversion_image_vers_ecran() {
        // Sans réduction : X = left + xi.
        let z = zone(100, 50, 800, 600);
        assert_eq!(image_vers_ecran(&z, (800, 600), (0, 0)), Some((100, 50)));
        assert_eq!(image_vers_ecran(&z, (800, 600), (799, 599)), Some((899, 649)));
        assert_eq!(image_vers_ecran(&z, (800, 600), (812 - 100, 344 - 50)), Some((812, 344)));
        // Capture réduite par le côté (5120 → 2560 : facteur 2) : le centre du bloc de 2 px.
        let z = zone(0, 0, 5120, 1440);
        assert_eq!(image_vers_ecran(&z, (2560, 720), (0, 0)), Some((1, 1)));
        assert_eq!(image_vers_ecran(&z, (2560, 720), (2559, 719)), Some((5119, 1439)));
        // Image rognée plus petite que la zone visible : c'est la zone de l'image qui compte.
        let z = zone(-1920, 200, 1000, 700);
        assert_eq!(image_vers_ecran(&z, (1000, 700), (10, 10)), Some((-1910, 210)));
        // Origine négative et réduction non entière : floor, jamais vers le haut d'un côté et vers
        // le bas de l'autre.
        let z = zone(-2560, -300, 3000, 1000);
        let (w, h) = (2000, 667);
        let mut avant = i32::MIN;
        for xi in 0..w as i64 {
            let (x, _) = image_vers_ecran(&z, (w, h), (xi, 0)).unwrap();
            assert!(x > avant && (-2560..440).contains(&x), "{xi} → {x}");
            avant = x;
        }
        // Deux écrans d'échelles différentes : le bureau virtuel est continu en pixels physiques.
        let z = zone(-1280, 0, 1280 + 2560, 1440);
        assert_eq!(image_vers_ecran(&z, (3840, 1440), (1280, 700)), Some((0, 700)));
        assert_eq!(image_vers_ecran(&z, (3840, 1440), (1279, 700)), Some((-1, 700)));
        // Hors de l'image : aucun point.
        for p in [(-1, 0), (0, -1), (3840, 0), (0, 1440)] {
            assert_eq!(image_vers_ecran(&z, (3840, 1440), p), None, "{p:?}");
        }
        // Aller et retour : au pixel près (le centre d'un pixel agrandi peut tomber au bord du
        // pixel voisin).
        let z = zone(-700, 33, 1777, 999);
        let img = (1200, 675);
        for xi in [0i64, 1, 599, 1199] {
            let (x, y) = image_vers_ecran(&z, img, (xi, 10)).unwrap();
            let (xr, yr) = ecran_vers_image(&z, img, (x, y));
            assert!((xr - xi).abs() <= 1 && yr == 10, "{xi} → {x} → {xr}");
        }
        assert_eq!(rect_vers_image(&zone(100, 100, 200, 200), (100, 100), &Rect::new(100, 100, 102, 101)), Rect::new(0, 0, 1, 1));
    }

    #[test]
    fn methode_de_capture_et_dpi_de_la_fenetre() {
        assert_eq!(decider_methode(true, false, 144), (Methode::Ecran, false), "devant : l'écran, même mise à l'échelle");
        assert_eq!(decider_methode(false, true, 144), (Methode::Dessin, false));
        assert_eq!(decider_methode(false, false, 96), (Methode::Dessin, false), "100 % : pas d'agrandissement");
        // Fenêtre non PerMonitor à 150 % derrière une autre : pas de PrintWindow, point interdit.
        assert_eq!(decider_methode(false, false, 144), (Methode::EcranRepli, true));
        assert_eq!(serde_json::to_string(&Methode::EcranRepli).unwrap(), "\"ecran-repli\"");
        assert_eq!(Methode::Dessin.nom(), "dessin");
    }

    #[test]
    fn noms_de_capture() {
        assert!(nom_de_capture_valide("ecran-20261221-101502-118.png"));
        for n in ["ecran-20261221-101502-118.json", "ecran-2026122-101502-118.png", "Ecran-20261221-101502-118.png", "ecran-20261221_101502-118.png", "ecran-x0261221-101502-118.png", "autre.png", "ecran-.png"] {
            assert!(!nom_de_capture_valide(n), "{n}");
        }
    }

    pub(crate) fn fiche() -> Fiche {
        Fiche {
            version: VERSION,
            id: "ecran-20261221-101502-118.png".into(),
            instant_ms: 1_000_000,
            hwnd: 4242,
            pid: 77,
            programme: "chrome.exe".into(),
            titre: "Rapports - Mon outil".into(),
            rect: Rect::new(-8, -8, 1928, 1048).into(),
            visible: Rect::new(0, 0, 1920, 1040).into(),
            zone: Zone { left: 0, top: 0, largeur: 1920, hauteur: 1040 },
            image_avant: (1920, 1040),
            image_apres: (1920, 1040),
            methode: Methode::Dessin,
            ecran: Some(1),
            dpi_ecran: 96,
            dpi_fenetre: 96,
            fenetre_par_ecran: true,
            point_interdit: false,
            surgissantes: Vec::new(),
            numeros: vec![Numero { k: 1, rect: Rect::new(800, 330, 824, 354).into(), point: (812, 342), point_image: (812, 342), type_id: 50000, nom: String::new(), runtime_id: Some(vec![42, 7]) }],
            grille: Grille::default(),
        }
    }

    #[test]
    fn fiche_chargee_seulement_depuis_le_dossier_avec_son_empreinte() {
        let base = std::env::temp_dir().join(format!("sooavoice-test-fiche-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (dossier, empreintes, ailleurs) = (base.join("captures"), base.join("empreintes"), base.join("ailleurs"));
        for d in [&dossier, &empreintes, &ailleurs] {
            std::fs::create_dir_all(d).unwrap();
        }
        let f = fiche();
        let octets = serde_json::to_vec(&f).unwrap();
        let png = dossier.join(&f.id);
        std::fs::write(&png, b"png").unwrap();
        let charger = |p: &Path| charger_fiche(p, &dossier, &empreintes, "chrome");
        // Sans fiche (capture faite sans --reperes, ou d'un écran).
        assert!(charger(&png).unwrap_err().starts_with("capture sans fiche : refais pilote-ecran --reperes --fenetre chrome"));
        // Fiche sans empreinte gardée par Sooavoice (écrite par la conversation) : refusée.
        std::fs::write(png.with_extension("json"), &octets).unwrap();
        assert!(charger(&png).unwrap_err().contains("non reconnue"));
        noter_empreinte(&empreintes, &f.id, &octets).unwrap();
        assert_eq!(charger(&png).unwrap(), f);
        // Fiche modifiée après coup : refusée.
        let mut autre = f.clone();
        autre.hwnd = 1;
        std::fs::write(png.with_extension("json"), serde_json::to_vec(&autre).unwrap()).unwrap();
        assert!(charger(&png).unwrap_err().contains("non reconnue"));
        std::fs::write(png.with_extension("json"), &octets).unwrap();
        // Hors du dossier, même nom et même fiche.
        let copie = ailleurs.join(&f.id);
        std::fs::copy(&png, &copie).unwrap();
        std::fs::copy(png.with_extension("json"), copie.with_extension("json")).unwrap();
        assert!(charger(&copie).unwrap_err().contains("pas une capture de pilote-ecran"));
        // Chemin détourné vers le dossier : rendu canonique, accepté.
        assert!(charger(&dossier.join("..").join("captures").join(&f.id)).is_ok());
        // Mal nommée.
        let mal = dossier.join("ecran-recent.png");
        std::fs::write(&mal, b"png").unwrap();
        assert!(charger(&mal).unwrap_err().starts_with("nom de capture inattendu"));
        // Absente, ou fiche sans son PNG.
        assert!(charger(&dossier.join("ecran-20261221-101502-119.png")).unwrap_err().starts_with("capture introuvable"));
        std::fs::remove_file(&png).unwrap();
        assert!(charger(&png).unwrap_err().starts_with("capture introuvable"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn instants_des_gestes() {
        let dir = std::env::temp_dir().join(format!("sooavoice-test-gestes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(dernier_geste(&dir, 5), Ok(None));
        noter_geste(&dir, 5, 1_000_000).unwrap();
        noter_geste(&dir, 6, 1_000_100).unwrap();
        assert_eq!(dernier_geste(&dir, 5), Ok(Some(1_000_000)));
        assert_eq!(dernier_geste(&dir, 7), Ok(None));
        // Les vieux instants sont oubliés.
        noter_geste(&dir, 6, 1_000_000 + GESTES_GARDES_MS + 1).unwrap();
        assert_eq!(dernier_geste(&dir, 5), Ok(None));
        // Illisible : la fiche ne peut pas être dite non consommée ; noter le remplace.
        std::fs::write(dir.join(FICHIER_GESTES), b"{x").unwrap();
        assert!(dernier_geste(&dir, 6).is_err());
        noter_geste(&dir, 6, 2).unwrap();
        assert_eq!(dernier_geste(&dir, 6), Ok(Some(2)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validite_dans_le_temps() {
        let f = fiche();
        let ici = Some(FenetreMaintenant { pid: 77, rect: f.rect.rect(), visible: f.visible.rect() });
        let ok = |maintenant: i64, geste: Option<i64>, w: Option<FenetreMaintenant>| validite(&f, maintenant, geste, w, "chrome");
        assert_eq!(ok(f.instant_ms + 60_000, None, ici), Ok(()));
        // Capture de 61 s.
        let e = ok(f.instant_ms + 61_000, None, ici).unwrap_err();
        assert_eq!(e.0, "capture trop ancienne");
        assert!(e.1.contains("refais pilote-ecran --reperes --fenetre chrome") && e.1.contains("rien n'a été fait"), "{}", e.1);
        assert_eq!(ok(f.instant_ms - 5000, None, ici).unwrap_err().0, "capture datée dans le futur");
        // Fiche consommée par un geste (ou un défilement) fait depuis dans cette fenêtre.
        assert_eq!(ok(f.instant_ms + 10, Some(f.instant_ms + 5), ici).unwrap_err().0, "capture consommée");
        assert_eq!(ok(f.instant_ms + 10, Some(f.instant_ms), ici).unwrap_err().0, "capture consommée");
        assert_eq!(ok(f.instant_ms + 10, Some(f.instant_ms - 1), ici), Ok(()), "geste d'avant la capture");
        // Fenêtre disparue, ou hwnd repris par un autre processus.
        assert_eq!(ok(f.instant_ms + 10, None, None).unwrap_err().0, "fenêtre disparue");
        assert_eq!(ok(f.instant_ms + 10, None, Some(FenetreMaintenant { pid: 78, ..ici.unwrap() })).unwrap_err().0, "fenêtre disparue");
        // Fenêtre déplacée de 3 px (2 tolérés).
        let bouge = |d: i32| Some(FenetreMaintenant { pid: 77, rect: Rect::new(-8 + d, -8, 1928 + d, 1048), visible: Rect::new(d, 0, 1920 + d, 1040) });
        assert_eq!(ok(f.instant_ms + 10, None, bouge(2)), Ok(()));
        assert_eq!(ok(f.instant_ms + 10, None, bouge(3)).unwrap_err().0, "la fenêtre a bougé");
        // Redimensionnée sur place.
        let grande = Some(FenetreMaintenant { pid: 77, rect: f.rect.rect(), visible: Rect::new(0, 0, 1900, 1040) });
        assert_eq!(ok(f.instant_ms + 10, None, grande).unwrap_err().0, "la fenêtre a bougé");
    }

    fn maillon(type_id: i32, nom: &str, rect: Rect) -> Maillon {
        Maillon { type_id, nom: nom.into(), rect, ..Default::default() }
    }

    #[test]
    fn numero_relu_au_point() {
        let f = fiche();
        let n = &f.numeros[0];
        let bouton = maillon(50000, "", n.rect.rect());
        let id = Some(vec![42, 7]);
        // L'icône d'un bouton sans nom : le bouton est relu sous elle.
        let chaine = [maillon(50006, "", Rect::new(804, 334, 820, 350)), bouton.clone(), maillon(50030, "Page", Rect::new(0, 0, 1920, 1040))];
        assert_eq!(rang_du_numero(&chaine, &[None, id.clone(), None], n), Some(1));
        // Nom ou rôle changé : la page a changé à cet endroit.
        assert_eq!(rang_du_numero(&[maillon(50000, "Supprimer", n.rect.rect())], &[id.clone()], n), None);
        assert_eq!(rang_du_numero(&[maillon(50005, "", n.rect.rect())], &[id.clone()], n), None);
        // Rectangle déplacé de 9 px (8 tolérés).
        let r = n.rect.rect();
        assert_eq!(rang_du_numero(&[maillon(50000, "", Rect::new(r.left, r.top + 8, r.right, r.bottom + 8))], &[id.clone()], n), Some(0));
        assert_eq!(rang_du_numero(&[maillon(50000, "", Rect::new(r.left, r.top + 9, r.right, r.bottom + 9))], &[id.clone()], n), None);
        // Même nom, même rôle, même endroit, mais un autre élément (ligne suivante remontée).
        assert_eq!(rang_du_numero(&[bouton.clone()], &[Some(vec![42, 8])], n), None);
        assert_eq!(rang_du_numero(&[bouton.clone()], &[None], n), None, "identifiant illisible alors que la fiche en a un");
        // Sans identifiant dans la fiche : le reste suffit.
        let mut sans = n.clone();
        sans.runtime_id = None;
        assert_eq!(rang_du_numero(&[bouton.clone()], &[None], &sans), Some(0));
        // Un autre bouton sous le point (carte qui contient un bouton) : refusé.
        assert_eq!(rang_du_numero(&[maillon(50000, "Ouvrir", Rect::new(805, 335, 815, 345)), bouton], &[None, id], n), None);
        assert!(ligne_cible(&f, n).starts_with("cible : numéro de capture [1] de ecran-20261221-101502-118.png, (812, 342) dans l'image, écran (812, 342)"));
    }

    fn lu(role: Role, type_id: i32, nom: &str, rect: Rect, actionnable: bool) -> Lu {
        Lu {
            noeud: Noeud { repere: 0, profondeur: 0, role, nom: nom.into(), valeur: None, desactive: false, mot_de_passe: false, coche: false, selectionne: false, actionnable, a_valeur: false },
            type_id,
            rect,
            hors_vue: false,
            focus: false,
            defilable: false,
        }
    }

    #[test]
    fn elements_numerotes_et_priorite() {
        let z = Rect::new(0, 0, 1000, 800);
        let tous = |l: &Lu| !l.hors_vue;
        let lus = vec![
            lu(Role::Document, 50030, "Page", Rect::new(0, 0, 1000, 800), false),
            lu(Role::Groupe, 50026, "", Rect::new(0, 0, 900, 700), false),
            lu(Role::Bouton, 50000, "Exporter", Rect::new(10, 10, 110, 40), true),
            lu(Role::Texte, 50020, "Exporter", Rect::new(20, 15, 100, 35), false),
            lu(Role::Bouton, 50000, "", Rect::new(500, 10, 524, 34), true),
            lu(Role::Image, 50006, "", Rect::new(504, 14, 520, 30), false),
            lu(Role::Texte, 50020, "Titre", Rect::new(10, 100, 300, 130), false),
            lu(Role::Decor, 50027, "", Rect::new(990, 0, 1000, 800), false),
            lu(Role::Lien, 50005, "Doublon", Rect::new(10, 200, 100, 220), true),
            lu(Role::Texte, 50020, "Doublon", Rect::new(10, 200, 100, 220), false),
            lu(Role::Bouton, 50000, "Hors", Rect::new(10, 900, 100, 920), true),
        ];
        let v = numerotables(&lus, &z, &tous);
        // Petit sans nom d'abord, puis les actionnables (plus petits d'abord), puis les autres ;
        // document, grand groupe, décor, doublon et hors zone écartés. Texte et image dans leur
        // porteur restent candidats : ils ne s'effacent que si le porteur est numéroté.
        assert_eq!(v, vec![5, 4, 8, 2, 3, 6]);
        let porteurs = porteurs_des_inertes(&lus, &v);
        assert_eq!(porteurs, vec![vec![4], vec![], vec![], vec![], vec![2], vec![]]);
        // Tous les porteurs ont un point : on vise le porteur, l'inerte s'efface (le porteur est essayé
        // avant lui, même s'il vient après dans l'ordre de priorité).
        let r = chercher_les_points(&v, &porteurs, NUMEROS_MAX, || false, |i| Some(lus[i].centre()));
        assert_eq!(r.trouves.iter().map(|t| t.0).collect::<Vec<_>>(), vec![4, 8, 2, 6]);
        assert!(!r.en_partie);
        // Porteur sans point valable (son centre est sur un bouton enfant, par exemple) : ses enfants
        // inertes restent numérotés.
        let r = chercher_les_points(&v, &porteurs, NUMEROS_MAX, || false, |i| (i != 4).then(|| lus[i].centre()));
        assert_eq!(r.trouves.iter().map(|t| t.0).collect::<Vec<_>>(), vec![5, 8, 2, 6]);
        // Porteur coupé par le plafond : ni lui ni son enfant, et la capture est « en partie ».
        let r = chercher_les_points(&v, &porteurs, 1, || false, |i| Some(lus[i].centre()));
        assert_eq!(r.trouves.iter().map(|t| t.0).collect::<Vec<_>>(), vec![4]);
        assert!(r.en_partie);
        // Plafond : priorité aux petits sans nom.
        let mut beaucoup: Vec<Lu> = (0..200).map(|i| lu(Role::Bouton, 50000, &format!("B{i}"), Rect::new((i % 20) * 45, (i / 20) * 30, (i % 20) * 45 + 40, (i / 20) * 30 + 20), true)).collect();
        beaucoup.push(lu(Role::Bouton, 50000, "", Rect::new(950, 700, 970, 720), true));
        let v = numerotables(&beaucoup, &z, &tous);
        assert_eq!(v[0], 200);
        assert_eq!(v.len(), 201, "le plafond de 150 est appliqué après la recherche des points");
        // Plafond de 150 : le petit sans nom en premier, puis « en partie ».
        let porteurs = porteurs_des_inertes(&beaucoup, &v);
        let r = chercher_les_points(&v, &porteurs, NUMEROS_MAX, || false, |i| Some(beaucoup[i].centre()));
        assert_eq!(r.trouves.len(), NUMEROS_MAX);
        assert_eq!(r.trouves[0].0, 200);
        assert!(r.en_partie);
        // Exactement 150 numérotables : pas « en partie ».
        let r = chercher_les_points(&v[..150], &porteurs[..150], NUMEROS_MAX, || false, |i| Some(beaucoup[i].centre()));
        assert!(r.trouves.len() == 150 && !r.en_partie);
        // Éléments sans point valable : non numérotés, sans compter dans le plafond.
        let r = chercher_les_points(&v, &porteurs, NUMEROS_MAX, || false, |i| (i % 2 == 0).then(|| beaucoup[i].centre()));
        assert!(r.trouves.iter().all(|t| t.0 % 2 == 0) && r.trouves.len() == 101 && !r.en_partie);
        // Temps dépassé après trois essais : numérotés en partie.
        let mut n = 0;
        let r = chercher_les_points(&v, &porteurs, NUMEROS_MAX, || { n += 1; n > 3 }, |i| Some(beaucoup[i].centre()));
        assert!(r.trouves.len() == 3 && r.en_partie);
    }

    #[test]
    fn points_vises_d_une_carte_et_d_un_element_sans_point() {
        // Une carte qui contient un bouton à son centre : le point de la carte est cherché hors du
        // bouton (le centre toucherait le bouton, pas la carte).
        let carte = Rect::new(100, 100, 300, 200);
        let bouton = Rect::new(170, 130, 230, 170);
        let p = premier_point(&carte, |p| !cherche::contient(&bouton, p)).unwrap();
        assert!(cherche::contient(&carte, p) && !cherche::contient(&bouton, p), "{p:?}");
        assert_ne!(p, cherche::centre(&carte));
        // Aucun point valable (élément entièrement recouvert) : pas de point, pas de numéro.
        assert_eq!(premier_point(&carte, |_| false), None);
    }

    #[test]
    fn devant_et_surgissantes_dans_l_image() {
        assert!(devant(Some(10), 10, &[]));
        assert!(devant(Some(11), 10, &[11, 12]), "un menu de la fenêtre tient le premier plan");
        assert!(!devant(Some(13), 10, &[11, 12]));
        assert!(!devant(None, 10, &[11]));
        // Fenêtre derrière une autre avec un menu ouvert : dessin, sans les entrées du menu.
        let (m, _) = decider_methode(devant(Some(99), 10, &[11]), true, 96);
        assert_eq!(m, Methode::Dessin);
        assert!(!surgissantes_dans_l_image(m));
        // Menu devant : l'écran, qui montre le menu.
        let (m, _) = decider_methode(devant(Some(11), 10, &[11]), true, 96);
        assert_eq!(m, Methode::Ecran);
        assert!(surgissantes_dans_l_image(m) && surgissantes_dans_l_image(Methode::EcranRepli));
    }

    #[test]
    fn points_d_essai_dans_l_element() {
        let r = Rect::new(100, 100, 200, 140);
        let p = points_d_essai(&r);
        assert_eq!(p[0], (150, 120), "le centre d'abord");
        assert!(p.len() >= 5 && p.iter().all(|q| cherche::contient(&r, *q)));
        assert_eq!(points_d_essai(&Rect::new(0, 0, 1, 1)), vec![(0, 0)]);
    }

    fn num(rect: Rect) -> Numero {
        Numero { k: 0, rect: rect.into(), point: cherche::centre(&rect), point_image: (0, 0), type_id: 50000, nom: String::new(), runtime_id: None }
    }

    #[test]
    fn ordre_de_lecture_des_numeros() {
        let mut v = vec![(num(Rect::new(300, 100, 320, 120)), 'a'), (num(Rect::new(10, 103, 30, 123)), 'b'), (num(Rect::new(500, 10, 520, 30)), 'c')];
        numeroter(&mut v);
        assert_eq!(v.iter().map(|(n, x)| (n.k, n.rect.left, *x)).collect::<Vec<_>>(), vec![(1, 500, 'c'), (2, 10, 'b'), (3, 300, 'a')]);
        // Même rangée à cheval sur une tranche de 8 px (103 et 104) : de gauche à droite.
        let mut v = vec![(num(Rect::new(300, 103, 320, 123)), 'a'), (num(Rect::new(10, 104, 30, 124)), 'b')];
        numeroter(&mut v);
        assert_eq!(v.iter().map(|(n, x)| (n.k, *x)).collect::<Vec<_>>(), vec![(1, 'b'), (2, 'a')]);
        // Rangée prise depuis son premier élément : 100, 106 puis 112 (à 12 px du premier) commence
        // une autre rangée.
        let mut v = vec![(num(Rect::new(50, 112, 70, 130)), 'c'), (num(Rect::new(300, 100, 320, 120)), 'a'), (num(Rect::new(10, 106, 30, 126)), 'b')];
        numeroter(&mut v);
        assert_eq!(v.iter().map(|(_, x)| *x).collect::<String>(), "bac");
    }

    #[test]
    fn renumerotes_quand_une_etiquette_n_a_pas_de_place() {
        // Image de 30×20 : le premier élément (coin haut gauche) a sa place, le second, collé, non.
        let mut v = vec![(num(Rect::new(0, 0, 4, 4)), 'a'), (num(Rect::new(5, 0, 9, 4)), 'b'), (num(Rect::new(0, 15, 30, 20)), 'c')];
        let (poses, sans_place) = poser_les_numeros(&mut v, (30, 20), |n| n.rect.rect());
        assert!(sans_place >= 1, "{poses:?}");
        assert_eq!(poses.len(), v.len());
        // Numéros de 1 à n sans trou, dans l'ordre de lecture, une étiquette chacun.
        assert_eq!(v.iter().map(|(n, _)| n.k).collect::<Vec<_>>(), (1..=v.len()).collect::<Vec<_>>());
        assert_eq!(poses.iter().map(|p| p.2).collect::<Vec<_>>(), (1..=v.len()).collect::<Vec<_>>());
        for (i, a) in poses.iter().enumerate() {
            for b in &poses[i + 1..] {
                assert!(!se_touchent(&a.1, &b.1));
            }
        }
        // Tous ont leur place : rien de retiré.
        let mut v = vec![(num(Rect::new(100, 100, 116, 116)), 'a'), (num(Rect::new(200, 100, 216, 116)), 'b')];
        let (poses, sans_place) = poser_les_numeros(&mut v, (400, 300), |n| n.rect.rect());
        assert_eq!((poses.len(), sans_place), (2, 0));
    }

    #[test]
    fn etiquettes_hors_du_cadre_dans_l_image_sans_chevauchement() {
        assert_eq!(taille_etiquette(7), (10, 14));
        assert_eq!(taille_etiquette(12), (18, 14));
        assert_eq!(taille_etiquette(150), (26, 14));
        let img = (400, 300);
        // Au-dessus, hors du cadre.
        let c = Rect::new(100, 100, 116, 116);
        let p = placer_etiquettes(&[(c, 1)], img);
        let e = p[0].unwrap();
        assert!(e.bottom <= c.top - 1 && e.left == c.left, "{e:?}");
        // Au bord haut de l'image : à gauche, dans l'image.
        let haut = Rect::new(50, 0, 66, 16);
        let e = placer_etiquettes(&[(haut, 2)], img)[0].unwrap();
        assert!(e.top >= 0 && e.right <= haut.left - 1, "{e:?}");
        // Au coin haut gauche : à droite ou en dessous, jamais sur le cadre.
        let coin = Rect::new(0, 0, 16, 16);
        let e = placer_etiquettes(&[(coin, 3)], img)[0].unwrap();
        assert!(!se_touchent(&e, &coin) && e.left >= 0 && e.top >= 0, "{e:?}");
        // Bord droit et bas : ramenée dans l'image.
        let bas = Rect::new(390, 290, 400, 300);
        let e = placer_etiquettes(&[(bas, 4)], img)[0].unwrap();
        assert!(e.right <= 400 && e.bottom <= 300 && !se_touchent(&e, &bas), "{e:?}");
        // Une rangée serrée d'icônes de 16 px : aucune étiquette ne chevauche une autre ni un cadre
        // de son élément.
        let cadres: Vec<(Rect, usize)> = (0..12).map(|i| (Rect::new(20 + i * 20, 150, 36 + i * 20, 166), i as usize + 1)).collect();
        let p = placer_etiquettes(&cadres, img);
        let posees: Vec<Rect> = p.iter().flatten().copied().collect();
        assert!(posees.len() >= 10, "{p:?}");
        for (i, a) in posees.iter().enumerate() {
            assert!(a.left >= 0 && a.top >= 0 && a.right <= 400 && a.bottom <= 300);
            for b in &posees[i + 1..] {
                assert!(!se_touchent(a, b), "{a:?} {b:?}");
            }
        }
        for ((c, _), e) in cadres.iter().zip(&p) {
            if let Some(e) = e {
                assert!(!se_touchent(e, c), "{e:?} sur {c:?}");
            }
        }
        // Barre d'outils sur deux rangées serrées : l'étiquette d'une icône du bas ne cache pas l'icône
        // du haut (ni aucun autre cadre) quand une autre place existe.
        let deux: Vec<(Rect, usize)> = (0..2).flat_map(|r| (0..3).map(move |i| (Rect::new(100 + i * 60, 100 + r * 20, 116 + i * 60, 116 + r * 20), (r * 3 + i + 1) as usize))).collect();
        let p = placer_etiquettes(&deux, img);
        for (j, e) in p.iter().enumerate() {
            let e = e.expect("place trouvée");
            for (i, (c, _)) in deux.iter().enumerate() {
                assert!(i == j || !se_touchent(&e, c), "étiquette {} sur le cadre {}", j + 1, i + 1);
            }
        }
        // Un conteneur numéroté ne gêne pas l'étiquette d'un de ses éléments (au-dessus, dans la carte).
        let carte = Rect::new(50, 50, 300, 250);
        let dedans = Rect::new(100, 150, 116, 166);
        let p = placer_etiquettes(&[(carte, 1), (dedans, 2)], img);
        let e = p[1].unwrap();
        assert!(e.bottom <= dedans.top && e.left == dedans.left, "{e:?}");
        // Plus aucune autre place : couvrir un autre cadre en dernier recours plutôt que rien.
        let serre = [(Rect::new(0, 14, 16, 30), 1), (Rect::new(0, 0, 40, 14), 2), (Rect::new(20, 14, 40, 30), 3), (Rect::new(0, 30, 40, 44), 4)];
        let p = placer_etiquettes(&serre, (40, 44));
        assert!(p[0].is_some(), "{p:?}");
        // Image trop petite pour une étiquette : pas de numéro.
        assert_eq!(placer_etiquettes(&[(Rect::new(0, 0, 4, 4), 1)], (5, 5)), vec![None]);
    }

    fn image_unie(w: usize, h: usize, v: u8) -> Image {
        Image { largeur: w, hauteur: h, rvb: vec![v; w * h * 3] }
    }

    /// Image de la zone où le pixel (x, y) vaut `f(x, y)` en gris.
    fn image_par(w: usize, h: usize, f: impl Fn(usize, usize) -> u8) -> Image {
        let mut rvb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let v = f(x, y);
                rvb.extend_from_slice(&[v, v, v]);
            }
        }
        Image { largeur: w, hauteur: h, rvb }
    }

    #[test]
    fn grille_d_empreintes_de_l_image() {
        // 40×20 : 3 colonnes (la dernière de 8 px), 2 rangées (la dernière de 4 px).
        let img = image_par(40, 20, |x, y| if x >= 32 { 200 } else if y >= 16 { 100 } else { 10 });
        let g = Grille::de(&img);
        assert_eq!((g.colonnes, g.rangees, g.luminances.len()), (3, 2, 12));
        assert_eq!(g.extraire(&Blocs { x0: 0, y0: 0, x1: 3, y1: 2 }), Some(vec![10, 10, 200, 100, 100, 200]));
        assert_eq!(g.extraire(&Blocs { x0: 1, y0: 1, x1: 3, y1: 2 }), Some(vec![100, 200]));
        assert_eq!(g.extraire(&Blocs { x0: 0, y0: 0, x1: 4, y1: 1 }), None, "hors de la grille");
        // Luminance pondérée : rouge pur 76, vert pur 150, bleu pur 29.
        let rouge = Image { largeur: 16, hauteur: 16, rvb: [255u8, 0, 0].repeat(256) };
        assert_eq!(Grille::de(&rouge).luminances, "4c");
        // Grille abîmée : rien d'extrait.
        let abimee = Grille { colonnes: 3, rangees: 2, luminances: "zz".repeat(6) };
        assert_eq!(abimee.extraire(&Blocs { x0: 0, y0: 0, x1: 1, y1: 1 }), None);
        assert_eq!(Grille { luminances: "0a".into(), ..g }.extraire(&Blocs { x0: 0, y0: 0, x1: 1, y1: 1 }), None);
    }

    #[test]
    fn blocs_autour_d_un_point() {
        // Point aligné sur un bloc (64) : de 32 à 95, blocs 2 à 5 (4 blocs).
        assert_eq!(blocs_autour((1920, 1040), (64, 64)), Some(Blocs { x0: 2, y0: 2, x1: 6, y1: 6 }));
        // Point non aligné (70) : de 38 à 101, blocs 2 à 6 (5 blocs).
        let b = blocs_autour((1920, 1040), (70, 75)).unwrap();
        assert_eq!(b, Blocs { x0: 2, y0: 2, x1: 7, y1: 7 });
        assert_eq!(b.pixels((1920, 1040)), Rect::new(32, 32, 112, 112));
        // Au bord : borné à l'image, bloc partiel compris.
        let b = blocs_autour((1000, 700), (5, 690)).unwrap();
        assert_eq!(b, Blocs { x0: 0, y0: 41, x1: 3, y1: 44 });
        assert_eq!(b.pixels((1000, 700)), Rect::new(0, 656, 48, 700));
        // Hors de l'image.
        for p in [(-1, 5), (5, -1), (1000, 5), (5, 700)] {
            assert_eq!(blocs_autour((1000, 700), p), None, "{p:?}");
        }
    }

    #[test]
    fn luminances_d_une_partie_de_l_image() {
        let img = image_par(100, 60, |x, y| ((x / 16) * 20 + (y / 16) * 3) as u8);
        let g = Grille::de(&img);
        let b = blocs_autour((100, 60), (50, 40)).unwrap();
        let px = b.pixels((100, 60));
        // La même partie, recapturée seule : mêmes luminances que la grille.
        let partie = ecran::rogner(&img, px.left as usize, px.top as usize, px.width() as usize, px.height() as usize);
        assert_eq!(luminances_des_blocs(&partie, (px.left as usize, px.top as usize), &b, (100, 60)), g.extraire(&b));
        // Partie trop petite (fenêtre rognée par Windows) : aucun relevé.
        let courte = ecran::rogner(&img, px.left as usize, px.top as usize, px.width() as usize - 1, px.height() as usize);
        assert_eq!(luminances_des_blocs(&courte, (px.left as usize, px.top as usize), &b, (100, 60)), None);
    }

    #[test]
    fn zones_semblables_au_seuil() {
        let a = vec![100u8; 25];
        assert!(zone_semblable(&a, &a));
        // Écart moyen de 6 : semblable ; de 7 : changé.
        assert!(zone_semblable(&a, &vec![106u8; 25]));
        assert!(!zone_semblable(&a, &vec![107u8; 25]));
        // Un seul bloc au-delà de 24 suffit, même si la moyenne est faible.
        let mut un = a.clone();
        un[12] = 125;
        assert!(!zone_semblable(&a, &un));
        un[12] = 124;
        assert!(zone_semblable(&a, &un));
        // Longueurs différentes ou vide : jamais semblables.
        assert!(!zone_semblable(&a, &a[..24]));
        assert!(!zone_semblable(&[], &[]));
    }

    fn fiche_a_grille(img: &Image, methode: Methode) -> Fiche {
        let mut f = fiche();
        f.zone = Zone { left: -1920, top: 100, largeur: img.largeur as i32, hauteur: img.hauteur as i32 };
        f.image_avant = (img.largeur, img.hauteur);
        f.image_apres = (img.largeur, img.hauteur);
        f.methode = methode;
        f.grille = Grille::de(img);
        f
    }

    #[test]
    fn zone_du_point_comparee_a_la_fiche() {
        // Image de la capture : un dégradé ; la zone est sur un écran à gauche (origine négative).
        let img = image_par(300, 200, |x, y| ((x + 2 * y) % 251) as u8);
        let f = fiche_a_grille(&img, Methode::Dessin);
        let point = (-1920 + 150, 100 + 77);
        // `relire` reçoit le rectangle relatif à la zone et rend ce que la même méthode voit.
        let pareil = |r: &Reprise| -> Result<Image, String> { Ok(ecran::rogner(&img, r.relatif.left as usize, r.relatif.top as usize, r.relatif.width() as usize, r.relatif.height() as usize)) };
        assert_eq!(zone_inchangee(&f, point, pareil, "chrome"), Ok(()));
        // Zone changée autour du point (un menu ouvert, une page qui a bougé) : code 1.
        let changee = image_par(300, 200, |x, y| if (130..170).contains(&x) && (60..100).contains(&y) { 255 } else { ((x + 2 * y) % 251) as u8 });
        let autre = |r: &Reprise| -> Result<Image, String> { Ok(ecran::rogner(&changee, r.relatif.left as usize, r.relatif.top as usize, r.relatif.width() as usize, r.relatif.height() as usize)) };
        let e = zone_inchangee(&f, point, autre, "chrome").unwrap_err();
        assert_eq!(e.0, "la zone a changé");
        assert!(e.1.contains("refais pilote-ecran --reperes --fenetre chrome") && e.1.contains("rien n'a été fait"), "{}", e.1);
        // Un changement loin du point ne compte pas.
        let loin = image_par(300, 200, |x, y| if x < 40 { 0 } else { ((x + 2 * y) % 251) as u8 });
        let loin_lu = |r: &Reprise| -> Result<Image, String> { Ok(ecran::rogner(&loin, r.relatif.left as usize, r.relatif.top as usize, r.relatif.width() as usize, r.relatif.height() as usize)) };
        assert_eq!(zone_inchangee(&f, point, loin_lu, "chrome"), Ok(()));
        // Bruit léger (rendu, lissage) sous le seuil : inchangée.
        let bruit = image_par(300, 200, |x, y| ((x + 2 * y) % 251) as u8 + u8::from((x + y) % 2 == 0) * 3);
        let bruit_lu = |r: &Reprise| -> Result<Image, String> { Ok(ecran::rogner(&bruit, r.relatif.left as usize, r.relatif.top as usize, r.relatif.width() as usize, r.relatif.height() as usize)) };
        assert_eq!(zone_inchangee(&f, point, bruit_lu, "chrome"), Ok(()));
        // Capture refusée par Windows, ou image plus petite (fenêtre rognée) : code 1, jamais un geste.
        assert_eq!(zone_inchangee(&f, point, |_| Err("refusé".into()), "chrome").unwrap_err().0, "zone illisible");
        assert_eq!(zone_inchangee(&f, point, |_| Ok(image_unie(3, 3, 0)), "chrome").unwrap_err().0, "la zone a changé");
        // Grille absente ou d'une autre taille (fiche d'une autre version) : refusée.
        let mut sans = f.clone();
        sans.grille = Grille::default();
        assert_eq!(zone_inchangee(&sans, point, pareil, "chrome").unwrap_err().0, "la zone a changé");
        // Point hors de la zone : refusé.
        assert_eq!(zone_inchangee(&f, (-1921, 150), pareil, "chrome").unwrap_err().0, "la zone a changé");
    }

    #[test]
    fn recapture_par_la_methode_de_la_fiche() {
        // Le rognage du dessin : la partie visible dans le rectangle de GetWindowRect.
        assert_eq!(decalage_du_dessin(Rect::new(-8, -8, 1928, 1048), Rect::new(0, 0, 1920, 1040)), (8, 8));
        assert_eq!(decalage_du_dessin(Rect::new(10, 10, 50, 50), Rect::new(5, 5, 50, 50)), (0, 0), "jamais négatif");
        // Dessin : la fenêtre entière, rognée du décalage plus la partie relative.
        let mut f = fiche();
        f.zone = Zone { left: 0, top: 0, largeur: 1920, hauteur: 1040 };
        let r = Rect::new(100, 50, 164, 114);
        assert_eq!(reprise(&f, Methode::Dessin, r), Reprise { relatif: r, source: Source::Dessin { fenetre: Rect::new(-8, -8, 1928, 1048), rognage: (108, 58, 64, 64) } });
        // Écran (et repli) : le rectangle absolu, origine négative comprise.
        f.zone = Zone { left: -1920, top: 100, largeur: 1920, hauteur: 1040 };
        assert_eq!(reprise(&f, Methode::Ecran, r).source, Source::Ecran(Rect::new(-1820, 150, -1756, 214)));
        assert_eq!(reprise(&f, Methode::EcranRepli, r).source, Source::Ecran(Rect::new(-1820, 150, -1756, 214)));
        // La validité du point recapture par la méthode de la fiche, jamais par une autre.
        let img = image_par(300, 200, |x, y| ((x + 2 * y) % 251) as u8);
        for m in [Methode::Dessin, Methode::Ecran, Methode::EcranRepli] {
            let f = fiche_a_grille(&img, m);
            let vue = std::cell::Cell::new(None);
            let lu = |r: &Reprise| -> Result<Image, String> {
                vue.set(Some(r.source));
                Ok(ecran::rogner(&img, r.relatif.left as usize, r.relatif.top as usize, r.relatif.width() as usize, r.relatif.height() as usize))
            };
            assert_eq!(zone_inchangee(&f, (-1920 + 150, 100 + 77), lu, "chrome"), Ok(()));
            let source = vue.get().expect("zone relue");
            assert_eq!(matches!(source, Source::Dessin { .. }), m == Methode::Dessin, "{m:?} : {source:?}");
        }
    }

    #[test]
    fn preuve_par_les_pixels_seulement_sur_une_zone_stable() {
        let (calme, change) = (vec![50u8; 25], vec![200u8; 25]);
        assert!(preuve_par_les_pixels(&calme, &calme, &calme, &change));
        assert!(!preuve_par_les_pixels(&calme, &calme, &calme, &calme), "rien n'a changé");
        // La zone bougeait déjà entre les témoins (animation) : rien ne prouve le geste.
        assert!(!preuve_par_les_pixels(&calme, &change, &change, &calme));
        // Changée pendant la question, avant le geste : non plus.
        assert!(!preuve_par_les_pixels(&calme, &calme, &change, &calme));
        assert!(!preuve_par_les_pixels(&[], &[], &[], &[]));
    }

    #[test]
    fn point_de_capture_vers_l_ecran() {
        assert_eq!(lire_point("812,344"), Ok((812, 344)));
        assert_eq!(lire_point(" 3 , 4 "), Ok((3, 4)));
        assert_eq!(lire_point("-5,2"), Ok((-5, 2)));
        for p in ["812", "812;344", "a,b", "1,2,3", ""] {
            assert!(lire_point(p).unwrap_err().contains("--point attend x,y"), "{p}");
        }
        // Capture réduite (2560×1600 → 1456×910 par exemple) : le point de l'image vers l'écran.
        let mut f = fiche();
        f.zone = Zone { left: 100, top: 50, largeur: 2560, hauteur: 1600 };
        f.image_apres = (1280, 800);
        assert_eq!(point_vise(&f, (0, 0), "chrome"), Ok((101, 51)));
        assert_eq!(point_vise(&f, (640, 400), "chrome"), Ok((1381, 851)));
        // Hors de l'image : code 2, avec la taille de l'image.
        for p in [(1280, 0), (0, 800), (-1, 3)] {
            match point_vise(&f, p, "chrome") {
                Err(PointRefuse::HorsImage(l)) => assert!(l.contains("(1280×800)") && l.contains("de (0, 0) à (1279, 799)"), "{l}"),
                autre => panic!("{p:?} : {autre:?}"),
            }
        }
        // Fenêtre non PerMonitor à 150 %, capturée derrière une autre : point interdit, code 1.
        f.point_interdit = true;
        match point_vise(&f, (10, 10), "chrome") {
            Err(PointRefuse::Interdit(l)) => assert!(l.starts_with("échec : fenêtre mise à l'échelle par Windows : passe-la devant et refais la capture"), "{l}"),
            autre => panic!("{autre:?}"),
        }
        f.point_interdit = false;
        assert_eq!(ligne_cible_point(&f, (640, 400), (1381, 851)), "cible : point (640, 400) de ecran-20261221-101502-118.png (image 1280×800), écran (1381, 851)");
        // Réduction de --reperes : niveau standard, la plus stricte des deux.
        assert_eq!(NIVEAU, Niveau::Standard);
        assert_eq!(taille_pour_le_modele(1920, 1080), (1456, 819));
        assert_eq!(Niveau::HauteResolution.bornes(), (2576, 4784));
    }

    #[test]
    fn fiche_version_2_avec_sa_grille() {
        let img = image_par(40, 20, |x, _| x as u8);
        let f = fiche_a_grille(&img, Methode::Ecran);
        assert_eq!(VERSION, 2);
        let relue: Fiche = serde_json::from_slice(&serde_json::to_vec(&f).unwrap()).unwrap();
        assert_eq!(relue, f);
        // Une fiche du lot 5 (sans grille) n'est pas lue.
        let mut v = serde_json::to_value(&f).unwrap();
        v.as_object_mut().unwrap().remove("grille");
        assert!(serde_json::from_value::<Fiche>(v).is_err());
    }

    #[test]
    fn chiffres_distincts() {
        for (i, a) in CHIFFRES.iter().enumerate() {
            for b in &CHIFFRES[i + 1..] {
                assert_ne!(a, b);
            }
            assert!(a.iter().all(|l| *l <= 0b111));
        }
    }
}

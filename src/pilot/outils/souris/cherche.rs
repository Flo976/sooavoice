//! `pilote-souris`, partie pure : recherche d'un élément par son nom dans une lecture à plat,
//! visibilité, ordre de lecture, ce qui entoure le point (`contexte_plat`, `texte_voisin`).
//! Testé sans fenêtre.

use super::super::super::arrange::Rect;
use super::super::{grave_a_distance, nom_verrouille, tronque};
use super::super::ui::{Noeud, Role};
use crate::voicecmd::normalize;

/// Éléments lus au plus par une lecture à plat (au-delà, l'unicité n'est plus garantie).
pub const MAX_ELEMENTS: usize = 5000;
/// Taille minimale d'un élément visé (pixels physiques).
pub const COTE_MIN: i32 = 4;
/// Distance au plus du texte voisin d'un élément sans nom (pixels physiques, choix).
pub const VOISIN_MAX_PX: i32 = 200;
/// Texte voisin coupé à ce nombre de caractères.
pub const VOISIN_MAX_CARACTERES: usize = 60;
/// Noms du voisinage gardés au plus dans le cadre du verrou.
pub const VOISINAGE: usize = 80;
/// Distance au plus du point d'un nom du voisinage gardé dans le cadre du verrou (pixels
/// physiques, choix) : un lien « Moyens de paiement » d'un bandeau à l'autre bout de la page ne dit
/// pas ce qu'engage un « Continuer ». Un dialogue, un formulaire de paiement tiennent dans ce rayon.
/// Valeur à 100 % (96 ppp) : agrandie à l'échelle de la fenêtre (`rayon_du_cadre`), pour que le
/// rayon couvre la même part de la page à 150 % ou 200 %.
pub const CADRE_MAX_PX: i32 = 600;

/// Rayon du cadre pour une fenêtre à `dpi` points par pouce (pur, testé) : `CADRE_MAX_PX` à 96 ppp,
/// 1 200 px physiques à 200 %. Un DPI illisible (0) ou plus petit que 96 compte pour 96.
pub fn rayon_du_cadre(dpi: u32) -> i32 {
    let dpi = i64::from(dpi.clamp(96, 96 * 8));
    (i64::from(CADRE_MAX_PX) * dpi / 96) as i32
}

/// Nom du voisinage qui peut dire ce qu'engage un bouton passe-partout (pur) : un texte, un
/// en-tête, un champ (« Numéro de carte »), un conteneur voisin (cadre de paiement intégré), mais
/// aussi une case (« Je comprends que cette suppression est définitive »), une option (« Carte
/// bancaire », « PayPal »), un onglet ou un élément d'étape (« Paiement ») : ce sont des états de la
/// page, qui disent ce qu'engage le bouton. Pas un bouton, un lien, un menu ou un nœud d'arbre : son
/// nom est un autre geste, pas le cadre de celui-ci.
fn du_cadre(v: &Voisin) -> bool {
    !matches!(v.role, Role::Bouton | Role::Lien | Role::Menu | Role::Noeud | Role::Decor)
}

/// Nom du voisinage gardé dans le cadre SANS limite de distance (pur, testé) : tout nom que garde
/// `du_cadre` (texte, en-tête, champ, case, option, choix, onglet, élément d'étape, groupe,
/// document, volet, image…) et qui dit à lui seul, en peu de mots, un paiement ou une suppression
/// définitive (`grave_a_distance`, plus strict que `categorie_du_cadre`) : « Supprimer
/// définitivement le compte », « Paiement », « Numéro de carte », un groupe ou une barre d'étapes
/// « Paiement », un cadre de paiement intégré. Sur une page au titre neutre, un « Continuer »
/// éloigné de plus de 600 px de son formulaire de paiement reste ainsi verrouillé. Le reste du
/// voisinage reste borné par la distance ; les boutons, liens et menus éloignés n'entrent jamais
/// (`du_cadre`), et un texte long ou qui ne dit que « définitif » ou « Apple Pay » non plus, pour
/// ne pas poser la question en trop.
fn grave_sans_limite(v: &Voisin) -> bool {
    du_cadre(v) && grave_a_distance(&v.nom).is_some()
}

/// Un élément de la lecture à plat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lu {
    /// Rôle, nom, états (structure de `pilote-ui`).
    pub noeud: Noeud,
    /// Type de contrôle UI Automation (UIA_*ControlTypeId).
    pub type_id: i32,
    /// Rectangle à l'écran, en pixels physiques.
    pub rect: Rect,
    /// `IsOffscreen` : hors de la vue (défilé, onglet caché, menu fermé).
    pub hors_vue: bool,
    /// A le focus du clavier.
    pub focus: bool,
    /// Zone qui défile verticalement par l'accessibilité (`ScrollPattern`, `VerticallyScrollable`).
    pub defilable: bool,
}

impl Lu {
    pub fn centre(&self) -> (i32, i32) {
        centre(&self.rect)
    }

    /// Maillon de cet élément, tenu pour la cible (jugement sur l'élément seul).
    pub fn maillon_cible(&self) -> Maillon {
        Maillon { type_id: self.type_id, nom: self.noeud.nom.clone(), actionnable: self.noeud.actionnable, mot_de_passe: self.noeud.mot_de_passe, rect: self.rect, est_cible: true }
    }
}

/// Rectangle des maillons d'essai (tests des autres modules).
#[cfg(test)]
pub fn tests_rect() -> Rect {
    Rect::new(10, 10, 50, 30)
}

/// Centre d'un rectangle.
pub fn centre(r: &Rect) -> (i32, i32) {
    (r.left + r.width() / 2, r.top + r.height() / 2)
}

/// Point dans un rectangle (bords droit et bas exclus).
pub fn contient(r: &Rect, (x, y): (i32, i32)) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// Formes au plus d'un pré-filtre (choix : la condition « ou » reste courte, quelques dizaines de
/// « nom contient »).
pub const FORMES_MAX: usize = 50;

/// Formes d'une lettre de la demande repliée (minuscule sans accent) qu'un nom d'élément peut
/// porter : elle-même et chaque lettre minuscule que `normalize` replie sur elle (« e » : e, è, é,
/// ê, ë). Tirées de `normalize` lui-même : le repli des deux côtés reste le même. La casse est
/// laissée à UI Automation (`IgnoreCase`).
fn formes_de_la_lettre(c: char) -> Vec<char> {
    let mut v = vec![c];
    let cible = c.to_string();
    v.extend(('\u{C0}'..='\u{24F}').filter(|a| a.is_lowercase() && *a != c && normalize(&a.to_string()) == cible));
    v
}

/// Pré-filtre de la lecture à plat (`CreatePropertyConditionEx`, sans casse, « contient »), replié
/// des deux côtés (pur, testé). UI Automation tient compte des accents, `normalize` non : la
/// demande est repliée (« Créer » comme « Creer » donnent « creer »), puis un morceau d'un de ses
/// mots est rendu sous toutes les formes accentuées qu'un nom peut porter (« reer », « réer »,
/// « réér »…), réunies par « ou » : un nom qui correspond à la demande contient toujours l'une
/// d'elles, avec ou sans accents, des deux côtés. Morceau retenu : le plus long d'au moins deux
/// lettres dont les formes ne dépassent pas `FORMES_MAX` (à longueur égale, le moins de formes).
/// Les paires « oe », « ae » n'en font jamais partie (« œ », « æ » d'un nom s'y replient).
/// `None` : aucun morceau sûr (« à », une lettre), lecture sans condition. Le pré-filtre ne fait
/// que réduire la lecture : s'il ne trouve rien qui corresponde, la lecture se refait sans
/// condition de nom.
pub fn mot_du_prefiltre(demande: &str) -> Option<Vec<String>> {
    let norm = normalize(demande);
    // (longueur, formes, lettres) du meilleur morceau.
    let mut meilleur: Option<(usize, usize, Vec<char>)> = None;
    for mot in norm.split(' ') {
        let c: Vec<char> = mot.chars().collect();
        // Lettres prises dans une paire « oe » ou « ae » : séparateurs.
        let mut interdit = vec![false; c.len()];
        for i in 1..c.len() {
            if c[i] == 'e' && matches!(c[i - 1], 'o' | 'a') {
                interdit[i] = true;
                interdit[i - 1] = true;
            }
        }
        let nombres: Vec<usize> = c.iter().map(|l| formes_de_la_lettre(*l).len()).collect();
        for debut in 0..c.len() {
            let mut produit = 1usize;
            for fin in debut..c.len() {
                if interdit[fin] {
                    break;
                }
                produit = produit.saturating_mul(nombres[fin]);
                if produit > FORMES_MAX {
                    break;
                }
                let long = fin + 1 - debut;
                let mieux = meilleur.as_ref().is_none_or(|(l, p, _)| long > *l || (long == *l && produit < *p));
                if long >= 2 && mieux {
                    meilleur = Some((long, produit, c[debut..=fin].to_vec()));
                }
            }
        }
    }
    let (_, _, lettres) = meilleur?;
    let mut formes = vec![String::new()];
    for l in lettres {
        let f = formes_de_la_lettre(l);
        formes = formes.iter().flat_map(|debut| f.iter().map(move |x| format!("{debut}{x}"))).collect();
    }
    Some(formes)
}

/// Correspondance d'un nom d'élément avec la demande (normalisés) : exacte, ou la demande en mots
/// entiers dans le nom (« ok » ne trouve pas « bookmark »). Pas de correspondance floue : Claude
/// lit les noms, il ne les entend pas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Accord {
    Exact,
    MotsEntiers,
}

pub fn correspondance(nom: &str, demande: &str) -> Option<Accord> {
    let (n, q) = (normalize(nom), normalize(demande));
    if q.is_empty() || n.is_empty() {
        return None;
    }
    if n == q {
        return Some(Accord::Exact);
    }
    format!(" {n} ").contains(&format!(" {q} ")).then_some(Accord::MotsEntiers)
}

/// Visible pour un geste : au moins 4×4 px, centre dans une des `zones` (partie visible de la
/// fenêtre, ou d'une de ses surgissantes) et dans un écran (`dans_un_ecran`), pas hors de la vue.
pub fn visible(l: &Lu, zones: &[Rect], dans_un_ecran: &dyn Fn((i32, i32)) -> bool) -> bool {
    let c = l.centre();
    !l.hors_vue && l.rect.width() >= COTE_MIN && l.rect.height() >= COTE_MIN && zones.iter().any(|z| contient(z, c)) && dans_un_ecran(c)
}

/// Issue de la recherche par nom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouve {
    /// Indice de l'élément dans la lecture.
    Unique(usize),
    /// Plusieurs candidats visibles, dans l'ordre de lecture.
    Plusieurs(Vec<usize>),
    /// Aucun visible, mais un élément de ce nom existe hors de la vue.
    HorsDeLaVue(Vec<usize>),
    Aucun,
}

/// Ordre de lecture : de haut en bas, puis de gauche à droite (à 8 px près sur la hauteur : une
/// même ligne).
pub fn ordre_de_lecture(lus: &[Lu], indices: &mut [usize]) {
    indices.sort_by_key(|i| {
        let r = &lus[*i].rect;
        (r.top.div_euclid(8), r.left)
    });
}

/// Élément désigné par `demande` (et `role`) parmi `lus` : exact d'abord, puis mots entiers ; les
/// éléments actionnables passent devant (un lien et son texte : le lien) ; seuls les visibles
/// comptent (`est_visible`), les autres disent seulement « hors de la vue ».
pub fn trouver(lus: &[Lu], demande: &str, role: Option<Role>, est_visible: &dyn Fn(&Lu) -> bool) -> Trouve {
    let convient = |l: &Lu| l.noeud.role != Role::Decor && role.is_none_or(|r| l.noeud.role == r);
    let meilleurs = |pool: Vec<usize>| -> Vec<usize> {
        let rang = |i: &usize| correspondance(&lus[*i].noeud.nom, demande);
        let Some(meilleur) = pool.iter().filter_map(rang).min() else { return Vec::new() };
        let mut v: Vec<usize> = pool.into_iter().filter(|i| rang(i) == Some(meilleur)).collect();
        if v.iter().any(|i| lus[*i].noeud.actionnable) {
            v.retain(|i| lus[*i].noeud.actionnable);
        }
        v
    };
    let tous: Vec<usize> = (0..lus.len()).filter(|i| convient(&lus[*i]) && correspondance(&lus[*i].noeud.nom, demande).is_some()).collect();
    let mut vus = meilleurs(tous.iter().copied().filter(|i| est_visible(&lus[*i])).collect());
    ordre_de_lecture(lus, &mut vus);
    match vus.len() {
        1 => Trouve::Unique(vus[0]),
        0 if !tous.is_empty() => {
            let mut caches = meilleurs(tous);
            ordre_de_lecture(lus, &mut caches);
            Trouve::HorsDeLaVue(caches)
        }
        0 => Trouve::Aucun,
        _ => Trouve::Plusieurs(vus),
    }
}

// ------------------------------------------------------------------ ce qui entoure le point

/// Un maillon de la chaîne lue sous le point : l'élément que Windows y voit (indice 0), puis ses
/// parents en vue brute.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Maillon {
    /// Type de contrôle UI Automation (UIA_*ControlTypeId).
    pub type_id: i32,
    pub nom: String,
    /// A un motif d'action (Invoke, Toggle, SelectionItem, ExpandCollapse).
    pub actionnable: bool,
    /// Champ mot de passe (illisible : traité comme tel).
    pub mot_de_passe: bool,
    pub rect: Rect,
    /// C'est l'élément désigné (même élément UI Automation).
    pub est_cible: bool,
}

impl Maillon {
    pub fn role(&self) -> Role {
        Role::de_type(self.type_id)
    }

    /// Description courte : « Bouton « Exporter » », « Image « » ».
    pub fn decrire(&self) -> String {
        let nom = tronque(&self.nom, 60);
        if nom.is_empty() { format!("{} « »", self.role().nom()) } else { format!("{} « {nom} »", self.role().nom()) }
    }
}

/// Types de contrôle qu'une cible peut porter au-dessus d'elle sans que le clic change de sens,
/// pour la souris : texte (50020), groupe (50026), volet (50033), image (50006, l'icône `<svg>`
/// d'un bouton) et personnalisé (50025), s'ils n'ont aucun motif d'action.
pub fn inerte_pour_la_souris(m: &Maillon) -> bool {
    matches!(m.type_id, 50020 | 50026 | 50033 | 50006 | 50025) && !m.actionnable && !m.mot_de_passe
}

/// Rang de la cible dans la chaîne si l'élément sous le point est elle, ou un de ses descendants
/// inertes ; `None` : quelque chose d'autre est sous le point.
pub fn rang_de_la_cible(chaine: &[Maillon]) -> Option<usize> {
    let k = chaine.iter().position(|m| m.est_cible)?;
    chaine[..k].iter().all(inerte_pour_la_souris).then_some(k)
}

/// Un mot de passe sous le point : l'élément vu ou un de ses porteurs jusqu'à la cible comprise.
pub fn mot_de_passe_sous_le_point(chaine: &[Maillon], rang: usize) -> bool {
    chaine.iter().take(rang + 1).any(|m| m.mot_de_passe)
}

/// Même chaîne (rôles et noms) et cible au même endroit, à `tol` px près : deux lectures
/// concordantes, ou la page inchangée pendant la question.
pub fn meme_lecture(a: &[Maillon], b: &[Maillon], tol: i32) -> bool {
    let cle = |c: &[Maillon]| c.iter().map(|m| (m.type_id, normalize(&m.nom), m.est_cible)).collect::<Vec<_>>();
    let rect = |c: &[Maillon]| c.iter().find(|m| m.est_cible).map(|m| m.rect);
    cle(a) == cle(b) && matches!((rect(a), rect(b)), (Some(x), Some(y)) if x.near(&y, tol))
}

/// Porteur pour le verrou : élément qui serait actionné avec ce qu'il contient (lien, bouton,
/// élément de liste avec motif d'action…), comme `ui::contexte_de`.
pub(super) fn porteur(m: &Maillon) -> bool {
    m.actionnable || matches!(m.role(), Role::Bouton | Role::Lien | Role::Element | Role::Option | Role::Onglet | Role::Menu | Role::Noeud | Role::Case)
}

/// Un nom lu autour du point, avec son rectangle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Voisin {
    pub role: Role,
    pub nom: String,
    pub rect: Rect,
}

/// Distance d'un point à un rectangle (0 dedans), en pixels.
pub fn distance(r: &Rect, (x, y): (i32, i32)) -> i64 {
    let dx = i64::from((r.left - x).max(0).max(x - (r.right - 1)));
    let dy = i64::from((r.top - y).max(0).max(y - (r.bottom - 1)));
    ((dx * dx + dy * dy) as f64).sqrt().round() as i64
}

/// Ce qui entoure l'élément sous le point, pour `geste_verrouille_dans` (pur) :
/// - `nom` : celui de l'élément vu sous le point ;
/// - porteurs : les parents nommés actionnables ou d'un rôle porteur (bouton, lien, élément…),
///   du plus proche au plus lointain. La cible désignée n'en est un qu'à ce titre : un conteneur
///   nommé (document, groupe, volet) visé par Claude ne prête pas son nom à l'icône sans nom qui
///   est à son centre ; son nom va au cadre ;
/// - cadre : le titre de la fenêtre, les noms des simples ancêtres (document, groupe, barre), puis
///   les noms du voisinage (lus à plat dans le plus proche ancêtre fenêtre ou dialogue), les 80
///   plus proches du point (choix : un voisinage borné par la distance plutôt que par l'ordre),
///   à `CADRE_MAX_PX` au plus, hors éléments actionnables (`du_cadre`) ; les noms courts qui disent
///   un paiement ou une suppression y entrent tous, à toute distance (`grave_sans_limite`).
pub fn contexte_plat(chaine: &[Maillon], voisins: &[Voisin], point: (i32, i32), titre: &str) -> (String, Vec<String>, Vec<String>) {
    contexte_plat_dans(chaine, voisins, point, titre, CADRE_MAX_PX)
}

/// `contexte_plat`, le voisinage pris à `rayon` pixels physiques au plus (`rayon_du_cadre`).
pub fn contexte_plat_dans(chaine: &[Maillon], voisins: &[Voisin], point: (i32, i32), titre: &str, rayon: i32) -> (String, Vec<String>, Vec<String>) {
    let nom = chaine.first().map(|m| m.nom.clone()).unwrap_or_default();
    let mut porteurs = Vec::new();
    let mut cadre = Vec::new();
    if !titre.trim().is_empty() {
        cadre.push(titre.to_string());
    }
    for m in chaine.iter().skip(1) {
        if m.nom.trim().is_empty() {
            continue;
        }
        // La cible désignée par son nom garde ce nom s'il est verrouillé (un groupe « Envoyer »
        // avec une icône sans nom à son centre) : sinon le verrou ne le verrait pas.
        if porteur(m) || (m.est_cible && nom_verrouille(&m.nom)) {
            porteurs.push(m.nom.clone());
        } else {
            cadre.push(m.nom.clone());
        }
    }
    let nommes = || voisins.iter().filter(|v| !v.nom.trim().is_empty() && du_cadre(v));
    // Textes graves : tous, à toute distance, hors du plafond de `VOISINAGE`.
    let mut graves: Vec<&Voisin> = nommes().filter(|v| grave_sans_limite(v)).collect();
    graves.sort_by_key(|v| distance(&v.rect, point));
    let mut proches: Vec<&Voisin> = nommes().filter(|v| !grave_sans_limite(v) && distance(&v.rect, point) <= i64::from(rayon)).collect();
    proches.sort_by_key(|v| distance(&v.rect, point));
    cadre.extend(graves.into_iter().map(|v| v.nom.clone()));
    cadre.extend(proches.into_iter().take(VOISINAGE).map(|v| v.nom.clone()));
    (nom, porteurs, cadre)
}

/// Conteneur vu sous un point désigné sur une capture (`--point`) : document, volet, groupe,
/// fenêtre, élément personnalisé, barre, liste, arbre, tableau…, sans motif d'action ni rôle
/// porteur. Son nom est celui d'une région, pas de ce qui est visé.
pub fn conteneur_au_point(m: &Maillon) -> bool {
    !porteur(m) && matches!(m.type_id, 50030 | 50033 | 50026 | 50032 | 50025 | 50021 | 50037 | 50017 | 50010 | 50008 | 50023 | 50036 | 50028 | 50034)
}

/// Ce qui entoure un point désigné sur une capture, pour le verrou (pur, testé) : comme
/// `contexte_plat`, mais un conteneur vu sous le point (une page, un canevas, un volet) ne prête
/// pas son nom au geste : son nom va au cadre, et ce qui est visé est jugé « sans nom » (dans un
/// navigateur ou une messagerie, la question est posée). Sauf un nom que le verrou des gestes
/// verrouille (un groupe « Envoyer », « Acheter maintenant ») : il passe en porteur, et le geste est
/// jugé comme visé par ce nom. Un nom qui vient de Claude n'existe pas ici.
pub fn contexte_d_un_point(chaine: &[Maillon], voisins: &[Voisin], point: (i32, i32), titre: &str) -> (String, Vec<String>, Vec<String>) {
    contexte_d_un_point_dans(chaine, voisins, point, titre, CADRE_MAX_PX)
}

/// `contexte_d_un_point`, le voisinage pris à `rayon` pixels physiques au plus.
pub fn contexte_d_un_point_dans(chaine: &[Maillon], voisins: &[Voisin], point: (i32, i32), titre: &str, rayon: i32) -> (String, Vec<String>, Vec<String>) {
    let (mut nom, mut porteurs, mut cadre) = contexte_plat_dans(chaine, voisins, point, titre, rayon);
    if chaine.first().is_some_and(conteneur_au_point) {
        if nom_verrouille(&nom) {
            porteurs.insert(0, std::mem::take(&mut nom));
        } else if !nom.trim().is_empty() {
            cadre.insert(usize::from(!titre.trim().is_empty()), std::mem::take(&mut nom));
        }
        nom.clear();
    }
    (nom, porteurs, cadre)
}

/// Rien de nommé n'est visé au point : ni l'élément vu (conteneur exclu), ni un porteur.
pub fn rien_de_nomme_au_point(chaine: &[Maillon]) -> bool {
    let (nom, porteurs, _) = contexte_d_un_point(chaine, &[], (0, 0), "");
    nom.trim().is_empty() && porteurs.iter().all(|p| p.trim().is_empty())
}

/// Texte voisin d'un élément sans nom, pour la question d'accord (pur) : le nom de l'élément
/// nommé le plus proche du point (texte, lien, bouton, en-tête…), à 200 px au plus, coupé à 60
/// caractères ; `None` : aucun texte lisible autour. Il vient de la lecture de Sooavoice, jamais
/// d'un argument de la commande.
pub fn texte_voisin(voisins: &[Voisin], point: (i32, i32)) -> Option<String> {
    voisins
        .iter()
        .filter(|v| !v.nom.trim().is_empty() && !matches!(v.role, Role::Fenetre | Role::Document | Role::Decor))
        .map(|v| (distance(&v.rect, point), v))
        .filter(|(d, _)| *d <= i64::from(VOISIN_MAX_PX))
        .min_by_key(|(d, _)| *d)
        .map(|(_, v)| tronque(&v.nom, VOISIN_MAX_CARACTERES))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lu(role: Role, nom: &str, rect: Rect) -> Lu {
        Lu {
            noeud: Noeud {
                repere: 0,
                profondeur: 0,
                role,
                nom: nom.into(),
                valeur: None,
                desactive: false,
                mot_de_passe: false,
                coche: false,
                selectionne: false,
                actionnable: matches!(role, Role::Bouton | Role::Lien),
                a_valeur: false,
            },
            type_id: 0,
            rect,
            hors_vue: false,
            focus: false,
            defilable: false,
        }
    }

    fn r(x: i32, y: i32) -> Rect {
        Rect::new(x, y, x + 40, y + 20)
    }

    const ZONE: Rect = Rect::new(0, 0, 1000, 800);

    fn chercher(lus: &[Lu], q: &str, role: Option<Role>) -> Trouve {
        trouver(lus, q, role, &|l| visible(l, &[ZONE], &|_| true))
    }

    #[test]
    fn prefiltre_sans_accent() {
        // Ce que fait UI Automation : « nom contient » sans casse, accents comptés, une des formes.
        let garde = |nom: &str, demande: &str| mot_du_prefiltre(demande).is_some_and(|f| f.iter().any(|x| nom.to_lowercase().contains(&x.to_lowercase())));
        assert_eq!(formes_de_la_lettre('e'), ['e', 'è', 'é', 'ê', 'ë']);
        assert_eq!(formes_de_la_lettre('r'), ['r']);
        let f = mot_du_prefiltre("Exporter le rapport").unwrap();
        assert!(f.len() <= FORMES_MAX && f.contains(&"xporter".to_string()) && f.contains(&"xpörtér".to_string()), "{f:?}");
        // Défaut F : « Créer » et « Creer », dans un sens comme dans l'autre (avant : « Creer »
        // demandé ne gardait pas le bouton « Créer »).
        for (nom, demande) in [("Créer", "Creer"), ("Creer", "Créer"), ("Créer", "Créer"), ("CRÉER un compte", "creer"), ("Éditer", "Editer"), ("Editer", "Éditer")] {
            assert!(garde(nom, demande), "{nom} / {demande}");
        }
        assert!(!garde("Supprimer", "Creer"));
        // « œ », « æ » d'un nom : les paires « oe », « ae » ne sont jamais dans le morceau.
        assert!(garde("Œuvre complète", "oeuvre") && garde("Oeuvre", "Œuvre"));
        assert!(garde("Résumé", "Resume") && garde("Resume", "Résumé"));
        assert_eq!(mot_du_prefiltre("à"), None);
        assert_eq!(mot_du_prefiltre("X"), None);
        assert!(garde("OK", "ok") && garde("Bouton ok", "OK"));
    }

    #[test]
    fn correspondance_par_nom() {
        assert_eq!(correspondance("Exporter", "exporter"), Some(Accord::Exact));
        assert_eq!(correspondance("Exporter le rapport", "exporter"), Some(Accord::MotsEntiers));
        // Mots entiers : « ok » ne trouve pas « bookmark ».
        assert_eq!(correspondance("Bookmark", "ok"), None);
        assert_eq!(correspondance("OK", "ok"), Some(Accord::Exact));
        // Sans accents ni casse : « editer » trouve « Éditer ».
        assert_eq!(correspondance("Éditer", "editer"), Some(Accord::Exact));
        assert_eq!(correspondance("", "x"), None);
        assert_eq!(correspondance("x", "  "), None);
    }

    #[test]
    fn recherche_par_nom() {
        // Exact d'abord.
        let lus = vec![lu(Role::Bouton, "Exporter le rapport", r(10, 10)), lu(Role::Bouton, "Exporter", r(100, 10))];
        assert_eq!(chercher(&lus, "exporter", None), Trouve::Unique(1));
        // Rôle.
        let lus = vec![lu(Role::Lien, "Aide", r(10, 10)), lu(Role::Bouton, "Aide", r(100, 10))];
        assert_eq!(chercher(&lus, "aide", Some(Role::Bouton)), Trouve::Unique(1));
        assert_eq!(chercher(&lus, "aide", None), Trouve::Plusieurs(vec![0, 1]));
        // Doublons : un lien et son texte, le lien est pris.
        let lus = vec![lu(Role::Texte, "Exporter", r(12, 12)), lu(Role::Lien, "Exporter", r(10, 10))];
        assert_eq!(chercher(&lus, "Exporter", None), Trouve::Unique(1));
        // Un `div` sans motif d'action est trouvé (pas de filtre « actionnable »).
        let mut div = lu(Role::Groupe, "Carte du jour", r(10, 10));
        div.noeud.actionnable = false;
        assert_eq!(chercher(&[div], "carte du jour", None), Trouve::Unique(0));
        // Hors de la vue : dit à part.
        let mut cache = lu(Role::Bouton, "Suivant", r(10, 900));
        cache.hors_vue = true;
        assert_eq!(chercher(std::slice::from_ref(&cache), "suivant", None), Trouve::HorsDeLaVue(vec![0]));
        // Centre hors de la fenêtre : hors de la vue aussi.
        assert_eq!(chercher(&[lu(Role::Bouton, "Suivant", r(10, 900))], "suivant", None), Trouve::HorsDeLaVue(vec![0]));
        assert_eq!(chercher(&[lu(Role::Bouton, "Suivant", r(10, 10))], "precedent", None), Trouve::Aucun);
        // Trop petit : pas visible.
        assert_eq!(chercher(&[lu(Role::Bouton, "Mini", Rect::new(10, 10, 13, 13))], "mini", None), Trouve::HorsDeLaVue(vec![0]));
        // Décor jamais visé ; grisé trouvé (le refus est dit ensuite, code 1).
        assert_eq!(chercher(&[lu(Role::Decor, "Barre", r(10, 10))], "barre", None), Trouve::Aucun);
        let mut grise = lu(Role::Bouton, "Valider", r(10, 10));
        grise.noeud.desactive = true;
        assert_eq!(chercher(&[grise], "valider", None), Trouve::Unique(0));
        // Hors d'un écran.
        assert_eq!(trouver(&[lu(Role::Bouton, "X1", r(10, 10))], "x1", None, &|l| visible(l, &[ZONE], &|_| false)), Trouve::HorsDeLaVue(vec![0]));
    }

    #[test]
    fn ordre_de_lecture_des_candidats() {
        let lus = vec![lu(Role::Bouton, "Ok", r(300, 100)), lu(Role::Bouton, "Ok", r(10, 103)), lu(Role::Bouton, "Ok", r(10, 10))];
        assert_eq!(chercher(&lus, "ok", None), Trouve::Plusieurs(vec![2, 1, 0]));
    }

    #[test]
    fn plafond_et_duree_de_la_recherche() {
        let lus: Vec<Lu> = (0..MAX_ELEMENTS).map(|i| lu(Role::Texte, &format!("Ligne {i}"), r((i % 20) as i32 * 45, (i / 20) as i32 % 700))).collect();
        let debut = std::time::Instant::now();
        assert_eq!(chercher(&lus, "Ligne 4321", None), Trouve::Unique(4321));
        // Mesuré en release : bien sous 20 ms ; la borne laisse de la marge à une machine chargée.
        assert!(debut.elapsed() < std::time::Duration::from_millis(200), "{:?}", debut.elapsed());
    }

    fn m(type_id: i32, nom: &str) -> Maillon {
        Maillon { type_id, nom: nom.into(), actionnable: matches!(type_id, 50000 | 50005), rect: r(10, 10), ..Default::default() }
    }

    #[test]
    fn cible_sous_le_point() {
        // Image d'un bouton : acceptée comme inerte.
        let mut b = m(50000, "Exporter");
        b.est_cible = true;
        assert_eq!(rang_de_la_cible(&[m(50006, ""), b.clone()]), Some(1));
        assert_eq!(rang_de_la_cible(&[m(50025, ""), m(50020, "Exporter"), b.clone()]), Some(2));
        // Un autre bouton sous le point (carte qui contient un bouton) : refusé.
        assert_eq!(rang_de_la_cible(&[m(50000, "Supprimer"), b.clone()]), None);
        // Image actionnable : ce n'est plus un descendant inerte.
        let mut img = m(50006, "");
        img.actionnable = true;
        assert_eq!(rang_de_la_cible(&[img, b.clone()]), None);
        // Cible absente de la chaîne.
        assert_eq!(rang_de_la_cible(&[m(50006, ""), m(50000, "Autre")]), None);
        // Mot de passe sous le point.
        let mut mdp = m(50004, "Mot de passe");
        mdp.mot_de_passe = true;
        mdp.est_cible = true;
        assert!(mot_de_passe_sous_le_point(&[mdp], 0));
        assert!(!mot_de_passe_sous_le_point(&[m(50006, ""), b.clone()], 1));
    }

    #[test]
    fn lectures_concordantes() {
        let mut b = m(50000, "Exporter");
        b.est_cible = true;
        let a = vec![m(50006, ""), b.clone()];
        let mut bouge = b.clone();
        bouge.rect = Rect::new(10, 19, 50, 39);
        assert!(meme_lecture(&a, &a, 8));
        assert!(!meme_lecture(&a, &[m(50006, ""), bouge.clone()], 8), "déplacé de 9 px");
        bouge.rect = Rect::new(10, 18, 50, 38);
        assert!(meme_lecture(&a, &[m(50006, ""), bouge], 8), "8 px : toléré");
        assert!(!meme_lecture(&a, &[m(50020, "Autre"), b.clone()], 8), "autre élément sous le point");
        assert!(!meme_lecture(&a, &[m(50006, ""), m(50000, "Exporter")], 8), "plus de cible");
    }

    fn v(role: Role, nom: &str, x: i32, y: i32) -> Voisin {
        Voisin { role, nom: nom.into(), rect: r(x, y) }
    }

    #[test]
    fn contexte_autour_du_point() {
        let mut lien = m(50005, "Payer");
        lien.est_cible = true;
        let chaine = vec![m(50020, "12,90 €"), lien, m(50026, "Récapitulatif"), m(50030, "Boutique")];
        let voisins = vec![v(Role::Texte, "Loin", 500, 300), v(Role::Texte, "Total", 60, 10), v(Role::Texte, "Trop loin", 900, 700)];
        let (nom, porteurs, cadre) = contexte_plat(&chaine, &voisins, (20, 20), "Paiement - Boutique");
        assert_eq!(nom, "12,90 €");
        assert_eq!(porteurs, ["Payer"]);
        assert_eq!(cadre, ["Paiement - Boutique", "Récapitulatif", "Boutique", "Total", "Loin"]);
        // Une cible conteneur (groupe, document) ne prête pas son nom à l'icône sans nom de son
        // centre : pas de porteur, son nom va au cadre (la sûreté juge alors un élément sans nom).
        let mut groupe = m(50026, "Carte Exporter");
        groupe.est_cible = true;
        let (nom, porteurs, cadre) = contexte_plat(&[m(50006, ""), groupe], &[], (20, 20), "");
        assert_eq!(nom, "");
        assert!(porteurs.is_empty(), "{porteurs:?}");
        assert_eq!(cadre, ["Carte Exporter"]);
        let mut doc = m(50030, "Gmail");
        doc.est_cible = true;
        let (_, porteurs, _) = contexte_plat(&[m(50006, ""), m(50026, ""), doc], &[], (20, 20), "");
        assert!(porteurs.is_empty());
        // Une cible bouton reste un porteur.
        let mut bouton = m(50000, "Exporter");
        bouton.est_cible = true;
        let (_, porteurs, _) = contexte_plat(&[m(50006, ""), bouton], &[], (20, 20), "");
        assert_eq!(porteurs, ["Exporter"]);
        // Voisinage borné à 80 noms, les plus proches.
        let beaucoup: Vec<Voisin> = (0..200).map(|i| v(Role::Texte, &format!("t{i}"), 10 + i * 5, 10)).collect();
        let (_, _, cadre) = contexte_plat(&[m(50006, "")], &beaucoup, (10, 10), "");
        assert_eq!(cadre.len(), VOISINAGE);
        assert_eq!(cadre[0], "t0");
    }

    #[test]
    fn cadre_du_verrou_restreint() {
        use super::super::super::geste_verrouille_dans;
        // Défaut B : « Continuer » ou « OK » sur une page ordinaire de boutique.
        let bouton = |nom: &str| {
            let mut b = m(50000, nom);
            b.est_cible = true;
            vec![m(50020, nom), b, m(50030, "Boutique")]
        };
        let juge = |nom: &str, voisins: &[Voisin], titre: &str| {
            let chaine = bouton(nom);
            let (n, porteurs, cadre) = contexte_plat(&chaine, voisins, (20, 20), titre);
            geste_verrouille_dans(&n, "chrome.exe", &porteurs, &cadre).map(|(c, _)| c)
        };
        // Un lien ou un menu voisin qui parle de paiement ou de commande : un autre geste, pas le cadre.
        let liens = [v(Role::Lien, "Moyens de paiement", 60, 10), v(Role::Menu, "Ma commande", 60, 40), v(Role::Bouton, "Supprimer définitivement", 100, 10)];
        assert_eq!(juge("Continuer", &liens, "Boutique - Chrome"), None);
        assert_eq!(juge("OK", &liens, "Boutique - Chrome"), None);
        // Une option ordinaire à l'autre bout de l'écran : hors du cadre (borné par la distance) ;
        // un onglet « Paiement », lui, dit l'étape à toute distance (`grave_sans_limite`).
        let loin = [v(Role::Option, "PayPal", 1500, 900)];
        assert_eq!(juge("Continuer", &loin, "Boutique - Chrome"), None);
        let (_, _, cadre) = contexte_plat(&bouton("OK"), &loin, (20, 20), "");
        assert!(!cadre.iter().any(|c| c == "PayPal"), "{cadre:?}");
        assert_eq!(juge("Continuer", &[v(Role::Onglet, "Paiement", 1500, 950)], "Boutique - Chrome"), Some(Categorie::Paiement));
        // Vrais cas, inchangés : « Confirmer » dans une étape de paiement (titre, en-tête, champ de
        // carte proches), « OK » dans un dialogue de suppression définitive.
        use super::super::super::Categorie;
        assert_eq!(juge("Confirmer", &[], "Paiement - Boutique"), Some(Categorie::Paiement));
        assert_eq!(juge("Confirmer", &[v(Role::Texte, "Paiement", 20, 400)], "Boutique"), Some(Categorie::Paiement));
        assert_eq!(juge("Confirmer", &[v(Role::Champ, "Numéro de carte", 20, 300)], "Boutique"), Some(Categorie::Paiement));
        assert_eq!(juge("OK", &[v(Role::Texte, "Supprimer définitivement ces 3 éléments ?", 20, 250)], "Explorateur"), Some(Categorie::Suppression));
        // Défaut B, suite : une case, une option, un onglet ou un élément d'étape voisins sont des
        // états de la page : ils restent dans le cadre.
        assert_eq!(juge("OK", &[v(Role::Case, "Je comprends que cette suppression est définitive", 20, 200)], "Explorateur"), Some(Categorie::Suppression));
        assert_eq!(juge("Supprimer", &[v(Role::Case, "Supprimer définitivement (sans corbeille)", 20, 120)], "Explorateur"), Some(Categorie::Suppression));
        assert_eq!(juge("Continuer", &[v(Role::Option, "Carte bancaire", 20, 150), v(Role::Option, "PayPal", 20, 190)], "Boutique"), Some(Categorie::Paiement));
        assert_eq!(juge("Continuer", &[v(Role::Onglet, "Paiement", 300, 20)], "Boutique"), Some(Categorie::Paiement));
        assert_eq!(juge("Continuer", &[v(Role::Element, "Paiement", 300, 20)], "Boutique"), Some(Categorie::Paiement));
        // À 200 % : un texte à 900 px physiques (450 px de page) reste dans le cadre agrandi.
        assert_eq!((rayon_du_cadre(96), rayon_du_cadre(0), rayon_du_cadre(144), rayon_du_cadre(192)), (600, 600, 900, 1200));
        // (une case ordinaire ; un nom grave, lui, entre à toute distance, voir `cadre_garde_les_textes_graves_eloignes`)
        let loin_a_200 = [v(Role::Case, "Je comprends que cette action est définitive", 20, 900)];
        let (n, porteurs, cadre) = contexte_plat_dans(&bouton("OK"), &loin_a_200, (20, 20), "Explorateur", rayon_du_cadre(192));
        assert_eq!(geste_verrouille_dans(&n, "explorer.exe", &porteurs, &cadre).map(|(c, _)| c), Some(Categorie::Suppression));
        let (_, _, cadre) = contexte_plat_dans(&bouton("OK"), &loin_a_200, (20, 20), "Explorateur", rayon_du_cadre(96));
        assert!(!cadre.iter().any(|c| c.contains("définitive")), "à 100 %, 900 px est hors du cadre : {cadre:?}");
        // Un porteur « Payer » reste jugé (verrou par le porteur, pas par le cadre).
        let mut lien = m(50005, "Payer");
        lien.est_cible = true;
        let (n, porteurs, cadre) = contexte_plat(&[m(50020, "12,90 €"), lien], &[], (20, 20), "Boutique");
        assert_eq!(geste_verrouille_dans(&n, "chrome.exe", &porteurs, &cadre).map(|(c, _)| c), Some(Categorie::Paiement));
    }

    #[test]
    fn cadre_garde_les_textes_graves_eloignes() {
        use super::super::super::{Categorie, categorie_du_cadre, geste_verrouille_dans};
        // Relecture B : page au titre neutre, « Continuer » en bas à droite (1500, 900), le seul texte
        // grave en haut à gauche, à plus de 700 px ; ni titre, ni ancêtre, ni conteneur ne le dit.
        let bouton = |nom: &str| {
            let mut b = m(50000, nom);
            b.est_cible = true;
            vec![m(50020, nom), b, m(50030, "Console")]
        };
        let juge = |nom: &str, voisins: &[Voisin]| {
            let (n, porteurs, cadre) = contexte_plat(&bouton(nom), voisins, (1500, 900), "Console - Chrome");
            geste_verrouille_dans(&n, "chrome.exe", &porteurs, &cadre).map(|(c, _)| c)
        };
        assert_eq!(juge("Continuer", &[v(Role::Entete, "Supprimer définitivement le compte", 300, 200)]), Some(Categorie::Suppression));
        assert_eq!(juge("Valider", &[v(Role::Texte, "Paiement", 300, 300)]), Some(Categorie::Paiement));
        assert_eq!(juge("Continuer", &[v(Role::Champ, "Numéro de carte", 300, 500)]), Some(Categorie::Paiement));
        // Élément sans nom hors programme sensible (surete::juger) : le cadre seul décide.
        let (_, _, cadre) = contexte_plat(&[m(50006, "")], &[v(Role::Texte, "Paiement", 300, 300)], (1500, 900), "Console");
        assert_eq!(categorie_du_cadre(&cadre), Some(Categorie::Paiement));
        // Les boutons, liens, menus éloignés restent hors du cadre, même graves ; un texte éloigné
        // ordinaire aussi.
        let autres = [v(Role::Lien, "Moyens de paiement", 300, 200), v(Role::Bouton, "Supprimer définitivement", 300, 250), v(Role::Menu, "Paiement", 300, 300), v(Role::Texte, "Bienvenue", 300, 400)];
        assert_eq!(juge("Continuer", &autres), None);
        let (_, _, cadre) = contexte_plat(&bouton("OK"), &autres, (1500, 900), "");
        assert!(!cadre.iter().any(|c| c == "Bienvenue" || c.contains("aiement") || c.contains("Supprimer")), "{cadre:?}");
        // Hors du plafond de 80 : 200 textes proches n'éjectent pas le texte grave lointain.
        let mut beaucoup: Vec<Voisin> = (0..200).map(|i| v(Role::Texte, &format!("t{i}"), 1400 + i, 900)).collect();
        beaucoup.push(v(Role::Texte, "Paiement", 100, 100));
        assert_eq!(juge("Continuer", &beaucoup), Some(Categorie::Paiement));
        // Vérification adverse, constat 2 : tout rôle que garde `du_cadre` entre à toute distance
        // s'il est grave (groupe ou formulaire, cadre de paiement intégré, liste déroulante, case,
        // onglet, élément d'étape, option…), pas seulement texte, en-tête et champ.
        for (role, nom) in [
            (Role::Groupe, "Paiement"),
            (Role::Document, "Paiement sécurisé"),
            (Role::Volet, "Paiement"),
            (Role::Image, "Paiement sécurisé"),
            (Role::Autre, "Paiement"),
            (Role::Tableau, "Paiement"),
            (Role::Choix, "Moyen de paiement"),
            (Role::Onglet, "Paiement"),
            (Role::Element, "Paiement"),
            (Role::Option, "Carte bancaire"),
        ] {
            assert_eq!(juge("Continuer", &[v(role, nom, 100, 100)]), Some(Categorie::Paiement), "{role:?} « {nom} »");
        }
        assert_eq!(juge("OK", &[v(Role::Case, "Je comprends que la suppression est définitive", 100, 100)]), Some(Categorie::Suppression));
        // Scénario de la vérification : barre d'étapes en éléments de liste, formulaire dans un groupe.
        let etapes = [v(Role::Element, "Panier", 100, 50), v(Role::Element, "Livraison", 200, 50), v(Role::Element, "Paiement", 300, 50), v(Role::Groupe, "Paiement", 100, 200)];
        assert_eq!(juge("Continuer", &etapes), Some(Categorie::Paiement));
        // Constat 3 : formes courantes d'un formulaire de carte, reconnues à toute distance.
        for nom in ["N° de carte", "Numéro de la carte", "Cryptogramme visuel (CVV)", "Paiements acceptés", "PAIEMENT SÉCURISÉ", "NUMÉRO DE CARTE"] {
            assert_eq!(juge("Continuer", &[v(Role::Champ, nom, 100, 100)]), Some(Categorie::Paiement), "{nom}");
        }
        // Constat 4 : pas de question en trop sur un « OK » ou un « Continuer » à cause d'un texte
        // lointain qui ne dit pas l'étape elle-même (proches, ces textes comptent comme avant).
        for (bouton_nom, texte) in [
            ("Continuer sans accepter", "Suivre votre commande"),
            ("OK", "Apple Pay et Google Pay acceptés"),
            ("OK", "Résultat définitif des élections"),
            ("OK", "Permanent address"),
            ("Valider", "En validant, vous acceptez les conditions générales de vente, dont les modalités de livraison, de retour et le paiement"),
        ] {
            assert_eq!(juge(bouton_nom, &[v(Role::Texte, texte, 100, 100)]), None, "{bouton_nom} / {texte}");
        }
        let (n, porteurs, cadre) = contexte_plat(&bouton("OK"), &[v(Role::Texte, "Résultat définitif des élections", 1400, 850)], (1500, 900), "Console - Chrome");
        assert_eq!(geste_verrouille_dans(&n, "chrome.exe", &porteurs, &cadre).map(|(c, _)| c), Some(Categorie::Suppression), "proche, le cadre ordinaire juge comme avant");
    }

    #[test]
    fn contexte_d_un_point_de_capture() {
        let doc = Maillon { type_id: 50030, nom: "Boîte de réception - Gmail".into(), ..Default::default() };
        let fen = Maillon { type_id: 50032, nom: "Gmail".into(), ..Default::default() };
        // Un canevas ou une page sous le point : le nom de la page va au cadre, le geste est « sans nom ».
        let (nom, porteurs, cadre) = contexte_d_un_point(&[doc.clone(), fen.clone()], &[], (5, 5), "Gmail - Google Chrome");
        assert_eq!((nom.as_str(), porteurs.len()), ("", 0));
        assert_eq!(cadre[..3], ["Gmail - Google Chrome".to_string(), "Boîte de réception - Gmail".to_string(), "Gmail".to_string()]);
        assert!(rien_de_nomme_au_point(&[doc.clone(), fen.clone()]));
        // Une image nommée, un texte, un bouton : leur nom compte.
        let img = Maillon { type_id: 50006, nom: "Logo".into(), ..Default::default() };
        assert_eq!(contexte_d_un_point(&[img.clone(), doc.clone()], &[], (5, 5), "").0, "Logo");
        assert!(!rien_de_nomme_au_point(&[img, doc.clone()]));
        // Une icône sans nom dans un lien nommé : le porteur compte.
        let icone = Maillon { type_id: 50006, ..Default::default() };
        let lien = Maillon { type_id: 50005, nom: "Envoyer".into(), actionnable: true, ..Default::default() };
        let (nom, porteurs, _) = contexte_d_un_point(&[icone.clone(), lien.clone(), doc.clone()], &[], (5, 5), "");
        assert_eq!((nom.as_str(), porteurs), ("", vec!["Envoyer".to_string()]));
        assert!(!rien_de_nomme_au_point(&[icone.clone(), lien]));
        assert!(rien_de_nomme_au_point(&[icone, doc.clone()]));
        // Un groupe actionnable (élément cliquable d'une page) n'est pas un simple conteneur.
        let cliquable = Maillon { type_id: 50026, nom: "Ouvrir le message".into(), actionnable: true, ..Default::default() };
        assert_eq!(contexte_d_un_point(&[cliquable, doc.clone()], &[], (5, 5), "").0, "Ouvrir le message");
        // Un conteneur au nom verrouillé (div sans rôle « Envoyer ») garde son nom, en porteur.
        let groupe = Maillon { type_id: 50026, nom: "Acheter maintenant".into(), ..Default::default() };
        let (nom, porteurs, cadre) = contexte_d_un_point(&[groupe.clone(), doc.clone()], &[], (5, 5), "");
        assert_eq!((nom.as_str(), porteurs), ("", vec!["Acheter maintenant".to_string()]));
        assert!(!cadre.contains(&"Acheter maintenant".to_string()));
        assert!(!rien_de_nomme_au_point(&[groupe, doc.clone()]));
        // Même règle pour un conteneur visé par son nom, une icône sans nom à son centre (lot 3).
        let icone = Maillon { type_id: 50006, ..Default::default() };
        let cible = Maillon { type_id: 50026, nom: "Envoyer".into(), est_cible: true, ..Default::default() };
        let (_, porteurs, _) = contexte_plat(&[icone.clone(), cible, doc.clone()], &[], (5, 5), "");
        assert_eq!(porteurs, ["Envoyer"]);
        // Un conteneur au nom ordinaire, visé par son nom, reste au cadre.
        let cible = Maillon { type_id: 50026, nom: "Rapports".into(), est_cible: true, ..Default::default() };
        let (_, porteurs, cadre) = contexte_plat(&[icone, cible, doc], &[], (5, 5), "");
        assert!(porteurs.is_empty() && cadre.contains(&"Rapports".to_string()));
    }

    #[test]
    fn texte_voisin_le_plus_proche() {
        let voisins = vec![v(Role::Texte, "Loin", 400, 10), v(Role::Lien, "Rechercher", 60, 10), v(Role::Document, "Page", 0, 0)];
        assert_eq!(texte_voisin(&voisins, (20, 20)).as_deref(), Some("Rechercher"));
        // Coupé à 60 caractères.
        let long = "a".repeat(100);
        let t = texte_voisin(&[v(Role::Texte, &long, 30, 10)], (20, 20)).unwrap();
        assert_eq!(t.chars().count(), 61);
        assert!(t.ends_with('…'));
        // Rien à 200 px : aucun texte lisible autour.
        assert_eq!(texte_voisin(&[v(Role::Texte, "Loin", 400, 10)], (20, 20)), None);
        assert_eq!(texte_voisin(&[v(Role::Texte, "Bord", 220, 10)], (20, 20)).as_deref(), Some("Bord"), "200 px pile");
        assert_eq!(texte_voisin(&[], (20, 20)), None);
    }

    #[test]
    fn distances() {
        let b = Rect::new(10, 10, 20, 20);
        assert_eq!(distance(&b, (15, 15)), 0);
        assert_eq!(distance(&b, (25, 15)), 6);
        assert_eq!(distance(&b, (15, 0)), 10);
    }
}

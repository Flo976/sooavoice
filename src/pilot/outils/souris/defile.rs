//! `pilote-souris defiler` et `survol`, partie pure : choix de la zone qui défile, point de la
//! molette, réglage de Windows pour la molette, ce que la molette changerait sous le point, constat
//! du défilement et de ce qui est apparu. Testé sans fenêtre.

use std::collections::HashMap;

use super::super::super::arrange::Rect;
use super::super::ui::Role;
use super::cherche::{Lu, Maillon, centre, contient};
use crate::voicecmd::normalize;

/// Petits pas (« ligne ») du motif de défilement par cran : un cran de molette fait défiler trois
/// lignes avec le réglage par défaut de Windows (choix).
pub const PAS_PAR_CRAN: usize = 3;
/// Éléments apparus ou entrés dans la vue listés au plus.
pub const APPARUS_MAX: usize = 30;
/// Valeur de `MouseWheelRouting` (`HKCU\Control Panel\Desktop`) : la molette va à la fenêtre sous le
/// curseur (« Faire défiler les fenêtres inactives quand je les survole »).
pub const ROUTAGE_SOUS_LE_CURSEUR: u32 = 2;

/// Pas du motif de défilement pour `crans` crans (validés de −15 à 15, sans zéro).
pub fn pas_du_motif(crans: i32) -> usize {
    crans.unsigned_abs() as usize * PAS_PAR_CRAN
}

fn aire(r: &Rect) -> i64 {
    i64::from(r.width().max(0)) * i64::from(r.height().max(0))
}

/// Intersection de deux rectangles (vide : `None`).
pub fn intersection(a: &Rect, b: &Rect) -> Option<Rect> {
    let r = Rect::new(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom));
    (r.width() > 0 && r.height() > 0).then_some(r)
}

/// Une zone qui défile compte si elle n'est pas hors de la vue et touche une des `vues` (partie
/// visible de la fenêtre ou d'une surgissante) : une liste plus haute que la fenêtre a souvent son
/// centre hors de la vue, elle défile quand même.
pub fn touche_la_vue(l: &Lu, vues: &[Rect]) -> bool {
    !l.hors_vue && l.rect.width() >= super::cherche::COTE_MIN && l.rect.height() >= super::cherche::COTE_MIN && vues.iter().any(|v| intersection(&l.rect, v).is_some())
}

/// Centre de la partie visible de `r` dans `vue` (là où la molette tombe sur la zone) ; sans
/// partie visible, le centre de `r`.
pub fn centre_visible(r: &Rect, vue: &Rect) -> (i32, i32) {
    centre(&intersection(r, vue).unwrap_or(*r))
}

/// Zone à faire défiler parmi les éléments à motif de défilement lus (`defilables`), seulement ceux
/// qui défilent verticalement et que `compte` garde :
/// - une cible désignée : la plus petite zone qui contient son centre (elle-même si elle défile,
///   sinon la liste ou la page qui la porte) ;
/// - sans cible, dans un navigateur : le plus grand document (la page, pas un cadre intégré) ;
/// - sinon : la plus petite zone qui contient le centre de la partie visible de la fenêtre.
///
/// `None` : aucune zone ne défile par l'accessibilité (la molette est alors le seul moyen).
pub fn choisir_zone(defilables: &[Lu], cible: Option<&Rect>, centre_fenetre: (i32, i32), navigateur: bool, compte: &dyn Fn(&Lu) -> bool) -> Option<usize> {
    let ok: Vec<usize> = (0..defilables.len()).filter(|i| defilables[*i].defilable && compte(&defilables[*i])).collect();
    let plus_petite = |p: (i32, i32)| ok.iter().copied().filter(|i| contient(&defilables[*i].rect, p)).min_by_key(|i| aire(&defilables[*i].rect));
    if let Some(c) = cible {
        return plus_petite(centre(c));
    }
    if navigateur {
        let page = ok.iter().copied().filter(|i| defilables[*i].type_id == 50030).max_by_key(|i| aire(&defilables[*i].rect));
        if page.is_some() {
            return page;
        }
    }
    plus_petite(centre_fenetre)
}

/// La molette suit le focus (fenêtre à mettre au premier plan d'abord) : tout réglage autre que
/// « sous le curseur », et un réglage illisible (choix : le premier plan marche dans tous les cas).
pub fn molette_suit_le_focus(routage: Option<u32>) -> bool {
    routage != Some(ROUTAGE_SOUS_LE_CURSEUR)
}

/// Ce que la molette changerait sous le point (pur) : une liste déroulante, un champ numérique
/// ou un curseur de réglage, entre l'élément vu sous le point et la cible comprise (toute la chaîne
/// sans cible) : la molette y change la valeur au lieu de faire défiler.
pub fn valeur_sous_le_point(chaine: &[Maillon]) -> Option<&'static str> {
    let fin = chaine.iter().position(|m| m.est_cible).map_or(chaine.len(), |k| k + 1);
    chaine[..fin].iter().find_map(|m| match m.type_id {
        50003 => Some("une liste déroulante"),
        50016 => Some("un champ numérique"),
        50015 => Some("un curseur de réglage"),
        _ => None,
    })
}

/// Même chaîne sous le point (rôles, noms, cible) : la lecture juste avant la molette doit être
/// celle qui a été contrôlée.
pub fn meme_chaine(a: &[Maillon], b: &[Maillon]) -> bool {
    let cle = |c: &[Maillon]| c.iter().map(|m| (m.type_id, normalize(&m.nom), m.est_cible)).collect::<Vec<_>>();
    cle(a) == cle(b)
}

/// La zone est déjà au bout dans le sens demandé (position lue par l'accessibilité).
pub fn deja_au_bout(position: Option<f64>, crans: i32) -> bool {
    position.is_some_and(|p| if crans > 0 { p >= 99.5 } else { p <= 0.5 })
}

fn pct(v: f64) -> String {
    format!("{:.0} %", v)
}

/// Ligne « défilement : 40 % → 65 % » de la sortie.
pub fn ligne_defilement(avant: Option<f64>, apres: Option<f64>) -> String {
    match (avant, apres) {
        (Some(a), Some(b)) => format!("défilement : {} → {}", pct(a), pct(b)),
        (None, Some(b)) => format!("défilement : ? → {}", pct(b)),
        (_, None) => "défilement : position non lisible (la zone ne la donne pas)".to_string(),
    }
}

/// Ligne « fin atteinte : oui/non » de la sortie, dans le sens demandé.
pub fn ligne_fin(apres: Option<f64>, crans: i32) -> String {
    match apres {
        Some(_) if deja_au_bout(apres, crans) => "fin atteinte : oui".to_string(),
        Some(_) => "fin atteinte : non".to_string(),
        None => "fin atteinte : inconnue (position non lisible)".to_string(),
    }
}

/// Un élément nommé vu dans une zone (constat du défilement et du survol).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vu {
    pub role: Role,
    pub nom: String,
    /// Ligne de sortie (format de `pilote-ui lire`).
    pub ligne: String,
    pub rect: Rect,
}

impl Vu {
    fn cle(&self) -> (Role, String) {
        (self.role, normalize(&self.nom))
    }
}

/// Éléments nommés visibles dont le centre est dans une des `zones`, dans l'ordre de lecture (pur).
pub fn vue_de(lus: &[Lu], zones: &[Rect]) -> Vec<Vu> {
    let mut v: Vec<Vu> = lus
        .iter()
        .filter(|l| !l.hors_vue && l.noeud.role != Role::Decor && !l.noeud.nom.trim().is_empty() && zones.iter().any(|z| contient(z, l.centre())))
        .map(|l| Vu { role: l.noeud.role, nom: l.noeud.nom.clone(), ligne: l.noeud.ligne(false), rect: l.rect })
        .collect();
    v.sort_by_key(|x| (x.rect.top.div_euclid(8), x.rect.left));
    v
}

fn comptes(v: &[Vu]) -> HashMap<(Role, String), usize> {
    let mut m = HashMap::new();
    for x in v {
        *m.entry(x.cle()).or_insert(0) += 1;
    }
    m
}

/// Éléments de `apres` absents de `avant` (par rôle et nom), dans l'ordre de lecture, 30 au plus.
pub fn apparus(avant: &[Vu], apres: &[Vu]) -> Vec<String> {
    let a = comptes(avant);
    let mut vus = std::collections::HashSet::new();
    apres.iter().filter(|x| !a.contains_key(&x.cle()) && vus.insert(x.cle())).take(APPARUS_MAX).map(|x| format!("  {}", x.ligne)).collect()
}

/// Constat d'un défilement.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConstatDefilement {
    /// Ce qui prouve que la zone a défilé (code 0).
    pub preuves: Vec<String>,
    /// Éléments nommés entrés dans la vue (listés dans tous les cas).
    pub entres: Vec<String>,
}

/// Écart minimal de position (en points de pourcentage) qui compte comme un défilement.
const ECART_DE_POSITION: f64 = 0.5;

/// Positions lues par l'accessibilité (`None` : non lisible) : au témoin, juste avant le geste,
/// après le geste.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Positions {
    pub temoin: Option<f64>,
    pub avant: Option<f64>,
    pub apres: Option<f64>,
}

/// Regard du constat : le premier (400 ms après le geste) prend toutes les preuves ; le second
/// (à 1 s) seulement la position, jamais le contenu (règle du témoin : un contenu qui change
/// lentement passerait pour défilé).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Regard {
    Premier,
    Second,
}

/// Constat d'un défilement (pur). Preuves :
/// - la position lue par l'accessibilité a changé, si elle ne bougeait pas déjà entre le témoin et
///   l'instant d'avant ;
/// - au premier regard seulement : des éléments nommés de la zone, uniques et immobiles entre le
///   témoin et l'instant d'avant, ont bougé ; ou, si la zone était immobile entre le témoin et
///   l'instant d'avant (mêmes éléments aux mêmes places), des éléments y sont entrés (liste
///   virtuelle qui remplace ses lignes).
///
/// Une zone qui bouge seule (animation, message entrant) ne prouve donc rien. Position lisible et
/// inchangée : aucun élément entré ne prouve rien (une heure « il y a 2 min » devenue « 3 min »),
/// et, défilement par l'accessibilité (`par_le_motif`, la zone lue est celle qui a reçu l'ordre),
/// aucun élément déplacé non plus. Par la molette, une liste intérieure peut défiler sans que la
/// position de la zone change : ses éléments déplacés comptent.
pub fn constat_defilement(position: Positions, temoin: &[Vu], avant: &[Vu], apres: &[Vu], regard: Regard, par_le_motif: bool) -> ConstatDefilement {
    let mut c = ConstatDefilement { entres: apparus(avant, apres), ..Default::default() };
    let ecart = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) => Some((a - b).abs()),
        _ => None,
    };
    let bougeait_seule = ecart(position.temoin, position.avant).is_some_and(|e| e >= ECART_DE_POSITION);
    if let (Some(a), Some(b)) = (position.avant, position.apres)
        && (a - b).abs() >= ECART_DE_POSITION
        && !bougeait_seule
    {
        c.preuves.push(format!("position de la zone : {} → {}", pct(a), pct(b)));
    }
    if regard == Regard::Second {
        return c;
    }
    let position_immobile = ecart(position.avant, position.apres).is_some_and(|e| e < ECART_DE_POSITION);
    if position_immobile && par_le_motif {
        return c;
    }
    let (ct, ca, cp) = (comptes(temoin), comptes(avant), comptes(apres));
    let unique = |m: &HashMap<(Role, String), usize>, k: &(Role, String)| m.get(k) == Some(&1);
    let rect_de = |v: &[Vu], k: &(Role, String)| v.iter().find(|x| &x.cle() == k).map(|x| x.rect);
    let deplaces = avant
        .iter()
        .map(Vu::cle)
        .filter(|k| unique(&ct, k) && unique(&ca, k) && unique(&cp, k))
        .filter(|k| rect_de(temoin, k) == rect_de(avant, k))
        .filter(|k| rect_de(apres, k).map(|r| r.top) != rect_de(avant, k).map(|r| r.top))
        .count();
    if deplaces > 0 {
        c.preuves.push(format!("{deplaces} élément(s) nommé(s) de la zone ont bougé"));
    }
    if deplaces == 0 && !position_immobile && !c.entres.is_empty() && temoin == avant {
        c.preuves.push(format!("{} élément(s) nommé(s) sont entrés dans la vue", c.entres.len()));
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pilot::outils::ui::Noeud;

    fn lu(type_id: i32, nom: &str, rect: Rect, defilable: bool) -> Lu {
        Lu {
            noeud: Noeud { repere: 0, profondeur: 0, role: Role::de_type(type_id), nom: nom.into(), valeur: None, desactive: false, mot_de_passe: false, coche: false, selectionne: false, actionnable: false, a_valeur: false },
            type_id,
            rect,
            hors_vue: false,
            focus: false,
            defilable,
        }
    }

    const VUE: Rect = Rect::new(0, 0, 1000, 800);

    fn compte(l: &Lu) -> bool {
        touche_la_vue(l, &[VUE])
    }

    #[test]
    fn zone_a_faire_defiler() {
        let page = lu(50030, "Boîte de réception", Rect::new(0, 100, 1000, 800), true);
        let cadre = lu(50030, "Publicité", Rect::new(800, 600, 1000, 800), true);
        let liste = lu(50008, "Messages", Rect::new(200, 150, 900, 700), true);
        let fige = lu(50008, "Dossiers", Rect::new(0, 150, 200, 700), false);
        let d = vec![page.clone(), cadre, liste, fige];
        // Navigateur sans cible : la page (le plus grand document).
        assert_eq!(choisir_zone(&d, None, (500, 400), true, &compte), Some(0));
        // Hors navigateur sans cible : la plus petite zone au centre de la fenêtre.
        assert_eq!(choisir_zone(&d, None, (500, 400), false, &compte), Some(2));
        // Une cible dans la liste : la liste ; la liste visée elle-même : la liste.
        assert_eq!(choisir_zone(&d, Some(&Rect::new(300, 300, 400, 320)), (500, 400), true, &compte), Some(2));
        // Une cible dans une zone qui ne défile pas : la page qui la porte.
        assert_eq!(choisir_zone(&d, Some(&Rect::new(50, 300, 150, 320)), (500, 400), true, &compte), Some(0));
        // Rien qui défile sous la cible : la molette seule.
        assert_eq!(choisir_zone(&d, Some(&Rect::new(10, 10, 50, 30)), (500, 400), true, &compte), None);
        // Une zone hors de la vue ne compte pas ; une liste plus haute que la fenêtre, si.
        let mut cachee = page.clone();
        cachee.hors_vue = true;
        assert_eq!(choisir_zone(&[cachee], None, (500, 400), true, &compte), None);
        assert!(compte(&lu(50008, "Longue", Rect::new(200, 150, 900, 2000), true)), "liste plus haute que la fenêtre");
        assert!(!compte(&lu(50008, "Loin", Rect::new(0, 900, 100, 1000), true)));
        assert_eq!(choisir_zone(&[], None, (500, 400), false, &compte), None);
    }

    #[test]
    fn point_de_la_molette() {
        // Liste qui dépasse la fenêtre en bas : centre de sa partie visible.
        assert_eq!(centre_visible(&Rect::new(200, 150, 900, 2000), &VUE), (550, 475));
        assert_eq!(centre_visible(&Rect::new(10, 10, 50, 30), &VUE), (30, 20));
        // Sans partie visible : son centre.
        assert_eq!(centre_visible(&Rect::new(0, 900, 100, 1000), &VUE), (50, 950));
    }

    #[test]
    fn reglage_de_la_molette() {
        assert!(!molette_suit_le_focus(Some(2)), "sous le curseur");
        for v in [Some(0), Some(1), Some(7), None] {
            assert!(molette_suit_le_focus(v), "{v:?}");
        }
    }

    fn m(type_id: i32, cible: bool) -> Maillon {
        Maillon { type_id, est_cible: cible, ..Default::default() }
    }

    #[test]
    fn molette_sur_une_valeur() {
        // Une liste déroulante sous le point, dans la liste visée : la molette changerait son choix.
        assert_eq!(valeur_sous_le_point(&[m(50020, false), m(50003, false), m(50008, true)]), Some("une liste déroulante"));
        assert_eq!(valeur_sous_le_point(&[m(50016, false), m(50030, true)]), Some("un champ numérique"));
        // La cible elle-même.
        assert_eq!(valeur_sous_le_point(&[m(50015, true)]), Some("un curseur de réglage"));
        // Au-dessus de la cible : sans effet.
        assert_eq!(valeur_sous_le_point(&[m(50007, false), m(50008, true), m(50003, false)]), None);
        // Sans cible : toute la chaîne.
        assert_eq!(valeur_sous_le_point(&[m(50007, false), m(50003, false)]), Some("une liste déroulante"));
        assert_eq!(valeur_sous_le_point(&[m(50007, false), m(50030, false)]), None);
    }

    #[test]
    fn chaine_relue_avant_la_molette() {
        let a = [m(50007, false), m(50008, true)];
        assert!(meme_chaine(&a, &a));
        assert!(!meme_chaine(&a, &[m(50003, false), m(50008, true)]), "une liste déroulante a surgi");
        assert!(!meme_chaine(&a, &[m(50007, false), m(50008, false)]), "plus la zone");
    }

    #[test]
    fn lignes_du_defilement() {
        assert_eq!(ligne_defilement(Some(40.2), Some(65.0)), "défilement : 40 % → 65 %");
        assert_eq!(ligne_defilement(None, Some(10.0)), "défilement : ? → 10 %");
        assert!(ligne_defilement(Some(3.0), None).contains("non lisible"));
        assert_eq!(ligne_fin(Some(100.0), 3), "fin atteinte : oui");
        assert_eq!(ligne_fin(Some(60.0), 3), "fin atteinte : non");
        assert_eq!(ligne_fin(Some(0.0), -2), "fin atteinte : oui");
        assert_eq!(ligne_fin(Some(0.0), 2), "fin atteinte : non");
        assert!(ligne_fin(None, 2).starts_with("fin atteinte : inconnue"));
        assert!(deja_au_bout(Some(99.7), 1) && !deja_au_bout(Some(99.7), -1) && !deja_au_bout(None, 1));
        assert_eq!(pas_du_motif(-15), 45);
        assert_eq!(pas_du_motif(1), 3);
    }

    fn vu(nom: &str, top: i32) -> Vu {
        Vu { role: Role::Texte, nom: nom.into(), ligne: format!("Texte « {nom} »"), rect: Rect::new(10, top, 200, top + 20) }
    }

    /// Positions au témoin, avant et après le geste.
    fn pos(t: Option<f64>, a: Option<f64>, b: Option<f64>) -> Positions {
        Positions { temoin: t, avant: a, apres: b }
    }

    const SANS: Positions = Positions { temoin: None, avant: None, apres: None };

    #[test]
    fn constat_du_defilement() {
        use Regard::{Premier, Second};
        let avant = vec![vu("Ligne 1", 100), vu("Ligne 2", 130), vu("Ligne 3", 160)];
        // Position changée : preuve, même sans élément, aux deux regards et par les deux moyens.
        for (r, m) in [(Premier, true), (Second, true), (Premier, false), (Second, false)] {
            let c = constat_defilement(pos(Some(40.0), Some(40.0), Some(65.0)), &[], &[], &[], r, m);
            assert_eq!(c.preuves, ["position de la zone : 40 % → 65 %"], "{r:?} {m}");
        }
        assert!(constat_defilement(pos(None, Some(40.0), Some(40.2)), &[], &[], &[], Premier, true).preuves.is_empty());
        // Position qui bougeait déjà seule entre le témoin et l'instant d'avant : pas une preuve.
        assert!(constat_defilement(pos(Some(30.0), Some(40.0), Some(65.0)), &[], &[], &[], Premier, true).preuves.is_empty());
        // Éléments déplacés vers le haut, un nouveau entré (position non lisible).
        let apres = vec![vu("Ligne 2", 70), vu("Ligne 3", 100), vu("Ligne 4", 130)];
        let c = constat_defilement(SANS, &avant, &avant, &apres, Premier, false);
        assert_eq!(c.preuves, ["2 élément(s) nommé(s) de la zone ont bougé"]);
        assert_eq!(c.entres, ["  Texte « Ligne 4 »"]);
        // Second regard : jamais le contenu (les entrés restent listés).
        let c = constat_defilement(SANS, &avant, &avant, &apres, Second, false);
        assert!(c.preuves.is_empty());
        assert_eq!(c.entres, ["  Texte « Ligne 4 »"]);
        // Zone qui bougeait déjà seule (témoin différent) : pas une preuve.
        let temoin = vec![vu("Ligne 1", 90), vu("Ligne 2", 120), vu("Ligne 3", 150)];
        assert!(constat_defilement(SANS, &temoin, &avant, &apres, Premier, false).preuves.is_empty());
        // Rien n'a bougé : rien.
        let c = constat_defilement(pos(Some(100.0), Some(100.0), Some(100.0)), &avant, &avant, &avant, Premier, true);
        assert!(c.preuves.is_empty() && c.entres.is_empty());
        // Liste virtuelle : les lignes sont remplacées aux mêmes places.
        let remplacees = vec![vu("Ligne 7", 100), vu("Ligne 8", 130), vu("Ligne 9", 160)];
        let c = constat_defilement(SANS, &avant, &avant, &remplacees, Premier, false);
        assert_eq!(c.preuves, ["3 élément(s) nommé(s) sont entrés dans la vue"]);
        // … mais pas si la zone changeait déjà avant le geste, ni au second regard.
        assert!(constat_defilement(SANS, &avant[..2], &avant, &remplacees, Premier, false).preuves.is_empty());
        assert!(constat_defilement(SANS, &avant, &avant, &remplacees, Second, false).preuves.is_empty());
        // Position lisible et inchangée, un élément nouveau (« il y a 2 min » devenu « 3 min »),
        // témoin égal à avant : aucune preuve, par les deux moyens.
        let horloge = vec![vu("Ligne 1", 100), vu("Ligne 2", 130), vu("il y a 3 min", 160)];
        let avec_heure = vec![vu("Ligne 1", 100), vu("Ligne 2", 130), vu("il y a 2 min", 160)];
        for m in [true, false] {
            let c = constat_defilement(pos(Some(100.0), Some(100.0), Some(100.0)), &avec_heure, &avec_heure, &horloge, Premier, m);
            assert!(c.preuves.is_empty(), "{m}");
            assert_eq!(c.entres, ["  Texte « il y a 3 min »"]);
        }
        // Position lisible et inchangée, éléments déplacés (message entrant qui pousse la liste) :
        // pas une preuve par l'accessibilité (la zone lue est celle qui a reçu l'ordre) ; par la
        // molette, une liste intérieure a pu défiler.
        assert!(constat_defilement(pos(Some(50.0), Some(50.0), Some(50.0)), &avant, &avant, &apres, Premier, true).preuves.is_empty());
        assert_eq!(constat_defilement(pos(Some(50.0), Some(50.0), Some(50.0)), &avant, &avant, &apres, Premier, false).preuves, ["2 élément(s) nommé(s) de la zone ont bougé"]);
        // Doublons : jamais comptés comme déplacés.
        let doubles = vec![vu("Lu", 100), vu("Lu", 130)];
        let bouges = vec![vu("Lu", 70), vu("Lu", 100)];
        assert!(constat_defilement(SANS, &doubles, &doubles, &bouges, Premier, false).preuves.is_empty());
    }

    #[test]
    fn apparus_au_survol() {
        let avant = vec![vu("Fichier", 10)];
        let apres = vec![vu("Fichier", 10), vu("Ouvrir", 40), vu("Enregistrer", 70), vu("Ouvrir", 100)];
        assert_eq!(apparus(&avant, &apres), ["  Texte « Ouvrir »", "  Texte « Enregistrer »"]);
        let beaucoup: Vec<Vu> = (0..50).map(|i| vu(&format!("e{i}"), i * 30)).collect();
        assert_eq!(apparus(&[], &beaucoup).len(), APPARUS_MAX);
    }

    #[test]
    fn vue_d_une_zone() {
        let mut cache = lu(50020, "Caché", Rect::new(10, 10, 50, 30), false);
        cache.hors_vue = true;
        let lus = vec![lu(50020, "B", Rect::new(100, 40, 150, 60), false), lu(50020, "A", Rect::new(10, 42, 50, 60), false), lu(50020, "", Rect::new(10, 10, 50, 30), false), cache, lu(50020, "Loin", Rect::new(10, 900, 50, 930), false)];
        let v = vue_de(&lus, &[VUE]);
        assert_eq!(v.iter().map(|x| x.nom.as_str()).collect::<Vec<_>>(), ["A", "B"]);
    }
}

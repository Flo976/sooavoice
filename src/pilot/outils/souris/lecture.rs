//! `pilote-souris`, lectures UI Automation : lecture à plat en vue brute (une fenêtre et ses
//! surgissantes), chaîne de l'élément sous un point, voisinage nommé. Session bornée
//! (`Session::ouvrir_bornee`).

use windows::Win32::Foundation::POINT;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    IUIAutomationCacheRequest, IUIAutomationScrollPattern, ScrollAmount_NoAmount, ScrollAmount_SmallDecrement, ScrollAmount_SmallIncrement, UIA_ScrollPatternId, IUIAutomationCondition, IUIAutomationElement, PropertyConditionFlags, PropertyConditionFlags_IgnoreCase,
    PropertyConditionFlags_MatchSubstring, TreeScope_Children, TreeScope_Descendants, UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId, UIA_HasKeyboardFocusPropertyId,
    UIA_IsEnabledPropertyId, UIA_IsExpandCollapsePatternAvailablePropertyId, UIA_IsInvokePatternAvailablePropertyId, UIA_IsOffscreenPropertyId,
    UIA_IsPasswordPropertyId, UIA_IsSelectionItemPatternAvailablePropertyId, UIA_IsTogglePatternAvailablePropertyId, UIA_IsValuePatternAvailablePropertyId,
    UIA_IsScrollPatternAvailablePropertyId, UIA_NamePropertyId, UIA_PROPERTY_ID, UIA_ScrollVerticallyScrollablePropertyId, UIA_SelectionItemIsSelectedPropertyId,
    UIA_ToggleToggleStatePropertyId,
};

use super::super::super::arrange::{self, Rect};
use super::super::ui::uia::Session;
use super::super::ui::{Noeud, Role};
use super::cherche::{Lu, MAX_ELEMENTS, Maillon, Voisin};

/// Parents lus au plus au-dessus de l'élément sous le point.
const NIVEAUX: usize = 10;
/// Éléments nommés du voisinage au plus : au-delà, le voisinage n'est pas jugé à moitié (erreur).
/// Tous sont lus (un seul appel entre processus, le reste est lu dans le cache), puis triés par
/// distance au point : jamais coupés dans l'ordre de l'arbre.
pub const VOISINS_MAX: usize = 20_000;

/// Propriétés mises en cache : une lecture à plat est un seul appel entre processus.
const PROPRIETES: &[UIA_PROPERTY_ID] = &[
    UIA_NamePropertyId,
    UIA_ControlTypePropertyId,
    UIA_IsEnabledPropertyId,
    UIA_IsPasswordPropertyId,
    UIA_IsValuePatternAvailablePropertyId,
    UIA_IsInvokePatternAvailablePropertyId,
    UIA_IsTogglePatternAvailablePropertyId,
    UIA_IsSelectionItemPatternAvailablePropertyId,
    UIA_IsExpandCollapsePatternAvailablePropertyId,
    UIA_ToggleToggleStatePropertyId,
    UIA_SelectionItemIsSelectedPropertyId,
    UIA_BoundingRectanglePropertyId,
    UIA_IsOffscreenPropertyId,
    UIA_HasKeyboardFocusPropertyId,
    UIA_IsScrollPatternAvailablePropertyId,
    UIA_ScrollVerticallyScrollablePropertyId,
];

/// Lecture à plat d'une fenêtre : les éléments et, au même indice, leur élément UI Automation.
#[derive(Default)]
pub struct Plat {
    pub lus: Vec<Lu>,
    pub elements: Vec<IUIAutomationElement>,
    /// Lecture arrêtée au plafond de `MAX_ELEMENTS` : l'unicité d'un candidat n'est pas garantie.
    pub coupe: bool,
}

fn err(e: windows::core::Error) -> String {
    format!("UI Automation : {e}")
}

/// Élément lu d'un élément dont le cache est rempli (la valeur n'est jamais lue).
fn lu_de(el: &IUIAutomationElement) -> Lu {
    // SAFETY : lectures du cache d'un élément valide ; une erreur donne la valeur neutre.
    unsafe {
        let dispo = |id: UIA_PROPERTY_ID| el.GetCachedPropertyValue(id).ok().and_then(|v| bool::try_from(&v).ok()).unwrap_or(false);
        let entier = |id: UIA_PROPERTY_ID| el.GetCachedPropertyValueEx(id, true).ok().and_then(|v| i32::try_from(&v).ok());
        let r = el.CachedBoundingRectangle().unwrap_or_default();
        let type_id = el.CachedControlType().map(|t| t.0).unwrap_or(0);
        Lu {
            type_id,
            noeud: Noeud {
                repere: 0,
                profondeur: 0,
                role: Role::de_type(type_id),
                nom: el.CachedName().map(|b| b.to_string()).unwrap_or_default(),
                valeur: None,
                desactive: el.CachedIsEnabled().is_ok_and(|b| !b.as_bool()),
                // Illisible : traité comme un mot de passe.
                mot_de_passe: el.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(true),
                coche: entier(UIA_ToggleToggleStatePropertyId) == Some(1),
                selectionne: el.GetCachedPropertyValueEx(UIA_SelectionItemIsSelectedPropertyId, true).ok().and_then(|v| bool::try_from(&v).ok()).unwrap_or(false),
                actionnable: dispo(UIA_IsInvokePatternAvailablePropertyId)
                    || dispo(UIA_IsTogglePatternAvailablePropertyId)
                    || dispo(UIA_IsSelectionItemPatternAvailablePropertyId)
                    || dispo(UIA_IsExpandCollapsePatternAvailablePropertyId),
                a_valeur: dispo(UIA_IsValuePatternAvailablePropertyId),
            },
            rect: Rect::new(r.left, r.top, r.right, r.bottom),
            hors_vue: el.CachedIsOffscreen().map(|b| b.as_bool()).unwrap_or(true),
            focus: el.CachedHasKeyboardFocus().is_ok_and(|b| b.as_bool()),
            defilable: dispo(UIA_IsScrollPatternAvailablePropertyId)
                && el.GetCachedPropertyValueEx(UIA_ScrollVerticallyScrollablePropertyId, true).ok().and_then(|v| bool::try_from(&v).ok()).unwrap_or(false),
        }
    }
}

impl Session {
    /// Demande de cache des lectures de la souris, en vue brute (les `div` d'une page web ne sont
    /// pas des « contrôles »).
    fn requete_souris(&self) -> Result<IUIAutomationCacheRequest, String> {
        // SAFETY : appels COM du système.
        unsafe {
            let req = self.auto.CreateCacheRequest().map_err(err)?;
            for p in PROPRIETES {
                req.AddProperty(*p).map_err(err)?;
            }
            req.SetTreeFilter(&self.auto.RawViewCondition().map_err(err)?).map_err(err)?;
            Ok(req)
        }
    }

    /// Condition « nom contient l'une des `formes` » (sans casse ; formes de
    /// `cherche::mot_du_prefiltre`) ; `None` si Windows ne la sait pas faire.
    fn nom_contient(&self, formes: &[String]) -> Option<IUIAutomationCondition> {
        let drapeaux = PropertyConditionFlags(PropertyConditionFlags_IgnoreCase.0 | PropertyConditionFlags_MatchSubstring.0);
        // SAFETY : appels COM du système.
        unsafe {
            let conds: Vec<Option<IUIAutomationCondition>> =
                formes.iter().map(|f| self.auto.CreatePropertyConditionEx(UIA_NamePropertyId, &VARIANT::from(f.as_str()), drapeaux).ok().map(Some)).collect::<Option<_>>()?;
            match conds.as_slice() {
                [] => None,
                [seule] => seule.clone(),
                _ => self.auto.CreateOrConditionFromNativeArray(&conds).ok(),
            }
        }
    }

    /// Lecture à plat des descendants des fenêtres `hwnds` (la fenêtre puis ses surgissantes), en un
    /// appel par fenêtre. `mot` : pré-filtre « nom contient l'une des formes » ; s'il ne trouve
    /// rien, ou si la condition n'existe pas, nouvelle lecture sans condition de nom.
    pub fn lire_a_plat(&self, hwnds: &[isize], mot: Option<&[String]>) -> Result<Plat, String> {
        let req = self.requete_souris()?;
        // SAFETY : appel COM du système.
        let tout = unsafe { self.auto.CreateTrueCondition() }.map_err(err)?;
        if let Some(c) = mot.and_then(|m| self.nom_contient(m)) {
            let p = self.lire_avec(hwnds, &c, &req)?;
            if !p.lus.is_empty() {
                return Ok(p);
            }
        }
        self.lire_avec(hwnds, &tout, &req)
    }

    /// Lecture à plat des descendants des fenêtres `hwnds` qui satisfont `cond`, en un appel par
    /// fenêtre ; la fenêtre principale illisible est une erreur, une surgissante disparue est sautée.
    fn lire_avec(&self, hwnds: &[isize], cond: &IUIAutomationCondition, req: &IUIAutomationCacheRequest) -> Result<Plat, String> {
        let mut p = Plat::default();
        for (rang, h) in hwnds.iter().enumerate() {
            // SAFETY : appels COM ; la fenêtre peut avoir disparu (erreur rendue pour la première).
            let racine = match unsafe { self.auto.ElementFromHandleBuildCache(arrange::win_handle(*h), req) } {
                Ok(r) => r,
                Err(e) if rang == 0 => return Err(format!("fenêtre illisible par UI Automation ({e})")),
                Err(_) => continue,
            };
            match self.lire_sous_avec(&racine, cond, req, &mut p) {
                Ok(true) => {}
                Ok(false) => return Ok(p),
                Err(e) if rang == 0 => return Err(e),
                Err(_) => continue,
            }
        }
        Ok(p)
    }

    /// Ajoute à `p` les descendants de `racine` qui satisfont `cond` ; `Ok(false)` : plafond atteint
    /// (`p.coupe`), lecture arrêtée.
    fn lire_sous_avec(&self, racine: &IUIAutomationElement, cond: &IUIAutomationCondition, req: &IUIAutomationCacheRequest, p: &mut Plat) -> Result<bool, String> {
        // SAFETY : appels COM ; indices dans les bornes du tableau.
        unsafe {
            let tous = racine.FindAllBuildCache(TreeScope_Descendants, cond, req).map_err(|e| format!("fenêtre illisible par UI Automation ({e})"))?;
            let n = tous.Length().unwrap_or(0).max(0) as usize;
            for i in 0..n {
                if p.lus.len() >= MAX_ELEMENTS {
                    p.coupe = true;
                    return Ok(false);
                }
                if let Ok(el) = tous.GetElement(i as i32) {
                    p.lus.push(lu_de(&el));
                    p.elements.push(el);
                }
            }
            Ok(true)
        }
    }

    /// Zones qui ont un motif de défilement (`ScrollPattern`), lues à plat dans les fenêtres
    /// `hwnds` : une lecture courte, quelle que soit la taille de la page.
    pub fn lire_defilables(&self, hwnds: &[isize]) -> Result<Plat, String> {
        let req = self.requete_souris()?;
        // SAFETY : appel COM du système.
        let cond = unsafe { self.auto.CreatePropertyCondition(UIA_IsScrollPatternAvailablePropertyId, &VARIANT::from(true)) }.map_err(err)?;
        self.lire_avec(hwnds, &cond, &req)
    }

    /// Descendants d'un élément (une zone qui défile), lus à plat, 5 000 au plus.
    pub fn lire_sous(&self, el: &IUIAutomationElement) -> Result<Plat, String> {
        let req = self.requete_souris()?;
        // SAFETY : appel COM du système.
        let tout = unsafe { self.auto.CreateTrueCondition() }.map_err(err)?;
        let mut p = Plat::default();
        self.lire_sous_avec(el, &tout, &req, &mut p)?;
        Ok(p)
    }

    /// Élément racine d'une fenêtre.
    pub fn element_de(&self, hwnd: isize) -> Option<IUIAutomationElement> {
        // SAFETY : appel COM ; la fenêtre peut avoir disparu (None).
        unsafe { self.auto.ElementFromHandle(arrange::win_handle(hwnd)) }.ok()
    }

    /// Position verticale de la zone, en pour cent (0 en haut, 100 en bas), lue maintenant ;
    /// `None` : pas de motif de défilement, zone qui ne défile pas, ou lecture en échec.
    pub fn position(&self, el: &IUIAutomationElement) -> Option<f64> {
        // SAFETY : appels COM sur un élément peut-être disparu (None).
        unsafe {
            let p: IUIAutomationScrollPattern = el.GetCurrentPatternAs(UIA_ScrollPatternId).ok()?;
            if !p.CurrentVerticallyScrollable().ok()?.as_bool() {
                return None;
            }
            let v = p.CurrentVerticalScrollPercent().ok()?;
            (0.0..=100.0).contains(&v).then_some(v)
        }
    }

    /// Fait défiler la zone de `crans` crans par son motif de défilement, sans souris : chaque cran
    /// vaut trois petits pas (« ligne »), comme un cran de molette réglé sur trois lignes (choix).
    /// `Err((pas faits, raison))` : rien (0) ou une partie seulement n'a défilé.
    pub fn faire_defiler(&self, el: &IUIAutomationElement, crans: i32) -> Result<(), (usize, String)> {
        let pas = super::defile::pas_du_motif(crans);
        let sens = if crans > 0 { ScrollAmount_SmallIncrement } else { ScrollAmount_SmallDecrement };
        // SAFETY : appels COM sur un élément peut-être disparu (erreur rendue).
        unsafe {
            let p: IUIAutomationScrollPattern = el.GetCurrentPatternAs(UIA_ScrollPatternId).map_err(|e| (0, err(e)))?;
            for fait in 0..pas {
                if let Err(e) = p.Scroll(ScrollAmount_NoAmount, sens) {
                    return Err((fait, err(e)));
                }
            }
        }
        Ok(())
    }

    /// Relit l'élément (cache rafraîchi) ; `None` : il n'existe plus.
    pub fn relire(&self, el: &IUIAutomationElement) -> Option<Lu> {
        let req = self.requete_souris().ok()?;
        // SAFETY : appel COM sur un élément peut-être disparu (erreur rendue).
        unsafe { el.BuildUpdatedCache(&req) }.ok().map(|e| lu_de(&e))
    }

    /// Chaîne de l'élément que Windows voit au point (x, y) : lui, puis ses parents en vue brute
    /// (10 au plus), chacun comparé à `cible`. Rend aussi le plus proche ancêtre fenêtre (où lire
    /// le voisinage), s'il est dans la chaîne.
    pub fn sous_le_point(&self, x: i32, y: i32, cible: &IUIAutomationElement) -> Result<(Vec<Maillon>, Option<IUIAutomationElement>), String> {
        let req = self.requete_souris()?;
        // SAFETY : appels COM ; tout échec arrête la chaîne là où elle en est.
        unsafe {
            let marcheur = self.auto.RawViewWalker().map_err(err)?;
            let racine = self.auto.GetRootElement().ok();
            let mut vu = self.auto.ElementFromPointBuildCache(POINT { x, y }, &req).map_err(|e| format!("rien de lisible sous le point ({e})"))?;
            let mut chaine = Vec::new();
            let mut fenetre = None;
            for _ in 0..=NIVEAUX {
                if racine.as_ref().is_some_and(|r| self.auto.CompareElements(r, &vu).is_ok_and(|b| b.as_bool())) {
                    break;
                }
                let l = lu_de(&vu);
                let type_id = l.type_id;
                if type_id == 50032 && fenetre.is_none() && !chaine.is_empty() {
                    fenetre = Some(vu.clone());
                }
                chaine.push(Maillon {
                    type_id,
                    nom: l.noeud.nom,
                    actionnable: l.noeud.actionnable,
                    mot_de_passe: l.noeud.mot_de_passe,
                    rect: l.rect,
                    est_cible: self.auto.CompareElements(cible, &vu).is_ok_and(|b| b.as_bool()),
                });
                match marcheur.GetParentElementBuildCache(&vu, &req) {
                    Ok(p) => vu = p,
                    Err(_) => break,
                }
            }
            Ok((chaine, fenetre))
        }
    }

    /// L'élément `el` est sous le point (x, y) : Windows y voit `el` ou un de ses descendants
    /// inertes (règle du contrôle 7, `cherche::inerte_pour_la_souris`). Montée arrêtée au premier
    /// élément qui n'est ni `el` ni inerte : une lecture courte, pour les numéros de capture.
    pub fn touche(&self, x: i32, y: i32, el: &IUIAutomationElement) -> bool {
        let Ok(req) = self.requete_souris() else { return false };
        // SAFETY : appels COM ; tout échec rend « ne touche pas ».
        unsafe {
            let Ok(marcheur) = self.auto.RawViewWalker() else { return false };
            let Ok(mut vu) = self.auto.ElementFromPointBuildCache(POINT { x, y }, &req) else { return false };
            for _ in 0..=NIVEAUX {
                if self.auto.CompareElements(el, &vu).is_ok_and(|b| b.as_bool()) {
                    return true;
                }
                let l = lu_de(&vu);
                let m = Maillon { type_id: l.type_id, nom: l.noeud.nom, actionnable: l.noeud.actionnable, mot_de_passe: l.noeud.mot_de_passe, rect: l.rect, est_cible: false };
                if !super::cherche::inerte_pour_la_souris(&m) {
                    return false;
                }
                match marcheur.GetParentElementBuildCache(&vu, &req) {
                    Ok(p) => vu = p,
                    Err(_) => return false,
                }
            }
            false
        }
    }

    /// Chaîne vue au point (x, y), sans cible désignée : l'élément que Windows y voit, puis ses
    /// parents en vue brute (10 au plus), avec leurs éléments UI Automation (même indice).
    pub fn chaine_au_point(&self, x: i32, y: i32) -> Result<(Vec<Maillon>, Vec<IUIAutomationElement>), String> {
        let req = self.requete_souris()?;
        // SAFETY : appels COM ; tout échec arrête la chaîne là où elle en est.
        unsafe {
            let marcheur = self.auto.RawViewWalker().map_err(err)?;
            let racine = self.auto.GetRootElement().ok();
            let mut vu = self.auto.ElementFromPointBuildCache(POINT { x, y }, &req).map_err(|e| format!("rien de lisible sous le point ({e})"))?;
            let (mut chaine, mut elements) = (Vec::new(), Vec::new());
            for _ in 0..=NIVEAUX {
                if racine.as_ref().is_some_and(|r| self.auto.CompareElements(r, &vu).is_ok_and(|b| b.as_bool())) {
                    break;
                }
                let l = lu_de(&vu);
                chaine.push(Maillon { type_id: l.type_id, nom: l.noeud.nom, actionnable: l.noeud.actionnable, mot_de_passe: l.noeud.mot_de_passe, rect: l.rect, est_cible: false });
                elements.push(vu.clone());
                match marcheur.GetParentElementBuildCache(&vu, &req) {
                    Ok(p) => vu = p,
                    Err(_) => break,
                }
            }
            Ok((chaine, elements))
        }
    }

    /// Identifiant d'exécution UI Automation de l'élément (`GetRuntimeId`) ; `None` : illisible.
    pub fn identifiant(&self, el: &IUIAutomationElement) -> Option<Vec<i32>> {
        use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound};
        // SAFETY : tableau rendu par UI Automation, lu dans ses bornes puis détruit une seule fois.
        unsafe {
            let sa = el.GetRuntimeId().ok()?;
            if sa.is_null() {
                return None;
            }
            let lu = (|| {
                let (bas, haut) = (SafeArrayGetLBound(sa, 1).ok()?, SafeArrayGetUBound(sa, 1).ok()?);
                if haut < bas || haut - bas > 64 {
                    return None;
                }
                let mut v = Vec::with_capacity((haut - bas + 1) as usize);
                for i in bas..=haut {
                    let mut x = 0i32;
                    SafeArrayGetElement(sa, &i, (&mut x as *mut i32).cast()).ok()?;
                    v.push(x);
                }
                Some(v)
            })();
            let _ = SafeArrayDestroy(sa);
            lu.filter(|v| !v.is_empty())
        }
    }

    /// Type de contrôle UI Automation de la racine de la fenêtre `hwnd` (une infobulle : 50022),
    /// ou celui de l'infobulle qu'une racine d'enveloppe (volet, fenêtre, élément personnalisé)
    /// porte en enfant direct (`super::super::ui::type_d_infobulle`) ; `None` : illisible.
    pub fn type_de_fenetre(&self, hwnd: isize) -> Option<i32> {
        let req = self.requete_souris().ok()?;
        // SAFETY : appels COM ; un échec rend `None` (racine) ou aucun enfant.
        unsafe {
            let el = self.auto.ElementFromHandleBuildCache(arrange::win_handle(hwnd), &req).ok()?;
            let racine = lu_de(&el).type_id;
            let enfants: Vec<i32> = if super::super::ui::enveloppe_d_infobulle(racine) {
                self.auto
                    .CreateTrueCondition()
                    .and_then(|vrai| el.FindAllBuildCache(TreeScope_Children, &vrai, &req))
                    .map(|tous| (0..tous.Length().unwrap_or(0).clamp(0, 50)).filter_map(|i| tous.GetElement(i).ok()).map(|e| lu_de(&e).type_id).collect())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            super::super::ui::type_d_infobulle(Some(racine), &enfants)
        }
    }

    /// Noms du voisinage : éléments nommés et visibles sous `racine` (le plus proche ancêtre
    /// fenêtre ou dialogue, sinon la fenêtre `hwnd`), tous lus. `Err` : lecture en échec (délai
    /// de la session dépassé…) ou plus de `VOISINS_MAX` éléments : le verrou ne juge pas sur un
    /// voisinage vide ou coupé (un dialogue de suppression en fin d'arbre serait manqué).
    pub fn voisins(&self, racine: Option<&IUIAutomationElement>, hwnd: isize) -> Result<Vec<Voisin>, String> {
        let req = self.requete_souris()?;
        // SAFETY : appels COM ; tout échec est rendu.
        unsafe {
            let racine = match racine {
                Some(r) => r.clone(),
                None => self.auto.ElementFromHandleBuildCache(arrange::win_handle(hwnd), &req).map_err(err)?,
            };
            let vide = self.auto.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from("")).map_err(err)?;
            let nomme = self.auto.CreateNotCondition(&vide).map_err(err)?;
            let tous = racine.FindAllBuildCache(TreeScope_Descendants, &nomme, &req).map_err(err)?;
            let n = tous.Length().map_err(err)?.max(0) as usize;
            if n > VOISINS_MAX {
                return Err(format!("voisinage trop grand ({n} éléments nommés, {VOISINS_MAX} au plus)"));
            }
            let mut v = Vec::with_capacity(n);
            for i in 0..n {
                let l = lu_de(&tous.GetElement(i as i32).map_err(err)?);
                if !l.hors_vue && !l.noeud.nom.trim().is_empty() {
                    v.push(Voisin { role: l.noeud.role, nom: l.noeud.nom, rect: l.rect });
                }
            }
            Ok(v)
        }
    }

    /// Plus proche parent nommé de `el` qui l'actionnerait avec lui (bouton, lien, élément…,
    /// `cherche::porteur`), décrit « Lien « Exporter » » ; `None` : aucun dans les 10 niveaux.
    pub fn porteur_nomme(&self, el: &IUIAutomationElement) -> Option<String> {
        let req = self.requete_souris().ok()?;
        // SAFETY : appels COM ; un échec arrête la montée.
        unsafe {
            let marcheur = self.auto.RawViewWalker().ok()?;
            let mut vu = el.clone();
            for _ in 0..NIVEAUX {
                vu = marcheur.GetParentElementBuildCache(&vu, &req).ok()?;
                let l = lu_de(&vu);
                let m = Maillon { type_id: l.type_id, nom: l.noeud.nom, actionnable: l.noeud.actionnable, ..Default::default() };
                if m.role() == Role::Fenetre {
                    return None;
                }
                if !m.nom.trim().is_empty() && super::cherche::porteur(&m) {
                    return Some(m.decrire());
                }
            }
            None
        }
    }
}

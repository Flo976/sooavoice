//! `pilote-ecran --reperes --fenetre <fenêtre>` (lot 5) : capture de la fenêtre où chaque élément
//! visible et lisible de la lecture à plat (vue brute, surgissantes comprises) porte un **numéro de
//! capture** `[k]`, dessiné dans l'image (pastille jaune, chiffres noirs tracés à la main, hors du cadre
//! de l'élément) et listé en texte. Claude le désigne ensuite par
//! `pilote-souris <geste> <fenêtre> --capture <image> --numero <k>`.
//!
//! Pour chaque élément, un point qui le touche vraiment est cherché (le centre, puis quelques points
//! de son rectangle, chacun vérifié par `ElementFromPoint` et la règle du contrôle 7) ; un élément sans
//! un tel point n'est pas numéroté. La fiche `ecran-<horodatage>.json` est écrite à côté du PNG, son
//! empreinte dans le dossier protégé de Sooavoice (`souris::capture`). Rien n'est cliqué, rien n'est
//! mis au premier plan ; Florent ne voit rien.

use std::path::Path;
use std::time::{Duration, Instant};

use super::super::arrange::{self, Rect, WinInfo};
use super::ecran::{self, EcranInfo, Image};
use super::souris::capture::{self, Fiche, Methode, Numero, Zone};
use super::souris::cherche::{self, Lu, Maillon, Voisin};
use super::souris::surete;
use super::ui::{Role, uia};
use super::{CODE_AMBIGU, CODE_ECHEC, CODE_FAIT, tronque};

/// Recherche des points au plus (au-delà : numérotés en partie).
const RECHERCHE_MAX: Duration = Duration::from_secs(4);
/// Réveil de l'accessibilité d'un navigateur (première lecture d'une page).
const REVEIL_NAVIGATEUR: Duration = Duration::from_secs(2);
/// Couleurs : cadre et trait (magenta, visible sur clair comme sur sombre), pastille, chiffres.
const CADRE: [u8; 3] = [230, 0, 200];
const JAUNE: [u8; 3] = [255, 225, 0];
const NOIR: [u8; 3] = [0, 0, 0];
/// Règle : traits et chiffres bleus, sur fond blanc.
const REGLE: [u8; 3] = [0, 60, 200];
const BLANC: [u8; 3] = [255, 255, 255];

// ------------------------------------------------------------------ dessin (pur)

fn poser(img: &mut Image, x: i32, y: i32, c: [u8; 3]) {
    if x < 0 || y < 0 || x as usize >= img.largeur || y as usize >= img.hauteur {
        return;
    }
    let i = (y as usize * img.largeur + x as usize) * 3;
    img.rvb[i..i + 3].copy_from_slice(&c);
}

/// Cadre d'un pixel d'épaisseur (bords droit et bas exclus du rectangle), borné à l'image.
pub fn dessiner_cadre(img: &mut Image, r: &Rect, c: [u8; 3]) {
    let (w, h) = (img.largeur as i32, img.hauteur as i32);
    for x in r.left.max(-1)..r.right.min(w + 1) {
        poser(img, x, r.top, c);
        poser(img, x, r.bottom - 1, c);
    }
    for y in r.top.max(-1)..r.bottom.min(h + 1) {
        poser(img, r.left, y, c);
        poser(img, r.right - 1, y, c);
    }
}

/// Trait d'un point à un autre (Bresenham), 10 000 pixels au plus.
pub fn dessiner_trait(img: &mut Image, (x0, y0): (i32, i32), (x1, y1): (i32, i32), c: [u8; 3]) {
    let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
    let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
    let (mut x, mut y, mut e) = (x0, y0, dx + dy);
    for _ in 0..10_000 {
        poser(img, x, y, c);
        if x == x1 && y == y1 {
            break;
        }
        let e2 = 2 * e;
        if e2 >= dy {
            e += dy;
            x += sx;
        }
        if e2 <= dx {
            e += dx;
            y += sy;
        }
    }
}

/// Chiffres de `n` (3×5 agrandis deux fois), le premier à partir de `(x0, y0)`.
fn dessiner_chiffres(img: &mut Image, (mut x0, y0): (i32, i32), n: usize, c: [u8; 3]) {
    for ch in n.to_string().bytes() {
        let motif = capture::CHIFFRES[(ch - b'0') as usize];
        for (ligne, bits) in motif.iter().enumerate() {
            for col in 0..3 {
                if bits & (0b100 >> col) != 0 {
                    for dy in 0..capture::ECHELLE {
                        for dx in 0..capture::ECHELLE {
                            poser(img, x0 + col * capture::ECHELLE + dx, y0 + ligne as i32 * capture::ECHELLE + dy, c);
                        }
                    }
                }
            }
        }
        x0 += 3 * capture::ECHELLE + capture::ESPACE;
    }
}

/// Étiquette du numéro `k` dans le rectangle `r` (taille de `capture::taille_etiquette`) : pastille
/// jaune bordée de noir, chiffres noirs 3×5 agrandis deux fois.
pub fn dessiner_etiquette(img: &mut Image, r: &Rect, k: usize) {
    for y in r.top..r.bottom {
        for x in r.left..r.right {
            poser(img, x, y, JAUNE);
        }
    }
    dessiner_cadre(img, r, NOIR);
    dessiner_chiffres(img, (r.left + capture::MARGE, r.top + capture::MARGE), k, NOIR);
}

/// Pas de la règle, en pixels de l'image.
pub const PAS_REGLE: i32 = 100;
/// Longueur des traits de la règle.
const TRAIT_REGLE: i32 = 6;

/// Règle discrète (pure, testée), pour viser par `--point` : un trait court tous les 100 pixels de
/// l'image sur les quatre bords, et sa valeur en chiffres bleus sur fond blanc le long du bord haut
/// (abscisses) et du bord gauche (ordonnées). Dessinée avant les numéros, qui passent par-dessus.
pub fn dessiner_regle(img: &mut Image) {
    let (w, h) = (img.largeur as i32, img.hauteur as i32);
    for x in (PAS_REGLE..w).step_by(PAS_REGLE as usize) {
        dessiner_trait(img, (x, 0), (x, TRAIT_REGLE - 1), REGLE);
        dessiner_trait(img, (x, h - TRAIT_REGLE), (x, h - 1), REGLE);
        valeur_de_regle(img, (x + 2, 1), x as usize);
    }
    for y in (PAS_REGLE..h).step_by(PAS_REGLE as usize) {
        dessiner_trait(img, (0, y), (TRAIT_REGLE - 1, y), REGLE);
        dessiner_trait(img, (w - TRAIT_REGLE, y), (w - 1, y), REGLE);
        valeur_de_regle(img, (1, y + 2), y as usize);
    }
}

/// Valeur d'un trait de la règle : chiffres bleus sur un fond blanc juste assez grand.
fn valeur_de_regle(img: &mut Image, (x, y): (i32, i32), n: usize) {
    let (lw, lh) = capture::taille_etiquette(n);
    for yy in y..y + lh - 2 {
        for xx in x..x + lw - 2 {
            poser(img, xx, yy, BLANC);
        }
    }
    dessiner_chiffres(img, (x + capture::MARGE - 1, y + capture::MARGE - 1), n, REGLE);
}

/// Point de `r` le plus proche de `p` (bords compris).
fn proche(r: &Rect, (x, y): (i32, i32)) -> (i32, i32) {
    (x.clamp(r.left, (r.right - 1).max(r.left)), y.clamp(r.top, (r.bottom - 1).max(r.top)))
}

/// Dessine les cadres, les traits puis les étiquettes (au-dessus de tout) : (cadre, étiquette, k).
pub fn dessiner_numeros(img: &mut Image, poses: &[(Rect, Rect, usize)]) {
    for (cadre, _, _) in poses {
        dessiner_cadre(img, cadre, CADRE);
    }
    for (cadre, etiquette, _) in poses {
        let dedans = etiquette.left >= cadre.left && etiquette.right <= cadre.right && etiquette.top >= cadre.top && etiquette.bottom <= cadre.bottom;
        if !dedans {
            let de = proche(etiquette, cherche::centre(cadre));
            dessiner_trait(img, de, proche(cadre, de), CADRE);
        }
    }
    for (_, etiquette, k) in poses {
        dessiner_etiquette(img, etiquette, *k);
    }
}

// ------------------------------------------------------------------ texte (pur)

/// Plus petit élément nommé, actionnable ou d'un rôle porteur, de la lecture qui contient
/// l'élément `i` : « Lien « Exporter » ».
pub fn porteur_dans(lus: &[Lu], i: usize) -> Option<String> {
    let r = lus[i].rect;
    let dedans = |o: &Rect| r.left >= o.left && r.top >= o.top && r.right <= o.right && r.bottom <= o.bottom && *o != r;
    lus.iter()
        .filter(|o| !o.noeud.nom.trim().is_empty() && dedans(&o.rect))
        .map(|o| (Maillon { type_id: o.type_id, nom: o.noeud.nom.clone(), actionnable: o.noeud.actionnable, ..Default::default() }, i64::from(o.rect.width()) * i64::from(o.rect.height())))
        .filter(|(m, _)| m.actionnable || matches!(m.role(), Role::Bouton | Role::Lien | Role::Element | Role::Option | Role::Onglet | Role::Menu | Role::Noeud | Role::Case))
        .min_by_key(|(_, aire)| *aire)
        .map(|(m, _)| m.decrire())
}

/// Ligne d'un numéro (pure, testée) : « [12] Bouton « » près de « Rechercher », (812, 344) dans
/// l'image ». Un élément sans nom est situé par son porteur nommé, sinon par le texte voisin.
pub fn ligne_numero(n: &Numero, porteur: Option<&str>, voisin: Option<&str>) -> String {
    let m = Maillon { type_id: n.type_id, nom: n.nom.clone(), ..Default::default() };
    let ou = if !n.nom.trim().is_empty() {
        String::new()
    } else if let Some(p) = porteur {
        format!(" dans {p}")
    } else if let Some(v) = voisin {
        format!(" près de « {v} »")
    } else {
        ", aucun texte lisible autour".to_string()
    };
    format!("  [{}] {}{ou}, ({}, {}) dans l'image", n.k, m.decrire(), n.point_image.0, n.point_image.1)
}

/// Ligne qui dit comment viser un point de l'image (pure, testée) : coordonnées en pixels de cette
/// image, règle sur les bords ; ou le refus de `--point` pour une fenêtre mise à l'échelle.
pub fn ligne_du_point(point_interdit: bool, (w, h): (usize, usize), sel: &str) -> String {
    if point_interdit {
        return "point : --point refusé pour cette capture (fenêtre mise à l'échelle par Windows, capturée derrière d'autres fenêtres) : passe-la devant et refais la capture pour viser un point ; les numéros servent".to_string();
    }
    format!(
        "point : pour un endroit sans numéro (dessin, image, canevas immobile), pilote-souris <geste> {} --capture <image> --point <x>,<y> : coordonnées en pixels de cette image ({w}×{h}), règle tous les {PAS_REGLE} px sur les bords",
        super::souris::argument_dit(sel)
    )
}

/// Noms visibles de la lecture, pour situer les éléments sans nom.
fn voisins_de(lus: &[Lu]) -> Vec<Voisin> {
    lus.iter().filter(|l| !l.hors_vue && !l.noeud.nom.trim().is_empty()).map(|l| Voisin { role: l.noeud.role, nom: l.noeud.nom.clone(), rect: l.rect }).collect()
}

// ------------------------------------------------------------------ Windows

/// DPI de la fenêtre : (DPI par écran, DPI de la fenêtre, DPI effectif de son écran).
pub(super) fn dpi_de(hwnd: isize) -> (bool, u32, u32) {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    use windows::Win32::UI::HiDpi::{DPI_AWARENESS_PER_MONITOR_AWARE, GetAwarenessFromDpiAwarenessContext, GetDpiForMonitor, GetDpiForWindow, GetWindowDpiAwarenessContext, MDT_EFFECTIVE_DPI};
    let h = arrange::win_handle(hwnd);
    // SAFETY : lectures sans effet de bord sur une fenêtre peut-être disparue (valeurs neutres).
    unsafe {
        let par_ecran = GetAwarenessFromDpiAwarenessContext(GetWindowDpiAwarenessContext(h)) == DPI_AWARENESS_PER_MONITOR_AWARE;
        let dpi_fenetre = GetDpiForWindow(h);
        let (mut x, mut y) = (0u32, 0u32);
        let dpi_ecran = if GetDpiForMonitor(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI, &mut x, &mut y).is_ok() && x > 0 { x } else { 96 };
        (par_ecran, dpi_fenetre, dpi_ecran)
    }
}

/// Lecture à plat de la fenêtre et de ses surgissantes ; un navigateur encore endormi (aucun
/// document lu) est relu pendant 2 s au plus.
#[allow(clippy::type_complexity)]
fn lire(s: &uia::Session, w: &WinInfo, hwnds: &[isize]) -> Result<(Vec<Lu>, Vec<windows::Win32::UI::Accessibility::IUIAutomationElement>, bool), String> {
    let fin = Instant::now() + REVEIL_NAVIGATEUR;
    loop {
        let p = s.lire_a_plat(hwnds, None)?;
        if !w.is_browser() || p.lus.iter().any(|l| l.type_id == 50030) || Instant::now() >= fin {
            return Ok((p.lus, p.elements, p.coupe));
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// `sooavoice pilote-ecran --reperes --fenetre <fenêtre>` (l'état en texte est déjà imprimé).
pub fn executer(sel: &str, wins: &[WinInfo], ecrans: &[EcranInfo], dossier: &Path) -> i32 {
    if !arrange::win::DpiGuard::is_per_monitor() {
        dire!("image : aucune (DPI par écran indisponible : les numéros seraient mal placés)");
        return CODE_ECHEC;
    }
    // Pas de capture pendant un geste de pilote-souris (l'image montrerait un état qui change).
    let _souris = match crate::win::souris::Verrou::prendre() {
        Ok(v) => v,
        Err(e) => {
            dire!("image : aucune ({e})");
            return CODE_ECHEC;
        }
    };
    let instant_ms = chrono::Utc::now().timestamp_millis();
    let horodatage = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
    let propre = super::exe_propre();
    let premier_plan = arrange::win::foreground_hwnd();
    let choix = match super::choisir_fenetre(sel, &super::hors_sooavoice(wins.to_vec(), &propre), premier_plan, std::process::id()) {
        Ok(c) => c,
        Err(m) => {
            dire!("image : aucune ({m})");
            return CODE_AMBIGU;
        }
    };
    let w = choix.fenetre;
    let mut quoi = format!("fenêtre {}", super::libelle(&w));
    if choix.egalite > 1 {
        quoi.push_str(&format!(" ({} fenêtres à égalité : la plus haute dans la pile)", choix.egalite));
    }
    if w.minimized {
        dire!("image : aucune ({quoi} : réduite, pas d'image possible sans l'afficher)");
        return CODE_ECHEC;
    }
    // Méthode : l'écran si la fenêtre est devant (elle ou un de ses menus ouverts) ; jamais le dessin
    // d'une fenêtre mise à l'échelle.
    let menus = super::souris::surgissantes(&w, wins);
    let menus_hwnds: Vec<isize> = menus.iter().map(|m| m.hwnd).collect();
    let (par_ecran, dpi_fenetre, dpi_ecran) = dpi_de(w.hwnd);
    let (mut methode, point_interdit) = capture::decider_methode(capture::devant(premier_plan, w.hwnd, &menus_hwnds), par_ecran, dpi_ecran);
    let visible = w.visible_rect();
    let mut notes: Vec<&'static str> = Vec::new();
    let image = match methode {
        Methode::Dessin => match ecran::capturer_fenetre(w.hwnd, w.rect).map(|img| {
            let (dx, dy) = capture::decalage_du_dessin(w.rect, visible);
            ecran::rogner(&img, dx, dy, visible.width().max(0) as usize, visible.height().max(0) as usize)
        }) {
            Ok(img) if !ecran::uniforme(&img) => Ok(img),
            _ => {
                methode = Methode::EcranRepli;
                notes.push("attention : la fenêtre ne s'est pas dessinée seule : image de sa zone à l'écran, d'autres fenêtres peuvent la recouvrir (elles ne portent pas de numéro)");
                ecran::capturer_zone(visible)
            }
        },
        Methode::Ecran => {
            notes.push("note : image de sa zone à l'écran : une fenêtre toujours au-dessus (bulle, mini-fenêtre d'appel) peut y figurer");
            ecran::capturer_zone(visible)
        }
        Methode::EcranRepli => {
            notes.push("attention : fenêtre mise à l'échelle par Windows, capturée à l'écran derrière d'autres fenêtres : seuls les numéros servent à viser");
            ecran::capturer_zone(visible)
        }
    };
    let image = match image {
        Ok(i) => i,
        Err(m) => {
            dire!("image : aucune ({m})");
            return CODE_ECHEC;
        }
    };
    let (w0, h0) = (image.largeur, image.hauteur);
    let zone = Zone { left: visible.left, top: visible.top, largeur: w0 as i32, hauteur: h0 as i32 };
    let zone_rect = Rect::new(zone.left, zone.top, zone.left + zone.largeur, zone.top + zone.hauteur);

    // Lecture à plat : la fenêtre et ses surgissantes.
    let session = match uia::Session::ouvrir_bornee() {
        Ok(s) => s,
        Err(e) => {
            dire!("image : aucune ({e})");
            return CODE_ECHEC;
        }
    };
    // Le dessin de la fenêtre (PrintWindow) ne montre pas ses menus ouverts : leurs entrées ne sont
    // alors pas numérotées (elles se visent par leur nom), pour ne jamais poser un numéro sur un fond
    // où l'élément n'est pas.
    let menus = if capture::surgissantes_dans_l_image(methode) { menus } else { Vec::new() };
    if !capture::surgissantes_dans_l_image(methode) && !menus_hwnds.is_empty() {
        notes.push("note : menus ou listes ouverts absents de l'image (fenêtre dessinée seule, pas au premier plan) : leurs entrées ne sont pas numérotées, vise-les par leur nom");
    }
    let mut hwnds = vec![w.hwnd];
    hwnds.extend(menus.iter().map(|m| m.hwnd));
    let (lus, elements, coupe) = match lire(&session, &w, &hwnds) {
        Ok(x) => x,
        Err(e) => {
            dire!("image : aucune ({e})");
            return CODE_ECHEC;
        }
    };
    let mut zones = vec![visible];
    zones.extend(menus.iter().map(|m| m.visible_rect()));
    let est_visible = |l: &Lu| cherche::visible(l, &zones, &super::souris::dans_un_ecran);
    let ordre = capture::numerotables(&lus, &zone_rect, &est_visible);

    // Un point qui touche vraiment chaque élément, dans l'ordre de priorité, 150 au plus ; un inerte
    // ne s'efface que devant un porteur numéroté.
    let debut = Instant::now();
    let porteurs = capture::porteurs_des_inertes(&lus, &ordre);
    let recherche = capture::chercher_les_points(
        &ordre,
        &porteurs,
        capture::NUMEROS_MAX,
        || debut.elapsed() > RECHERCHE_MAX,
        |i| {
            capture::premier_point(&lus[i].rect, |p| {
                cherche::contient(&zone_rect, p)
                    && zones.iter().any(|z| cherche::contient(z, p))
                    && surete::controle_du_point(super::souris::racine_au_point(p.0, p.1), w.hwnd, &hwnds[1..]).is_ok()
                    && session.touche(p.0, p.1, &elements[i])
            })
        },
    );
    let (trouves, en_partie) = (recherche.trouves, recherche.en_partie);

    // Grille d'empreintes de l'image physique, avant réduction et sans annotation (`--point`).
    let grille = capture::Grille::de(&image);
    // Image réduite aux deux bornes du modèle qui la lira (côté et cases de 28 px : elle ne sera
    // plus réduite, et les coordonnées que Claude y lit sont celles de l'image), règle, numéros
    // dans l'ordre de lecture, étiquettes placées (un numéro sans place est retiré, et les autres
    // renumérotés).
    let mut image = ecran::reduire_a(&image, capture::taille_pour_le_modele(w0, h0));
    if !point_interdit {
        dessiner_regle(&mut image);
    }
    let apres = (image.largeur, image.hauteur);
    let mut numeros: Vec<(Numero, usize)> = trouves
        .iter()
        .map(|(i, p)| {
            let l = &lus[*i];
            let n = Numero { k: 0, rect: l.rect.into(), point: *p, point_image: capture::ecran_vers_image(&zone, apres, *p), type_id: l.type_id, nom: l.noeud.nom.clone(), runtime_id: session.identifiant(&elements[*i]) };
            (n, *i)
        })
        .collect();
    let (poses, sans_place) = capture::poser_les_numeros(&mut numeros, apres, |n| capture::rect_vers_image(&zone, apres, &n.rect.rect()));
    dessiner_numeros(&mut image, &poses);

    // PNG, fiche à côté, empreinte de la fiche dans le dossier protégé.
    let nom = format!("ecran-{horodatage}.png");
    let chemin = dossier.join(&nom);
    let fiche = Fiche {
        version: capture::VERSION,
        id: nom.clone(),
        instant_ms,
        hwnd: w.hwnd as i64,
        pid: w.pid,
        programme: w.exe.clone(),
        titre: w.title.clone(),
        rect: w.rect.into(),
        visible: visible.into(),
        zone,
        image_avant: (w0, h0),
        image_apres: apres,
        methode,
        ecran: ecrans.iter().position(|e| e.monitor == w.monitor).map(|i| i + 1),
        dpi_ecran,
        dpi_fenetre,
        fenetre_par_ecran: par_ecran,
        point_interdit,
        surgissantes: menus.iter().map(|m| m.hwnd as i64).collect(),
        numeros: numeros.iter().map(|(n, _)| n.clone()).collect(),
        grille,
    };
    let ecrit = ecran::encoder_png(&image).and_then(|png| {
        std::fs::create_dir_all(dossier).and_then(|_| std::fs::write(&chemin, png)).map_err(|e| format!("écriture de la capture ({e})"))
    });
    if let Err(e) = ecrit {
        dire!("image : aucune ({e})");
        return CODE_ECHEC;
    }
    let fiche_ecrite = serde_json::to_vec(&fiche).map_err(|e| e.to_string()).and_then(|octets| {
        let empreintes = capture::dossier_des_empreintes()?;
        std::fs::write(chemin.with_extension("json"), &octets).map_err(|e| format!("écriture de la fiche ({e})"))?;
        capture::noter_empreinte(&empreintes, &nom, &octets)
    });

    let reduite = if apres != (w0, h0) { format!(", réduite de {w0}×{h0}") } else { String::new() };
    dire!("capture : {quoi} ({}×{}{reduite}), méthode {}, {} numéro(s) de capture", apres.0, apres.1, methode.nom(), numeros.len());
    for n in &notes {
        dire!("{n}");
    }
    if coupe {
        dire!("attention : fenêtre lue en partie ({} éléments au plus)", cherche::MAX_ELEMENTS);
    }
    dire!("{}", ligne_du_point(point_interdit, apres, sel));
    if numeros.is_empty() {
        dire!("numéros de capture : aucun (rien de lisible à désigner à un endroit visible de la fenêtre)");
    } else {
        dire!(
            "numéros de capture de {} : pilote-souris <geste> {} --capture <image> --numero <k> (valable 60 s, pour un seul geste, tant que la fenêtre ne bouge pas) :",
            tronque(&w.exe, 40),
            super::souris::argument_dit(sel)
        );
        let voisins = voisins_de(&lus);
        for (n, i) in &numeros {
            let porteur = if n.nom.trim().is_empty() { porteur_dans(&lus, *i) } else { None };
            let voisin = if n.nom.trim().is_empty() && porteur.is_none() { cherche::texte_voisin(&voisins, n.point) } else { None };
            dire!("{}", ligne_numero(n, porteur.as_deref(), voisin.as_deref()));
        }
    }
    if en_partie {
        dire!(
            "attention : trop d'éléments, numérotés en partie ({} sur {} : d'abord les éléments sans nom et petits, puis les actionnables) ; un élément nommé se vise aussi par son nom",
            numeros.len(),
            ordre.len()
        );
    }
    if sans_place > 0 {
        dire!("note : {sans_place} élément(s) sans place pour leur numéro, non numérotés");
    }
    let code = match fiche_ecrite {
        Ok(()) => CODE_FAIT,
        Err(e) => {
            dire!("attention : fiche de la capture non enregistrée ({e}) : --numero refusera cette capture");
            CODE_ECHEC
        }
    };
    dire!("image : {}", chemin.display());
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pilot::outils::ui::Noeud;

    fn blanche(w: usize, h: usize) -> Image {
        Image { largeur: w, hauteur: h, rvb: vec![255; w * h * 3] }
    }

    fn px(img: &Image, x: usize, y: usize) -> [u8; 3] {
        let i = (y * img.largeur + x) * 3;
        [img.rvb[i], img.rvb[i + 1], img.rvb[i + 2]]
    }

    /// Relit les chiffres d'une étiquette dessinée (motifs 3×5 lus pixel par pixel).
    fn relire_chiffres(img: &Image, r: &Rect) -> String {
        let mut out = String::new();
        let mut x0 = r.left + capture::MARGE;
        while x0 + 3 * capture::ECHELLE <= r.right - capture::MARGE {
            let mut motif = [0u8; 5];
            for (ligne, m) in motif.iter_mut().enumerate() {
                for col in 0..3 {
                    let (x, y) = (x0 + col * capture::ECHELLE, r.top + capture::MARGE + ligne as i32 * capture::ECHELLE);
                    if px(img, x as usize, y as usize) == NOIR {
                        *m |= 0b100 >> col;
                    }
                }
            }
            out.push((b'0' + capture::CHIFFRES.iter().position(|c| *c == motif).expect("chiffre illisible") as u8) as char);
            x0 += 3 * capture::ECHELLE + capture::ESPACE;
        }
        out
    }

    #[test]
    fn chiffres_lisibles() {
        for k in [1usize, 7, 10, 42, 99, 108, 150] {
            let (lw, lh) = capture::taille_etiquette(k);
            let r = Rect::new(3, 4, 3 + lw, 4 + lh);
            let mut img = blanche(60, 30);
            dessiner_etiquette(&mut img, &r, k);
            assert_eq!(relire_chiffres(&img, &r), k.to_string());
            // Pastille jaune bordée de noir, rien en dehors.
            assert_eq!(px(&img, 3, 4), NOIR);
            assert_eq!(px(&img, 4, 5), JAUNE);
            assert_eq!(px(&img, 2, 4), [255, 255, 255]);
            assert_eq!(px(&img, r.right as usize, 4), [255, 255, 255]);
        }
    }

    #[test]
    fn cadres_traits_et_etiquettes() {
        let mut img = blanche(100, 60);
        let cadre = Rect::new(40, 30, 56, 46);
        let (lw, lh) = capture::taille_etiquette(5);
        let etiquette = Rect::new(40, 30 - capture::ECART - lh, 40 + lw, 30 - capture::ECART);
        dessiner_numeros(&mut img, &[(cadre, etiquette, 5)]);
        assert_eq!(px(&img, 40, 30), CADRE);
        assert_eq!(px(&img, 55, 45), CADRE);
        assert_eq!(px(&img, 48, 38), [255, 255, 255], "l'intérieur du cadre reste visible (icône de 16 px)");
        // Le trait relie l'étiquette au cadre.
        assert!((etiquette.bottom..cadre.top).all(|y| (40..40 + lw).any(|x| px(&img, x as usize, y as usize) == CADRE)));
        assert_eq!(relire_chiffres(&img, &etiquette), "5");
        // Dessin hors de l'image : sans effet, sans panique.
        dessiner_cadre(&mut img, &Rect::new(-10, -10, 200, 200), CADRE);
        dessiner_trait(&mut img, (-5, -5), (500, 500), CADRE);
    }

    /// Relit les chiffres de la règle (chiffres de couleur `c`) à partir de `(x0, y0)`.
    fn relire_valeur(img: &Image, (mut x0, y0): (i32, i32), c: [u8; 3]) -> String {
        let mut out = String::new();
        loop {
            let mut motif = [0u8; 5];
            for (ligne, m) in motif.iter_mut().enumerate() {
                for col in 0..3 {
                    if px(img, (x0 + col * capture::ECHELLE) as usize, (y0 + ligne as i32 * capture::ECHELLE) as usize) == c {
                        *m |= 0b100 >> col;
                    }
                }
            }
            match capture::CHIFFRES.iter().position(|ch| *ch == motif) {
                Some(d) if motif != [0; 5] => out.push((b'0' + d as u8) as char),
                _ => return out,
            }
            x0 += 3 * capture::ECHELLE + capture::ESPACE;
        }
    }

    #[test]
    fn regle_tous_les_cent_pixels() {
        let mut img = blanche(450, 320);
        dessiner_regle(&mut img);
        // Traits sur les quatre bords, tous les 100 px.
        for x in [100usize, 200, 300, 400] {
            assert_eq!(px(&img, x, 0), REGLE);
            assert_eq!(px(&img, x, 5), REGLE);
            assert_eq!(px(&img, x, 319), REGLE);
            assert_eq!(px(&img, x, 10), [255, 255, 255], "trait court, l'image reste lisible");
        }
        for y in [100usize, 200, 300] {
            assert_eq!(px(&img, 0, y), REGLE);
            assert_eq!(px(&img, 449, y), REGLE);
        }
        assert_eq!(px(&img, 50, 0), [255, 255, 255]);
        // Valeurs lisibles le long du bord haut et du bord gauche.
        let m = capture::MARGE - 1;
        assert_eq!(relire_valeur(&img, (102 + m, 1 + m), REGLE), "100");
        assert_eq!(relire_valeur(&img, (402 + m, 1 + m), REGLE), "400");
        assert_eq!(relire_valeur(&img, (1 + m, 302 + m), REGLE), "300");
        // Rien au-delà de l'image (450 n'a pas de trait), pas de panique sur une petite image.
        let mut petite = blanche(50, 50);
        dessiner_regle(&mut petite);
        assert_eq!(petite, blanche(50, 50));
    }

    #[test]
    fn ligne_pour_viser_un_point() {
        assert_eq!(
            ligne_du_point(false, (1456, 819), "chrome"),
            "point : pour un endroit sans numéro (dessin, image, canevas immobile), pilote-souris <geste> chrome --capture <image> --point <x>,<y> : coordonnées en pixels de cette image (1456×819), règle tous les 100 px sur les bords"
        );
        assert!(ligne_du_point(true, (1456, 819), "chrome").starts_with("point : --point refusé pour cette capture"));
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
    fn lignes_des_numeros() {
        let n = |nom: &str, type_id: i32| Numero { k: 12, rect: Rect::new(800, 330, 824, 354).into(), point: (812, 342), point_image: (812, 344), type_id, nom: nom.into(), runtime_id: None };
        assert_eq!(ligne_numero(&n("", 50000), None, Some("Rechercher")), "  [12] Bouton « » près de « Rechercher », (812, 344) dans l'image");
        assert_eq!(ligne_numero(&n("Exporter", 50005), None, None), "  [12] Lien « Exporter », (812, 344) dans l'image");
        assert_eq!(ligne_numero(&n("", 50006), Some("Lien « Exporter le rapport »"), Some("x")), "  [12] Image « » dans Lien « Exporter le rapport », (812, 344) dans l'image");
        assert_eq!(ligne_numero(&n("", 50006), None, None), "  [12] Image « », aucun texte lisible autour, (812, 344) dans l'image");
        // Porteur : le plus petit élément nommé porteur qui contient l'élément.
        let lus = vec![
            lu(Role::Groupe, 50026, "Barre d'outils", Rect::new(0, 0, 900, 60), false),
            lu(Role::Lien, 50005, "Exporter", Rect::new(790, 320, 900, 360), true),
            lu(Role::Bouton, 50000, "Grand", Rect::new(700, 300, 950, 400), true),
            lu(Role::Groupe, 50026, "Carte", Rect::new(795, 325, 850, 358), false),
            lu(Role::Image, 50006, "", Rect::new(800, 330, 824, 354), false),
        ];
        assert_eq!(porteur_dans(&lus, 4).as_deref(), Some("Lien « Exporter »"));
        assert_eq!(porteur_dans(&lus, 0), None);
    }
}

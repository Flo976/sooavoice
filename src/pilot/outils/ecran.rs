//! `pilote-ecran` : ce que montre le bureau, en texte d'abord (fenêtre au premier plan, fenêtres
//! utiles dans l'ordre d'empilement, écrans, session verrouillée), puis en image (capture GDI en
//! PNG, réduite si elle dépasse 2560 px de côté).
//!
//! Les captures vont dans `%TEMP%\sooavoice-pilote-ecran\` ; chaque appel supprime celles de plus
//! de 10 minutes. Aucune fenêtre n'est déplacée ni activée.
//!
//! Le PNG est écrit ici (zlib de `flate2`, CRC de `crc32fast`, déjà compilés pour d'autres
//! crates) : pas de crate d'image.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::super::arrange::{self, Rect, WinInfo};
use super::{CODE_AMBIGU, CODE_ECHEC, CODE_FAIT, EcranArgs, tronque};

/// Plus grand côté d'une capture (au-delà : réduite).
pub const COTE_MAX: usize = 2560;
/// Âge au-delà duquel une capture (et sa fiche) est supprimée.
pub const AGE_MAX: Duration = Duration::from_secs(600);
/// Dossier des captures, sous %TEMP%.
pub const DOSSIER: &str = "sooavoice-pilote-ecran";
/// Fiches des captures `--reperes` (`ecran-<horodatage>.json`, à côté du PNG) : réservées à
/// Sooavoice, le verrou les refuse à la conversation en lecture comme en écriture (le PNG et le
/// dossier restent libres).
pub const FICHES: &str = "ecran-*.json";

// ------------------------------------------------------------------ état en texte

/// Écran du bureau, en pixels physiques.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EcranInfo {
    /// HMONITOR.
    pub monitor: isize,
    pub rect: Rect,
    pub principal: bool,
}

/// Fenêtre utile de l'état.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LigneFenetre {
    pub programme: String,
    pub titre: String,
    /// Numéro de l'écran (1 = le principal) ; `None` : inconnu.
    pub ecran: Option<usize>,
    pub reduite: bool,
    pub agrandie: bool,
    pub administrateur: bool,
}

/// État du bureau.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Etat {
    /// Programme et titre de la fenêtre au premier plan.
    pub premier_plan: Option<(String, String)>,
    /// Fenêtres utiles, de la plus haute à la plus basse.
    pub fenetres: Vec<LigneFenetre>,
    pub ecrans: Vec<EcranInfo>,
    pub verrouillee: bool,
}

/// Écrans dans l'ordre de leur numéro : le principal, puis de gauche à droite et de haut en bas.
pub fn ordonner(mut ecrans: Vec<EcranInfo>) -> Vec<EcranInfo> {
    ecrans.sort_by_key(|e| (!e.principal, e.rect.left, e.rect.top));
    ecrans
}

/// État des fenêtres `wins` (ordre d'empilement) et des écrans (pur).
pub fn etat_de(wins: &[WinInfo], premier_plan: Option<isize>, ecrans: &[EcranInfo], verrouillee: bool, own_pid: u32) -> Etat {
    let fenetres = wins
        .iter()
        .filter(|w| arrange::useful(w, own_pid, true))
        .map(|w| LigneFenetre {
            programme: w.exe.clone(),
            titre: w.title.clone(),
            ecran: ecrans.iter().position(|e| e.monitor == w.monitor).map(|i| i + 1),
            reduite: w.minimized,
            agrandie: w.maximized,
            administrateur: w.elevated == Some(true),
        })
        .collect();
    let premier_plan = premier_plan.and_then(|f| wins.iter().find(|w| w.hwnd == f)).map(|w| (w.exe.clone(), w.title.clone()));
    Etat { premier_plan, fenetres, ecrans: ecrans.to_vec(), verrouillee }
}

fn programme(p: &str) -> &str {
    if p.is_empty() { "?" } else { p }
}

/// État en texte, une ligne par fenêtre (titre coupé à 80 caractères).
pub fn etat_texte(e: &Etat) -> String {
    let mut out = String::new();
    match &e.premier_plan {
        Some((p, t)) if t.trim().is_empty() => out.push_str(&format!("premier plan : {} (sans titre)\n", programme(p))),
        Some((p, t)) => out.push_str(&format!("premier plan : {} « {} »\n", programme(p), tronque(t, 80))),
        None => out.push_str("premier plan : aucune fenêtre\n"),
    }
    out.push_str(&format!("fenêtres ({}, de la plus haute à la plus basse) :\n", e.fenetres.len()));
    for (i, f) in e.fenetres.iter().enumerate() {
        let mut l = format!("  {}. {} « {} »", i + 1, programme(&f.programme), tronque(&f.titre, 80));
        match f.ecran {
            Some(n) => l.push_str(&format!(", écran {n}")),
            None => l.push_str(", écran inconnu"),
        }
        if f.reduite {
            l.push_str(", réduite");
        }
        if f.agrandie {
            l.push_str(", agrandie");
        }
        if f.administrateur {
            l.push_str(", administrateur");
        }
        out.push_str(&l);
        out.push('\n');
    }
    out.push_str(&format!("écrans : {}\n", e.ecrans.len()));
    for (i, s) in e.ecrans.iter().enumerate() {
        out.push_str(&format!(
            "  écran {} : {}×{} en ({},{}){}\n",
            i + 1,
            s.rect.width(),
            s.rect.height(),
            s.rect.left,
            s.rect.top,
            if s.principal { ", principal" } else { "" }
        ));
    }
    out.push_str(if e.verrouillee { "session verrouillée (ou bureau sécurisé) : oui\n" } else { "session verrouillée : non\n" });
    out
}

// ------------------------------------------------------------------ image

/// Image RVB, 8 bits par composante, lignes de haut en bas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub largeur: usize,
    pub hauteur: usize,
    pub rvb: Vec<u8>,
}

/// Taille après réduction : le plus grand côté ramené à `cote_max`, proportions gardées.
pub fn taille_reduite(largeur: usize, hauteur: usize, cote_max: usize) -> (usize, usize) {
    let grand = largeur.max(hauteur);
    if grand <= cote_max || cote_max == 0 {
        return (largeur, hauteur);
    }
    let f = |v: usize| ((v as u64 * cote_max as u64 + grand as u64 / 2) / grand as u64).max(1) as usize;
    (f(largeur), f(hauteur))
}

/// Taille après réduction à deux bornes (pure, testée), selon la règle du modèle qui lira l'image
/// (documentation des images de l'API, « How Claude resizes and pads images », relue le
/// 21/12/2026) : la plus grande taille aux mêmes proportions dont chaque côté, arrondi au multiple
/// de 28 supérieur, ne dépasse pas `cote_max`, et dont le nombre de cases de 28×28 px
/// (⌈l/28⌉×⌈h/28⌉) ne dépasse pas `cases_max`. Recherche par dichotomie sur le grand côté, l'autre
/// arrondi au pair le plus proche, exactement comme l'implémentation de référence : une image ainsi
/// réduite n'est plus réduite par le modèle, et les coordonnées qu'il lit sont celles de l'image.
/// Une image qui tient déjà est inchangée.
pub fn taille_reduite_deux_bornes(largeur: usize, hauteur: usize, cote_max: usize, cases_max: usize) -> (usize, usize) {
    let tient = |w: usize, h: usize| w.div_ceil(28) * 28 <= cote_max && h.div_ceil(28) * 28 <= cote_max && w.div_ceil(28) * h.div_ceil(28) <= cases_max;
    if largeur == 0 || hauteur == 0 || tient(largeur, hauteur) {
        return (largeur, hauteur);
    }
    if hauteur > largeur {
        let (h, w) = taille_reduite_deux_bornes(hauteur, largeur, cote_max, cases_max);
        return (w, h);
    }
    let rapport = largeur as f64 / hauteur as f64;
    let autre = |w: usize| ((w as f64 / rapport).round_ties_even() as usize).max(1);
    let (mut bas, mut haut) = (1usize, largeur);
    while bas + 1 < haut {
        let milieu = (bas + haut) / 2;
        if tient(milieu, autre(milieu)) {
            bas = milieu;
        } else {
            haut = milieu;
        }
    }
    (bas, autre(bas))
}

/// Image réduite pour que son plus grand côté ne dépasse pas `cote_max` (moyenne des pixels de
/// chaque bloc) ; inchangée si elle est déjà assez petite.
pub fn reduire(img: &Image, cote_max: usize) -> Image {
    reduire_a(img, taille_reduite(img.largeur, img.hauteur, cote_max))
}

/// Image ramenée à la taille `(w, h)` (au plus la sienne), moyenne des pixels de chaque bloc ;
/// inchangée à la même taille.
pub fn reduire_a(img: &Image, (w, h): (usize, usize)) -> Image {
    let (w, h) = (w.clamp(1, img.largeur.max(1)), h.clamp(1, img.hauteur.max(1)));
    if (w, h) == (img.largeur, img.hauteur) || img.largeur == 0 || img.hauteur == 0 {
        return img.clone();
    }
    let mut rvb = Vec::with_capacity(w * h * 3);
    for dy in 0..h {
        let y0 = dy * img.hauteur / h;
        let y1 = ((dy + 1) * img.hauteur / h).max(y0 + 1).min(img.hauteur);
        for dx in 0..w {
            let x0 = dx * img.largeur / w;
            let x1 = ((dx + 1) * img.largeur / w).max(x0 + 1).min(img.largeur);
            let mut somme = [0u32; 3];
            for y in y0..y1 {
                let ligne = &img.rvb[(y * img.largeur + x0) * 3..(y * img.largeur + x1) * 3];
                for p in ligne.chunks_exact(3) {
                    somme[0] += p[0] as u32;
                    somme[1] += p[1] as u32;
                    somme[2] += p[2] as u32;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            rvb.extend(somme.iter().map(|s| ((s + n / 2) / n) as u8));
        }
    }
    Image { largeur: w, hauteur: h, rvb }
}

/// Partie de l'image (bornée à ses limites).
pub fn rogner(img: &Image, x: usize, y: usize, largeur: usize, hauteur: usize) -> Image {
    let x = x.min(img.largeur);
    let y = y.min(img.hauteur);
    let w = largeur.min(img.largeur - x);
    let h = hauteur.min(img.hauteur - y);
    let mut rvb = Vec::with_capacity(w * h * 3);
    for l in y..y + h {
        rvb.extend_from_slice(&img.rvb[(l * img.largeur + x) * 3..(l * img.largeur + x + w) * 3]);
    }
    Image { largeur: w, hauteur: h, rvb }
}

/// Vrai si tous les pixels sont identiques (écran verrouillé, contenu protégé, fenêtre non rendue).
pub fn uniforme(img: &Image) -> bool {
    match img.rvb.chunks_exact(3).next() {
        Some(premier) => img.rvb.chunks_exact(3).all(|p| p == premier),
        None => true,
    }
}

fn bloc_png(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(data);
    out.extend_from_slice(&crc.finalize().to_be_bytes());
}

/// PNG de l'image (RVB 8 bits, filtre « Sub » par ligne, zlib rapide).
pub fn encoder_png(img: &Image) -> Result<Vec<u8>, String> {
    if img.largeur == 0 || img.hauteur == 0 || img.rvb.len() != img.largeur * img.hauteur * 3 {
        return Err("image vide".into());
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::with_capacity(img.rvb.len() / 8), flate2::Compression::new(3));
    let mut ligne = vec![0u8; img.largeur * 3 + 1];
    for src in img.rvb.chunks_exact(img.largeur * 3) {
        // Filtre 1 (Sub) : différence avec le pixel de gauche.
        ligne[0] = 1;
        for (i, v) in src.iter().enumerate() {
            ligne[i + 1] = v.wrapping_sub(if i >= 3 { src[i - 3] } else { 0 });
        }
        z.write_all(&ligne).map_err(|e| format!("compression de l'image ({e})"))?;
    }
    let data = z.finish().map_err(|e| format!("compression de l'image ({e})"))?;
    let mut out = Vec::with_capacity(data.len() + 64);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(img.largeur as u32).to_be_bytes());
    ihdr.extend_from_slice(&(img.hauteur as u32).to_be_bytes());
    // 8 bits, couleur RVB (2), compression 0, filtre 0, sans entrelacement.
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    bloc_png(&mut out, b"IHDR", &ihdr);
    bloc_png(&mut out, b"IDAT", &data);
    bloc_png(&mut out, b"IEND", &[]);
    Ok(out)
}

/// Supprime du dossier les captures (`ecran-*.png`), leurs fiches (`ecran-*.json`) et les empreintes
/// des fiches (`ecran-*.sha256`) plus vieilles que `age_max`. Rend leur nombre.
pub fn purger(dossier: &Path, age_max: Duration, maintenant: SystemTime) -> usize {
    let Ok(rd) = std::fs::read_dir(dossier) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let nom = e.file_name().to_string_lossy().to_string();
        if !nom.starts_with("ecran-") || ![".png", ".json", ".sha256"].iter().any(|x| nom.ends_with(x)) {
            continue;
        }
        let vieux = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| maintenant.duration_since(t).is_ok_and(|d| d > age_max));
        if vieux && std::fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    n
}

// ------------------------------------------------------------------ Win32

mod win {
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject,
        EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW, HBITMAP, HDC, HMONITOR, MONITORINFO, ReleaseDC, SRCCOPY, SelectObject,
    };
    use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
    use windows::core::BOOL;

    use super::{EcranInfo, Image, Rect};

    /// MONITORINFOF_PRIMARY.
    const PRINCIPAL: u32 = 1;
    /// PW_RENDERFULLCONTENT : rendu complet (fenêtres composées par DirectX, Chrome compris).
    const RENDU_COMPLET: u32 = 2;
    /// Pixels au plus d'une capture (garde-fou : 16 écrans 4K).
    const PIXELS_MAX: i64 = 140_000_000;

    /// Écrans du bureau (ordre de Windows).
    pub fn ecrans() -> Vec<EcranInfo> {
        unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
            // SAFETY : `lp` pointe sur le Vec local de `ecrans`, vivant pendant l'énumération.
            let v = unsafe { &mut *(lp.0 as *mut Vec<isize>) };
            v.push(m.0 as isize);
            BOOL(1)
        }
        let mut all: Vec<isize> = Vec::new();
        // SAFETY : rappel synchrone ; le Vec vit jusqu'au retour.
        let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut all as *mut Vec<isize> as isize)) };
        let mut out = Vec::new();
        for m in all {
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            // SAFETY : structure locale de taille déclarée.
            if unsafe { GetMonitorInfoW(HMONITOR(m as *mut core::ffi::c_void), &mut mi) }.as_bool() {
                let r = mi.rcMonitor;
                out.push(EcranInfo { monitor: m, rect: Rect::new(r.left, r.top, r.right, r.bottom), principal: mi.dwFlags & PRINCIPAL != 0 });
            }
        }
        out
    }

    /// Contexte mémoire et bitmap de la taille voulue, libérés au Drop.
    struct Toile {
        ecran: HDC,
        mem: HDC,
        bmp: HBITMAP,
        ancien: windows::Win32::Graphics::Gdi::HGDIOBJ,
        w: i32,
        h: i32,
    }

    impl Toile {
        fn creer(w: i32, h: i32) -> Result<Self, String> {
            if w <= 0 || h <= 0 || w as i64 * h as i64 > PIXELS_MAX {
                return Err(format!("zone à capturer invalide ({w}×{h})"));
            }
            // SAFETY : objets GDI créés ici et libérés par Drop ; les échecs sont testés.
            unsafe {
                let ecran = GetDC(None);
                if ecran.is_invalid() {
                    return Err("contexte d'affichage indisponible".into());
                }
                let mem = CreateCompatibleDC(Some(ecran));
                let bmp = CreateCompatibleBitmap(ecran, w, h);
                if mem.is_invalid() || bmp.is_invalid() {
                    if !bmp.is_invalid() {
                        let _ = DeleteObject(bmp.into());
                    }
                    if !mem.is_invalid() {
                        let _ = DeleteDC(mem);
                    }
                    ReleaseDC(None, ecran);
                    return Err("mémoire d'image indisponible".into());
                }
                let ancien = SelectObject(mem, bmp.into());
                Ok(Self { ecran, mem, bmp, ancien, w, h })
            }
        }

        /// Pixels de la toile en RVB.
        fn image(&self) -> Result<Image, String> {
            let (w, h) = (self.w as usize, self.h as usize);
            let mut bgra = vec![0u8; w * h * 4];
            let mut bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: self.w,
                    // Négatif : lignes de haut en bas.
                    biHeight: -self.h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            // SAFETY : le bitmap n'est plus sélectionné pendant GetDIBits ; le tampon a w×h×4 octets.
            let lignes = unsafe {
                SelectObject(self.mem, self.ancien);
                let n = GetDIBits(self.mem, self.bmp, 0, self.h as u32, Some(bgra.as_mut_ptr().cast()), &mut bi, DIB_RGB_COLORS);
                SelectObject(self.mem, self.bmp.into());
                n
            };
            if lignes != self.h {
                return Err("lecture des pixels refusée par Windows".into());
            }
            let mut rvb = Vec::with_capacity(w * h * 3);
            for p in bgra.chunks_exact(4) {
                rvb.extend_from_slice(&[p[2], p[1], p[0]]);
            }
            Ok(Image { largeur: w, hauteur: h, rvb })
        }
    }

    impl Drop for Toile {
        fn drop(&mut self) {
            // SAFETY : objets créés par `creer`, libérés une seule fois.
            unsafe {
                SelectObject(self.mem, self.ancien);
                let _ = DeleteObject(self.bmp.into());
                let _ = DeleteDC(self.mem);
                ReleaseDC(None, self.ecran);
            }
        }
    }

    /// Ce que l'écran affiche dans le rectangle `r` (coordonnées du bureau virtuel).
    pub fn capturer_zone(r: Rect) -> Result<Image, String> {
        let t = Toile::creer(r.width(), r.height())?;
        // SAFETY : copie de l'écran vers la toile, tailles vérifiées par `creer`.
        unsafe { BitBlt(t.mem, 0, 0, t.w, t.h, Some(t.ecran), r.left, r.top, SRCCOPY | CAPTUREBLT) }.map_err(|e| format!("copie de l'écran refusée ({e})"))?;
        t.image()
    }

    /// La fenêtre telle qu'elle se dessine (même recouverte), rectangle `rect` de GetWindowRect.
    pub fn capturer_fenetre(hwnd: isize, rect: Rect) -> Result<Image, String> {
        let t = Toile::creer(rect.width(), rect.height())?;
        // SAFETY : la fenêtre peut avoir disparu : PrintWindow échoue alors sans effet.
        let ok = unsafe { PrintWindow(HWND(hwnd as *mut core::ffi::c_void), t.mem, PRINT_WINDOW_FLAGS(RENDU_COMPLET)) }.as_bool();
        if !ok {
            return Err("la fenêtre a refusé de se dessiner".into());
        }
        t.image()
    }

    /// Rectangle du bureau virtuel (tous les écrans).
    pub fn bureau_virtuel() -> Rect {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};
        // SAFETY : lectures sans effet de bord.
        unsafe {
            let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
            Rect::new(x, y, x + GetSystemMetrics(SM_CXVIRTUALSCREEN), y + GetSystemMetrics(SM_CYVIRTUALSCREEN))
        }
    }
}

/// Écrans du bureau, dans l'ordre de leur numéro.
pub fn ecrans() -> Vec<EcranInfo> {
    ordonner(win::ecrans())
}

/// Ce que l'écran affiche dans le rectangle `r` (coordonnées du bureau virtuel).
pub fn capturer_zone(r: Rect) -> Result<Image, String> {
    win::capturer_zone(r)
}

/// La fenêtre telle qu'elle se dessine (même recouverte), rectangle `rect` de GetWindowRect.
pub fn capturer_fenetre(hwnd: isize, rect: Rect) -> Result<Image, String> {
    win::capturer_fenetre(hwnd, rect)
}

/// Dossier des captures.
pub fn dossier_captures() -> PathBuf {
    std::env::temp_dir().join(DOSSIER)
}

/// Capture demandée : l'image, ce qu'elle montre, et une réserve éventuelle.
struct Capture {
    image: Image,
    quoi: String,
    /// Ligne entière à imprimer (« attention : … » ou une simple note).
    reserve: Option<&'static str>,
}

fn capturer(a: &EcranArgs, wins: &[WinInfo], ecrans: &[EcranInfo]) -> Result<Capture, (i32, String)> {
    if let Some(n) = a.ecran {
        let e = n.checked_sub(1).and_then(|i| ecrans.get(i)).ok_or((CODE_AMBIGU, format!("écran {n} inconnu : {} écran(s)", ecrans.len())))?;
        let image = win::capturer_zone(e.rect).map_err(|m| (CODE_ECHEC, m))?;
        return Ok(Capture { image, quoi: format!("écran {n}"), reserve: None });
    }
    let Some(sel) = &a.fenetre else {
        let image = win::capturer_zone(win::bureau_virtuel()).map_err(|m| (CODE_ECHEC, m))?;
        return Ok(Capture { image, quoi: "tout le bureau".into(), reserve: None });
    };
    let premier_plan = arrange::win::foreground_hwnd();
    let c = super::choisir_fenetre(sel, wins, premier_plan, std::process::id()).map_err(|m| (CODE_AMBIGU, m))?;
    let w = c.fenetre;
    let mut quoi = format!("fenêtre {}", super::libelle(&w));
    if c.egalite > 1 {
        quoi.push_str(&format!(" ({} fenêtres à égalité : la plus haute dans la pile)", c.egalite));
    }
    if w.minimized {
        return Err((CODE_ECHEC, format!("{quoi} : réduite, pas d'image possible sans l'afficher")));
    }
    let visible = w.visible_rect();
    if Some(w.hwnd) == premier_plan {
        // Au premier plan : l'écran montre aussi ses menus et ses listes déroulantes — et ce qui
        // reste au-dessus d'elle.
        let image = win::capturer_zone(visible).map_err(|m| (CODE_ECHEC, m))?;
        return Ok(Capture { image, quoi, reserve: Some("note : image de sa zone à l'écran : une fenêtre toujours au-dessus (bulle, mini-fenêtre d'appel) peut y figurer") });
    }
    let dessinee = win::capturer_fenetre(w.hwnd, w.rect).map(|img| {
        let (dx, dy) = ((visible.left - w.rect.left).max(0) as usize, (visible.top - w.rect.top).max(0) as usize);
        rogner(&img, dx, dy, visible.width().max(0) as usize, visible.height().max(0) as usize)
    });
    match dessinee {
        Ok(image) if !uniforme(&image) => Ok(Capture { image, quoi, reserve: None }),
        _ => {
            let image = win::capturer_zone(visible).map_err(|m| (CODE_ECHEC, m))?;
            Ok(Capture { image, quoi, reserve: Some("attention : la fenêtre ne s'est pas dessinée seule : image de sa zone à l'écran, d'autres fenêtres peuvent la recouvrir") })
        }
    }
}

/// `sooavoice pilote-ecran` : état en texte, puis capture (sauf `--sans-image`).
pub fn executer(a: &EcranArgs) -> i32 {
    let _dpi = arrange::win::DpiGuard::per_monitor();
    let dossier = dossier_captures();
    purger(&dossier, AGE_MAX, SystemTime::now());
    if a.reperes {
        if let Ok(d) = super::souris::capture::dossier_des_empreintes() {
            purger(&d, AGE_MAX, SystemTime::now());
        }
    }
    let wins = arrange::win::list();
    let ecrans = ecrans();
    let verrouillee = !crate::win::foreground::input_desktop_is_default();
    dire!("{}", etat_texte(&etat_de(&wins, arrange::win::foreground_hwnd(), &ecrans, verrouillee, std::process::id())).trim_end());
    if !arrange::win::DpiGuard::is_per_monitor() {
        dire!("attention : DPI par écran indisponible, tailles peut-être fausses sur un écran mis à l'échelle");
    }
    if a.sans_image {
        return CODE_FAIT;
    }
    if verrouillee {
        dire!("image : aucune (session verrouillée ou bureau sécurisé)");
        return CODE_ECHEC;
    }
    if a.reperes {
        return super::reperes::executer(a.fenetre.as_deref().unwrap_or("active"), &wins, &ecrans, &dossier);
    }
    let c = match capturer(a, &wins, &ecrans) {
        Ok(c) => c,
        Err((code, motif)) => {
            dire!("image : aucune ({motif})");
            return code;
        }
    };
    let (w0, h0) = (c.image.largeur, c.image.hauteur);
    let vide = uniforme(&c.image);
    let image = reduire(&c.image, COTE_MAX);
    let nom = format!("ecran-{}.png", chrono::Local::now().format("%Y%m%d-%H%M%S-%3f"));
    let chemin = dossier.join(nom);
    let ecrit = encoder_png(&image).and_then(|png| {
        std::fs::create_dir_all(&dossier).and_then(|_| std::fs::write(&chemin, png)).map_err(|e| format!("écriture de la capture ({e})"))
    });
    if let Err(e) = ecrit {
        dire!("image : aucune ({e})");
        return CODE_ECHEC;
    }
    let reduite = if (image.largeur, image.hauteur) != (w0, h0) { format!(", réduite de {w0}×{h0}") } else { String::new() };
    dire!("capture : {} ({}×{}{reduite})", c.quoi, image.largeur, image.hauteur);
    if let Some(r) = c.reserve {
        dire!("{r}");
    }
    if vide {
        dire!("attention : image d'une seule couleur (contenu protégé, écran éteint ou fenêtre non rendue ?)");
    }
    dire!("image : {}", chemin.display());
    CODE_FAIT
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fen(hwnd: isize, exe: &str, title: &str, monitor: isize) -> WinInfo {
        WinInfo {
            hwnd,
            pid: 100 + hwnd as u32,
            exe: exe.into(),
            title: title.into(),
            class: "Classe".into(),
            visible: true,
            rect: Rect::new(0, 0, 1000, 800),
            frame: Rect::new(0, 0, 1000, 800),
            normal: Rect::new(0, 0, 1000, 800),
            monitor,
            ..Default::default()
        }
    }

    #[test]
    fn etat_en_texte() {
        let ecrans = ordonner(vec![
            EcranInfo { monitor: 20, rect: Rect::new(2560, 0, 4480, 1080), principal: false },
            EcranInfo { monitor: 10, rect: Rect::new(0, 0, 2560, 1440), principal: true },
        ]);
        assert_eq!(ecrans[0].monitor, 10);
        let long = "x".repeat(100);
        let mut reduite = fen(3, "notepad.exe", &long, 20);
        reduite.minimized = true;
        reduite.elevated = Some(true);
        let mut agrandie = fen(1, "chrome.exe", "Recettes de saison - Google Chrome", 10);
        agrandie.maximized = true;
        let mut outil = fen(2, "outil.exe", "Palette", 10);
        outil.tool = true;
        let wins = vec![agrandie, outil, reduite, fen(4, "app.exe", "Ailleurs", 99)];
        let e = etat_de(&wins, Some(1), &ecrans, false, 9);
        assert_eq!(e.fenetres.len(), 3);
        let t = etat_texte(&e);
        let attendu = format!(
            "premier plan : chrome.exe « Recettes de saison - Google Chrome »\n\
             fenêtres (3, de la plus haute à la plus basse) :\n  \
             1. chrome.exe « Recettes de saison - Google Chrome », écran 1, agrandie\n  \
             2. notepad.exe « {}… », écran 2, réduite, administrateur\n  \
             3. app.exe « Ailleurs », écran inconnu\n\
             écrans : 2\n  \
             écran 1 : 2560×1440 en (0,0), principal\n  \
             écran 2 : 1920×1080 en (2560,0)\n\
             session verrouillée : non\n",
            "x".repeat(80)
        );
        assert_eq!(t, attendu);
        let verrou = etat_texte(&etat_de(&[], None, &[], true, 9));
        assert!(verrou.contains("premier plan : aucune fenêtre") && verrou.contains("session verrouillée (ou bureau sécurisé) : oui"), "{verrou}");
    }

    #[test]
    fn reduction_d_image() {
        assert_eq!(taille_reduite(5120, 1440, 2560), (2560, 720));
        assert_eq!(taille_reduite(1440, 5120, 2560), (720, 2560));
        assert_eq!(taille_reduite(1920, 1080, 2560), (1920, 1080));
        assert_eq!(taille_reduite(7680, 2160, 2560), (2560, 720));
        assert_eq!(taille_reduite(3000, 1, 2560), (2560, 1));
        // Deux bornes, exemples de la documentation des images de l'API : niveau standard (1 568 px,
        // 1 568 cases) et haute résolution (2 576 px, 4 784 cases).
        assert_eq!(taille_reduite_deux_bornes(1920, 1080, 1568, 1568), (1456, 819));
        assert_eq!(taille_reduite_deux_bornes(1075, 1520, 1568, 1568), (924, 1307));
        // La table de la documentation dit 1269×952 (demi arrondi vers le haut) ; la référence
        // (arrondi au pair) rend 1270×952. Les deux tiennent dans les bornes : le modèle ne réduit
        // plus l'image, c'est ce qui compte pour les coordonnées.
        let (w, h) = taille_reduite_deux_bornes(2000, 1500, 1568, 1568);
        assert!((1269..=1270).contains(&w) && h == 952 && w.div_ceil(28) * h.div_ceil(28) <= 1568, "{w}×{h}");
        assert_eq!(taille_reduite_deux_bornes(3840, 2160, 1568, 1568), (1456, 819));
        assert_eq!(taille_reduite_deux_bornes(3840, 2160, 2576, 4784), (2576, 1449));
        assert_eq!(taille_reduite_deux_bornes(1920, 1080, 2576, 4784), (1920, 1080), "tient : inchangée");
        assert_eq!(taille_reduite_deux_bornes(1000, 1000, 1568, 1568), (1000, 1000));
        // 2560×1600 : côté sous 2 576 mais trop de cases (92×58) : réduite, et la réduite tient.
        let (w, h) = taille_reduite_deux_bornes(2560, 1600, 2576, 4784);
        assert!(w < 2560 && w.div_ceil(28) * h.div_ceil(28) <= 4784 && (w as f64 / h as f64 - 1.6).abs() < 0.01, "{w}×{h}");
        // Une capture haute et étroite : bornée par le côté.
        let (w, h) = taille_reduite_deux_bornes(400, 6000, 1568, 1568);
        assert!(h.div_ceil(28) * 28 <= 1568 && w >= 1, "{w}×{h}");
        assert_eq!(taille_reduite_deux_bornes(0, 10, 1568, 1568), (0, 10));
        // 4×2 → 2×1 : moyenne de chaque bloc de 2×2.
        let px = |r: u8, v: u8, b: u8| [r, v, b];
        let mut rvb = Vec::new();
        for ligne in [[px(0, 0, 0), px(100, 0, 0), px(10, 20, 30), px(10, 20, 30)], [px(0, 100, 0), px(100, 100, 0), px(10, 20, 30), px(10, 20, 30)]] {
            for p in ligne {
                rvb.extend_from_slice(&p);
            }
        }
        let img = Image { largeur: 4, hauteur: 2, rvb };
        let r = reduire(&img, 2);
        assert_eq!((r.largeur, r.hauteur), (2, 1));
        assert_eq!(r.rvb, vec![50, 50, 0, 10, 20, 30]);
        // Déjà assez petite : inchangée.
        assert_eq!(reduire(&img, 4), img);
        // Rapport non entier : toutes les tailles restent cohérentes.
        let grand = Image { largeur: 7, hauteur: 5, rvb: vec![200; 7 * 5 * 3] };
        let r = reduire(&grand, 3);
        assert_eq!((r.largeur, r.hauteur), (3, 2));
        assert_eq!(r.rvb, vec![200; 3 * 2 * 3]);
    }

    #[test]
    fn rognage_et_image_uniforme() {
        let rvb: Vec<u8> = (0..3 * 2 * 3).map(|i| i as u8).collect();
        let img = Image { largeur: 3, hauteur: 2, rvb };
        let r = rogner(&img, 1, 1, 5, 5);
        assert_eq!((r.largeur, r.hauteur), (2, 1));
        assert_eq!(r.rvb, vec![12, 13, 14, 15, 16, 17]);
        assert!(!uniforme(&img));
        assert!(uniforme(&Image { largeur: 2, hauteur: 2, rvb: vec![7; 12] }));
        assert_eq!(rogner(&img, 9, 9, 1, 1).rvb.len(), 0);
    }

    /// Relit un PNG écrit par `encoder_png` : taille, CRC des blocs, pixels.
    fn decoder(png: &[u8]) -> Image {
        use std::io::Read;
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let (mut pos, mut w, mut h, mut idat, mut fin) = (8, 0usize, 0usize, Vec::new(), false);
        while pos < png.len() {
            let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
            let kind = &png[pos + 4..pos + 8];
            let data = &png[pos + 8..pos + 8 + len];
            let crc = u32::from_be_bytes(png[pos + 8 + len..pos + 12 + len].try_into().unwrap());
            let mut hc = crc32fast::Hasher::new();
            hc.update(kind);
            hc.update(data);
            assert_eq!(hc.finalize(), crc, "CRC du bloc");
            match kind {
                b"IHDR" => {
                    w = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
                    h = u32::from_be_bytes(data[4..8].try_into().unwrap()) as usize;
                    assert_eq!(&data[8..], &[8, 2, 0, 0, 0]);
                }
                b"IDAT" => idat.extend_from_slice(data),
                b"IEND" => fin = true,
                _ => panic!("bloc inattendu"),
            }
            pos += 12 + len;
        }
        assert!(fin);
        let mut brut = Vec::new();
        flate2::read::ZlibDecoder::new(&idat[..]).read_to_end(&mut brut).unwrap();
        assert_eq!(brut.len(), h * (w * 3 + 1));
        let mut rvb = Vec::new();
        for ligne in brut.chunks_exact(w * 3 + 1) {
            assert_eq!(ligne[0], 1);
            let debut = rvb.len();
            for (i, v) in ligne[1..].iter().enumerate() {
                let gauche = if i >= 3 { rvb[debut + i - 3] } else { 0u8 };
                rvb.push(v.wrapping_add(gauche));
            }
        }
        Image { largeur: w, hauteur: h, rvb }
    }

    #[test]
    fn png_relu_a_l_identique() {
        let (w, h) = (37, 11);
        let rvb: Vec<u8> = (0..w * h * 3).map(|i| ((i * 31 + i / 7) % 251) as u8).collect();
        let img = Image { largeur: w, hauteur: h, rvb };
        let png = encoder_png(&img).unwrap();
        assert_eq!(decoder(&png), img);
        assert!(encoder_png(&Image { largeur: 0, hauteur: 0, rvb: Vec::new() }).is_err());
        assert!(encoder_png(&Image { largeur: 2, hauteur: 2, rvb: vec![0; 5] }).is_err());
    }

    #[test]
    fn vieilles_captures_supprimees() {
        let dir = std::env::temp_dir().join(format!("sooavoice-test-ecran-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let maintenant = SystemTime::now();
        let vieux = maintenant - Duration::from_secs(3600);
        let poser = |nom: &str, quand: SystemTime| {
            let p = dir.join(nom);
            std::fs::write(&p, b"x").unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(quand).unwrap();
        };
        poser("ecran-ancien.png", vieux);
        poser("ecran-recent.png", maintenant);
        poser("autre-ancien.png", vieux);
        poser("ecran-ancien.txt", vieux);
        // Fiches et empreintes des captures --reperes : supprimées au même âge.
        poser("ecran-ancien.json", vieux);
        poser("ecran-ancien.sha256", vieux);
        poser("ecran-recent.json", maintenant);
        assert_eq!(purger(&dir, AGE_MAX, maintenant), 3);
        let mut restants: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        restants.sort();
        assert_eq!(restants, vec!["autre-ancien.png", "ecran-ancien.txt", "ecran-recent.json", "ecran-recent.png"]);
        assert_eq!(purger(&dir.join("absent"), AGE_MAX, maintenant), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reperes_dans_la_ligne_de_commande() {
        use clap::Parser;
        #[derive(Parser)]
        struct C {
            #[command(flatten)]
            a: EcranArgs,
        }
        let lire = |l: &[&str]| C::try_parse_from(std::iter::once("x").chain(l.iter().copied())).map(|c| c.a);
        let a = lire(&["--reperes", "--fenetre", "chrome"]).unwrap();
        assert!(a.reperes && a.fenetre.as_deref() == Some("chrome"));
        // Capture numérotée d'une fenêtre seulement (pas d'un écran ni du bureau), avec une image.
        assert!(lire(&["--reperes"]).is_err());
        assert!(lire(&["--reperes", "--ecran", "1"]).is_err());
        assert!(lire(&["--reperes", "--fenetre", "chrome", "--sans-image"]).is_err());
        assert!(!lire(&["--fenetre", "chrome"]).unwrap().reperes);
    }

    /// Capture réelle du bureau : lit l'écran de l'utilisateur. À lancer à la main.
    #[test]
    #[ignore = "capture l'écran réel"]
    fn capture_reelle_du_bureau() {
        let _dpi = arrange::win::DpiGuard::per_monitor();
        let e = ecrans();
        assert!(!e.is_empty() && e[0].principal);
        let img = win::capturer_zone(e[0].rect).unwrap();
        assert_eq!((img.largeur as i32, img.hauteur as i32), (e[0].rect.width(), e[0].rect.height()));
        assert!(encoder_png(&reduire(&img, COTE_MAX)).unwrap().len() > 100);
    }
}

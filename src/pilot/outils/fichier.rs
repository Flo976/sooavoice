//! `pilote-fichier` : trouver un fichier par les mots de son nom, l'ouvrir et constater sa fenêtre.
//!
//! - `chercher` : parcourt en largeur les dossiers de l'utilisateur (Bureau, Documents,
//!   Téléchargements, Images, Vidéos, Musique, `dev`, dossiers de synchronisation), sans suivre
//!   les liens ni entrer dans les dossiers cachés, système ou de dépendances. Borné en temps et
//!   en nombre d'entrées, et le dit. Lecture seule.
//! - `ouvrir` : refuse les exécutables et les scripts (`kb::scan::risky_file`), ShellExecute
//!   « open », puis attend la fenêtre du fichier.
//!
//! Jamais de suppression, de déplacement ni d'écriture. `kb::privacy` ne liste que des sites
//! sensibles, pas des dossiers : aucun filtre de ce genre n'est appliqué ici.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use super::super::arrange;
use super::super::kb::{fuzzy, scan};
use super::{CODE_AMBIGU, CODE_ECHEC, CODE_FAIT, CODE_REFUSE, FichierAction};
use crate::voicecmd::normalize;

/// Durée d'une recherche au plus.
pub const DUREE_MAX: Duration = Duration::from_secs(6);
/// Entrées (fichiers et dossiers) vues au plus.
pub const ENTREES_MAX: usize = 400_000;
/// Score d'un candidat net, et écart exigé avec le suivant.
const SCORE_NET: f64 = 0.9;
const ECART_NET: f64 = 0.1;
/// Attente de la fenêtre d'un fichier ouvert.
const ATTENTE_FENETRE: Duration = Duration::from_secs(5);

/// Dossiers jamais parcourus (noms en minuscules).
const DOSSIERS_SAUTES: &[&str] = &["node_modules", "target", "appdata", "$recycle.bin", "system volume information", "__pycache__"];

/// Mots trop courants pour désigner un fichier (retirés s'il reste d'autres mots).
const MOTS_VIDES: &[&str] = &["le", "la", "les", "l", "un", "une", "de", "du", "des", "d", "mon", "ma", "mes", "fichier", "document", "dossier"];

/// FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM.
const CACHE_OU_SYSTEME: u32 = 0x2 | 0x4;

// ------------------------------------------------------------------ classement

/// Mots cherchés (normalisés, sans mots vides s'il reste autre chose).
pub fn mots_cherches(mots: &[String]) -> Vec<String> {
    let tous: Vec<String> = mots.iter().flat_map(|m| normalize(m).split(' ').map(str::to_string).collect::<Vec<_>>()).filter(|m| !m.is_empty()).collect();
    let utiles: Vec<String> = tous.iter().filter(|m| !MOTS_VIDES.contains(&m.as_str())).cloned().collect();
    if utiles.is_empty() { tous } else { utiles }
}

/// Nom sans extension et extension en minuscules (« Devis.final.PDF » → « Devis.final », « pdf »).
/// Un dossier n'a pas d'extension.
pub fn nom_et_extension(nom: &str, dossier: bool) -> (&str, String) {
    if dossier {
        return (nom, String::new());
    }
    match nom.rsplit_once('.') {
        Some((base, ext)) if !base.is_empty() && !ext.is_empty() && ext.len() <= 10 && !ext.contains(' ') => (base, ext.to_lowercase()),
        _ => (nom, String::new()),
    }
}

/// Ressemblance entre les mots dits et un nom de fichier, de 0 à 1 ; 0 : au moins un mot dit
/// n'est ni dans le nom ni dans le dossier parent. Tout est comparé sans accents ni casse.
///
/// Chaque mot dit vaut : 1 s'il est un mot du nom ; 0,92 s'il en commence un ; 0,9 s'il est
/// l'extension ; 0,85 s'il est dans le nom sans espaces ; un peu moins que `fuzzy::score` pour
/// une faute de transcription ; 0,6 (0,55) s'il n'est que dans le nom du dossier parent. La
/// moyenne est ensuite pondérée par la part du nom que les mots couvrent (« budget » désigne
/// mieux « budget.xlsx » que « budget prévisionnel 2026 v3.xlsx »). Un mot qui porte un chiffre
/// doit être exact (« 2026 » n'est pas « 2025 »).
pub fn score_nom(mots: &[String], nom: &str, parent: &str, dossier: bool) -> f64 {
    if mots.is_empty() {
        return 0.0;
    }
    let (base, ext) = nom_et_extension(nom, dossier);
    let nn = normalize(base);
    if nn.is_empty() {
        return 0.0;
    }
    let mots_nom: Vec<&str> = nn.split(' ').collect();
    let compact: String = nn.chars().filter(|c| *c != ' ').collect();
    let np = normalize(parent);
    let mots_parent: Vec<&str> = np.split(' ').filter(|m| !m.is_empty()).collect();
    // Le nom entier d'un coup, seulement s'il est le même à l'espacement ou à l'ordre des mots
    // près (« vs code » ~ « vscode ») : les fautes sont tolérées mot par mot, plus bas.
    let entier = Some(fuzzy::score(&mots.join(" "), &nn)).filter(|s| *s >= 0.95).unwrap_or(0.0);
    let mut somme = 0.0;
    let mut couvert = 0usize;
    for q in mots {
        let long = q.chars().count();
        let dans_nom = if mots_nom.contains(&q.as_str()) {
            1.0
        } else if long >= 3 && mots_nom.iter().any(|m| m.starts_with(q.as_str())) {
            0.92
        } else if long >= 3 && compact.contains(q.as_str()) {
            0.85
        } else if q.chars().any(|c| c.is_ascii_digit()) {
            0.0
        } else {
            let flou = mots_nom.iter().map(|m| fuzzy::score(q, m)).fold(0.0, f64::max);
            if flou >= 0.8 { flou * 0.95 } else { 0.0 }
        };
        let s = if dans_nom > 0.0 {
            couvert += long;
            dans_nom
        } else if !ext.is_empty() && *q == ext {
            0.9
        } else if mots_parent.contains(&q.as_str()) {
            0.6
        } else if long >= 3 && mots_parent.iter().any(|m| m.starts_with(q.as_str())) {
            0.55
        } else {
            return entier;
        };
        somme += s;
    }
    let moyenne = somme / mots.len() as f64;
    let part = (couvert as f64 / compact.chars().count().max(1) as f64).min(1.0);
    (moyenne * (0.8 + 0.2 * part)).max(entier)
}

/// Fichier ou dossier trouvé.
#[derive(Debug, Clone, PartialEq)]
pub struct Trouve {
    pub chemin: PathBuf,
    pub nom: String,
    pub dossier: bool,
    pub score: f64,
    pub modifie: Option<SystemTime>,
    pub taille: u64,
}

/// Recherche demandée.
#[derive(Debug, Clone)]
pub struct Recherche {
    /// Mots cherchés (voir `mots_cherches`).
    pub mots: Vec<String>,
    /// Extensions gardées, en minuscules, sans point (vide : tout, dossiers compris).
    pub types: Vec<String>,
    /// Résultats gardés au plus.
    pub max: usize,
    pub duree_max: Duration,
    pub entrees_max: usize,
}

/// Bilan d'une recherche.
#[derive(Debug, Clone, Default)]
pub struct Bilan {
    /// Meilleurs résultats, du meilleur au moins bon.
    pub resultats: Vec<Trouve>,
    /// Fichiers et dossiers qui correspondent en tout.
    pub correspondances: usize,
    /// Entrées vues.
    pub vues: usize,
    /// Limite atteinte (« temps », « nombre d'entrées ») : la recherche est incomplète.
    pub limite: Option<&'static str>,
    /// Le premier résultat domine nettement toutes les correspondances (pas seulement celles
    /// gardées), et la recherche est complète.
    pub net: bool,
}

/// Du meilleur au moins bon : score (au centième), puis modification la plus récente, puis chemin.
fn ordre(a: &Trouve, b: &Trouve) -> std::cmp::Ordering {
    let c = |t: &Trouve| (t.score * 100.0).round() as i64;
    c(b).cmp(&c(a)).then_with(|| b.modifie.cmp(&a.modifie)).then_with(|| a.chemin.cmp(&b.chemin))
}

/// Vrai si le premier résultat domine : score ≥ 0,9 et écart ≥ 0,1 avec le suivant.
pub fn candidat_net(resultats: &[Trouve]) -> bool {
    match resultats {
        [] => false,
        [seul] => seul.score >= SCORE_NET,
        [premier, second, ..] => premier.score >= SCORE_NET && premier.score - second.score >= ECART_NET - 1e-9,
    }
}

/// Types « pdf, .DOCX » → extensions en minuscules sans point.
pub fn types_depuis(liste: &str) -> Vec<String> {
    liste.split([',', ';', ' ']).map(|t| t.trim().trim_start_matches('.').to_lowercase()).filter(|t| !t.is_empty()).collect()
}

/// Dossier où l'on n'entre pas : caché (nom en « . »), de dépendances ou du système.
fn dossier_saute(nom: &str) -> bool {
    let n = nom.to_lowercase();
    n.starts_with('.') || DOSSIERS_SAUTES.contains(&n.as_str())
}

/// Cherche sous `racines` (parcours en largeur, sans suivre les liens ni les jonctions, sans les
/// dossiers ni les fichiers cachés ou système). Lecture seule.
pub fn chercher(racines: &[PathBuf], r: &Recherche) -> Bilan {
    let debut = Instant::now();
    let mut bilan = Bilan::default();
    let mut trouves: Vec<Trouve> = Vec::new();
    let mut file: VecDeque<PathBuf> = racines.iter().cloned().collect();
    'parcours: while let Some(dir) = file.pop_front() {
        // Le temps est regardé à chaque dossier (un dossier synchronisé peut être lent à lister),
        // et avant le nombre d'entrées.
        if debut.elapsed() >= r.duree_max {
            bilan.limite = Some("temps");
            break 'parcours;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let parent = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        for e in rd.flatten() {
            if bilan.vues % 64 == 0 && debut.elapsed() >= r.duree_max {
                bilan.limite = Some("temps");
                break 'parcours;
            }
            if bilan.vues >= r.entrees_max {
                bilan.limite = Some("nombre d'entrées");
                break 'parcours;
            }
            bilan.vues += 1;
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let md = e.metadata().ok();
            #[cfg(windows)]
            if md.as_ref().is_some_and(|m| std::os::windows::fs::MetadataExt::file_attributes(m) & CACHE_OU_SYSTEME != 0) {
                continue;
            }
            let nom = e.file_name().to_string_lossy().to_string();
            let dossier = ft.is_dir();
            if dossier {
                if dossier_saute(&nom) {
                    continue;
                }
                file.push_back(e.path());
                if !r.types.is_empty() {
                    continue;
                }
            } else if !r.types.is_empty() && !r.types.contains(&nom_et_extension(&nom, false).1) {
                continue;
            }
            let score = score_nom(&r.mots, &nom, &parent, dossier);
            if score <= 0.0 {
                continue;
            }
            bilan.correspondances += 1;
            trouves.push(Trouve {
                chemin: e.path(),
                nom,
                dossier,
                score,
                modifie: md.as_ref().and_then(|m| m.modified().ok()),
                taille: if dossier { 0 } else { md.as_ref().map_or(0, |m| m.len()) },
            });
            // Mémoire bornée : seuls les meilleurs sont gardés.
            if trouves.len() > 4096 {
                trouves.sort_by(ordre);
                trouves.truncate(r.max.max(64));
            }
        }
    }
    trouves.sort_by(ordre);
    // Avant de couper à `max` (avec `--max 1`, le second à égalité ne se verrait plus), et jamais
    // sur une recherche incomplète : un meilleur fichier peut être au-delà de la limite.
    bilan.net = bilan.limite.is_none() && candidat_net(&trouves);
    trouves.truncate(r.max);
    bilan.resultats = trouves;
    bilan
}

/// Retire les doublons et les dossiers contenus dans un autre de la liste (ordre gardé).
pub fn sans_doublons(racines: Vec<PathBuf>) -> Vec<PathBuf> {
    let cle = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase().replace('/', "\\");
    let cles: Vec<String> = racines.iter().map(|p| cle(p)).collect();
    let mut out = Vec::new();
    for (i, p) in racines.iter().enumerate() {
        let contenu = cles.iter().enumerate().any(|(j, autre)| j != i && (cles[i].starts_with(&format!("{autre}\\")) || (cles[i] == *autre && j < i)));
        if !contenu {
            out.push(p.clone());
        }
    }
    out
}

/// Dossier de synchronisation dans le profil : OneDrive*, Google Drive, Mon Drive, Dropbox…
fn dossier_synchronise(nom: &str) -> bool {
    let n = nom.to_lowercase();
    n.starts_with("onedrive") || matches!(n.as_str(), "google drive" | "googledrive" | "mon drive" | "my drive" | "dropbox" | "icloud drive" | "iclouddrive")
}

mod win {
    use std::path::PathBuf;

    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath,
    };
    use windows::core::HSTRING;

    /// Bureau, Documents, Téléchargements, Images, Vidéos, Musique (dossiers connus de Windows).
    pub fn dossiers_connus() -> Vec<PathBuf> {
        let mut out = Vec::new();
        for id in [&FOLDERID_Desktop, &FOLDERID_Documents, &FOLDERID_Downloads, &FOLDERID_Pictures, &FOLDERID_Videos, &FOLDERID_Music] {
            // SAFETY : la chaîne renvoyée est copiée puis libérée par CoTaskMemFree.
            unsafe {
                if let Ok(p) = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None) {
                    if let Ok(s) = p.to_string() {
                        out.push(PathBuf::from(s));
                    }
                    CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
                }
            }
        }
        out
    }

    /// Lecteurs locaux (DRIVE_FIXED) autres que C: : « D:\ », « G:\ »…
    pub fn lecteurs_fixes() -> Vec<PathBuf> {
        /// DRIVE_FIXED.
        const FIXE: u32 = 3;
        // SAFETY : lectures sans effet de bord ; chaîne valide le temps de l'appel.
        let masque = unsafe { GetLogicalDrives() };
        (b'D'..=b'Z')
            .filter(|l| masque & (1u32 << (l - b'A')) != 0)
            .map(|l| format!("{}:\\", l as char))
            .filter(|racine| unsafe { GetDriveTypeW(&HSTRING::from(racine.as_str())) } == FIXE)
            .map(PathBuf::from)
            .collect()
    }
}

/// Dossiers parcourus : `dans` d'abord, puis les dossiers connus, `%USERPROFILE%\dev`, les
/// dossiers de synchronisation du profil et « Mon Drive » d'un lecteur Google Drive.
pub fn racines(dans: Option<&Path>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = dans.map(Path::to_path_buf).into_iter().collect();
    out.extend(win::dossiers_connus());
    if let Some(profil) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        out.push(profil.join("dev"));
        if let Ok(rd) = std::fs::read_dir(&profil) {
            let mut sync: Vec<PathBuf> =
                rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && dossier_synchronise(&e.file_name().to_string_lossy())).map(|e| e.path()).collect();
            sync.sort();
            out.extend(sync);
        }
    }
    for lecteur in win::lecteurs_fixes() {
        for nom in ["Mon Drive", "My Drive"] {
            out.push(lecteur.join(nom));
        }
    }
    sans_doublons(out.into_iter().filter(|p| p.is_dir()).collect())
}

// ------------------------------------------------------------------ affichage

/// Taille lisible : « 532 o », « 12 Ko », « 1,4 Mo », « 2,1 Go ».
pub fn taille_lisible(octets: u64) -> String {
    const KO: f64 = 1024.0;
    let o = octets as f64;
    if octets < 1024 {
        format!("{octets} o")
    } else if o < KO * KO {
        format!("{:.0} Ko", o / KO)
    } else if o < KO * KO * KO {
        format!("{:.1} Mo", o / (KO * KO)).replace('.', ",")
    } else {
        format!("{:.1} Go", o / (KO * KO * KO)).replace('.', ",")
    }
}

/// Dossier abrégé : le profil devient « ~ », le milieu d'un chemin long devient « … ».
pub fn dossier_abrege(dossier: &str, profil: &str) -> String {
    let profil = profil.trim_end_matches(['\\', '/']);
    let dans_profil = !profil.is_empty()
        && dossier.len() >= profil.len()
        && dossier.is_char_boundary(profil.len())
        && dossier[..profil.len()].eq_ignore_ascii_case(profil)
        && matches!(dossier[profil.len()..].chars().next(), None | Some('\\' | '/'));
    let d = if dans_profil {
        format!("~{}", &dossier[profil.len()..])
    } else {
        dossier.to_string()
    };
    let n = d.chars().count();
    if n <= 60 {
        return d;
    }
    let debut: String = d.chars().take(24).collect();
    let fin: String = d.chars().skip(n - 34).collect();
    format!("{debut}…{fin}")
}

fn date_lisible(t: Option<SystemTime>) -> String {
    match t {
        Some(t) => chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M").to_string(),
        None => "date inconnue".into(),
    }
}

/// Lignes d'un résultat : résumé, puis le chemin entier.
pub fn lignes_resultat(rang: usize, t: &Trouve, profil: &str) -> [String; 2] {
    let parent = t.chemin.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let quoi = if t.dossier { "dossier".to_string() } else { taille_lisible(t.taille) };
    [
        format!("{rang}. {} — {} — {} — {quoi}", t.nom, dossier_abrege(&parent, profil), date_lisible(t.modifie)),
        format!("   chemin : {}", t.chemin.display()),
    ]
}

fn executer_chercher(mots: &[String], dans: Option<&Path>, types: Option<&str>, max: usize) -> i32 {
    let cherches = mots_cherches(mots);
    if cherches.is_empty() {
        dire!("échec : aucun mot à chercher");
        return CODE_ECHEC;
    }
    if let Some(d) = dans
        && !d.is_dir()
    {
        dire!("introuvable : le dossier « {} » n'existe pas", d.display());
        return CODE_AMBIGU;
    }
    let r = Recherche { mots: cherches, types: types.map(types_depuis).unwrap_or_default(), max: max.clamp(1, 50), duree_max: DUREE_MAX, entrees_max: ENTREES_MAX };
    let debut = Instant::now();
    let b = chercher(&racines(dans), &r);
    let profil = std::env::var("USERPROFILE").unwrap_or_default();
    let duree = format!("{:.1}", debut.elapsed().as_secs_f64()).replace('.', ",");
    dire!("{} correspondance(s) pour « {} », {} entrées vues en {duree} s", b.correspondances, r.mots.join(" "), b.vues);
    for (i, t) in b.resultats.iter().enumerate() {
        for l in lignes_resultat(i + 1, t, &profil) {
            dire!("{l}");
        }
    }
    if let Some(l) = b.limite {
        dire!("(recherche incomplète : limite de {l} atteinte ; préciser --dans <dossier>)");
    }
    if b.resultats.is_empty() {
        dire!("introuvable : aucun nom de fichier ne contient ces mots");
        return CODE_AMBIGU;
    }
    dire!("candidat net : {}", if b.net { "oui" } else { "non" });
    CODE_FAIT
}

// ------------------------------------------------------------------ ouverture

/// Fenêtre vue pendant l'attente : poignée, programme, titre.
pub type Vue = (isize, String, String);

/// Ce que montrent les fenêtres après l'ouverture d'un fichier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Constat {
    /// Preuve : une fenêtre porte le nom du fichier dans son titre, et elle est nouvelle, ou son
    /// titre vient de changer, ou elle vient de passer au premier plan (programme).
    Titre(String),
    /// Pas une preuve : une fenêtre nouvelle est apparue, sans le nom du fichier dans son titre
    /// (programme) — une notification ou un autre programme fait de même.
    Nouvelle(String),
    /// Pas une preuve : une fenêtre portait déjà ce nom avant l'appel et rien n'a changé
    /// (programme) — un onglet de navigateur au même titre, ou le document déjà affiché.
    DejaLa(String),
}

/// Ce que montrent les fenêtres `apres` l'ouverture d'un fichier de nom `nom` (sans extension),
/// comparées à celles d'`avant` l'appel (`premier_plan_avant` : la fenêtre alors au premier plan).
/// Un titre qui contient ce nom ne prouve l'ouverture que dans une fenêtre nouvelle, dans une
/// fenêtre dont le titre ne le portait pas avant, ou dans une fenêtre passée au premier plan
/// depuis (document déjà ouvert).
pub fn constat_ouverture(avant: &[Vue], premier_plan_avant: Option<isize>, apres: &[Vue], premier_plan: Option<isize>, nom: &str) -> Option<Constat> {
    let n = normalize(nom);
    let porte = |titre: &str| n.chars().count() >= 2 && format!(" {} ", normalize(titre)).contains(&format!(" {n} "));
    let ancienne = |h: isize| avant.iter().find(|(a, _, _)| *a == h);
    let prouve = |(h, _, t): &&Vue| {
        porte(t)
            && match ancienne(*h) {
                None => true,
                Some((_, _, titre_avant)) => !porte(titre_avant) || (Some(*h) == premier_plan && premier_plan_avant != Some(*h)),
            }
    };
    if let Some((_, exe, _)) = apres.iter().find(prouve) {
        return Some(Constat::Titre(exe.clone()));
    }
    if let Some((_, exe, _)) = apres.iter().find(|(h, _, _)| ancienne(*h).is_none()) {
        return Some(Constat::Nouvelle(exe.clone()));
    }
    apres.iter().find(|(_, _, t)| porte(t)).map(|(_, exe, _)| Constat::DejaLa(exe.clone()))
}

/// Fenêtre qui peut prouver l'ouverture d'un fichier : ni une fenêtre de Sooavoice (reconnu à son
/// programme `propre` : ce processus court n'a pas le PID de l'application), ni un terminal — le
/// titre de celui qui héberge la conversation de Claude reprend le sujet en cours, donc souvent le
/// nom du fichier demandé, sans rien montrer du fichier.
fn peut_prouver(w: &arrange::WinInfo, propre: &str) -> bool {
    !super::fenetre_de_sooavoice(w, propre) && !crate::win::foreground::is_terminal(&w.exe, &w.class)
}

/// Fenêtres utiles du bureau qui peuvent prouver l'ouverture ([`peut_prouver`]).
fn vues() -> Vec<Vue> {
    let own = std::process::id();
    let propre = super::exe_propre();
    arrange::win::list().into_iter().filter(|w| arrange::useful(w, own, true) && peut_prouver(w, &propre)).map(|w| (w.hwnd, w.exe, w.title)).collect()
}

fn executer_ouvrir(chemin: &Path) -> i32 {
    let chemin = std::path::absolute(chemin).unwrap_or_else(|_| chemin.to_path_buf());
    let Ok(md) = std::fs::metadata(&chemin) else {
        dire!("introuvable : « {} » n'existe pas", chemin.display());
        return CODE_AMBIGU;
    };
    let texte = chemin.to_string_lossy().to_string();
    if !md.is_dir() && scan::risky_file(&texte) {
        dire!("refusé : Sooavoice n'ouvre pas un programme, un script, un raccourci ni un fichier sans extension");
        return CODE_REFUSE;
    }
    if !crate::win::foreground::input_desktop_is_default() {
        dire!("échec : session verrouillée ou bureau sécurisé, rien n'a été ouvert");
        return CODE_ECHEC;
    }
    let nom = chemin.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let (base, _) = nom_et_extension(&nom, md.is_dir());
    // Toutes les fenêtres d'avant (pas seulement les utiles) : une fenêtre qui devient utile
    // n'est pas une fenêtre nouvelle.
    let avant: Vec<Vue> = arrange::win::list().into_iter().map(|w| (w.hwnd, w.exe, w.title)).collect();
    let premier_plan_avant = arrange::win::foreground_hwnd();
    if let Err(e) = super::super::quick::shell_open(&texte) {
        dire!("échec : {e} ; rien n'a été ouvert");
        return CODE_ECHEC;
    }
    let fin = Instant::now() + ATTENTE_FENETRE;
    let mut dernier = None;
    loop {
        std::thread::sleep(Duration::from_millis(200));
        match constat_ouverture(&avant, premier_plan_avant, &vues(), arrange::win::foreground_hwnd(), base) {
            Some(Constat::Titre(exe)) => {
                dire!("ouvert et constaté : {exe} (une fenêtre porte le nom du fichier)");
                return CODE_FAIT;
            }
            autre => dernier = autre.or(dernier),
        }
        if Instant::now() >= fin {
            break;
        }
    }
    match dernier {
        Some(Constat::Nouvelle(exe)) => {
            dire!("lancé, fenêtre non constatée : une fenêtre nouvelle est apparue ({exe}), mais sans le nom du fichier dans son titre. Non vérifié : regarder l'écran avant de dire que c'est ouvert.")
        }
        Some(Constat::DejaLa(exe)) => {
            dire!("lancé, fenêtre non constatée : une fenêtre portait déjà ce nom avant l'appel ({exe}) et rien n'a changé depuis. Non vérifié : le fichier y est peut-être déjà affiché.")
        }
        _ => dire!("lancé, fenêtre non constatée"),
    }
    CODE_ECHEC
}

/// `sooavoice pilote-fichier <action>`.
pub fn executer(a: &FichierAction) -> i32 {
    match a {
        FichierAction::Chercher { mots, dans, types, max } => executer_chercher(mots, dans.as_deref(), types.as_deref(), *max),
        FichierAction::Ouvrir { chemin } => executer_ouvrir(chemin),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mots(s: &str) -> Vec<String> {
        mots_cherches(&s.split(' ').map(str::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn mots_et_noms_normalises() {
        assert_eq!(mots("Le Budget de l'Été 2026"), ["budget", "ete", "2026"]);
        // Que des mots vides : gardés.
        assert_eq!(mots("le document"), ["le", "document"]);
        assert_eq!(mots_cherches(&["devis  final".to_string(), "".to_string()]), ["devis", "final"]);
        assert_eq!(nom_et_extension("Devis.final.PDF", false), ("Devis.final", "pdf".to_string()));
        assert_eq!(nom_et_extension("LISEZMOI", false), ("LISEZMOI", String::new()));
        assert_eq!(nom_et_extension(".gitignore", false), (".gitignore", String::new()));
        assert_eq!(nom_et_extension("Projet v1.2", true), ("Projet v1.2", String::new()));
        assert_eq!(types_depuis("pdf, .DOCX;xlsx"), ["pdf", "docx", "xlsx"]);
    }

    #[test]
    fn score_des_noms() {
        let s = |q: &str, nom: &str, parent: &str| score_nom(&mots(q), nom, parent, false);
        // Nom exact, sans accents ni casse, séparateurs indifférents.
        assert_eq!(s("budget", "Budget.xlsx", "Compta"), 1.0);
        assert_eq!(s("procès verbal", "Proces-Verbal.docx", "x"), 1.0);
        assert_eq!(s("compte rendu été", "compte_rendu_ÉTÉ.md", "x"), 1.0);
        // Tous les mots sont exigés (nom, extension ou dossier parent).
        assert_eq!(s("budget voyage", "budget.xlsx", "Compta"), 0.0);
        assert!(s("budget voyage", "budget.xlsx", "Voyage Écosse") > 0.6);
        assert!(s("budget pdf", "budget.pdf", "x") > 0.9);
        // Le nom qui en dit le moins en plus l'emporte.
        assert!(s("budget", "budget.xlsx", "x") > s("budget", "budget 2026.xlsx", "x"));
        assert!(s("budget", "budget 2026.xlsx", "x") > s("budget", "budget prévisionnel 2026 version 3.xlsx", "x"));
        // Mot dans le nom > début de mot > dans le dossier parent seulement.
        assert!(s("fact", "facture.pdf", "x") < s("facture", "facture.pdf", "x"));
        assert!(s("facture", "scan.pdf", "facture") < s("fact", "facture.pdf", "x"));
        // Fautes de transcription tolérées (fuzzy::score), sous une correspondance exacte.
        let flou = s("affiniti", "affinity.txt", "x");
        assert!(flou > 0.7 && flou < 1.0, "{flou}");
        assert!(s("vs code", "vscode.txt", "x") > 0.9);
        // Un chiffre ne se devine pas.
        assert_eq!(s("budget 2026", "budget 2025.xlsx", "x"), 0.0);
        assert_eq!(s("budget 2026", "Budget 2026.xlsx", "x"), 1.0);
        // Mots sans rapport.
        assert_eq!(s("girafe", "budget.xlsx", "Compta"), 0.0);
        assert_eq!(score_nom(&[], "budget.xlsx", "x", false), 0.0);
    }

    fn trouve(nom: &str, score: f64, age_s: u64) -> Trouve {
        Trouve { chemin: PathBuf::from(nom), nom: nom.into(), dossier: false, score, modifie: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 - age_s)), taille: 1 }
    }

    #[test]
    fn ordre_et_candidat_net() {
        let mut v = vec![trouve("b", 0.80, 10), trouve("a", 0.95, 500), trouve("c", 0.801, 5), trouve("d", 0.80, 1)];
        v.sort_by(ordre);
        // Score d'abord, puis le plus récent à score égal (au centième).
        assert_eq!(v.iter().map(|t| t.nom.as_str()).collect::<Vec<_>>(), ["a", "d", "c", "b"]);
        assert!(candidat_net(&v));
        assert!(candidat_net(&[trouve("a", 0.9, 0)]));
        assert!(candidat_net(&[trouve("a", 1.0, 0), trouve("b", 0.9, 0)]));
        assert!(!candidat_net(&[trouve("a", 1.0, 0), trouve("b", 0.95, 0)]));
        assert!(!candidat_net(&[trouve("a", 0.89, 0), trouve("b", 0.5, 0)]));
        assert!(!candidat_net(&[trouve("a", 0.85, 0)]));
        assert!(!candidat_net(&[]));
    }

    /// Dossier temporaire du test, supprimé à la fin.
    struct Temp(PathBuf);

    impl Temp {
        fn creer(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("sooavoice-test-fichier-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }

        fn poser(&self, rel: &str, age_s: u64) -> PathBuf {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"contenu").unwrap();
            let quand = SystemTime::now() - Duration::from_secs(age_s);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(quand).unwrap();
            p
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn recherche(q: &str, types: &str, max: usize) -> Recherche {
        Recherche { mots: mots(q), types: types_depuis(types), max, duree_max: Duration::from_secs(20), entrees_max: 100_000 }
    }

    fn noms(b: &Bilan) -> Vec<String> {
        b.resultats.iter().map(|t| t.nom.clone()).collect()
    }

    #[test]
    fn classement_dans_un_dossier_temporaire() {
        let t = Temp::creer("classement");
        t.poser("Compta/budget.xlsx", 5000);
        t.poser("Compta/budget 2025.xlsx", 9000);
        t.poser("Compta/Budget 2026.xlsx", 100);
        t.poser("Voyage/budget.txt", 50);
        t.poser("Voyage/photos/plage.jpg", 10);
        t.poser("node_modules/budget.js", 1);
        t.poser(".git/budget", 1);
        t.poser("target/budget.rs", 1);
        t.poser(".cache/budget.tmp", 1);
        t.poser("AppData/budget.dat", 1);
        std::fs::create_dir_all(t.0.join("Archives budget")).unwrap();
        let racine = [t.0.clone()];

        let b = chercher(&racine, &recherche("budget", "", 8));
        // Noms exacts d'abord (le plus récent en tête), puis les noms plus longs (le plus récent
        // d'abord) ; rien des dossiers sautés.
        assert_eq!(noms(&b), ["budget.txt", "budget.xlsx", "Budget 2026.xlsx", "budget 2025.xlsx", "Archives budget"]);
        assert_eq!(b.correspondances, 5);
        assert!(b.limite.is_none() && !b.net);
        assert!(b.resultats[4].dossier && !b.resultats[0].dossier);
        assert_eq!(b.resultats[0].taille, 7);
        assert!(b.resultats.iter().all(|r| r.chemin.starts_with(&t.0)));

        // Deux mots : un seul fichier les porte, candidat net.
        let b = chercher(&racine, &recherche("budget 2026", "", 8));
        assert_eq!(noms(&b), ["Budget 2026.xlsx"]);
        assert!(b.net);
        // Le dossier parent complète le nom.
        let b = chercher(&racine, &recherche("budget voyage", "", 8));
        assert_eq!(noms(&b), ["budget.txt"]);
        assert!(!b.net);
        // Type demandé : les dossiers sont exclus.
        let b = chercher(&racine, &recherche("budget", "xlsx", 8));
        assert_eq!(noms(&b), ["budget.xlsx", "Budget 2026.xlsx", "budget 2025.xlsx"]);
        // Nombre de résultats borné, total compté.
        let b = chercher(&racine, &recherche("budget", "", 2));
        assert_eq!((b.resultats.len(), b.correspondances), (2, 5));
        // Rien.
        let b = chercher(&racine, &recherche("girafe", "", 8));
        assert!(b.resultats.is_empty() && !b.net && b.vues > 5);
    }

    #[test]
    fn limites_annoncees() {
        let t = Temp::creer("limites");
        for i in 0..30 {
            t.poser(&format!("notes {i}.txt"), i);
        }
        let b = chercher(&[t.0.clone()], &Recherche { entrees_max: 10, ..recherche("notes", "", 8) });
        assert_eq!(b.limite, Some("nombre d'entrées"));
        assert_eq!(b.vues, 10);
        let b = chercher(&[t.0.clone()], &Recherche { duree_max: Duration::ZERO, ..recherche("notes", "", 8) });
        assert_eq!(b.limite, Some("temps"));
        assert!(b.resultats.is_empty());
        // Racine absente : ignorée.
        let b = chercher(&[t.0.join("absent")], &recherche("notes", "", 8));
        assert!(b.resultats.is_empty() && b.limite.is_none());
    }

    #[test]
    fn racines_sans_doublons() {
        let p = |s: &str| PathBuf::from(s);
        let r = sans_doublons(vec![p(r"C:\Profil\Documents"), p(r"C:\Profil\OneDrive"), p(r"c:\profil\onedrive\Bureau"), p(r"C:\Profil\Documents\"), p(r"C:\Profil\Documents2")]);
        assert_eq!(r, vec![p(r"C:\Profil\Documents"), p(r"C:\Profil\OneDrive"), p(r"C:\Profil\Documents2")]);
        assert!(dossier_synchronise("OneDrive - Exemple") && dossier_synchronise("Dropbox") && dossier_synchronise("Mon Drive"));
        assert!(!dossier_synchronise("Documents") && !dossier_synchronise("Drive"));
        assert!(dossier_saute(".git") && dossier_saute("Node_Modules") && dossier_saute("AppData") && dossier_saute("target"));
        assert!(!dossier_saute("Documents") && !dossier_saute("targets"));
    }

    #[test]
    fn affichage_des_resultats() {
        assert_eq!(taille_lisible(532), "532 o");
        assert_eq!(taille_lisible(12 * 1024), "12 Ko");
        assert_eq!(taille_lisible(1_468_006), "1,4 Mo");
        assert_eq!(taille_lisible(2_254_857_830), "2,1 Go");
        assert_eq!(dossier_abrege(r"C:\Profil\Documents\Compta", r"C:\Profil"), r"~\Documents\Compta");
        assert_eq!(dossier_abrege(r"c:\profil\Documents", r"C:\Profil\"), r"~\Documents");
        assert_eq!(dossier_abrege(r"D:\Autre", r"C:\Profil"), r"D:\Autre");
        assert_eq!(dossier_abrege(r"C:\Profil2\Notes", r"C:\Profil"), r"C:\Profil2\Notes");
        let long = format!(r"C:\Profil\{}\fin", "a".repeat(100));
        let court = dossier_abrege(&long, r"C:\Profil");
        assert_eq!(court.chars().count(), 59);
        assert!(court.starts_with(r"~\aaaa") && court.contains('…') && court.ends_with(r"\fin"));
        let t = Trouve { chemin: PathBuf::from(r"C:\Profil\Documents\Compta\budget.xlsx"), nom: "budget.xlsx".into(), dossier: false, score: 1.0, modifie: None, taille: 24_576 };
        let [resume, chemin] = lignes_resultat(1, &t, r"C:\Profil");
        assert_eq!(resume, r"1. budget.xlsx — ~\Documents\Compta — date inconnue — 24 Ko");
        assert_eq!(chemin, r"   chemin : C:\Profil\Documents\Compta\budget.xlsx");
    }

    #[test]
    fn terminal_et_sooavoice_ne_prouvent_rien() {
        let w = |exe: &str, class: &str| arrange::WinInfo { exe: exe.into(), class: class.into(), title: "ouvrir budget 2026".into(), ..Default::default() };
        // Le terminal (celui de la conversation de Claude reprend le sujet dans son titre).
        assert!(!peut_prouver(&w("WindowsTerminal.exe", "CASCADIA_HOSTING_WINDOW_CLASS"), "sooavoice.exe"));
        assert!(!peut_prouver(&w("autre.exe", "ConsoleWindowClass"), "sooavoice.exe"));
        // Sooavoice lui-même.
        assert!(!peut_prouver(&w("Sooavoice.exe", "Classe"), "sooavoice.exe"));
        // Un programme ordinaire compte.
        assert!(peut_prouver(&w("tableur.exe", "Classe"), "sooavoice.exe"));
    }

    #[test]
    fn ouverture_constatee() {
        let v = |h: isize, exe: &str, titre: &str| (h, exe.to_string(), titre.to_string());
        let avant = [v(1, "terminal.exe", "Console"), v(2, "tableur.exe", "Autre classeur - Tableur")];
        // Fenêtre nouvelle au nom du fichier.
        let apres = [v(1, "terminal.exe", "Console"), v(3, "tableur.exe", "Budget 2026.xlsx - Tableur")];
        assert_eq!(constat_ouverture(&avant, Some(1), &apres, Some(3), "budget 2026"), Some(Constat::Titre("tableur.exe".into())));
        // Fenêtre ancienne dont le titre vient de prendre le nom (le document s'y est chargé).
        let apres = [v(1, "terminal.exe", "Console"), v(2, "tableur.exe", "budget 2026 - Tableur")];
        assert_eq!(constat_ouverture(&avant, Some(1), &apres, Some(1), "Budget 2026"), Some(Constat::Titre("tableur.exe".into())));
        // Document déjà ouvert derrière : sa fenêtre est passée au premier plan.
        let ouvert = [v(1, "terminal.exe", "Console"), v(2, "tableur.exe", "budget 2026 - Tableur")];
        assert_eq!(constat_ouverture(&ouvert, Some(1), &ouvert, Some(2), "Budget 2026"), Some(Constat::Titre("tableur.exe".into())));
        // Restée derrière : pas une preuve.
        assert_eq!(constat_ouverture(&ouvert, Some(1), &ouvert, Some(1), "Budget 2026"), Some(Constat::DejaLa("tableur.exe".into())));
        // Fenêtre ancienne DÉJÀ au premier plan dont le titre portait déjà ces mots (onglet de
        // navigateur du même nom) : rien n'a changé, pas une preuve.
        let onglet = [v(1, "navigateur.exe", "Budget – Notes en ligne"), v(2, "tableur.exe", "Autre classeur - Tableur")];
        assert_eq!(constat_ouverture(&onglet, Some(1), &onglet, Some(1), "budget"), Some(Constat::DejaLa("navigateur.exe".into())));
        // … jusqu'à ce que le tableur montre le fichier.
        let puis = [v(2, "tableur.exe", "budget.xlsx - Tableur"), v(1, "navigateur.exe", "Budget – Notes en ligne")];
        assert_eq!(constat_ouverture(&onglet, Some(1), &puis, Some(2), "budget"), Some(Constat::Titre("tableur.exe".into())));
        // Fenêtre nouvelle sans le nom (notification, autre programme) : pas une preuve.
        let apres = [v(1, "terminal.exe", "Console"), v(4, "visionneuse.exe", "Visionneuse")];
        assert_eq!(constat_ouverture(&avant, Some(1), &apres, Some(4), "plage"), Some(Constat::Nouvelle("visionneuse.exe".into())));
        // Le titre l'emporte sur une autre fenêtre nouvelle.
        let apres = [v(5, "bulle.exe", "Notification"), v(6, "visionneuse.exe", "plage.jpg")];
        assert_eq!(constat_ouverture(&avant, Some(1), &apres, None, "plage"), Some(Constat::Titre("visionneuse.exe".into())));
        // Rien de nouveau.
        assert_eq!(constat_ouverture(&avant, Some(1), &[v(1, "terminal.exe", "Console")], Some(1), "plage"), None);
        // Mots entiers : « plan » n'est pas « planning ».
        assert_eq!(constat_ouverture(&[v(1, "tableur.exe", "Console")], Some(1), &[v(1, "tableur.exe", "planning.xlsx")], Some(1), "plan"), None);
    }

    #[test]
    fn candidat_net_avant_la_coupe_et_recherche_complete() {
        let t = Temp::creer("net");
        t.poser("A/budget.xlsx", 100);
        t.poser("B/budget.xlsx", 200);
        t.poser("C/notes.txt", 300);
        let racine = [t.0.clone()];
        // Deux fichiers à égalité : avec un seul résultat gardé, le premier ne domine pas pour autant.
        let b = chercher(&racine, &recherche("budget", "", 1));
        assert_eq!((b.resultats.len(), b.correspondances), (1, 2));
        assert!(!b.net);
        // Un seul fichier : net.
        let b = chercher(&racine, &recherche("notes", "", 1));
        assert!(b.net && b.limite.is_none());
        // Recherche incomplète : jamais net, même avec un seul résultat parfait.
        let b = chercher(&racine, &Recherche { entrees_max: 4, ..recherche("budget", "", 8) });
        assert_eq!(b.limite, Some("nombre d'entrées"));
        assert!(!b.resultats.is_empty() && !b.net, "{b:?}");
    }
}

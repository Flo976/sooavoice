//! `pilote-souris` : un vrai geste de souris (clic, double clic, clic droit, survol, défilement) sur
//! un élément nommé d'une fenêtre, pour Claude (contrat `docs/superpowers/specs/2026-12-21-pilote-souris-voix-design.md`).
//!
//! L'élément est trouvé par une lecture à plat en vue brute (la fenêtre et ses surgissantes : menus,
//! listes), puis l'outil lit l'élément RÉELLEMENT sous le point juste avant le geste et le juge par
//! le même verrou des gestes que `pilote-ui cliquer` : envoi, paiement, suppression définitive
//! demandent un oui à voix haute ; un élément sans nom dans une fenêtre ou un dialogue sensible
//! aussi, par une question que Sooavoice construit seul. Sans oui : code 3. Le geste part par
//! `SendInput` (`win::souris`), la fenêtre passe au premier plan, le curseur revient où il était
//! après le constat.
//!
//! Contrôles, dans l'ordre (rien n'est fait si l'un échoue) : fenêtre ; session (bureau normal,
//! souris locale, pas de Freefall en cours, une seule commande souris) ; cible par nom ; refus qui
//! ne dépendent que de la cible ; calme de l'utilisateur (1 s sans saisie, renoncement à 3 s) ;
//! premier plan ; point à cette fenêtre ; deux lectures concordantes de l'élément sous le point à
//! 400 ms ; mot de passe ; refus propres à la souris et verrou (voisinage lu en entier, sinon
//! rien) ; accord ; instantané d'avant et onglets du navigateur oubliés ; témoin Freefall relu ;
//! dernière lecture du point (premier plan, point, élément, rectangle), juste avant le geste ;
//! geste ; constat.
//!
//! `survol` suit les mêmes contrôles (sans accord : il ne valide rien) et laisse le curseur sur
//! l'élément. `defiler` (lot 4) : la zone désignée, la page du navigateur ou le centre de la
//! fenêtre défile d'abord par l'accessibilité (`ScrollPattern`, sans souris ni premier plan),
//! sinon par la molette au point (fenêtre mise devant si la molette suit le focus), jamais sur une
//! liste déroulante, un champ numérique ou un curseur de réglage (la molette changerait sa valeur).
//!
//! Sur une capture `pilote-ecran --reperes` (lots 5 et 6), la cible est un numéro (`--numero`,
//! l'élément relu au point gardé) ou un point de l'image (`--point`, pixels autour du point
//! comparés à la grille d'empreintes de la fiche, puis ce que Windows voit au point est jugé).
//!
//! Chaque sortie porte, juste après la cible, la ligne `geste : fait` ou `geste : non fait (…)`.
//! Rien n'est écrit au journal ; l'outil ne parle qu'à l'application (accord vocal).

pub mod capture;
pub mod cherche;
pub mod defile;
mod lecture;
pub mod surete;

use std::time::{Duration, Instant};

use super::super::arrange::{self, WinInfo};
use super::ui::{self, FenetreVue, Instantane, Role, uia};
use super::{CODE_AMBIGU, CODE_ECHEC, CODE_FAIT, CODE_REFUSE, GesteSouris, SourisArgs, tronque};
use crate::voicecmd::normalize;
use cherche::{Lu, Maillon, Trouve, Voisin};
use defile::Vu;
use windows::Win32::UI::Accessibility::IUIAutomationElement;
use lecture::Plat;
use surete::{Calme, Verdict};

/// Écart entre les deux lectures de l'élément sous le point (elles servent aussi de témoins).
const ATTENTE_TEMOIN: Duration = Duration::from_millis(400);
/// Premier regard après le geste, puis second regard (à 1 s) si rien n'est vu.
const PREMIER_REGARD: Duration = Duration::from_millis(400);
const SECOND_REGARD: Duration = Duration::from_millis(600);
/// Attente après la mise au premier plan, avant de lire le point.
const ATTENTE_PREMIER_PLAN: Duration = Duration::from_millis(150);
/// Réveil de l'accessibilité d'un navigateur (première lecture d'une page).
const REVEIL_NAVIGATEUR: Duration = Duration::from_secs(2);
/// Attente du relâchement de Ctrl, Alt, Maj, Win.
const ATTENTE_MODIFICATEURS: Duration = Duration::from_millis(1500);
/// Rectangle de la cible relu après un oui : à 8 px près.
const TOLERANCE_PX: i32 = 8;
/// Entrées d'un menu apparu listées au plus.
const ENTREES_MAX: usize = 30;
/// Candidats listés au plus.
const CANDIDATS_MAX: usize = 30;
/// Attente après l'affichage d'une fenêtre réduite (animation de Windows), avant de la relire.
const ATTENTE_RESTAURATION: Duration = Duration::from_millis(350);
/// Fenêtre réduite qui n'a pas pu être affichée.
const LIGNE_REDUITE_NON_AFFICHEE: &str = "échec : la fenêtre est réduite et n'a pas pu être affichée ; rien n'a été fait. Demande à l'utilisateur de l'afficher, puis relance.";

/// Ce que fait la souris d'une fenêtre réduite.
#[derive(Debug, PartialEq, Eq)]
enum Reduite {
    /// Pas réduite : rien à faire.
    Non,
    /// Vrai geste : la fenêtre est affichée (sans l'activer) avant la lecture ; le geste l'aurait
    /// de toute façon mise au premier plan, et tous les contrôles suivent sur la fenêtre affichée.
    Afficher,
    /// Rien n'est fait : la ligne dit pourquoi et ce qui marchera.
    Refus(String),
}

/// Fenêtre réduite (pur, testé). L'essai à blanc ne change rien à l'écran (ni premier plan, ni
/// fenêtre affichée) : il le dit, et dit que le vrai geste l'affichera. Une capture faite avant la
/// réduction ne vaut plus (fenêtre déplacée) : une nouvelle capture, une fois la fenêtre affichée.
/// Le survol et le défilement ne prennent pas le premier plan par eux-mêmes : ils n'affichent pas
/// non plus une fenêtre réduite. Une fenêtre sensible (messagerie, banque : `surete::fenetre_sensible`)
/// n'est jamais affichée avant l'accord, donc jamais par le pilote : l'utilisateur l'affiche.
/// Jamais le conseil de faire défiler, qui ne la montrerait pas.
fn que_faire_si_reduite(reduite: bool, sans_action: bool, par_capture: bool, geste: GesteSouris, sensible: bool) -> Reduite {
    if !reduite {
        return Reduite::Non;
    }
    if par_capture {
        return Reduite::Refus(
            "échec : la fenêtre a été réduite depuis la capture ; rien n'a été fait. Désigne l'élément par son nom (le geste affiche la fenêtre), ou refais la capture une fois la fenêtre affichée.".to_string(),
        );
    }
    if sans_action {
        return Reduite::Refus(
            "fenêtre réduite : ses éléments ne sont pas à l'écran, et l'essai à blanc ne l'affiche pas ; rien n'a été fait. Le vrai geste (sans --sans-action) l'affiche d'abord, sans l'activer, puis la relit et fait tous ses contrôles.".to_string(),
        );
    }
    if matches!(geste, GesteSouris::Survol | GesteSouris::Defiler) {
        return Reduite::Refus(
            "fenêtre réduite : ce geste ne prend pas le premier plan, et ne l'affiche donc pas ; rien n'a été fait. Un clic par son nom l'affiche d'abord ; ou demande à l'utilisateur de l'afficher, puis relance.".to_string(),
        );
    }
    if sensible {
        return Reduite::Refus(
            "fenêtre réduite d'une application sensible (messagerie, banque…) : elle n'est pas affichée avant l'accord de l'utilisateur ; rien n'a été fait. Demande-lui de l'afficher, puis relance.".to_string(),
        );
    }
    Reduite::Afficher
}

/// Après la remise en réduction, le premier plan est rendu à la fenêtre d'avant (pur, testé)
/// seulement s'il est resté à la fenêtre réduite, ou à aucune : ce que Sooavoice a changé est
/// défait, mais une fenêtre que l'utilisateur a prise entre-temps n'est pas reprise.
fn rendre_le_premier_plan(devant: Option<isize>, maintenant: Option<isize>, fenetre: isize) -> bool {
    devant.is_some_and(|d| d != fenetre) && (maintenant == Some(fenetre) || maintenant.is_none())
}

/// Ligne dite quand une fenêtre réduite, affichée pour la lecture (`lue`) ou qui n'a pas pu
/// l'être, est réduite de nouveau faute de geste (pur, testé). « Rendue comme avant » seulement si
/// elle a été affichée et lue, qu'elle est relue réduite, que le premier plan relu (`apres`) est
/// celui d'avant son affichage (`devant`) et, si elle était agrandie (`agrandie_avant`), que son
/// placement relu après la remise dit qu'elle se rouvrira agrandie ; sinon ce qui est.
fn ligne_de_remise(lue: bool, agrandie_avant: bool, r: arrange::win::Reduction, devant: Option<isize>, apres: Option<isize>, fenetre: isize) -> String {
    if !r.reduite {
        let quoi = if lue { "affichée le temps de la lecture" } else { "qui n'a pas pu être affichée pour la lecture" };
        return format!("attention : la fenêtre {quoi} n'a pas pu être réduite de nouveau ; elle reste affichée (sans geste)");
    }
    // Jamais « affichée le temps de la lecture » si elle n'a pas pu l'être.
    let etat = if lue { "fenêtre réduite de nouveau (sans geste)" } else { "fenêtre toujours réduite : elle n'a pas pu être affichée pour la lecture (sans geste)" };
    // Taille au retour : dite d'après le placement relu après la remise, jamais promise.
    let taille = match (agrandie_avant, r.rouvrira_agrandie) {
        (false, _) => "",
        (true, Some(true)) => " ; elle se rouvrira agrandie (placement relu)",
        (true, Some(false)) => " ; attention : elle était agrandie, elle se rouvrira en taille normale (placement relu)",
        (true, None) => " ; attention : elle était agrandie, son placement n'a pas pu être relu : elle peut se rouvrir en taille normale",
    };
    let taille_comme_avant = !agrandie_avant || r.rouvrira_agrandie == Some(true);
    if apres == Some(fenetre) {
        return format!("attention : {etat}, mais elle a encore le premier plan : le clavier peut aller à cette fenêtre réduite ; la fenêtre d'avant n'a pas pu être remise au premier plan{taille}");
    }
    // Premier plan d'avant illisible : rien à rendre, et rien ne prouve qu'il est « comme avant ».
    if devant.is_none() {
        return format!("{etat} ; le premier plan d'avant son affichage n'avait pas pu être lu : il n'a pas été rendu{taille}");
    }
    if apres == devant {
        if lue && taille_comme_avant {
            return format!("fenêtre réduite de nouveau : affichée le temps de la lecture, sans geste, elle est rendue comme avant (premier plan rendu à la fenêtre d'avant){taille}");
        }
        return format!("{etat} ; le premier plan relu est celui d'avant{taille}");
    }
    format!("{etat} ; attention : le premier plan n'est plus celui d'avant son affichage (autre fenêtre, ou aucune){taille}")
}

/// Ligne dite quand la fenêtre réduite est affichée pour la lecture (pur, testé). Le premier plan
/// est dit d'après sa relecture après l'affichage (`apres`) comparée à celle d'avant (`devant`) :
/// « sans changer le premier plan » seulement si les deux ont été lues et sont égales.
fn ligne_d_affichage(a: arrange::win::Affichage, devant: Option<isize>, apres: Option<isize>, fenetre: isize) -> String {
    let plan = match (devant, apres) {
        (Some(d), Some(p)) if d == p => "sans changer le premier plan (relu)",
        (None, _) => "le premier plan d'avant n'avait pas pu être lu : rien ne dit qu'il est inchangé",
        (_, Some(p)) if p == fenetre => "attention : elle a pris le premier plan en s'affichant (relu) : le clavier peut aller à elle",
        (Some(_), None) => "le premier plan n'a pas pu être relu après l'affichage : rien ne dit qu'il est inchangé",
        _ => "attention : le premier plan n'est plus celui d'avant l'affichage (relu : une autre fenêtre)",
    };
    if a.agrandie_avant && !a.agrandie {
        format!("fenêtre réduite : affichée avant la lecture, {plan}, mais en taille normale alors qu'elle était agrandie (Windows ne l'agrandit pas sans l'activer) ; réduite de nouveau si le geste n'a pas lieu (sa taille au retour sera relue alors), sinon elle reste en taille normale")
    } else {
        format!("fenêtre réduite : affichée à sa place d'avant, avant la lecture, {plan} (réduite de nouveau si le geste n'a pas lieu)")
    }
}

/// Affiche la fenêtre réduite sans l'activer, puis la relit (position, taille). `None` : toujours
/// réduite, ou disparue.
fn afficher_la_fenetre_reduite(w: &WinInfo) -> (arrange::win::Affichage, Option<WinInfo>) {
    let a = arrange::win::restaurer_sans_activer(w.hwnd);
    if !a.affichee {
        return (a, None);
    }
    std::thread::sleep(ATTENTE_RESTAURATION);
    (a, arrange::win::list().into_iter().find(|o| o.hwnd == w.hwnd && o.pid == w.pid && !o.minimized))
}

/// Conseil quand plusieurs éléments portent le nom demandé (pur, testé) : préciser, ou désigner
/// le bon sur une capture numérotée de la même fenêtre (contrat : « précise par `--role`, ou
/// `pilote-ecran --reperes` puis `--numero k` »).
/// `reduite` : la fenêtre, affichée le temps de la lecture, va être réduite de nouveau ; une capture
/// numérotée et un geste par `--capture` la refusent tant qu'elle est réduite : le conseil le dit.
fn conseil_ambigu(geste: GesteSouris, fenetre: &str, reduite: bool) -> String {
    let (nom, crans) = match geste {
        GesteSouris::Clic => ("clic", ""),
        GesteSouris::Double => ("double", ""),
        GesteSouris::Droit => ("droit", ""),
        GesteSouris::Survol => ("survol", ""),
        GesteSouris::Defiler => ("defiler", " --crans <n>"),
    };
    let f = argument_dit(fenetre);
    if reduite {
        return format!(
            "Préciser le nom ou --role. La fenêtre est réduite de nouveau : pilote-ecran --reperes et un geste par --capture la refusent tant qu'elle est réduite ; pour désigner le bon sur une capture numérotée, demande d'abord à l'utilisateur de l'afficher, puis pilote-ecran --reperes --fenetre {f}, puis pilote-souris {nom} {f} --capture <image> --numero <k>{crans}."
        );
    }
    format!(
        "Préciser le nom ou --role, ou désigner le bon sur une capture numérotée : pilote-ecran --reperes --fenetre {f}, puis pilote-souris {nom} {f} --capture <image> --numero <k>{crans} (l'image de la ligne « image : », le numéro [k] du bon élément)."
    )
}

/// Conseil « hors de la vue » (pur, testé) : faire défiler la fenêtre, puis relancer.
fn conseil_hors_vue(fenetre: &str) -> String {
    format!("Fais défiler la fenêtre : pilote-souris defiler {} --crans 3 (négatif : vers le haut), puis relance.", argument_dit(fenetre))
}

/// Cible désignée sur une capture `--reperes` : un numéro, ou un point de l'image.
enum Visee {
    Numero(capture::Numero),
    /// Point en pixels de l'image, et le même à l'écran.
    Point { image: (i64, i64), ecran: (i32, i32) },
}

/// Fiche de la capture et ce qui y est visé.
struct Vise {
    fiche: capture::Fiche,
    visee: Visee,
}

impl Vise {
    /// Point visé à l'écran.
    fn point(&self) -> (i32, i32) {
        match &self.visee {
            Visee::Numero(n) => n.point,
            Visee::Point { ecran, .. } => *ecran,
        }
    }

    fn par_point(&self) -> bool {
        matches!(self.visee, Visee::Point { .. })
    }

    fn ligne_cible(&self) -> String {
        match &self.visee {
            Visee::Numero(n) => capture::ligne_cible(&self.fiche, n),
            Visee::Point { image, ecran } => capture::ligne_cible_point(&self.fiche, *image, *ecran),
        }
    }
}

/// Argument tel que Claude le retaperait (entre guillemets s'il contient un espace).
pub(super) fn argument_dit(s: &str) -> String {
    let t = tronque(s, 60);
    if t.contains(' ') || t.is_empty() { format!("\"{t}\"") } else { t }
}

/// Ce que la commande imprime, dans l'ordre : fenêtre, cible, ligne « geste : », détails, durées.
#[derive(Default)]
struct Sortie {
    fenetre: Option<String>,
    cible: String,
    /// `None` : geste fait ; `Some(raison)` : non fait.
    non_fait: Option<String>,
    /// Windows n'a pris le geste qu'en partie, après un appui de bouton (« fait (en partie) »).
    en_partie: bool,
    lignes: Vec<String>,
    durees: Durees,
    /// Fenêtre réduite affichée pour la lecture, pas encore engagée dans un geste : réduite de
    /// nouveau à la sortie (`executer`) si le geste n'a pas lieu (refus, ambiguïté, échec).
    reduite_affichee: Option<Remise>,
}

/// Ce qu'il faut pour rendre une fenêtre réduite affichée le temps de la lecture comme avant.
#[derive(Debug, Clone, Copy)]
struct Remise {
    hwnd: isize,
    /// Elle était agrandie avant sa réduction (son placement le dit).
    agrandie_avant: bool,
    /// Elle a été affichée et relue pour la lecture (faux : elle n'a pas pu être affichée, ou n'a
    /// pas été retrouvée ensuite ; la remise en réduction est tentée quand même).
    lue: bool,
    /// Fenêtre au premier plan juste avant son affichage : rendue au premier plan après la remise
    /// en réduction si le déroulé l'a activée (`derouler`, contrôle 5).
    devant: Option<isize>,
}

#[derive(Default)]
struct Durees {
    lecture: Duration,
    premier_plan: Duration,
    geste: Duration,
    constat: Duration,
}

impl Sortie {
    fn dire(&mut self, l: impl Into<String>) {
        self.lignes.push(l.into());
    }

    /// Rien n'a été fait : la raison courte (ligne « geste : ») et les lignes du motif.
    fn non_fait(&mut self, raison: &str, lignes: impl IntoIterator<Item = String>) {
        self.non_fait = Some(raison.to_string());
        self.lignes.extend(lignes);
    }

    fn imprimer(&self, debut: Instant) {
        if let Some(f) = &self.fenetre {
            dire!("{f}");
        }
        dire!("{}", self.cible);
        dire!("{}", ligne_geste(self.non_fait.as_deref(), self.en_partie));
        for l in &self.lignes {
            dire!("{l}");
        }
        dire!("{}", ligne_durees(&self.durees, debut.elapsed()));
    }
}

/// Dernière ligne de chaque sortie (pure, testée) : les durées en millisecondes, jamais de nom.
/// Lue telle quelle par `scripts/mesure-souris.ps1` (méthode de `docs/MESURES.md`) : son format
/// ne change pas sans eux.
fn ligne_durees(d: &Durees, total: Duration) -> String {
    let ms = |d: Duration| d.as_millis();
    format!("durées : lecture {} ms, premier plan {} ms, geste {} ms, constat {} ms, total {} ms", ms(d.lecture), ms(d.premier_plan), ms(d.geste), ms(d.constat), ms(total))
}

/// Ligne fixe de chaque sortie (pure, testée) : « non fait » se corrige et se relance sans risque ;
/// « fait » avec « effet non constaté », et « fait (en partie) », se relisent avant de recommencer.
fn ligne_geste(non_fait: Option<&str>, en_partie: bool) -> String {
    match non_fait {
        None if en_partie => "geste : fait (en partie)".to_string(),
        None => "geste : fait".to_string(),
        Some(r) => format!("geste : non fait ({r})"),
    }
}

/// Geste de `win::souris` d'un geste de la commande (`crans` : pour `defiler` seulement).
fn geste_windows(g: GesteSouris, crans: i32) -> crate::win::souris::Geste {
    match g {
        GesteSouris::Clic => crate::win::souris::Geste::Clic,
        GesteSouris::Double => crate::win::souris::Geste::Double,
        GesteSouris::Droit => crate::win::souris::Geste::Droit,
        GesteSouris::Survol => crate::win::souris::Geste::Survol,
        GesteSouris::Defiler => crate::win::souris::Geste::Molette(crans),
    }
}

/// Arguments cohérents (pur, testé ; sinon code 2) : un nom pour tout geste sauf `defiler`, dont la
/// zone est facultative ; `--crans` pour `defiler` seulement, de −15 à 15, sans zéro.
fn valider(a: &SourisArgs) -> Result<(), String> {
    let nom_vide = a.nom.as_deref().is_some_and(|n| normalize(n).is_empty());
    let visees = usize::from(a.numero.is_some()) + usize::from(a.point.is_some());
    if a.capture.is_some() && visees != 1 {
        return Err("--capture <image> va avec --numero <k> ou --point <x>,<y> (un seul des deux)".into());
    }
    if a.capture.is_none() && visees > 0 {
        return Err("--numero et --point se lisent sur une capture : ajoute --capture <image> (ligne « image : » de pilote-ecran --reperes)".into());
    }
    if a.numero == Some(0) {
        return Err("--numero commence à 1 (numéros [k] dessinés sur la capture)".into());
    }
    if let Some(p) = &a.point {
        capture::lire_point(p)?;
    }
    let par_numero = a.capture.is_some();
    if a.geste == GesteSouris::Defiler {
        let Some(n) = a.crans else {
            return Err("defiler exige --crans <n> : de -15 à 15, sans zéro ; négatif : vers le haut".into());
        };
        crate::win::souris::donnee_molette(n)?;
        if nom_vide {
            return Err("nom de zone vide : donne le nom de la zone, ou aucun nom pour la page ou le centre de la fenêtre".into());
        }
        if a.role.is_some() && a.nom.is_none() {
            return Err("--role précise un nom : donne aussi le nom de la zone".into());
        }
        return Ok(());
    }
    if a.crans.is_some() {
        return Err("--crans ne sert qu'à defiler".into());
    }
    if !par_numero && (a.nom.is_none() || nom_vide) {
        return Err("un nom d'élément est exigé, ou --capture <image> --numero <k> (ou --point <x>,<y>) (Sooavoice ne vise pas un élément sans savoir ce qu'il est)".into());
    }
    Ok(())
}

/// Première ligne « cible : » avant toute lecture (pure).
fn cible_demandee(a: &SourisArgs) -> String {
    if let Some(c) = &a.capture {
        let image = tronque(&c.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), 80);
        if let Some(k) = a.numero {
            return format!("cible : numéro de capture [{k}] de {image}");
        }
        if let Some(p) = &a.point {
            return format!("cible : point {} de {image}", tronque(p, 30));
        }
    }
    match &a.nom {
        Some(n) => format!("cible : « {} » (par son nom)", tronque(n, 60)),
        None => "cible : la zone visible de la fenêtre".to_string(),
    }
}

/// `sooavoice pilote-souris <geste> <fenêtre> ["<nom>"] [--crans <n>]`.
pub fn executer(a: &SourisArgs) -> i32 {
    let debut = Instant::now();
    let mut s = Sortie { cible: cible_demandee(a), ..Default::default() };
    let code = derouler(a, &mut s);
    if let Some(r) = s.reduite_affichee.take() {
        let reduction = arrange::win::reduire_sans_activer(r.hwnd, r.agrandie_avant);
        // SW_SHOWMINNOACTIVE ne passe pas l'activation à une autre fenêtre (sémantique à vérifier en
        // réel) : si la fenêtre réduite a gardé le premier plan, il est rendu à celle d'avant, par
        // le moyen habituel (`arrange::win::activate`) ; puis le premier plan est relu.
        if rendre_le_premier_plan(r.devant, arrange::win::foreground_hwnd(), r.hwnd) {
            if let Some(d) = r.devant {
                let _ = arrange::win::activate(d);
            }
        }
        s.dire(ligne_de_remise(r.lue, r.agrandie_avant, reduction, r.devant, arrange::win::foreground_hwnd(), r.hwnd));
    }
    if code != CODE_FAIT && s.non_fait.is_none() && s.lignes.is_empty() {
        s.non_fait = Some("échec".into());
    }
    s.imprimer(debut);
    code
}

// ------------------------------------------------------------------ Windows

/// Un processus de ce PID existe encore.
fn processus_vivant(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 {
        return false;
    }
    // SAFETY : handle fermé avant de sortir.
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            // Inaccessible (autre session, droits) : dans le doute, vivant.
            return windows::Win32::Foundation::GetLastError() == windows::Win32::Foundation::ERROR_ACCESS_DENIED;
        };
        let mut code = 0u32;
        let vivant = GetExitCodeProcess(h, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let _ = CloseHandle(h);
        vivant
    }
}

/// Dossier connu de l'utilisateur, par Windows (`SHGetKnownFolderPath`), jamais par une variable
/// d'environnement. `None` : introuvable.
fn dossier_connu(id: &windows::core::GUID) -> Option<std::path::PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{KNOWN_FOLDER_FLAG, SHGetKnownFolderPath};
    // SAFETY : la chaîne renvoyée est copiée puis libérée par CoTaskMemFree.
    unsafe {
        let p = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s.ok().filter(|s| !s.is_empty()).map(std::path::PathBuf::from)
    }
}

/// Dossier dit par la variable `var` de CETTE commande (repli sur `%USERPROFILE%\<repli>`), comme
/// `config` le calcule, sans rien créer.
fn dossier_de_la_variable(var: &str, repli: &[&str]) -> Option<std::path::PathBuf> {
    if let Some(v) = std::env::var_os(var).filter(|v| !v.is_empty()) {
        return Some(v.into());
    }
    let mut p = std::path::PathBuf::from(std::env::var_os("USERPROFILE").filter(|v| !v.is_empty())?);
    p.extend(repli);
    Some(p)
}

/// Dossiers de base où lire les réglages et le témoin (pur, testé). L'application calcule les
/// siens par `%APPDATA%` et `%LOCALAPPDATA%` (`config::data_dir`, `config::local_data_dir`) ; lancée
/// par Windows, ces variables valent ses dossiers connus. La commande, elle, est lancée par la
/// conversation, qui peut changer ses variables (`LOCALAPPDATA=C:\vide sooavoice pilote-souris …`) :
/// un dossier choisi ainsi ne doit jamais faire oublier le témoin Freefall ni les fenêtres
/// sensibles. D'où : le dossier connu de Windows d'abord (celui de l'application), puis celui de
/// la variable s'il diffère (l'application aurait été lancée avec la même), les deux lus. Vide :
/// aucun dossier sûr.
fn dossiers_a_lire(connu: Option<std::path::PathBuf>, variable: Option<std::path::PathBuf>) -> Vec<std::path::PathBuf> {
    let cle = |p: &std::path::Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let mut v: Vec<std::path::PathBuf> = connu.into_iter().collect();
    if let Some(d) = variable
        && !v.iter().any(|c| cle(c) == cle(&d))
    {
        v.push(d);
    }
    v
}

/// Freefall en cours d'après les témoins de ces dossiers de travail (`…\Sooavoice\pilote`) : un
/// seul vivant suffit ; aucun dossier sûr : dans le doute, en cours (aucun geste).
fn freefall_dans(dossiers: &[std::path::PathBuf], vivant: impl Fn(u32) -> bool) -> bool {
    dossiers.is_empty() || dossiers.iter().any(|d| crate::pilot::freefall::freefall_en_cours(d, &vivant))
}

/// Témoin Freefall de l'application présent et vivant, dans son dossier de travail
/// (`%LOCALAPPDATA%\Sooavoice\pilote`, `dossiers_a_lire`) ; dossier introuvable : dans le doute, en
/// cours (aucun geste).
fn freefall_en_cours() -> bool {
    use windows::Win32::UI::Shell::FOLDERID_LocalAppData;
    let bases = dossiers_a_lire(dossier_connu(&FOLDERID_LocalAppData), dossier_de_la_variable("LOCALAPPDATA", &["AppData", "Local"]));
    let travail: Vec<std::path::PathBuf> = bases.iter().map(|b| b.join(crate::config::APP_DIR_NAME).join("pilote")).collect();
    freefall_dans(&travail, processus_vivant)
}

/// Temps depuis la dernière saisie (clavier ou souris) de la session.
fn depuis_derniere_saisie() -> Duration {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut li = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY : structure locale de taille déclarée.
    if !unsafe { GetLastInputInfo(&mut li) }.as_bool() {
        // Illisible : on ne sait pas, on attend comme si l'utilisateur venait d'agir.
        return Duration::ZERO;
    }
    // SAFETY : lecture sans effet de bord.
    Duration::from_millis(u64::from(unsafe { GetTickCount() }.wrapping_sub(li.dwTime)))
}

/// Un bouton de souris (gauche, droit, milieu) ou Ctrl, Alt, Maj, Win enfoncé.
fn mains_occupees() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    // SAFETY : lecture d'état de touche, sans pointeur.
    [1, 2, 4].iter().any(|b| unsafe { GetAsyncKeyState(*b) } as u16 & 0x8000 != 0) || crate::win::foreground::modifiers_down()
}

/// Contrôle 3 : attend que l'utilisateur ne touche plus à rien depuis 1 s, 3 s au plus.
fn attendre_le_calme() -> Result<(), &'static str> {
    let _ = crate::win::foreground::wait_modifiers_released(ATTENTE_MODIFICATEURS);
    let debut = Instant::now();
    loop {
        match surete::calme(depuis_derniere_saisie(), debut.elapsed(), mains_occupees()) {
            Calme::Pret => return Ok(()),
            Calme::Renoncer => return Err(surete::RAISON_CALME),
            Calme::Attendre(d) => std::thread::sleep(d),
        }
    }
}

/// Fenêtre racine sous le point de l'écran.
pub(super) fn racine_au_point(x: i32, y: i32) -> Option<isize> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, WindowFromPoint};
    // SAFETY : lectures sans effet de bord.
    unsafe {
        let h = WindowFromPoint(POINT { x, y });
        if h.is_invalid() {
            return None;
        }
        let r = GetAncestor(h, GA_ROOT);
        (!r.is_invalid()).then_some(r.0 as isize)
    }
}

/// Le point est sur un écran.
pub(super) fn dans_un_ecran((x, y): (i32, i32)) -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};
    // SAFETY : lecture sans effet de bord.
    !unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) }.is_invalid()
}

/// Le presse-papiers contient un texte de plusieurs lignes ; illisible : tenu pour tel.
fn presse_papiers_multiligne() -> bool {
    match crate::win::clipboard::get_text() {
        Ok(Some(t)) => t.contains('\n') || t.contains('\r'),
        Ok(None) => false,
        Err(_) => true,
    }
}

/// Surgissantes visibles de la fenêtre `w` (menus, listes), de la plus haute à la plus basse.
pub(super) fn surgissantes(w: &WinInfo, wins: &[WinInfo]) -> Vec<WinInfo> {
    wins.iter().filter(|o| !o.cloaked && surete::surgissante((w.hwnd, w.pid, w.rect), (o.hwnd, o.pid, &o.title, o.rect, o.visible))).cloned().collect()
}

/// Réglages du verrou qui disent une fenêtre sensible (`toujours_demander_apps`,
/// `titres_messagerie`) : ceux de la configuration de l'utilisateur (`%APPDATA%\Sooavoice\config.toml`,
/// dossier connu de Windows), réunis à ceux du dossier de la variable s'il diffère
/// (`dossiers_a_lire`) : une configuration choisie par la commande ne peut qu'en ajouter.
/// Configuration absente : les valeurs par défaut.
fn reglages_sensibles() -> (Vec<String>, Vec<String>) {
    use windows::Win32::UI::Shell::FOLDERID_RoamingAppData;
    let bases = dossiers_a_lire(dossier_connu(&FOLDERID_RoamingAppData), dossier_de_la_variable("APPDATA", &["AppData", "Roaming"]));
    let lus: Vec<crate::types::PilotSettings> = bases
        .iter()
        .map(|b| crate::config::Config::load_or_default(&b.join(crate::config::APP_DIR_NAME).join(crate::config::CONFIG_FILE_NAME)).0.pilot)
        .collect();
    unir_reglages(&lus)
}

/// Réunion des fenêtres sensibles de plusieurs configurations (pur, testé), sans doublon (casse
/// ignorée) ; aucune : les valeurs par défaut.
fn unir_reglages(lus: &[crate::types::PilotSettings]) -> (Vec<String>, Vec<String>) {
    let defaut = [crate::types::PilotSettings::default()];
    let lus = if lus.is_empty() { &defaut[..] } else { lus };
    let unir = |liste: &dyn Fn(&crate::types::PilotSettings) -> &Vec<String>| {
        let mut v: Vec<String> = Vec::new();
        for s in lus.iter().flat_map(|p| liste(p).iter()) {
            if !v.iter().any(|x| x.to_lowercase() == s.to_lowercase()) {
                v.push(s.clone());
            }
        }
        v
    };
    (unir(&|p| &p.toujours_demander_apps), unir(&|p| &p.titres_messagerie))
}

// ------------------------------------------------------------------ fenêtre

/// Fenêtre désignée (contrôle 1), comme `pilote-ui` pour agir : plusieurs à égalité, code 2.
fn fenetre(sel: &str, s: &mut Sortie) -> Result<WinInfo, i32> {
    if !crate::win::foreground::input_desktop_is_default() {
        s.non_fait("session verrouillée", ["échec : session verrouillée ou bureau sécurisé ; rien n'a été fait".to_string()]);
        return Err(CODE_ECHEC);
    }
    let (w, ligne, rivales) = match super::fenetre_designee(sel) {
        Ok(x) => x,
        Err(e) if e.starts_with("la fenêtre désignée est une fenêtre de Sooavoice") => {
            s.non_fait("refusé", [surete::sortie_refus("Sooavoice ne pilote pas ses propres fenêtres")]);
            return Err(CODE_REFUSE);
        }
        Err(e) => {
            s.non_fait("fenêtre introuvable", e.lines().enumerate().map(|(i, l)| if i == 0 { format!("introuvable : {l}") } else { l.to_string() }));
            return Err(CODE_AMBIGU);
        }
    };
    s.fenetre = Some(ligne);
    if rivales.len() > 1 {
        let mut l = vec![format!("ambigu : {} fenêtres correspondent à « {} » :", rivales.len(), tronque(sel, 60))];
        l.extend(rivales.iter().map(|r| format!("  {r}")));
        l.push("Préciser par des mots du titre, ou désigner « active » la fenêtre au premier plan.".into());
        s.non_fait("fenêtre ambiguë", l);
        return Err(CODE_AMBIGU);
    }
    controler_fenetre(&w, s)?;
    Ok(w)
}

/// Fenêtre d'une capture numérotée (contrôle 1) : celle de la fiche (même `hwnd`, même `pid`) ; la
/// fenêtre dite doit seulement lui correspondre (code 2 sinon). Deux fenêtres Chrome ne gênent donc pas.
fn fenetre_de_la_capture(sel: &str, f: &capture::Fiche, s: &mut Sortie) -> Result<WinInfo, i32> {
    if !crate::win::foreground::input_desktop_is_default() {
        s.non_fait("session verrouillée", ["échec : session verrouillée ou bureau sécurisé ; rien n'a été fait".to_string()]);
        return Err(CODE_ECHEC);
    }
    let Some(w) = arrange::win::list().into_iter().find(|o| o.hwnd as i64 == f.hwnd && o.pid == f.pid) else {
        s.non_fait("fenêtre disparue", [format!("échec : la fenêtre de la capture n'existe plus : {} ; rien n'a été fait", capture::refais(sel))]);
        return Err(CODE_ECHEC);
    };
    s.fenetre = Some(format!("fenêtre : {}", super::libelle(&w)));
    if !designe_la_capture(sel, &w, arrange::win::foreground_hwnd()) {
        s.non_fait("pas la fenêtre de la capture", [format!(
            "échec : pas la fenêtre de la capture : « {} » ne désigne pas {} ; rien n'a été fait. Désigne-la par son programme ou des mots de son titre.",
            tronque(sel, 60),
            super::libelle(&w)
        )]);
        return Err(CODE_AMBIGU);
    }
    controler_fenetre(&w, s)?;
    Ok(w)
}

/// La fenêtre dite désigne celle de la capture (pur, testé) : `choisir_fenetre` appliqué à elle seule ;
/// « active » ne lui correspond que si elle est au premier plan.
fn designe_la_capture(sel: &str, w: &WinInfo, premier_plan: Option<isize>) -> bool {
    super::choisir_fenetre(sel, std::slice::from_ref(w), premier_plan, std::process::id()).is_ok()
}

/// Fenêtre de Sooavoice (code 3), administrateur ou bloquée (code 1).
fn controler_fenetre(w: &WinInfo, s: &mut Sortie) -> Result<(), i32> {
    if super::fenetre_de_sooavoice(w, &super::exe_propre()) {
        s.non_fait("refusé", [surete::sortie_refus("Sooavoice ne pilote pas ses propres fenêtres")]);
        return Err(CODE_REFUSE);
    }
    if w.elevated == Some(true) && !crate::win::foreground::current_process_elevated() {
        s.non_fait("fenêtre administrateur", ["échec : fenêtre administrateur : Windows jetterait le clic sans le dire ; rien n'a été fait".to_string()]);
        return Err(CODE_ECHEC);
    }
    if w.hung {
        s.non_fait("fenêtre bloquée", ["échec : la fenêtre ne répond plus ; rien n'a été fait".to_string()]);
        return Err(CODE_ECHEC);
    }
    Ok(())
}

// ------------------------------------------------------------------ cible

/// Lecture à plat de la fenêtre et de ses surgissantes ; un navigateur endormi (page encore vide)
/// est relu pendant 2 s au plus.
fn lire(s: &uia::Session, w: &WinInfo, hwnds: &[isize], mot: Option<&[String]>, demande: &str) -> Result<Plat, String> {
    let fin = Instant::now() + REVEIL_NAVIGATEUR;
    loop {
        let mut p = s.lire_a_plat(hwnds, mot)?;
        let a_la_demande = |p: &Plat| p.lus.iter().any(|l| cherche::correspondance(&l.noeud.nom, demande).is_some());
        // Le pré-filtre est replié des deux côtés (`cherche::mot_du_prefiltre`) ; s'il a lu d'autres
        // éléments mais aucun qui corresponde, lecture sans condition de nom, par sûreté.
        if mot.is_some() && !a_la_demande(&p) {
            p = s.lire_a_plat(hwnds, None)?;
        }
        let trouve = a_la_demande(&p);
        if trouve || !w.is_browser() || Instant::now() >= fin {
            return Ok(p);
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// Ligne d'un candidat (pure, testée) : rôle, nom, porteur nommé (plus proche parent actionnable
/// nommé, lu par `Session::porteur_nomme`), centre à l'écran.
fn ligne_candidat(l: &Lu, porteur: Option<&str>) -> String {
    let (x, y) = l.centre();
    let dans = porteur.map(|p| format!(" dans {p}")).unwrap_or_default();
    format!("  {}{dans} écran ({x}, {y})", l.noeud.ligne(false))
}

/// Fenêtre surgissante vue au constat (pur, testé) : son libellé, et vrai si elle ne compte jamais
/// comme preuve (champ `FenetreVue::infobulle`). Une infobulle par sa classe ou par le type lu de
/// sa racine ; un type illisible (`type_de_fenetre` en échec : délai, fenêtre fugace, application
/// occupée) laisse la fenêtre « inconnue » : dans le doute, pas de preuve (elle n'est pas un menu
/// prouvé). Seul un type lu qui n'est pas celui d'une infobulle fait un « menu ou liste ».
fn surgissante_vue(classe: &str, type_lu: Option<i32>, exe: &str) -> (String, bool) {
    let exe = if exe.is_empty() { "?" } else { exe };
    if ui::est_infobulle(classe, None) || ui::est_infobulle("", type_lu) {
        return (format!("infobulle de {exe}"), true);
    }
    match type_lu {
        None => (format!("fenêtre surgissante inconnue de {exe} (type illisible)"), true),
        Some(_) => (format!("menu ou liste de {exe}"), false),
    }
}

/// Fenêtre titrée vue au constat (pur, testé) : vrai si elle ne compte jamais comme preuve. Une
/// infobulle par sa classe Win32, ou par le type UI Automation lu de sa racine (`TYPE_INFOBULLE`,
/// ou une enveloppe qui en porte une, `ui::type_d_infobulle`). Type illisible (`None`) : jugée par
/// sa classe seule, comme avant. Ce n'est pas un trou de sûreté : une preuve en trop rend
/// « constaté » au lieu de « sans effet », elle ne fait aucun geste et n'ouvre aucun verrou (chaque
/// clic suivant est jugé à part) ; à l'inverse, tenir pour infobulle une vraie fenêtre titrée au type
/// illisible (un dialogue « Enregistrer sous » encore occupé) rendrait « sans effet » et pousserait à
/// refaire un geste déjà fait.
fn titree_infobulle(classe: &str, type_lu: Option<i32>) -> bool {
    ui::est_infobulle(classe, type_lu)
}

/// Ce qui est vu aujourd'hui de la fenêtre et de la cible (instantané limité).
fn instantane(s: &uia::Session, w: &WinInfo, plat: Option<&Plat>, cible: &Lu, el: &windows::Win32::UI::Accessibility::IUIAutomationElement) -> (Instantane, bool) {
    let wins = arrange::win::list();
    let propre = super::exe_propre();
    let titre = wins.iter().find(|o| o.hwnd == w.hwnd).map(|o| o.title.clone());
    let menus = surgissantes(w, &wins);
    let mut fenetres: Vec<FenetreVue> = wins
        .iter()
        .filter(|o| o.visible && !o.cloaked && !o.title.trim().is_empty() && !super::fenetre_de_sooavoice(o, &propre))
        .map(|o| {
            // Fenêtre titrée du programme actionné (hors la fenêtre elle-même) : son type est lu, une
            // infobulle portée par une fenêtre titrée (WinUI « PopupHost », Qt, Java) n'est pas une preuve.
            let a_lire = o.pid == w.pid && o.hwnd != w.hwnd && !ui::est_infobulle(&o.class, None);
            let type_lu = if a_lire { s.type_de_fenetre(o.hwnd) } else { None };
            FenetreVue { hwnd: o.hwnd, pid: o.pid, libelle: super::libelle(o), infobulle: titree_infobulle(&o.class, type_lu) }
        })
        .collect();
    // Surgissante : menu, liste, ou infobulle (sa classe, sinon le type UI Automation de sa racine,
    // seul moyen de la distinguer d'un menu dans Chrome) ; l'infobulle n'est jamais une preuve.
    fenetres.extend(menus.iter().map(|m| {
        // Le type n'est lu que si la classe ne suffit pas ; illisible : fenêtre « inconnue », jamais une preuve.
        let type_lu = if ui::est_infobulle(&m.class, None) { None } else { s.type_de_fenetre(m.hwnd) };
        let (libelle, infobulle) = surgissante_vue(&m.class, type_lu, &m.exe);
        FenetreVue { hwnd: m.hwnd, pid: m.pid, libelle, infobulle }
    }));
    let relu = s.relire(el);
    let meme = |l: &Lu| l.noeud.role == cible.noeud.role && normalize(&l.noeud.nom) == normalize(&cible.noeud.nom);
    let homonymes = plat.map(|p| p.lus.iter().filter(|l| meme(l)).count()).unwrap_or(usize::from(relu.is_some()));
    let noeuds: Vec<ui::Noeud> = plat.map(|p| p.lus.iter().map(|l| l.noeud.clone()).collect()).unwrap_or_default();
    let focus = relu.as_ref().is_some_and(|l| l.focus);
    (
        Instantane {
            titre,
            fenetres,
            premier_plan: arrange::win::foreground_hwnd(),
            element: relu.filter(|l| meme(l)).map(|l| l.noeud),
            homonymes,
            empreinte: ui::empreinte(&noeuds),
            elements: noeuds.len(),
            tronque: plat.is_none_or(|p| p.coupe),
        },
        focus,
    )
}

/// Description de la chaîne sous le point jusqu'à la cible : « Image « » dans Bouton « Exporter » ».
fn decrire_chaine(chaine: &[Maillon], rang: usize) -> String {
    chaine.iter().take(rang + 1).map(Maillon::decrire).collect::<Vec<_>>().join(" dans ")
}

/// Contrôles 5 à 7 : premier plan, point à la fenêtre, élément sous le point (la cible ou un
/// descendant inerte). `fiche_du_point` : pour `--point`, seuls les menus de l'image comptent
/// (`surete::surgissantes_admises`). `Ok` : la chaîne lue et le rang de la cible.
fn lire_le_point(
    s: &uia::Session,
    w: &WinInfo,
    point: (i32, i32),
    el: &windows::Win32::UI::Accessibility::IUIAutomationElement,
    premier_plan_exige: bool,
    fiche_du_point: Option<&capture::Fiche>,
) -> Result<(Vec<Maillon>, usize, Option<windows::Win32::UI::Accessibility::IUIAutomationElement>), &'static str> {
    let toutes: Vec<isize> = surgissantes(w, &arrange::win::list()).iter().map(|m| m.hwnd).collect();
    let menus = surete::surgissantes_admises(&toutes, fiche_du_point.map(|f| f.surgissantes.as_slice()));
    if premier_plan_exige {
        surete::controle_premier_plan(arrange::win::foreground_hwnd(), w.hwnd, &menus)?;
    }
    surete::controle_du_point(racine_au_point(point.0, point.1), w.hwnd, &menus)?;
    let (chaine, fenetre) = s.sous_le_point(point.0, point.1, el).map_err(|_| "quelque chose cache l'élément")?;
    let rang = cherche::rang_de_la_cible(&chaine).ok_or("quelque chose cache l'élément")?;
    Ok((chaine, rang, fenetre))
}

// ------------------------------------------------------------------ déroulé

/// Contrôles 1 et 2 et ouverture de la session UI Automation, communs à tous les gestes : la souris
/// (mutex, sauf essai à blanc), la fenêtre, l'état de la session.
fn preparer(a: &SourisArgs, fiche: Option<&capture::Fiche>, out: &mut Sortie) -> Result<(Option<crate::win::souris::Verrou>, WinInfo, uia::Session), i32> {
    // Une seule commande souris à la fois (le geste reprend le mutex sans se bloquer).
    let souris = if a.sans_action {
        None
    } else {
        match crate::win::souris::Verrou::prendre() {
            Ok(v) => Some(v),
            Err(e) => {
                out.non_fait("autre commande souris", [format!("échec : {e} ; rien n'a été fait")]);
                return Err(CODE_ECHEC);
            }
        }
    };
    let w = match fiche {
        Some(f) => fenetre_de_la_capture(&a.fenetre, f, out)?,
        None => fenetre(&a.fenetre, out)?,
    };
    let etat = surete::EtatSession {
        bureau_normal: true,
        souris_locale: crate::win::synergy::active_screen().screen == crate::types::ActiveScreen::Local,
        freefall: freefall_en_cours(),
    };
    if let Err(r) = surete::controle_session(etat) {
        out.non_fait(r, [format!("échec : {r} ; rien n'a été fait")]);
        return Err(CODE_ECHEC);
    }
    // Fenêtre réduite : ses éléments ne sont pas à l'écran (tous « hors de la vue »).
    let sensible = w.minimized && {
        let (toujours, titres) = reglages_sensibles();
        surete::fenetre_sensible(&w.exe, &w.title, &toujours, &titres)
    };
    let w = match que_faire_si_reduite(w.minimized, a.sans_action, fiche.is_some(), a.geste, sensible) {
        Reduite::Non => w,
        Reduite::Refus(l) => {
            out.non_fait("fenêtre réduite", [l]);
            return Err(CODE_ECHEC);
        }
        Reduite::Afficher => {
            // Contrôle 3 avancé : l'affichage change l'écran, il attend le calme comme la mise au
            // premier plan (refait ensuite avant elle).
            if let Err(r) = attendre_le_calme() {
                out.non_fait(r, [format!("échec : {r} : rien n'a été fait (fenêtre réduite laissée telle quelle). Relance quand l'utilisateur ne s'en sert plus.")]);
                return Err(CODE_ECHEC);
            }
            // Premier plan d'avant l'affichage : rendu après une remise en réduction (`executer`).
            let devant = arrange::win::foreground_hwnd();
            let (affichage, relue) = afficher_la_fenetre_reduite(&w);
            // Premier plan relu après l'affichage : la ligne dit ce qui est, jamais une promesse.
            let apres = arrange::win::foreground_hwnd();
            let remise = Remise { hwnd: w.hwnd, agrandie_avant: affichage.agrandie_avant, lue: relue.is_some(), devant };
            match relue {
            Some(w) => {
                // Sans geste au bout (refus, ambiguïté, échec), `executer` la réduit de nouveau.
                out.reduite_affichee = Some(remise);
                out.dire(ligne_d_affichage(affichage, devant, apres, w.hwnd));
                w
            }
            None => {
                // Peut-être affichée à moitié : la remise en réduction est tentée.
                out.reduite_affichee = Some(remise);
                out.non_fait("fenêtre réduite", [LIGNE_REDUITE_NON_AFFICHEE.to_string()]);
                return Err(CODE_ECHEC);
            }
            }
        }
    };
    let session = match uia::Session::ouvrir_bornee() {
        Ok(s) => s,
        Err(e) => {
            out.non_fait("UI Automation", [format!("échec : {e} ; rien n'a été fait")]);
            return Err(CODE_ECHEC);
        }
    };
    Ok((souris, w, session))
}

/// Contrôle 4, par le nom : l'élément unique et visible de la lecture qui porte ce nom (et ce rôle).
/// `Err(code)` : ambigu, hors de la vue, introuvable (code 2, candidats listés).
fn cible_par_nom(session: &uia::Session, plat: &Plat, nom: &str, role: Option<Role>, zones: &[arrange::Rect], fenetre_dite: &str, geste: GesteSouris, out: &mut Sortie) -> Result<usize, i32> {
    let est_visible = |l: &Lu| cherche::visible(l, zones, &dans_un_ecran);
    let reduite = out.reduite_affichee.is_some();
    match cherche::trouver(&plat.lus, nom, role, &est_visible) {
        Trouve::Unique(i) if !plat.coupe => Ok(i),
        Trouve::Unique(i) => {
            out.non_fait("ambigu", [
                format!("ambigu : la fenêtre n'a pas été lue en entier ({} éléments au plus) : l'unicité de ce candidat n'est pas garantie. Rien n'a été fait.", cherche::MAX_ELEMENTS),
                ligne_candidat(&plat.lus[i], session.porteur_nomme(&plat.elements[i]).as_deref()),
                conseil_ambigu(geste, fenetre_dite, reduite),
            ]);
            Err(CODE_AMBIGU)
        }
        Trouve::Plusieurs(v) => {
            let mut l = vec![format!("ambigu : {} éléments visibles correspondent à « {} ». Rien n'a été fait. Candidats :", v.len(), tronque(nom, 60))];
            l.extend(v.iter().take(CANDIDATS_MAX).map(|i| ligne_candidat(&plat.lus[*i], session.porteur_nomme(&plat.elements[*i]).as_deref())));
            if v.len() > CANDIDATS_MAX {
                l.push(format!("  … et {} autres", v.len() - CANDIDATS_MAX));
            }
            l.push(conseil_ambigu(geste, fenetre_dite, reduite));
            out.non_fait("ambigu", l);
            Err(CODE_AMBIGU)
        }
        Trouve::HorsDeLaVue(v) => {
            let mut l = vec![format!("hors de la vue : « {} » existe dans la fenêtre, mais pas à un endroit visible. Rien n'a été fait.", tronque(nom, 60))];
            l.extend(v.iter().take(5).map(|i| format!("  {}", plat.lus[*i].noeud.ligne(false))));
            l.push(conseil_hors_vue(fenetre_dite));
            out.non_fait("hors de la vue", l);
            Err(CODE_AMBIGU)
        }
        Trouve::Aucun => {
            out.non_fait("introuvable", [
                format!("introuvable : aucun élément nommé « {} » parmi {} éléments lus. Rien n'a été fait.", tronque(nom, 60), plat.lus.len()),
                "Relire la fenêtre : pilote-ui lire.".to_string(),
            ]);
            Err(CODE_AMBIGU)
        }
    }
}

fn derouler(a: &SourisArgs, out: &mut Sortie) -> i32 {
    if let Err(e) = valider(a) {
        out.non_fait("arguments", [format!("échec : {e}")]);
        return CODE_AMBIGU;
    }
    let role = match a.role.as_deref().map(|r| Role::depuis_nom(r).ok_or(r)).transpose() {
        Ok(r) => r,
        Err(inconnu) => {
            out.non_fait("rôle inconnu", [format!("échec : {}", ui::role_inconnu(inconnu))]);
            return CODE_AMBIGU;
        }
    };
    // --capture --numero|--point : DPI par écran exigé (un point faux enverrait le clic ailleurs),
    // fiche reconnue, numéro présent ou point dans l'image (code 2), puis validité dans le temps et,
    // pour un point, pixels inchangés autour de lui (code 1, avant le premier plan).
    let _dpi = a.capture.as_ref().map(|_| arrange::win::DpiGuard::per_monitor());
    let vise = match visee_de_la_capture(a, out) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let (_souris, w, session) = match preparer(a, vise.as_ref().map(|v| &v.fiche), out) {
        Ok(x) => x,
        Err(c) => return c,
    };
    if let Some(v) = &vise {
        if let Err(c) = capture_valide(&v.fiche, Some(&w), &a.fenetre, out).and_then(|()| zone_du_point_inchangee(v, &a.fenetre, out)) {
            return c;
        }
    }
    if a.geste == GesteSouris::Defiler {
        return defiler(a, &w, &session, role, vise.as_ref(), out);
    }
    // Contrôle 4 : la cible, par son nom ou par son numéro de capture.
    let t0 = Instant::now();
    let wins = arrange::win::list();
    let menus = surgissantes(&w, &wins);
    let mut hwnds = vec![w.hwnd];
    hwnds.extend(menus.iter().map(|m| m.hwnd));
    let (plat, cible, el, point, mot) = if let Some(v) = &vise {
        let (cible, el) = match element_de_la_visee(&session, &w, &menus, v, &a.fenetre, out) {
            Ok(x) => x,
            Err(c) => {
                out.durees.lecture = t0.elapsed();
                return c;
            }
        };
        let mot = cherche::mot_du_prefiltre(&cible.noeud.nom);
        let plat = match session.lire_a_plat(&hwnds, mot.as_deref()) {
            Ok(p) => p,
            Err(e) => {
                out.durees.lecture = t0.elapsed();
                out.non_fait("fenêtre illisible", [format!("échec : {e} ; rien n'a été fait")]);
                return CODE_ECHEC;
            }
        };
        out.cible = v.ligne_cible();
        (plat, cible, el, v.point(), mot)
    } else {
        let nom = a.nom.as_deref().unwrap_or_default();
        let mot = cherche::mot_du_prefiltre(nom);
        let plat = match lire(&session, &w, &hwnds, mot.as_deref(), nom) {
            Ok(p) => p,
            Err(e) => {
                out.durees.lecture = t0.elapsed();
                out.non_fait("fenêtre illisible", [format!("échec : {e} ; rien n'a été fait")]);
                return CODE_ECHEC;
            }
        };
        let mut zones = vec![w.visible_rect()];
        zones.extend(menus.iter().map(|m| m.visible_rect()));
        let i = match cible_par_nom(&session, &plat, nom, role, &zones, &a.fenetre, a.geste, out) {
            Ok(i) => i,
            Err(c) => {
                out.durees.lecture = t0.elapsed();
                return c;
            }
        };
        let cible = plat.lus[i].clone();
        let el = plat.elements[i].clone();
        let point = cible.centre();
        out.cible = format!("cible : {} par son nom, écran ({}, {})", cible.noeud.ligne(false), point.0, point.1);
        (plat, cible, el, point, mot)
    };
    out.durees.lecture = t0.elapsed();
    if cible.noeud.desactive {
        out.non_fait("élément désactivé", ["échec : l'élément est désactivé ; rien n'a été fait".to_string()]);
        return CODE_ECHEC;
    }
    let (toujours, titres) = reglages_sensibles();
    let sensible = surete::fenetre_sensible(&w.exe, &w.title, &toujours, &titres);
    // Refus qui ne dépendent que de la cible : jugés avant de prendre le premier plan.
    let titre = vec![w.title.clone()];
    let avant_tout = surete::juger(&surete::Situation {
        geste: a.geste,
        exe: &w.exe,
        classe: &w.class,
        nom: &cible.noeud.nom,
        porteurs: &[],
        cadre: &titre,
        mot_de_passe: cible.noeud.mot_de_passe,
        sensible,
        texte_voisin: None,
        presse_papiers_multiligne: &presse_papiers_multiligne,
    });
    if let Verdict::Refus(l) = avant_tout {
        out.non_fait("refusé", [l]);
        return CODE_REFUSE;
    }
    // Jugement complet sur ce qui est sous le point (voisinage lu en entier, sinon pas de geste).
    let par_point = vise.as_ref().is_some_and(Vise::par_point);
    let jugee = FenetreJugee { geste: a.geste, exe: &w.exe, classe: &w.class, titre: &w.title, sensible, presse_papiers_multiligne: &presse_papiers_multiligne, par_point };
    let juger_au_point = |chaine: &[Maillon], rang: usize, fenetre_ancetre: Option<&windows::Win32::UI::Accessibility::IUIAutomationElement>| -> Result<Verdict, String> {
        verdict_au_point(&jugee, chaine, rang, session.voisins(fenetre_ancetre, w.hwnd), point)
    };

    let fiche_du_point = vise.as_ref().filter(|v| v.par_point()).map(|v| &v.fiche);
    if a.sans_action {
        return essai_a_blanc(&session, &w, &cible, &el, point, fiche_du_point, &juger_au_point, out);
    }

    // Contrôle 3 (avant la mise au premier plan, qui peut envoyer elle-même une frappe).
    if let Err(r) = attendre_le_calme() {
        out.non_fait(r, [format!("échec : {r} : rien n'a été fait. Relance quand l'utilisateur ne s'en sert plus.")]);
        return CODE_ECHEC;
    }
    // L'attente du calme a pu durer 3 s : la capture est contrôlée de nouveau (âge, geste, fenêtre,
    // pixels autour d'un point).
    if let Some(v) = &vise {
        if let Err(c) = capture_encore_valide(&v.fiche, w.hwnd, &a.fenetre, out).and_then(|()| zone_du_point_inchangee(v, &a.fenetre, out)) {
            return c;
        }
    }
    // Contrôle 5 : premier plan (sauf s'il y est déjà, menu ouvert compris : l'activer le fermerait).
    let t1 = Instant::now();
    let devant = arrange::win::foreground_hwnd();
    let deja = devant == Some(w.hwnd) || menus.iter().any(|m| Some(m.hwnd) == devant);
    if !deja && !arrange::win::activate(w.hwnd) {
        out.durees.premier_plan = t1.elapsed();
        out.non_fait("premier plan", ["échec : la fenêtre n'a pas pu être mise au premier plan ; rien n'a été cliqué".to_string()]);
        return CODE_ECHEC;
    }
    std::thread::sleep(ATTENTE_PREMIER_PLAN);
    out.durees.premier_plan = t1.elapsed();
    // Contrôles 6 et 7 : deux lectures concordantes à 400 ms, qui servent aussi de témoins.
    let t2 = Instant::now();
    let (chaine1, _, _) = match lire_le_point(&session, &w, point, &el, true, fiche_du_point) {
        Ok(x) => x,
        Err(r) => {
            out.non_fait(r, [format!("échec : {r} ; rien n'a été cliqué")]);
            return CODE_ECHEC;
        }
    };
    let (temoin, _) = instantane(&session, &w, Some(&plat), &cible, &el);
    // Point de capture : les pixels autour du point servent aussi de témoins (à l'écran, la fenêtre
    // est maintenant devant).
    let pixels = |p: bool| if p { vise.as_ref().and_then(|v| pixels_a_l_ecran(&v.fiche, point)) } else { None };
    let pixels_temoin1 = pixels(par_point);
    std::thread::sleep(ATTENTE_TEMOIN);
    let pixels_temoin2 = pixels(par_point);
    let (chaine, rang, fenetre_ancetre) = match lire_le_point(&session, &w, point, &el, true, fiche_du_point) {
        Ok(x) if cherche::meme_lecture(&chaine1, &x.0, 0) => x,
        Ok(_) => {
            out.non_fait("la page bouge", ["échec : la page bouge encore à l'emplacement de l'élément ; rien n'a été cliqué. Relire la fenêtre puis recommencer.".to_string()]);
            return CODE_ECHEC;
        }
        Err(r) => {
            out.non_fait(r, [format!("échec : {r} ; rien n'a été cliqué")]);
            return CODE_ECHEC;
        }
    };
    out.durees.lecture += t2.elapsed().saturating_sub(ATTENTE_TEMOIN);
    out.dire(format!("sous le point : {}", decrire_chaine(&chaine, rang_dit(&chaine, rang, par_point))));
    // Pour un point où rien n'est nommé, la zone de pixels du point compte comme preuve.
    let pixels_comptent = pixels_comptent_comme_preuve(a.geste, par_point, &chaine);
    // Contrôles 8 et 9 : mot de passe, refus propres à la souris, verrou, élément sans nom.
    let verdict = match juger_au_point(&chaine, rang, fenetre_ancetre.as_ref()) {
        Ok(v) => v,
        Err(e) => {
            out.non_fait("voisinage illisible", [format!("échec : {e} : le verrou ne juge pas à moitié ; rien n'a été cliqué")]);
            return CODE_ECHEC;
        }
    };
    let apres_oui = match verdict {
        Verdict::Libre => false,
        Verdict::Refus(l) => {
            out.non_fait("refusé", [l]);
            return CODE_REFUSE;
        }
        Verdict::Accord { categorie, question, resume, sans_nom } => {
            if let Err(l) = surete::issue_de_l_accord(categorie, sans_nom, super::demander_accord(categorie, &question, resume)) {
                out.non_fait("accord non donné", l);
                return CODE_REFUSE;
            }
            out.dire("accord vocal donné");
            true
        }
    };
    // Ce qui peut durer (instantané d'avant, oubli des onglets avec son verrou de fichier) est fait
    // AVANT la dernière lecture : entre elle et le geste, rien d'autre.
    // Survol : lecture entière, pour dire ensuite ce qui est apparu dans la page.
    let avant_plat = session.lire_a_plat(&hwnds, if a.geste == GesteSouris::Survol { None } else { mot.as_deref() }).ok();
    let (avant, focus_avant) = instantane(&session, &w, avant_plat.as_ref(), &cible, &el);
    let pixels_avant = pixels(pixels_comptent);
    // Contrôle 11 : onglets du navigateur oubliés.
    if let Err((code, ligne)) = super::issue_de_l_oubli(crate::pilot::verrou_hook::oublier_les_onglets()) {
        out.non_fait("état du navigateur", [ligne]);
        return code;
    }
    // Freefall a pu démarrer pendant le calme ou la question.
    if freefall_en_cours() {
        out.non_fait(surete::RAISON_FREEFALL, [format!("échec : {} ; rien n'a été cliqué", surete::RAISON_FREEFALL)]);
        return CODE_ECHEC;
    }
    // Toute capture numérotée de cette fenêtre est consommée par ce geste.
    if let Err(c) = noter_le_geste(w.hwnd, out) {
        return c;
    }
    // Contrôle 10 et seconde lecture « juste avant le geste » : premier plan, point, élément et
    // rectangle relus (à 8 px près après un oui, exactement sinon), puis le geste aussitôt.
    if let Err((r, l)) = derniere_lecture(&chaine, lire_le_point(&session, &w, point, &el, true, fiche_du_point).map(|(c, _, _)| c), apres_oui) {
        out.non_fait(r, [l]);
        return CODE_ECHEC;
    }
    // Le geste part (calme, verdict, accord et dernière lecture passés). La fenêtre réduite
    // affichée pour la lecture ne reste affichée que si un geste est parti, même en partie ; si
    // Windows n'a rien pris, `reduite_affichee` reste posée et `executer` la réduit de nouveau.
    let t3 = Instant::now();
    let envoye = match crate::win::souris::geste(point.0, point.1, geste_windows(a.geste, 0), false) {
        Ok(e) => {
            out.reduite_affichee = None;
            e
        }
        Err(e) if e.appui_parti => {
            out.reduite_affichee = None;
            // Un appui est parti, le relâchement de secours l'a complété : le clic a pu agir.
            out.durees.geste = t3.elapsed();
            oublier_apres(out);
            out.en_partie = true;
            out.dire(format!("attention : {e} après un appui de bouton : le geste est parti en partie (bouton relâché aussitôt, curseur remis)"));
            out.dire("effet non constaté : le geste a pu agir : relire la fenêtre avant de recommencer.");
            return CODE_ECHEC;
        }
        Err(e) => {
            out.durees.geste = t3.elapsed();
            oublier_apres(out);
            out.non_fait(&e.message, [format!("échec : {e} ; rien n'a été cliqué")]);
            return CODE_ECHEC;
        }
    };
    out.durees.geste = t3.elapsed();
    if a.geste == GesteSouris::Survol {
        return constat_du_survol(&session, &w, &menus, &hwnds, avant_plat.as_ref(), envoye, deja, out);
    }
    // Constat, avant de rendre le curseur (un menu qui se ferme quand la souris part serait fermé).
    let t4 = Instant::now();
    std::thread::sleep(PREMIER_REGARD);
    let mut vu = ui::Effet::default();
    for second in [false, true] {
        if second {
            std::thread::sleep(SECOND_REGARD);
        }
        // Pixels d'après pris AVANT la liste des fenêtres de l'instantané : une infobulle qui change
        // la zone est déjà à l'écran à la capture, donc dans la liste (`infobulle_en_jeu`).
        let pixels_apres = if second { None } else { pixels(pixels_comptent) };
        let apres_plat = session.lire_a_plat(&hwnds, mot.as_deref()).ok();
        let (apres, focus_apres) = instantane(&session, &w, apres_plat.as_ref(), &cible, &el);
        vu = surete::constat_souris(&temoin, &avant, &apres, w.pid, second, (focus_avant, focus_apres));
        // Premier regard seulement (jamais les pixels au second) : la zone du point a changé alors
        // qu'elle était stable entre les témoins et juste avant le geste.
        // Une infobulle apparue, ou déjà là et fermée (par le clic ou son délai), change aussi la
        // zone : les pixels ne prouvent plus rien.
        if !second && vu.preuves.is_empty() && pixels_comptent && !ui::infobulle_en_jeu(&[&temoin, &avant, &apres]) {
            if let (Some(t1), Some(t2), Some(av), Some(ap)) = (&pixels_temoin1, &pixels_temoin2, &pixels_avant, &pixels_apres) {
                if capture::preuve_par_les_pixels(t1, t2, av, ap) {
                    vu.preuves.push("la zone autour du point a changé à l'écran (preuve faible : un simple effet de survol donne le même constat)".to_string());
                }
            }
        }
        if !vu.preuves.is_empty() {
            break;
        }
    }
    let apparus = if a.geste == GesteSouris::Droit { entrees_des_menus_apparus(&session, &w, &menus) } else { Vec::new() };
    out.durees.constat = t4.elapsed();
    let sur_le_point = envoye.sur_le_point;
    envoye.remettre();
    oublier_apres(out);
    out.dire(format!("détail : {}curseur remis en place", if deja { "" } else { "fenêtre mise au premier plan, " }));
    if !sur_le_point {
        out.dire("attention : le curseur n'était pas sur le point juste après le geste (souris déplacée ou retenue) : le geste a pu partir ailleurs");
    }
    rendre_le_constat(&vu, &apparus, out)
}

/// Après un survol : ce qui est apparu (menus du programme, éléments nommés de la page), le
/// curseur laissé sur l'élément. Le geste a déjà attendu 400 ms que le menu ou l'infobulle s'ouvre.
#[allow(clippy::too_many_arguments)]
fn constat_du_survol(s: &uia::Session, w: &WinInfo, menus: &[WinInfo], hwnds: &[isize], avant: Option<&Plat>, envoye: crate::win::souris::Envoye, deja: bool, out: &mut Sortie) -> i32 {
    let t4 = Instant::now();
    let mut apparus = entrees_des_menus_apparus(s, w, menus);
    let zones = [w.visible_rect()];
    if let (Some(av), Ok(ap)) = (avant, s.lire_a_plat(hwnds, None)) {
        apparus.extend(defile::apparus(&defile::vue_de(&av.lus, &zones), &defile::vue_de(&ap.lus, &zones)));
    }
    apparus.truncate(ENTREES_MAX);
    out.durees.constat = t4.elapsed();
    let sur_le_point = envoye.sur_le_point;
    // Le curseur reste sur l'élément (le menu doit rester ouvert) ; la souris est rendue.
    drop(envoye);
    oublier_apres(out);
    out.dire(format!("détail : {}curseur laissé sur l'élément : le menu ou l'infobulle reste ouvert tant que la souris n'en part pas", if deja { "" } else { "fenêtre mise au premier plan, " }));
    rendre_le_survol(sur_le_point, &apparus, out)
}

/// Lignes du constat d'un survol et code de sortie (pur, testé) : la preuve est le curseur sur
/// l'élément ; ce qui est apparu est listé (30 au plus).
fn rendre_le_survol(sur_le_point: bool, apparus: &[String], out: &mut Sortie) -> i32 {
    if !sur_le_point {
        out.dire("effet non constaté : le curseur n'était pas sur l'élément juste après le geste (souris déplacée ou retenue). Relire la fenêtre avant de recommencer.");
        return CODE_ECHEC;
    }
    out.dire("constaté :");
    out.dire("  le curseur est sur l'élément");
    if apparus.is_empty() {
        out.dire("apparu : rien de nommé (ni menu ni texte nouveau) ; une infobulle sans nom ne se lit pas");
    } else {
        out.dire("apparu :");
        out.lignes.extend(apparus.iter().cloned());
    }
    CODE_FAIT
}

// ------------------------------------------------------------------ défilement

/// Réglage de Windows pour la molette (`HKCU\Control Panel\Desktop\MouseWheelRouting`) ;
/// illisible : `None`.
fn routage_de_la_molette() -> Option<u32> {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(r"Control Panel\Desktop").and_then(|k| k.get_value::<u32, _>("MouseWheelRouting")).ok()
}

/// Zones qui défilent par l'accessibilité ; un navigateur endormi (aucun document lu) est relu
/// pendant 2 s au plus.
fn lire_les_defilables(s: &uia::Session, w: &WinInfo, hwnds: &[isize]) -> Result<Plat, String> {
    let fin = Instant::now() + REVEIL_NAVIGATEUR;
    loop {
        let p = s.lire_defilables(hwnds)?;
        if !w.is_browser() || p.lus.iter().any(|l| l.type_id == 50030) || Instant::now() >= fin {
            return Ok(p);
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// Juste avant un geste : onglets du navigateur oubliés (contrôle 11), puis le témoin Freefall relu
/// (il a pu démarrer pendant le calme). `Err(code)` : rien n'est fait.
fn avant_le_geste(hwnd: isize, out: &mut Sortie) -> Result<(), i32> {
    if let Err((code, ligne)) = super::issue_de_l_oubli(crate::pilot::verrou_hook::oublier_les_onglets()) {
        out.non_fait("état du navigateur", [ligne]);
        return Err(code);
    }
    if freefall_en_cours() {
        out.non_fait(surete::RAISON_FREEFALL, [format!("échec : {} ; rien n'a défilé", surete::RAISON_FREEFALL)]);
        return Err(CODE_ECHEC);
    }
    // Un défilement consomme aussi les captures numérotées de la fenêtre.
    noter_le_geste(hwnd, out)
}

// ------------------------------------------------------------------ numéros de capture

/// Fiche et cible désignées par `--capture <image> --numero <k>` ou `--point <x>,<y>` ; `None` sans
/// elles. Code 2 si la capture n'est pas une capture `--reperes` reconnue, si le numéro n'y est pas
/// ou si le point est hors de l'image ; code 1 si le processus n'est pas en DPI par écran (le point
/// visé serait faux) ou si viser un point de cette capture est interdit (fenêtre mise à l'échelle).
fn visee_de_la_capture(a: &SourisArgs, out: &mut Sortie) -> Result<Option<Vise>, i32> {
    let Some(png) = &a.capture else { return Ok(None) };
    if !arrange::win::DpiGuard::is_per_monitor() {
        out.non_fait("DPI", ["échec : DPI par écran indisponible : le point visé serait faux ; rien n'a été fait".to_string()]);
        return Err(CODE_ECHEC);
    }
    let empreintes = match capture::dossier_des_empreintes() {
        Ok(d) => d,
        Err(e) => {
            out.non_fait("capture", [format!("échec : {e} ; rien n'a été fait")]);
            return Err(CODE_ECHEC);
        }
    };
    let f = match capture::charger_fiche(png, &super::ecran::dossier_captures(), &empreintes, &a.fenetre) {
        Ok(f) => f,
        Err(e) => {
            out.non_fait("capture", [format!("échec : {e} ; rien n'a été fait")]);
            return Err(CODE_AMBIGU);
        }
    };
    let k = match (a.numero, a.point.as_deref()) {
        (Some(k), _) => k,
        (None, Some(p)) => {
            let image = match capture::lire_point(p) {
                Ok(p) => p,
                Err(e) => {
                    out.non_fait("arguments", [format!("échec : {e}")]);
                    return Err(CODE_AMBIGU);
                }
            };
            return match capture::point_vise(&f, image, &a.fenetre) {
                Ok(ecran) => {
                    out.cible = capture::ligne_cible_point(&f, image, ecran);
                    Ok(Some(Vise { fiche: f, visee: Visee::Point { image, ecran } }))
                }
                Err(capture::PointRefuse::Interdit(l)) => {
                    out.non_fait("point interdit", [l]);
                    Err(CODE_ECHEC)
                }
                Err(capture::PointRefuse::HorsImage(l)) => {
                    out.non_fait("point hors de l'image", [l]);
                    Err(CODE_AMBIGU)
                }
            };
        }
        (None, None) => return Ok(None),
    };
    let Some(n) = f.numeros.iter().find(|n| n.k == k).cloned() else {
        let l = match f.numeros.len() {
            0 => format!("numéro inconnu : la capture {} n'a aucun numéro ; rien n'a été fait", f.id),
            n => format!("numéro inconnu : [{k}] n'est pas sur la capture {} (numéros [1] à [{n}]) ; rien n'a été fait", f.id),
        };
        out.non_fait("numéro inconnu", [l]);
        return Err(CODE_AMBIGU);
    };
    Ok(Some(Vise { fiche: f, visee: Visee::Numero(n) }))
}

/// Image d'une partie de la zone d'une capture, reprise maintenant (`capture::reprise`) : le dessin de
/// la fenêtre (`PrintWindow`, rogné comme à la capture) ou l'écran.
fn image_reprise(f: &capture::Fiche, r: &capture::Reprise) -> Result<super::ecran::Image, String> {
    match r.source {
        capture::Source::Dessin { fenetre, rognage: (x, y, l, h) } => super::ecran::capturer_fenetre(f.hwnd as isize, fenetre).map(|img| super::ecran::rogner(&img, x, y, l, h)),
        capture::Source::Ecran(z) => super::ecran::capturer_zone(z),
    }
}

/// Validité « contenu inchangé » d'un point de capture, avant le premier plan : la zone de 64×64 px
/// autour du point, recapturée par la même méthode que la fiche, ressemble à sa grille (code 1
/// sinon). Rien à faire pour un numéro (l'élément relu au point garde).
fn zone_du_point_inchangee(v: &Vise, dite: &str, out: &mut Sortie) -> Result<(), i32> {
    if !v.par_point() {
        return Ok(());
    }
    match capture::zone_inchangee(&v.fiche, v.point(), |r| image_reprise(&v.fiche, r), dite) {
        Ok(()) => Ok(()),
        Err((r, l)) => {
            out.non_fait(r, [l]);
            Err(CODE_ECHEC)
        }
    }
}

/// Luminances des blocs autour du point, à l'écran (après la mise au premier plan) : témoins et
/// premier regard du constat d'un point. `None` : illisibles (le constat s'en passe).
fn pixels_a_l_ecran(f: &capture::Fiche, point: (i32, i32)) -> Option<Vec<u8>> {
    capture::luminances_autour(f, capture::Methode::Ecran, point, |r| image_reprise(f, r)).ok().flatten().map(|(_, v)| v)
}

/// L'élément visé sur une capture : celui du numéro, relu au point gardé, ou ce que Windows voit au
/// point désigné (avant le premier plan). Code 1 si une autre fenêtre couvre le point ou si rien n'y
/// est lisible ; rien n'est fait.
fn element_de_la_visee(s: &uia::Session, w: &WinInfo, menus: &[WinInfo], v: &Vise, dite: &str, out: &mut Sortie) -> Result<(Lu, IUIAutomationElement), i32> {
    let point = match &v.visee {
        Visee::Numero(n) => return element_du_numero(s, w, menus, n, dite, out),
        Visee::Point { ecran, .. } => *ecran,
    };
    // Seuls les menus qui figurent dans l'image de la fiche (aucun pour une fiche dessinée).
    let toutes: Vec<isize> = menus.iter().map(|m| m.hwnd).collect();
    let autres = surete::surgissantes_admises(&toutes, Some(&v.fiche.surgissantes));
    if let Err(r) = surete::controle_du_point(racine_au_point(point.0, point.1), w.hwnd, &autres) {
        out.non_fait(r, [format!("échec : {r} au point visé (une autre fenêtre est devant ?) ; rien n'a été fait")]);
        return Err(CODE_ECHEC);
    }
    let illisible = |out: &mut Sortie| {
        out.non_fait("rien de lisible sous le point", ["échec : rien de lisible par l'accessibilité sous le point ; rien n'a été fait".to_string()]);
        CODE_ECHEC
    };
    let Ok((_, elements)) = s.chaine_au_point(point.0, point.1) else { return Err(illisible(out)) };
    let Some(el) = elements.into_iter().next() else { return Err(illisible(out)) };
    match s.relire(&el) {
        Some(l) => Ok((l, el)),
        None => Err(illisible(out)),
    }
}

/// La zone de pixels du point compte comme preuve du geste (pur, testé) : seulement pour un clic
/// ou un double clic sur un point de capture où rien n'est nommé ; pour `droit`, seule preuve : un
/// menu du même programme qui apparaît.
fn pixels_comptent_comme_preuve(geste: GesteSouris, par_point: bool, chaine: &[Maillon]) -> bool {
    par_point && matches!(geste, GesteSouris::Clic | GesteSouris::Double) && cherche::rien_de_nomme_au_point(chaine)
}

/// Rang jusqu'où la chaîne sous le point est décrite (pur) : jusqu'à la cible ; pour un point de
/// capture, la cible est l'élément vu, et la chaîne est dite sur trois maillons au plus.
fn rang_dit(chaine: &[Maillon], rang: usize, par_point: bool) -> usize {
    if par_point { chaine.len().clamp(1, 3) - 1 } else { rang }
}

/// Validité de la capture avant tout geste, avant le premier plan : âge, fiche consommée, fenêtre
/// vivante et immobile (code 1, rien n'est fait).
fn capture_valide(f: &capture::Fiche, w: Option<&WinInfo>, dite: &str, out: &mut Sortie) -> Result<(), i32> {
    let dernier = match capture::dossier_des_empreintes().and_then(|d| capture::dernier_geste(&d, f.hwnd)) {
        Ok(d) => d,
        Err(e) => {
            out.non_fait("capture", [format!("échec : {e} ; rien n'a été fait")]);
            return Err(CODE_ECHEC);
        }
    };
    let maintenant = w.map(|w| capture::FenetreMaintenant { pid: w.pid, rect: w.rect, visible: w.visible_rect() });
    match capture::validite(f, chrono::Utc::now().timestamp_millis(), dernier, maintenant, dite) {
        Ok(()) => Ok(()),
        Err((r, l)) => {
            out.non_fait(r, [l]);
            Err(CODE_ECHEC)
        }
    }
}

/// Validité de la capture relue après l'attente du calme (jusqu'à 3 s), juste avant le premier plan :
/// fenêtre relue (position, processus), âge et geste depuis la capture.
fn capture_encore_valide(f: &capture::Fiche, hwnd: isize, dite: &str, out: &mut Sortie) -> Result<(), i32> {
    let maintenant = arrange::win::list().into_iter().find(|o| o.hwnd == hwnd);
    capture_valide(f, maintenant.as_ref(), dite, out)
}

/// L'élément d'un numéro de capture, relu maintenant au point gardé dans la fiche (avant le premier
/// plan) : le point doit être à la fenêtre, et la chaîne lue doit porter l'élément du numéro (même
/// rôle, même nom, rectangle à 8 px près, même identifiant d'exécution), sous des descendants
/// inertes seulement. Sinon code 1, rien n'est fait.
fn element_du_numero(s: &uia::Session, w: &WinInfo, menus: &[WinInfo], n: &capture::Numero, dite: &str, out: &mut Sortie) -> Result<(Lu, IUIAutomationElement), i32> {
    let autres: Vec<isize> = menus.iter().map(|m| m.hwnd).collect();
    if let Err(r) = surete::controle_du_point(racine_au_point(n.point.0, n.point.1), w.hwnd, &autres) {
        out.non_fait(r, [format!("échec : {r} au point du numéro (une autre fenêtre est devant ?) ; rien n'a été fait")]);
        return Err(CODE_ECHEC);
    }
    let change = |out: &mut Sortie| {
        out.non_fait("la page a changé", [format!("échec : la page a changé à cet endroit depuis la capture : {} ; rien n'a été fait", capture::refais(dite))]);
        CODE_ECHEC
    };
    let Ok((chaine, elements)) = s.chaine_au_point(n.point.0, n.point.1) else { return Err(change(out)) };
    // Identifiant d'exécution lu seulement pour les maillons qui pourraient être l'élément.
    let ids: Vec<Option<Vec<i32>>> = chaine.iter().zip(&elements).map(|(m, e)| (m.type_id == n.type_id && normalize(&m.nom) == normalize(&n.nom)).then(|| s.identifiant(e)).flatten()).collect();
    let Some(k) = capture::rang_du_numero(&chaine, &ids, n) else { return Err(change(out)) };
    let el = elements[k].clone();
    match s.relire(&el) {
        Some(l) => Ok((l, el)),
        None => Err(change(out)),
    }
}

/// Note l'instant du geste dans la fenêtre, juste avant qu'il parte : les captures numérotées de la
/// fenêtre faites avant sont consommées. Échec : aucun geste (code 1).
fn noter_le_geste(hwnd: isize, out: &mut Sortie) -> Result<(), i32> {
    match capture::noter_geste_maintenant(hwnd) {
        Ok(()) => Ok(()),
        Err(e) => {
            out.non_fait("préavis ou instant du geste", [format!("échec : {e} ; rien n'a été fait")]);
            Err(CODE_ECHEC)
        }
    }
}

/// Témoin du constat d'un défilement.
struct Temoin {
    vue: Vec<Vu>,
    position: Option<f64>,
    /// Fin de la lecture du témoin.
    instant: Instant,
}

/// Ce qui sera défilé, lu avant tout geste.
struct Defilement<'a> {
    session: &'a uia::Session,
    w: &'a WinInfo,
    /// Hwnd des surgissantes de la fenêtre (menus, listes).
    menus: Vec<isize>,
    hwnds: Vec<isize>,
    crans: i32,
    /// Point de la molette, à l'écran.
    point: (i32, i32),
    /// La cible désignée par son nom (elle doit être sous le point de la molette).
    cible: Option<IUIAutomationElement>,
    /// La zone qui défile par l'accessibilité, si une a été trouvée.
    zone: Option<IUIAutomationElement>,
    /// Partie de l'écran où le constat regarde les éléments nommés.
    cadre_vu: arrange::Rect,
}

impl Defilement<'_> {
    /// Éléments nommés visibles dans la zone (ou dans la fenêtre, sans zone) ; lecture en échec :
    /// rien (le constat ne peut alors s'appuyer que sur la position).
    fn vue(&self) -> Vec<Vu> {
        let p = match &self.zone {
            Some(z) => self.session.lire_sous(z),
            None => self.session.lire_a_plat(&self.hwnds, None),
        };
        p.map(|p| defile::vue_de(&p.lus, &[self.cadre_vu])).unwrap_or_default()
    }

    fn position(&self) -> Option<f64> {
        self.zone.as_ref().and_then(|z| self.session.position(z))
    }

    /// Témoin du constat : vue et position lues juste après le calme.
    fn temoin(&self) -> Temoin {
        let vue = self.vue();
        let position = self.position();
        Temoin { vue, position, instant: Instant::now() }
    }

    /// Vue « avant », lue au moins 400 ms après le témoin (règle du témoin : un témoin plus court que
    /// le premier regard ferait passer un contenu qui change lentement pour immobile).
    fn vue_avant(&self, t: &Temoin) -> Vec<Vu> {
        std::thread::sleep(ATTENTE_TEMOIN.saturating_sub(t.instant.elapsed()));
        self.vue()
    }

    /// Le point de la molette est à cette fenêtre (au premier plan si exigé), la cible est sous lui ;
    /// `Ok` : la chaîne lue sous le point.
    fn lire_le_point(&self, premier_plan_exige: bool) -> Result<Vec<Maillon>, &'static str> {
        if premier_plan_exige {
            surete::controle_premier_plan(arrange::win::foreground_hwnd(), self.w.hwnd, &self.menus)?;
        }
        surete::controle_du_point(racine_au_point(self.point.0, self.point.1), self.w.hwnd, &self.menus)?;
        let reference = self.cible.clone().or_else(|| self.zone.clone()).or_else(|| self.session.element_de(self.w.hwnd)).ok_or("fenêtre illisible par UI Automation")?;
        let (chaine, _) = self.session.sous_le_point(self.point.0, self.point.1, &reference).map_err(|_| "rien de lisible sous le point")?;
        if self.cible.is_some() && !chaine.iter().any(|m| m.est_cible) {
            return Err("quelque chose cache la zone");
        }
        Ok(chaine)
    }
}

/// `pilote-souris defiler <fenêtre> ["<zone>"] --crans <n>` : par l'accessibilité d'abord (sans
/// souris ni premier plan), sinon par la molette au point. Ne valide rien (pas d'accord) ; les
/// contrôles de session, de calme, de Freefall et l'oubli des onglets restent.
fn defiler(a: &SourisArgs, w: &WinInfo, session: &uia::Session, role: Option<Role>, vise: Option<&Vise>, out: &mut Sortie) -> i32 {
    let crans = a.crans.unwrap_or(1);
    let t0 = Instant::now();
    let menus = surgissantes(w, &arrange::win::list());
    let mut hwnds = vec![w.hwnd];
    hwnds.extend(menus.iter().map(|m| m.hwnd));
    let mut vues = vec![w.visible_rect()];
    vues.extend(menus.iter().map(|m| m.visible_rect()));
    // La zone désignée par son numéro de capture ou par son nom, s'il y en a une.
    let cible = match (vise, a.nom.as_deref()) {
        (Some(v), _) => match element_de_la_visee(session, w, &menus, v, &a.fenetre, out) {
            Ok(x) => Some(x),
            Err(c) => {
                out.durees.lecture = t0.elapsed();
                return c;
            }
        },
        (None, None) => None,
        (None, Some(nom)) => {
            let mot = cherche::mot_du_prefiltre(nom);
            let plat = match lire(session, w, &hwnds, mot.as_deref(), nom) {
                Ok(p) => p,
                Err(e) => {
                    out.durees.lecture = t0.elapsed();
                    out.non_fait("fenêtre illisible", [format!("échec : {e} ; rien n'a défilé")]);
                    return CODE_ECHEC;
                }
            };
            match cible_par_nom(session, &plat, nom, role, &vues, &a.fenetre, a.geste, out) {
                Ok(i) => Some((plat.lus[i].clone(), plat.elements[i].clone())),
                Err(c) => {
                    out.durees.lecture = t0.elapsed();
                    return c;
                }
            }
        }
    };
    let defilables = match lire_les_defilables(session, w, &hwnds) {
        Ok(p) => p,
        Err(e) => {
            out.durees.lecture = t0.elapsed();
            out.non_fait("fenêtre illisible", [format!("échec : {e} ; rien n'a défilé")]);
            return CODE_ECHEC;
        }
    };
    out.durees.lecture = t0.elapsed();
    let vue = w.visible_rect();
    let centre_fenetre = cherche::centre(&vue);
    let compte = |l: &Lu| defile::touche_la_vue(l, &vues);
    let j = defile::choisir_zone(&defilables.lus, cible.as_ref().map(|c| &c.0.rect), centre_fenetre, w.is_browser(), &compte);
    let zone_lu = j.map(|j| defilables.lus[j].clone());
    let point = match (&cible, &zone_lu) {
        (Some((l, _)), _) => vise.map(Vise::point).unwrap_or_else(|| defile::centre_visible(&l.rect, &vue)),
        (None, Some(z)) => defile::centre_visible(&z.rect, &vue),
        (None, None) => centre_fenetre,
    };
    out.cible = match (&cible, &zone_lu) {
        (Some(_), _) if vise.is_some() => vise.map(Vise::ligne_cible).unwrap_or_default(),
        (Some((l, _)), _) => format!("cible : {} par son nom, écran ({}, {})", l.noeud.ligne(false), point.0, point.1),
        (None, Some(z)) if w.is_browser() && z.type_id == 50030 => format!("cible : la page du navigateur, écran ({}, {})", point.0, point.1),
        (None, _) => format!("cible : la zone au centre de la fenêtre, écran ({}, {})", point.0, point.1),
    };
    out.dire(match &zone_lu {
        Some(z) => format!("zone : {} (défile par l'accessibilité, sans souris)", Maillon { type_id: z.type_id, nom: z.noeud.nom.clone(), ..Default::default() }.decrire()),
        None => format!("zone : aucune zone lisible ne défile par l'accessibilité : molette au point écran ({}, {})", point.0, point.1),
    });
    let d = Defilement {
        session,
        w,
        menus: menus.iter().map(|m| m.hwnd).collect(),
        hwnds,
        crans,
        point,
        cible: cible.map(|c| c.1),
        zone: j.map(|j| defilables.elements[j].clone()),
        cadre_vu: zone_lu.as_ref().and_then(|z| defile::intersection(&z.rect, &vue)).unwrap_or(vue),
    };
    // Première lecture de la position (au bout : rien à faire) ; elle est relue juste avant le geste.
    if deja_au_bout_rien_a_faire(d.position(), crans, out) {
        return CODE_ECHEC;
    }
    if a.sans_action {
        return essai_du_defilement(&d, out);
    }
    // Contrôle 3, comme pour les autres gestes.
    if let Err(r) = attendre_le_calme() {
        out.non_fait(r, [format!("échec : {r} : rien n'a défilé. Relance quand l'utilisateur ne s'en sert plus.")]);
        return CODE_ECHEC;
    }
    if let Some(v) = vise {
        if let Err(c) = capture_encore_valide(&v.fiche, w.hwnd, &a.fenetre, out).and_then(|()| zone_du_point_inchangee(v, &a.fenetre, out)) {
            return c;
        }
    }
    let temoin = d.temoin();
    if d.zone.is_some() {
        if let Some(code) = defiler_par_motif(&d, &temoin, out) {
            return code;
        }
    }
    defiler_a_la_molette(&d, &temoin, out)
}

/// Zone déjà au bout dans le sens demandé (position lue avant le calme, puis relue juste avant le
/// geste) : rien n'est fait (`true`, code 1).
fn deja_au_bout_rien_a_faire(position: Option<f64>, crans: i32, out: &mut Sortie) -> bool {
    if !defile::deja_au_bout(position, crans) {
        return false;
    }
    out.dire(defile::ligne_defilement(position, position));
    out.dire(defile::ligne_fin(position, crans));
    out.non_fait("fin atteinte", [format!("échec : la zone est déjà au bout vers le {} ; rien n'a défilé", if crans > 0 { "bas" } else { "haut" })]);
    true
}

/// Défilement par l'accessibilité (`ScrollPattern`). `None` : refusé avant le premier pas, rien n'a
/// bougé : la molette est essayée à la place.
fn defiler_par_motif(d: &Defilement, temoin: &Temoin, out: &mut Sortie) -> Option<i32> {
    let z = d.zone.as_ref()?;
    // Lecture de garde : déjà au bout, rien n'est annoncé ni consommé (le préavis note le geste et
    // consomme les captures de la fenêtre).
    if deja_au_bout_rien_a_faire(d.position(), d.crans, out) {
        return Some(CODE_ECHEC);
    }
    if let Err(c) = avant_le_geste(d.w.hwnd, out) {
        return Some(c);
    }
    // Vue et position relues APRÈS le préavis (il peut attendre que Sooavoice finisse d'écrire),
    // juste avant le geste : le constat ne compare pas à un « avant » périmé.
    let avant = d.vue_avant(temoin);
    let position_avant = d.position();
    if deja_au_bout_rien_a_faire(position_avant, d.crans, out) {
        return Some(CODE_ECHEC);
    }
    let t3 = Instant::now();
    let r = d.session.faire_defiler(z, d.crans);
    out.durees.geste = t3.elapsed();
    match r {
        Ok(()) => {}
        Err((0, e)) => {
            out.dire(format!("accessibilité : défilement refusé ({}) ; molette à la place", tronque(&e, 120)));
            return None;
        }
        Err((n, e)) => {
            out.en_partie = true;
            out.dire(format!("attention : défilement arrêté après {n} pas sur {} ({})", defile::pas_du_motif(d.crans), tronque(&e, 120)));
        }
    }
    let code = constat_du_defilement(d, temoin, position_avant, &avant, true, out);
    oublier_apres(out);
    out.dire("détail : défilé par l'accessibilité, sans souris ni premier plan");
    Some(if out.en_partie { CODE_ECHEC } else { code })
}

/// Défilement par la molette au point : fenêtre mise devant si la molette suit le focus, point à
/// la fenêtre, rien sous le point dont la molette changerait la valeur, dernière lecture juste
/// avant le geste ; curseur remis après le constat.
fn defiler_a_la_molette(d: &Defilement, temoin: &Temoin, out: &mut Sortie) -> i32 {
    let suit_le_focus = defile::molette_suit_le_focus(routage_de_la_molette());
    let t1 = Instant::now();
    let devant = arrange::win::foreground_hwnd();
    let deja = devant == Some(d.w.hwnd) || d.menus.iter().any(|m| Some(*m) == devant);
    if suit_le_focus && !deja {
        if !arrange::win::activate(d.w.hwnd) {
            out.durees.premier_plan = t1.elapsed();
            out.non_fait("premier plan", ["échec : la fenêtre n'a pas pu être mise au premier plan (la molette suit le focus) ; rien n'a défilé".to_string()]);
            return CODE_ECHEC;
        }
        std::thread::sleep(ATTENTE_PREMIER_PLAN);
    }
    out.durees.premier_plan = t1.elapsed();
    let chaine = match d.lire_le_point(suit_le_focus) {
        Ok(c) => c,
        Err(r) => {
            out.non_fait(r, [format!("échec : {r} ; rien n'a défilé")]);
            return CODE_ECHEC;
        }
    };
    out.dire(format!("sous le point : {}", decrire_chaine(&chaine, chaine.len().min(4).saturating_sub(1))));
    if let Some(v) = defile::valeur_sous_le_point(&chaine) {
        out.non_fait("valeur sous le point", [ligne_valeur_sous_le_point(v)]);
        return CODE_ECHEC;
    }
    if let Err(c) = avant_le_geste(d.w.hwnd, out) {
        return c;
    }
    // Vue relue après le préavis, comme le point et la position ci-dessous.
    let avant = d.vue_avant(temoin);
    // Dernière lecture du point, juste avant le geste.
    match d.lire_le_point(suit_le_focus) {
        Ok(c) if defile::meme_chaine(&chaine, &c) => {}
        Ok(_) => {
            out.non_fait("la page a changé", ["échec : la page a changé juste avant le geste ; rien n'a défilé. Relire la fenêtre puis recommencer.".to_string()]);
            return CODE_ECHEC;
        }
        Err(r) => {
            out.non_fait(r, [format!("échec : {r} ; rien n'a défilé")]);
            return CODE_ECHEC;
        }
    }
    // Position relue juste avant le geste (elle a pu bouger pendant le calme).
    let position_avant = d.position();
    if deja_au_bout_rien_a_faire(position_avant, d.crans, out) {
        return CODE_ECHEC;
    }
    let t3 = Instant::now();
    let envoye = match crate::win::souris::geste(d.point.0, d.point.1, geste_windows(GesteSouris::Defiler, d.crans), false) {
        Ok(e) => e,
        Err(e) => {
            out.durees.geste = t3.elapsed();
            oublier_apres(out);
            out.non_fait(&e.message, [format!("échec : {e} ; rien n'a défilé")]);
            return CODE_ECHEC;
        }
    };
    out.durees.geste = t3.elapsed();
    // Constat avant de rendre le curseur : la molette doit rester sur la zone pendant le regard.
    let code = constat_du_defilement(d, temoin, position_avant, &avant, false, out);
    let sur_le_point = envoye.sur_le_point;
    envoye.remettre();
    oublier_apres(out);
    out.dire(format!("détail : {}molette au point écran ({}, {}), curseur remis en place", if suit_le_focus && !deja { "fenêtre mise au premier plan (la molette suit le focus), " } else { "" }, d.point.0, d.point.1));
    if !sur_le_point {
        out.dire("attention : le curseur n'était pas sur le point juste après le geste (souris déplacée ou retenue) : la molette a pu aller ailleurs");
    }
    code
}

/// Ligne d'un refus de la molette sur une valeur (pure, testée).
fn ligne_valeur_sous_le_point(v: &str) -> String {
    format!("échec : sous le point, {v} : la molette changerait sa valeur au lieu de faire défiler ; rien n'a défilé. Désigne la zone à faire défiler par son nom, ou une autre zone.")
}

/// Constat d'un défilement : premier regard à 400 ms (toutes les preuves), second à 1 s si rien
/// n'est vu (la position seule) ; lignes « défilement », « fin atteinte », éléments entrés dans la
/// vue, puis preuves. `par_le_motif` : défilé par l'accessibilité.
fn constat_du_defilement(d: &Defilement, temoin: &Temoin, position_avant: Option<f64>, avant: &[Vu], par_le_motif: bool, out: &mut Sortie) -> i32 {
    let t4 = Instant::now();
    std::thread::sleep(PREMIER_REGARD);
    let mut c = defile::ConstatDefilement::default();
    let mut position_apres = None;
    for regard in [defile::Regard::Premier, defile::Regard::Second] {
        if regard == defile::Regard::Second {
            std::thread::sleep(SECOND_REGARD);
        }
        position_apres = d.position();
        let positions = defile::Positions { temoin: temoin.position, avant: position_avant, apres: position_apres };
        c = defile::constat_defilement(positions, &temoin.vue, avant, &d.vue(), regard, par_le_motif);
        if !c.preuves.is_empty() {
            break;
        }
    }
    out.durees.constat = t4.elapsed();
    rendre_le_defilement(&c, position_avant, position_apres, d.crans, out)
}

/// Lignes du constat d'un défilement et code de sortie (pur, testé).
fn rendre_le_defilement(c: &defile::ConstatDefilement, position_avant: Option<f64>, position_apres: Option<f64>, crans: i32, out: &mut Sortie) -> i32 {
    out.dire(defile::ligne_defilement(position_avant, position_apres));
    out.dire(defile::ligne_fin(position_apres, crans));
    if !c.entres.is_empty() {
        out.dire("entrés dans la vue :");
        out.lignes.extend(c.entres.iter().cloned());
    }
    if c.preuves.is_empty() {
        out.dire("effet non constaté : rien n'a bougé dans la zone. Le défilement a pu agir quand même (ou la zone est au bout) : relire la fenêtre avant de recommencer.");
        return CODE_ECHEC;
    }
    out.dire("constaté :");
    out.lignes.extend(c.preuves.iter().map(|l| format!("  {l}")));
    CODE_FAIT
}

/// `defiler --sans-action` : la zone, le moyen et le point, sans geste ni premier plan.
fn essai_du_defilement(d: &Defilement, out: &mut Sortie) -> i32 {
    out.non_fait = Some("essai à blanc".into());
    out.dire(match d.position() {
        Some(p) => format!("position : {p:.0} %"),
        None => "position : non lisible".to_string(),
    });
    let suit_le_focus = defile::molette_suit_le_focus(routage_de_la_molette());
    if d.zone.is_some() {
        out.dire("verdict : le défilement serait fait par l'accessibilité, sans souris ni premier plan (molette au point si elle refusait)");
        // Ce que la molette toucherait si l'accessibilité refusait dès le premier pas.
        match d.lire_le_point(false) {
            Ok(chaine) => {
                out.dire(format!("si la molette servait : sous le point écran ({}, {}) : {}", d.point.0, d.point.1, decrire_chaine(&chaine, chaine.len().min(4).saturating_sub(1))));
                if let Some(v) = defile::valeur_sous_le_point(&chaine) {
                    out.dire(format!("si la molette servait : {v} sous le point, elle serait refusée (code 1, rien ne défilerait)"));
                }
            }
            Err(r) => out.dire(format!("si la molette servait : {r} pour l'instant{}", if suit_le_focus { " (la fenêtre passerait d'abord au premier plan)" } else { "" })),
        }
        return CODE_FAIT;
    }
    match d.lire_le_point(false) {
        Ok(chaine) => {
            out.dire(format!("sous le point : {}", decrire_chaine(&chaine, chaine.len().min(4).saturating_sub(1))));
            if let Some(v) = defile::valeur_sous_le_point(&chaine) {
                out.dire(format!("verdict : {} (code 1)", ligne_valeur_sous_le_point(v)));
                return CODE_ECHEC;
            }
        }
        Err(r) => out.dire(format!("sous le point : {r} pour l'instant{}", if suit_le_focus { " (la fenêtre passerait d'abord au premier plan)" } else { "" })),
    }
    out.dire(format!(
        "verdict : le défilement serait fait par la molette au point écran ({}, {}){}",
        d.point.0,
        d.point.1,
        if suit_le_focus { ", après mise au premier plan de la fenêtre (la molette suit le focus)" } else { " (la molette va à la fenêtre sous le curseur)" }
    ));
    CODE_FAIT
}

/// Ce que la sûreté sait de la fenêtre visée, lu une fois avant le geste.
struct FenetreJugee<'a> {
    geste: GesteSouris,
    exe: &'a str,
    classe: &'a str,
    titre: &'a str,
    sensible: bool,
    presse_papiers_multiligne: &'a dyn Fn() -> bool,
    /// La cible est un point de capture (`--point`) : un conteneur sous le point ne prête pas son nom.
    par_point: bool,
}

/// Verdict sur ce qui est sous le point (pur, testé sur un bureau fictif) : nom, porteurs et cadre
/// tirés de la chaîne et du voisinage, puis `surete::juger`. Voisinage illisible ou trop grand :
/// `Err` (code 1, aucun geste) : un dialogue de suppression manqué laisserait passer un « OK ».
fn verdict_au_point(f: &FenetreJugee, chaine: &[Maillon], rang: usize, voisins: Result<Vec<Voisin>, String>, point: (i32, i32)) -> Result<Verdict, String> {
    let voisins = voisins.map_err(|e| format!("voisinage illisible ({e})"))?;
    let (nom, porteurs, cadre) = if f.par_point { cherche::contexte_d_un_point(chaine, &voisins, point, f.titre) } else { cherche::contexte_plat(chaine, &voisins, point, f.titre) };
    let voisin = cherche::texte_voisin(&voisins, point);
    Ok(surete::juger(&surete::Situation {
        geste: f.geste,
        exe: f.exe,
        classe: f.classe,
        nom: &nom,
        porteurs: &porteurs,
        cadre: &cadre,
        // Un point de capture n'a pas de cible désignée : toute la chaîne lue sous lui compte.
        mot_de_passe: if f.par_point { chaine.iter().any(|m| m.mot_de_passe) } else { cherche::mot_de_passe_sous_le_point(chaine, rang) },
        sensible: f.sensible,
        texte_voisin: voisin.as_deref(),
        presse_papiers_multiligne: f.presse_papiers_multiligne,
    }))
}

/// Dernière lecture du point, juste avant le geste (pure, testée) : la chaîne relue doit être celle
/// qui a été jugée (et, après un oui, au même endroit à 8 px près ; sans question, exactement).
/// `Err` : la raison courte et la ligne de sortie (code 1).
fn derniere_lecture(jugee: &[Maillon], relue: Result<Vec<Maillon>, &'static str>, apres_oui: bool) -> Result<(), (&'static str, String)> {
    let tol = if apres_oui { TOLERANCE_PX } else { 0 };
    match relue {
        Ok(c) if cherche::meme_lecture(jugee, &c, tol) => Ok(()),
        _ if apres_oui => Err(("la page a changé", "échec : la page a changé pendant la question, rien n'a été fait".to_string())),
        Ok(_) => Err(("la page a changé", "échec : la page a changé juste avant le geste ; rien n'a été cliqué. Relire la fenêtre puis recommencer.".to_string())),
        Err(r) => Err((r, format!("échec : {r} ; rien n'a été cliqué"))),
    }
}

/// Après le geste (ou sa tentative) : onglets oubliés de nouveau ; un échec est dit sans changer
/// le code de sortie.
fn oublier_apres(out: &mut Sortie) {
    if let Some(l) = super::ligne_de_l_oubli_apres(crate::pilot::verrou_hook::oublier_les_onglets()) {
        out.dire(l);
    }
}

/// Entrées (rôle, nom) des menus du programme apparus depuis le geste, 30 au plus.
fn entrees_des_menus_apparus(s: &uia::Session, w: &WinInfo, avant: &[WinInfo]) -> Vec<String> {
    let nouveaux: Vec<isize> = surgissantes(w, &arrange::win::list()).iter().filter(|m| !avant.iter().any(|a| a.hwnd == m.hwnd)).map(|m| m.hwnd).collect();
    if nouveaux.is_empty() {
        return Vec::new();
    }
    let Ok(p) = s.lire_a_plat(&nouveaux, None) else { return Vec::new() };
    p.lus
        .iter()
        .filter(|l| !l.hors_vue && l.noeud.role != Role::Decor && (!l.noeud.nom.trim().is_empty()) && matches!(l.noeud.role, Role::Menu | Role::Element | Role::Option | Role::Bouton | Role::Case | Role::Lien | Role::Texte))
        .take(ENTREES_MAX)
        .map(|l| format!("  {}", l.noeud.ligne(false)))
        .collect()
}

/// Lignes du constat et code de sortie (le geste est parti).
fn rendre_le_constat(vu: &ui::Effet, apparus: &[String], out: &mut Sortie) -> i32 {
    if !apparus.is_empty() {
        out.dire("menu apparu :");
        out.lignes.extend(apparus.iter().cloned());
    }
    if vu.preuves.is_empty() {
        if vu.autres.is_empty() {
            out.dire("effet non constaté : rien d'observable n'a changé. Le geste a pu agir quand même : vérifier avant de recommencer.");
        } else {
            out.dire("effet non constaté : des changements ont été vus, mais rien ne les lie au geste :");
            out.lignes.extend(vu.autres.iter().map(|l| format!("  {l}")));
            out.dire("Le geste a pu agir quand même : vérifier avant de recommencer.");
        }
        return CODE_ECHEC;
    }
    out.dire("constaté :");
    out.lignes.extend(vu.preuves.iter().map(|l| format!("  {l}")));
    if !vu.autres.is_empty() {
        out.dire("vu aussi, sans lien établi avec le geste :");
        out.lignes.extend(vu.autres.iter().map(|l| format!("  {l}")));
    }
    CODE_FAIT
}

/// `--sans-action` : ce qui serait fait, sans geste, sans premier plan, sans accord demandé. Le
/// point est lu tel qu'il est (la fenêtre peut être derrière une autre : elle passerait devant).
fn essai_a_blanc(
    s: &uia::Session,
    w: &WinInfo,
    cible: &Lu,
    el: &windows::Win32::UI::Accessibility::IUIAutomationElement,
    point: (i32, i32),
    fiche_du_point: Option<&capture::Fiche>,
    juger_au_point: &dyn Fn(&[Maillon], usize, Option<&windows::Win32::UI::Accessibility::IUIAutomationElement>) -> Result<Verdict, String>,
    out: &mut Sortie,
) -> i32 {
    out.non_fait = Some("essai à blanc".into());
    let verdict = match lire_le_point(s, w, point, el, false, fiche_du_point) {
        Ok((chaine, rang, fen)) => {
            out.dire(format!("sous le point : {}", decrire_chaine(&chaine, rang_dit(&chaine, rang, fiche_du_point.is_some()))));
            juger_au_point(&chaine, rang, fen.as_ref())
        }
        Err(r) => {
            out.dire(format!("sous le point : {r} pour l'instant (la fenêtre passerait d'abord au premier plan) ; verdict sur l'élément seul"));
            // Jugé sur la cible seule, avec le voisinage de la fenêtre.
            juger_au_point(&[cible.maillon_cible()], 0, None)
        }
    };
    let verdict = match verdict {
        Ok(v) => v,
        Err(e) => {
            out.dire(format!("verdict : {e} : le geste ne serait pas fait (code 1)"));
            return CODE_ECHEC;
        }
    };
    let (ligne, code) = ligne_du_verdict(&verdict);
    out.dire(ligne);
    code
}

/// Ligne « verdict : » de l'essai à blanc et son code (pur, testé) : 0 si le geste serait permis
/// (accord compris : il serait demandé), 3 s'il serait refusé.
fn ligne_du_verdict(v: &Verdict) -> (String, i32) {
    match v {
        Verdict::Libre => ("verdict : le geste serait fait sans question".into(), CODE_FAIT),
        Verdict::Accord { question, sans_nom, .. } => (
            format!("verdict : demanderait l'accord{} : « {} »", if *sans_nom { " (élément sans nom)" } else { "" }, question),
            CODE_FAIT,
        ),
        Verdict::Refus(l) => (format!("verdict : {l}"), CODE_REFUSE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pilot::verrou::Categorie;

    #[test]
    fn active_ne_designe_la_capture_que_devant() {
        let w = WinInfo { hwnd: 4242, pid: 77, exe: "chrome.exe".into(), title: "Rapports - Mon outil".into(), class: "Chrome_WidgetWin_1".into(), visible: true, rect: arrange::Rect::new(0, 0, 1000, 800), frame: arrange::Rect::new(0, 0, 1000, 800), normal: arrange::Rect::new(0, 0, 1000, 800), monitor: 1, ..Default::default() };
        assert!(designe_la_capture("active", &w, Some(4242)));
        assert!(!designe_la_capture("active", &w, Some(9999)), "fenêtre de la capture pas au premier plan");
        assert!(!designe_la_capture("active", &w, None));
        assert!(designe_la_capture("chrome", &w, Some(9999)));
        assert!(!designe_la_capture("outlook", &w, Some(4242)));
    }

    /// Relecture souris (B4) : la vue et la position comparées au constat sont lues après le
    /// préavis (qui peut attendre que Sooavoice finisse d'écrire), pas avant.
    #[test]
    fn defiler_lit_l_avant_apres_le_preavis() {
        let source = include_str!("mod.rs");
        for nom in ["defiler_par_motif", "defiler_a_la_molette"] {
            let d = source.find(&format!("\nfn {nom}(")).unwrap_or_else(|| panic!("{nom}"));
            let c = &source[d + 1..];
            let c = &c[..c[1..].find("\nfn ").map_or(c.len(), |i| i + 1)];
            let preavis = c.find("avant_le_geste(d.w.hwnd").unwrap_or_else(|| panic!("{nom} : pas de préavis"));
            assert!(preavis < c.find("d.vue_avant(temoin)").unwrap(), "{nom} : vue lue avant le préavis");
        }
        let d = source.find("\nfn defiler_par_motif(").unwrap();
        let c = &source[d..];
        assert!(c.find("avant_le_geste(").unwrap() < c.find("let position_avant = d.position()").unwrap());
        // Quatrième relecture (V3) : « déjà au bout » est vu une première fois avant le préavis.
        assert!(c.find("deja_au_bout_rien_a_faire(d.position(), d.crans, out)").unwrap() < c.find("avant_le_geste(").unwrap());
    }

    #[test]
    fn ligne_geste_dans_chaque_sortie() {
        assert_eq!(ligne_geste(None, false), "geste : fait");
        assert_eq!(ligne_geste(None, true), "geste : fait (en partie)");
        assert_eq!(ligne_geste(Some("la page bouge"), false), "geste : non fait (la page bouge)");
        // Ordre de la sortie : fenêtre, cible, geste, détails.
        let mut s = Sortie { cible: "cible : x".into(), ..Default::default() };
        s.non_fait("refusé", ["refusé : y".to_string()]);
        assert_eq!(s.non_fait.as_deref(), Some("refusé"));
        assert_eq!(s.lignes, ["refusé : y"]);
    }

    #[test]
    fn ligne_des_durees_lue_par_la_mesure() {
        let d = Durees { lecture: Duration::from_millis(41), premier_plan: Duration::from_micros(180_900), geste: Duration::from_millis(3), constat: Duration::from_millis(420) };
        let l = ligne_durees(&d, Duration::from_millis(1290));
        assert_eq!(l, "durées : lecture 41 ms, premier plan 180 ms, geste 3 ms, constat 420 ms, total 1290 ms");
        // Le script de mesure trouve la ligne par « dur*es : lecture » et chaque champ par
        // « <champ> (\d+) ms » : les cinq champs y sont, dans cet ordre.
        let script = include_str!("../../../../scripts/mesure-souris.ps1");
        assert!(script.contains("'dur*es : lecture *'"), "le script ne trouve plus la ligne");
        assert!(script.contains("'lecture', 'premier plan', 'geste', 'constat', 'total'"));
        assert!(script.contains("--sans-action") && script.contains("$Reel = $false"), "essai à blanc par défaut");
        let mut reste = l.as_str();
        for champ in ["lecture ", "premier plan ", "geste ", "constat ", "total "] {
            let i = reste.find(champ).unwrap_or_else(|| panic!("champ « {champ} » absent ou déplacé"));
            reste = &reste[i + champ.len()..];
            let chiffres: String = reste.chars().take_while(char::is_ascii_digit).collect();
            assert!(!chiffres.is_empty() && reste[chiffres.len()..].starts_with(" ms"), "{l}");
        }
        // La méthode de mesure nomme le script et la ligne lue.
        let mesures = include_str!("../../../../docs/MESURES.md");
        assert!(mesures.contains("scripts\\mesure-souris.ps1") && mesures.contains("durées : lecture"));
    }

    #[test]
    fn mesure_a_blanc_par_defaut() {
        // Le script de mesure ne fait de vrais gestes qu'avec « -Reel » écrit en entier avant le
        // geste : un préfixe (« -R ») ou une option du script écrite après le geste est refusé,
        // jamais lié à -Reel par PowerShell. « -Montrer » imprime la commande sans rien lancer.
        let chemin = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/mesure-souris.ps1");
        let script = include_str!("../../../../scripts/mesure-souris.ps1");
        assert!(!script.contains("ValueFromRemainingArguments"), "PowerShell lierait un préfixe de -Reel");
        let lance = |args: &[&str]| {
            let s = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", chemin, "-Exe", "x", "-Montrer"])
                .args(args)
                .output()
                .expect("powershell.exe");
            (s.status.code(), String::from_utf8_lossy(&s.stdout).into_owned())
        };
        for args in [&["clic", "active", "Retour", "-R"][..], &["clic", "active", "Retour", "-Reel"], &["-R", "clic", "active", "Retour"], &["-N", "3", "clic", "active", "Retour", "-E"]] {
            let (code, sortie) = lance(args);
            assert!(code != Some(0) && !sortie.contains("reel : True"), "{args:?} : {sortie}");
        }
        // L'exemple d'en-tête (sans -N) passe ; « --sans-action » n'est jamais ajouté deux fois ;
        // « --crans -3 » et « --role » sont transmis tels quels.
        let (code, sortie) = lance(&["clic", "active", "Retour"]);
        assert!(code == Some(0) && sortie.contains("reel : False") && sortie.contains("n : 20") && sortie.contains("commande : pilote-souris | clic | active | Retour | --sans-action"), "{sortie}");
        let (code, sortie) = lance(&["defiler", "active", "--crans", "-3", "--sans-action"]);
        assert!(code == Some(0) && sortie.lines().any(|l| l.trim_end() == "commande : pilote-souris | defiler | active | --crans | -3 | --sans-action"), "{sortie}");
        let (code, sortie) = lance(&["-Reel", "clic", "active", "Retour", "--role", "Bouton"]);
        assert!(code == Some(0) && sortie.contains("reel : True") && sortie.contains("commande : pilote-souris | clic | active | Retour | --role | Bouton") && !sortie.contains("--sans-action"), "{sortie}");
    }

    /// « sans nom » suivi, dans la même phrase (80 caractères au plus, espaces ramenés à un),
    /// de « est refusé » ou « sont refusés » : la règle qu'aucun texte ne doit dire.
    fn sans_nom_refuse(texte: &str) -> bool {
        let t = texte.split_whitespace().collect::<Vec<_>>().join(" ");
        t.match_indices("sans nom").any(|(i, m)| {
            let suite: String = t[i + m.len()..].chars().take(80).take_while(|&c| c != '.').collect();
            suite.contains("est refusé") || suite.contains("sont refusé")
        })
    }

    #[test]
    fn documentation_de_la_souris() {
        // Le guide nomme chaque geste, les trois façons de viser, l'essai à blanc et la question
        // d'un élément sans nom telle que Sooavoice la pose.
        let guide = include_str!("../../../../docs/UTILISATION.md");
        for t in ["pilote-souris", "--sans-action", "--reperes", "--numero", "--point", "--crans", "survol", "defiler", "double", "droit", "geste : non fait", "texte voisin", "aucun texte lisible autour", "Local\\sooavoice-souris"] {
            assert!(guide.contains(t), "UTILISATION.md sans « {t} »");
        }
        // La question entière, mot pour mot (espaces et sauts de ligne du guide ramenés à un
        // espace), et la fin de sa variante sans texte voisin.
        let plat = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        let guide_plat = plat(guide);
        let q = surete::question_sans_nom("chrome", Some("Rechercher"));
        assert!(guide_plat.contains(&plat(&q)), "UTILISATION.md ne cite plus la question : « {q} »");
        let q = surete::question_sans_nom("chrome", None);
        let fin = &q[q.find("dans chrome").unwrap()..];
        assert!(guide_plat.contains(fin), "UTILISATION.md ne cite plus la question sans texte voisin : « {fin} »");
        let partie = &guide[guide.find("### La souris de Claude").expect("partie « La souris de Claude »")..];
        let partie = &partie[..partie[4..].find("\n### ").map_or(partie.len(), |i| i + 4)];
        assert!(!sans_nom_refuse(partie), "un élément sans nom n'est pas refusé : l'accord est demandé");
        assert!(sans_nom_refuse("Un élément sans nom dans un navigateur est refusé.") && !sans_nom_refuse("Sans nom, il demande. Refusé est un autre mot."));
        assert!(partie.contains("1 s sans saisie") && partie.contains("3 s"), "calme de l'utilisateur");
        let archi = include_str!("../../../../docs/ARCHITECTURE.md");
        for t in ["src/win/souris.rs", "src/pilot/outils/souris/", "src/pilot/outils/reperes.rs", "ligne_durees"] {
            assert!(archi.contains(t), "ARCHITECTURE.md sans « {t} »");
        }
    }

    #[test]
    fn verdict_de_l_essai_a_blanc() {
        assert_eq!(ligne_du_verdict(&Verdict::Libre).1, CODE_FAIT);
        let (l, c) = ligne_du_verdict(&Verdict::Accord { categorie: Categorie::Envoi, question: "Je dois cliquer sur un élément sans nom dans chrome, aucun texte lisible autour. D'accord ?".into(), resume: surete::RESUME_SANS_NOM, sans_nom: true });
        assert_eq!(c, CODE_FAIT);
        assert!(l.starts_with("verdict : demanderait l'accord (élément sans nom) : « Je dois cliquer sur un élément sans nom"), "{l}");
        let (l, c) = ligne_du_verdict(&Verdict::Refus(surete::REFUS_CLIC_SIMPLE.into()));
        assert_eq!((l.as_str(), c), ("verdict : refusé : fais un clic simple ; rien n'a été fait", CODE_REFUSE));
    }

    #[test]
    fn gestes_vers_windows() {
        assert_eq!(geste_windows(GesteSouris::Clic, 0), crate::win::souris::Geste::Clic);
        assert_eq!(geste_windows(GesteSouris::Double, 0), crate::win::souris::Geste::Double);
        assert_eq!(geste_windows(GesteSouris::Droit, 0), crate::win::souris::Geste::Droit);
        assert_eq!(geste_windows(GesteSouris::Survol, 0), crate::win::souris::Geste::Survol);
        assert_eq!(geste_windows(GesteSouris::Defiler, -3), crate::win::souris::Geste::Molette(-3));
    }

    fn maillon(t: i32, n: &str, cible: bool) -> Maillon {
        Maillon { type_id: t, nom: n.into(), est_cible: cible, actionnable: matches!(t, 50000 | 50005), rect: cherche::tests_rect(), ..Default::default() }
    }

    fn jugee<'a>(geste: GesteSouris, exe: &'a str, sensible: bool) -> FenetreJugee<'a> {
        FenetreJugee { geste, exe, classe: "Chrome_WidgetWin_1", titre: "Boîte de réception - Gmail", sensible, presse_papiers_multiligne: &|| false, par_point: false }
    }

    #[test]
    fn cible_conteneur_sur_une_icone_sans_nom() {
        // Constat de relecture 1 : Claude vise le Document « Gmail » ; à son centre, une icône
        // `<svg>` sans nom dans un groupe sans nom. Ce n'est pas « Gmail » qui est cliqué : accord.
        let chaine = [maillon(50006, "", false), maillon(50026, "", false), maillon(50030, "Gmail", true)];
        let rang = cherche::rang_de_la_cible(&chaine).unwrap();
        let v = verdict_au_point(&jugee(GesteSouris::Clic, "chrome.exe", true), &chaine, rang, Ok(Vec::new()), (20, 20)).unwrap();
        assert!(matches!(v, Verdict::Accord { sans_nom: true, .. }), "{v:?}");
        // Double clic : refusé, clic simple exigé.
        let v = verdict_au_point(&jugee(GesteSouris::Double, "chrome.exe", true), &chaine, rang, Ok(Vec::new()), (20, 20)).unwrap();
        assert_eq!(v, Verdict::Refus(surete::REFUS_CLIC_SIMPLE.into()));
        // Même chaîne dans Paint (non sensible) : sans question.
        let v = verdict_au_point(&jugee(GesteSouris::Clic, "mspaint.exe", false), &chaine, rang, Ok(Vec::new()), (20, 20)).unwrap();
        assert_eq!(v, Verdict::Libre);
        // Un bouton nommé visé, son icône sous le point : jugé par le bouton, libre.
        let chaine = [maillon(50006, "", false), maillon(50000, "Exporter", true)];
        let v = verdict_au_point(&jugee(GesteSouris::Clic, "chrome.exe", true), &chaine, 1, Ok(Vec::new()), (20, 20)).unwrap();
        assert_eq!(v, Verdict::Libre);
    }

    #[test]
    fn point_de_capture_juge_sur_ce_qui_est_sous_lui() {
        let au_point = |geste, exe, sensible| FenetreJugee { par_point: true, ..jugee(geste, exe, sensible) };
        // Un canevas, une page sous le point (Document nommé « Gmail ») : rien de nommé n'est visé,
        // le nom de la page ne passe pas pour celui de la cible : accord dans Chrome.
        let chaine = [maillon(50030, "Gmail", true), maillon(50033, "Google Chrome", false)];
        let v = verdict_au_point(&au_point(GesteSouris::Clic, "chrome.exe", true), &chaine, 0, Ok(Vec::new()), (20, 20)).unwrap();
        assert!(matches!(v, Verdict::Accord { sans_nom: true, .. }), "{v:?}");
        // Le même document visé par son nom (et non par un point) : jugé par son nom.
        let v = verdict_au_point(&jugee(GesteSouris::Clic, "chrome.exe", true), &chaine, 0, Ok(Vec::new()), (20, 20)).unwrap();
        assert_eq!(v, Verdict::Libre);
        // Un dessin dans Paint : sans question.
        let toile = [maillon(50033, "Zone de dessin", true)];
        let v = verdict_au_point(&au_point(GesteSouris::Clic, "mspaint.exe", false), &toile, 0, Ok(Vec::new()), (20, 20)).unwrap();
        assert_eq!(v, Verdict::Libre);
        // Le point tombe sur un bouton « Envoyer » dans Outlook : verrouillé, accord ; double clic refusé.
        let envoyer = [maillon(50020, "Envoyer", true), maillon(50000, "Envoyer", false)];
        let v = verdict_au_point(&au_point(GesteSouris::Clic, "OUTLOOK.EXE", true), &envoyer, 0, Ok(Vec::new()), (20, 20)).unwrap();
        assert!(matches!(v, Verdict::Accord { sans_nom: false, .. }), "{v:?}");
        let v = verdict_au_point(&au_point(GesteSouris::Double, "OUTLOOK.EXE", true), &envoyer, 0, Ok(Vec::new()), (20, 20)).unwrap();
        assert_eq!(v, Verdict::Refus(surete::REFUS_CLIC_SIMPLE.into()));
        // Constat de relecture du lot 6 : un double clic sur une page ou un canevas sans nom dans
        // Chrome est refusé (clic simple exigé), comme pour une icône sans nom.
        let v = verdict_au_point(&au_point(GesteSouris::Double, "chrome.exe", true), &chaine, 0, Ok(Vec::new()), (20, 20)).unwrap();
        assert_eq!(v, Verdict::Refus(surete::REFUS_CLIC_SIMPLE.into()));
        // Un groupe sans rôle nommé « Envoyer » ou « Acheter maintenant » sous le point, dans un
        // programme qui n'est pas sensible : le nom n'est pas retiré, accord ; double clic refusé.
        for nom in ["Envoyer", "Acheter maintenant"] {
            let groupe = [maillon(50026, nom, true), maillon(50032, "Mon appli", false)];
            let v = verdict_au_point(&au_point(GesteSouris::Clic, "monappli.exe", false), &groupe, 0, Ok(Vec::new()), (20, 20)).unwrap();
            assert!(matches!(v, Verdict::Accord { sans_nom: false, .. }), "{nom} : {v:?}");
            let v = verdict_au_point(&au_point(GesteSouris::Double, "monappli.exe", false), &groupe, 0, Ok(Vec::new()), (20, 20)).unwrap();
            assert_eq!(v, Verdict::Refus(surete::REFUS_CLIC_SIMPLE.into()), "{nom}");
            // Le même groupe visé par son nom, une icône sans nom à son centre : accord aussi.
            let par_nom = [maillon(50006, "", false), maillon(50026, nom, true)];
            let v = verdict_au_point(&jugee(GesteSouris::Clic, "monappli.exe", false), &par_nom, 1, Ok(Vec::new()), (20, 20)).unwrap();
            assert!(matches!(v, Verdict::Accord { .. }), "{nom} par son nom : {v:?}");
        }
        // Un groupe au nom ordinaire hors programme sensible : sans question.
        let groupe = [maillon(50026, "Rapports", true)];
        assert_eq!(verdict_au_point(&au_point(GesteSouris::Clic, "monappli.exe", false), &groupe, 0, Ok(Vec::new()), (20, 20)).unwrap(), Verdict::Libre);
        // Preuve par les pixels : clic et double clic sur un point sans nom, jamais `droit`.
        assert!(pixels_comptent_comme_preuve(GesteSouris::Clic, true, &chaine));
        assert!(pixels_comptent_comme_preuve(GesteSouris::Double, true, &chaine));
        assert!(!pixels_comptent_comme_preuve(GesteSouris::Droit, true, &chaine));
        assert!(!pixels_comptent_comme_preuve(GesteSouris::Clic, false, &chaine));
        assert!(!pixels_comptent_comme_preuve(GesteSouris::Clic, true, &envoyer));
        // La chaîne dite : trois maillons au plus pour un point, jusqu'à la cible sinon.
        assert_eq!(rang_dit(&chaine, 0, true), 1);
        assert_eq!(rang_dit(&[maillon(50006, "", true)], 0, true), 0);
        assert_eq!(rang_dit(&[maillon(50006, "", false), maillon(50026, "", false), maillon(50000, "", false), maillon(50030, "", false)], 0, true), 2);
        assert_eq!(rang_dit(&chaine, 0, false), 0);
    }

    #[test]
    fn voisinage_illisible_aucun_geste() {
        // Constat de relecture 2 : voisinage en échec ou trop grand : pas de verdict, code 1.
        let chaine = [maillon(50000, "OK", true)];
        let e = verdict_au_point(&jugee(GesteSouris::Clic, "mspaint.exe", false), &chaine, 0, Err("délai dépassé".into()), (20, 20)).unwrap_err();
        assert_eq!(e, "voisinage illisible (délai dépassé)");
        // Lu en entier, un dialogue de suppression définitive rend le « OK » verrouillé.
        let voisins = vec![Voisin { role: Role::Texte, nom: "Supprimer définitivement ces 3 éléments ?".into(), rect: cherche::tests_rect() }];
        let v = verdict_au_point(&jugee(GesteSouris::Clic, "mspaint.exe", false), &chaine, 0, Ok(voisins), (20, 20)).unwrap();
        assert!(matches!(v, Verdict::Accord { sans_nom: false, .. }), "{v:?}");
    }

    #[test]
    fn derniere_lecture_avant_le_geste() {
        let jugee = vec![maillon(50006, "", false), maillon(50000, "Envoyer", true)];
        assert_eq!(derniere_lecture(&jugee, Ok(jugee.clone()), false), Ok(()));
        // Oui puis élément déplacé de 9 px : code 1, rien n'est fait.
        let mut bouge = jugee.clone();
        bouge[1].rect = arrange::Rect::new(bouge[1].rect.left, bouge[1].rect.top + 9, bouge[1].rect.right, bouge[1].rect.bottom + 9);
        let (r, l) = derniere_lecture(&jugee, Ok(bouge.clone()), true).unwrap_err();
        assert_eq!((r, l.as_str()), ("la page a changé", "échec : la page a changé pendant la question, rien n'a été fait"));
        // À 8 px après un oui : toléré ; sans question, même 1 px refuse.
        let mut peu = jugee.clone();
        peu[1].rect = arrange::Rect::new(peu[1].rect.left, peu[1].rect.top + 1, peu[1].rect.right, peu[1].rect.bottom + 1);
        assert_eq!(derniere_lecture(&jugee, Ok(peu.clone()), true), Ok(()));
        assert!(derniere_lecture(&jugee, Ok(peu), false).unwrap_err().1.contains("juste avant le geste"));
        // Un dialogue surgi : premier plan perdu, code 1 avec sa raison ; après un oui, la sortie
        // du contrôle 10 (la page a changé pendant la question).
        let (r, l) = derniere_lecture(&jugee, Err("la fenêtre au premier plan n'est pas celle visée"), false).unwrap_err();
        assert_eq!(r, "la fenêtre au premier plan n'est pas celle visée");
        assert!(l.contains("rien n'a été cliqué"), "{l}");
        assert_eq!(derniere_lecture(&jugee, Err("quelque chose cache l'élément"), true).unwrap_err().0, "la page a changé");
        // Autre élément sous le point.
        assert!(derniere_lecture(&jugee, Ok(vec![maillon(50000, "Supprimer", true)]), false).is_err());
    }

    #[test]
    fn candidat_avec_son_porteur() {
        let l = Lu { noeud: ui::Noeud { repere: 0, profondeur: 0, role: Role::Texte, nom: "Exporter".into(), valeur: None, desactive: false, mot_de_passe: false, coche: false, selectionne: false, actionnable: false, a_valeur: false }, type_id: 50020, rect: arrange::Rect::new(10, 10, 50, 30), hors_vue: false, focus: false, defilable: false };
        let sans = ligne_candidat(&l, None);
        assert!(sans.ends_with(" écran (30, 20)") && !sans.contains(" dans "), "{sans}");
        let avec = ligne_candidat(&l, Some("Lien « Rapport »"));
        assert!(avec.contains(" dans Lien « Rapport » écran (30, 20)"), "{avec}");
    }

    fn arguments(l: &[&str]) -> Result<SourisArgs, clap::Error> {
        use clap::Parser;
        #[derive(Parser)]
        struct C {
            #[command(flatten)]
            a: SourisArgs,
        }
        let mut v = vec!["x"];
        v.extend_from_slice(l);
        C::try_parse_from(v).map(|c| c.a)
    }

    #[test]
    fn souris_dans_la_ligne_de_commande() {
        let a = arguments(&["double", "chrome", "Exporter", "--role", "Bouton", "--sans-action"]).unwrap();
        assert_eq!((a.geste, a.fenetre.as_str(), a.nom.as_deref(), a.role.as_deref(), a.sans_action, a.crans), (GesteSouris::Double, "chrome", Some("Exporter"), Some("Bouton"), true, None));
        let a = arguments(&["clic", "active", "OK"]).unwrap();
        assert!(!a.sans_action && a.role.is_none() && a.geste == GesteSouris::Clic);
        assert_eq!(arguments(&["droit", "code", "Terminal"]).unwrap().geste, GesteSouris::Droit);
        assert_eq!(arguments(&["survol", "chrome", "Menu"]).unwrap().geste, GesteSouris::Survol);
        // Défilement : zone facultative, crans négatifs lus comme un nombre.
        let a = arguments(&["defiler", "chrome", "--crans", "-3"]).unwrap();
        assert_eq!((a.geste, a.nom.as_deref(), a.crans), (GesteSouris::Defiler, None, Some(-3)));
        let a = arguments(&["defiler", "outlook", "Messages", "--crans", "5", "--sans-action"]).unwrap();
        assert_eq!((a.nom.as_deref(), a.crans, a.sans_action), (Some("Messages"), Some(5), true));
        // Hors v1 : milieu ; une seule cible ; pas de --n.
        assert!(arguments(&["milieu", "chrome", "Menu"]).is_err());
        assert!(arguments(&["clic", "chrome", "A", "B"]).is_err());
        assert!(arguments(&["clic", "chrome", "A", "--n", "3"]).is_err(), "pas de --n en v1");
        assert!(arguments(&["defiler", "chrome", "--crans", "beaucoup"]).is_err());
    }

    #[test]
    fn arguments_valides() {
        let ok = |l: &[&str]| valider(&arguments(l).unwrap());
        assert_eq!(ok(&["clic", "chrome", "OK"]), Ok(()));
        assert_eq!(ok(&["defiler", "chrome", "--crans", "3"]), Ok(()));
        assert_eq!(ok(&["defiler", "chrome", "Messages", "--role", "Liste", "--crans", "-15"]), Ok(()));
        // Nom exigé pour tout geste sauf defiler (code 2).
        for g in ["clic", "double", "droit", "survol"] {
            assert!(ok(&[g, "chrome"]).unwrap_err().contains("un nom d'élément est exigé"), "{g}");
            assert!(ok(&[g, "chrome", "  "]).is_err(), "{g}");
            assert!(ok(&[g, "chrome", "OK", "--crans", "2"]).unwrap_err().contains("--crans ne sert qu'à defiler"), "{g}");
        }
        // Crans absents, nuls ou hors bornes.
        assert!(ok(&["defiler", "chrome"]).unwrap_err().contains("exige --crans"));
        for n in ["0", "16", "-16"] {
            assert!(ok(&["defiler", "chrome", "--crans", n]).unwrap_err().contains("de -15 à 15, sans zéro"), "{n}");
        }
        assert!(ok(&["defiler", "chrome", "", "--crans", "2"]).unwrap_err().contains("nom de zone vide"));
        assert!(ok(&["defiler", "chrome", "--role", "Liste", "--crans", "2"]).unwrap_err().contains("--role"));
        // Première ligne de sortie.
        assert_eq!(cible_demandee(&arguments(&["defiler", "chrome", "--crans", "2"]).unwrap()), "cible : la zone visible de la fenêtre");
        assert_eq!(cible_demandee(&arguments(&["survol", "chrome", "Menu"]).unwrap()), "cible : « Menu » (par son nom)");
    }

    #[test]
    fn arguments_par_numero_de_capture() {
        let png = r"C:\t\sooavoice-pilote-ecran\ecran-20261221-101502-118.png";
        let a = arguments(&["clic", "chrome", "--capture", png, "--numero", "12", "--sans-action"]).unwrap();
        assert_eq!((a.nom.as_deref(), a.numero, a.capture.as_deref().map(|p| p.to_string_lossy().to_string())), (None, Some(12), Some(png.to_string())));
        assert_eq!(valider(&a), Ok(()));
        assert_eq!(cible_demandee(&a), "cible : numéro de capture [12] de ecran-20261221-101502-118.png");
        for g in ["double", "droit", "survol"] {
            assert_eq!(valider(&arguments(&[g, "chrome", "--capture", png, "--numero", "1"]).unwrap()), Ok(()), "{g}");
        }
        assert_eq!(valider(&arguments(&["defiler", "chrome", "--capture", png, "--numero", "3", "--crans", "-2"]).unwrap()), Ok(()));
        // Une seule façon de viser : nom ou numéro ; --capture et --numero vont ensemble ; pas de --role.
        assert!(arguments(&["clic", "chrome", "OK", "--capture", png, "--numero", "1"]).is_err());
        assert!(arguments(&["clic", "chrome", "--capture", png]).is_err());
        assert!(arguments(&["clic", "chrome", "--numero", "1"]).is_err());
        assert!(arguments(&["clic", "chrome", "--capture", png, "--numero", "1", "--role", "Bouton"]).is_err());
        assert!(arguments(&["clic", "chrome", "--capture", png, "--numero", "-1"]).is_err());
        assert!(valider(&arguments(&["clic", "chrome", "--capture", png, "--numero", "0"]).unwrap()).unwrap_err().contains("commence à 1"));
        assert!(valider(&arguments(&["clic", "chrome", "--capture", png, "--numero", "1", "--crans", "2"]).unwrap()).unwrap_err().contains("--crans ne sert qu'à defiler"));
    }

    #[test]
    fn arguments_par_point_de_capture() {
        let png = r"C:\t\sooavoice-pilote-ecran\ecran-20261221-101502-118.png";
        let a = arguments(&["clic", "paint", "--capture", png, "--point", "812,344"]).unwrap();
        assert_eq!((a.point.as_deref(), a.numero, a.nom.as_deref()), (Some("812,344"), None, None));
        assert_eq!(valider(&a), Ok(()));
        assert_eq!(cible_demandee(&a), "cible : point 812,344 de ecran-20261221-101502-118.png");
        for g in ["double", "droit", "survol"] {
            assert_eq!(valider(&arguments(&[g, "paint", "--capture", png, "--point", "1,2", "--sans-action"]).unwrap()), Ok(()), "{g}");
        }
        assert_eq!(valider(&arguments(&["defiler", "paint", "--capture", png, "--point", "1,2", "--crans", "3"]).unwrap()), Ok(()));
        // Une seule visée : point et numéro, point et nom, point sans capture, point et --role.
        assert!(arguments(&["clic", "paint", "--capture", png, "--point", "1,2", "--numero", "3"]).is_err());
        assert!(arguments(&["clic", "paint", "OK", "--capture", png, "--point", "1,2"]).is_err());
        assert!(arguments(&["clic", "paint", "--point", "1,2"]).is_err());
        assert!(arguments(&["clic", "paint", "--capture", png, "--point", "1,2", "--role", "Bouton"]).is_err());
        // Mal écrit : code 2 (valider), négatif lu puis refusé hors de l'image plus loin.
        for p in ["812", "a,b", "1;2"] {
            assert!(valider(&arguments(&["clic", "paint", "--capture", png, "--point", p]).unwrap()).unwrap_err().contains("--point attend x,y"), "{p}");
        }
        assert_eq!(valider(&arguments(&["clic", "paint", "--capture", png, "--point", "-3,4"]).unwrap()), Ok(()));
    }

    #[test]
    fn dossiers_de_l_utilisateur_fiables() {
        // Défaut G : réglages et témoin Freefall lus dans le dossier de l'utilisateur (dossier connu
        // de Windows), et aussi dans celui de la variable s'il diffère.
        use crate::types::PilotSettings;
        use std::path::PathBuf;
        let connu = PathBuf::from(r"C:\Users\u\AppData\Local");
        assert_eq!(dossiers_a_lire(Some(connu.clone()), Some(PathBuf::from("c:/users/U/AppData/Local/"))), [connu.clone()]);
        assert_eq!(dossiers_a_lire(Some(connu.clone()), Some(PathBuf::from(r"C:\vide"))), [connu.clone(), PathBuf::from(r"C:\vide")]);
        assert_eq!(dossiers_a_lire(None, Some(PathBuf::from(r"C:\x"))), [PathBuf::from(r"C:\x")]);
        assert!(dossiers_a_lire(None, None).is_empty());
        // Témoin dans le dossier de l'application seul : une variable détournée ne le cache pas.
        let racine = std::env::temp_dir().join(format!("sooavoice-souris-g-{}", std::process::id()));
        let (app, vide) = (racine.join("app"), racine.join("vide"));
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(&vide).unwrap();
        std::fs::write(app.join(crate::pilot::freefall::FICHIER_TEMOIN), "12 34 5\n").unwrap();
        assert!(freefall_dans(&[app.clone(), vide.clone()], |p| p == 34));
        assert!(freefall_dans(&[vide.clone(), app.clone()], |p| p == 34));
        assert!(!freefall_dans(std::slice::from_ref(&vide), |_| true));
        assert!(!freefall_dans(&[app.clone(), vide.clone()], |_| false));
        assert!(freefall_dans(&[], |_| false), "aucun dossier sûr : en cours");
        let _ = std::fs::remove_dir_all(&racine);
        // Réglages : une configuration choisie par la commande peut en ajouter, jamais en retirer.
        let vraie = PilotSettings { toujours_demander_apps: vec!["banque.exe".into()], titres_messagerie: vec!["Gmail".into()], ..PilotSettings::default() };
        let choisie = PilotSettings { toujours_demander_apps: Vec::new(), titres_messagerie: vec!["gmail".into(), "Signal".into()], ..PilotSettings::default() };
        let (apps, titres) = unir_reglages(&[vraie, choisie]);
        assert_eq!((apps, titres), (vec!["banque.exe".to_string()], vec!["Gmail".to_string(), "Signal".to_string()]));
        let d = PilotSettings::default();
        assert_eq!(unir_reglages(&[]), (d.toujours_demander_apps, d.titres_messagerie));
    }

    #[test]
    fn conseil_hors_de_la_vue() {
        // Défaut D : une fenêtre réduite n'a jamais le conseil de défiler.
        let clic = GesteSouris::Clic;
        assert_eq!(que_faire_si_reduite(false, false, false, clic, false), Reduite::Non);
        assert_eq!(que_faire_si_reduite(false, true, true, clic, true), Reduite::Non);
        assert_eq!(que_faire_si_reduite(true, false, false, clic, false), Reduite::Afficher, "le vrai geste l'affiche");
        assert_eq!(que_faire_si_reduite(true, false, false, GesteSouris::Double, false), Reduite::Afficher);
        assert_eq!(que_faire_si_reduite(true, false, false, GesteSouris::Droit, false), Reduite::Afficher);
        // Défaut D, suite : ni survol ni défilement (pas de premier plan), ni fenêtre sensible
        // (jamais affichée avant l'accord) : rien n'est affiché.
        for (geste, sensible) in [(GesteSouris::Survol, false), (GesteSouris::Defiler, false), (clic, true), (GesteSouris::Survol, true)] {
            match que_faire_si_reduite(true, false, false, geste, sensible) {
                Reduite::Refus(l) => assert!(l.contains("réduite") && l.contains("rien n'a été fait") && !l.to_lowercase().contains("défiler"), "{l}"),
                autre => panic!("{autre:?}"),
            }
        }
        assert!(matches!(que_faire_si_reduite(true, false, false, clic, true), Reduite::Refus(l) if l.contains("sensible")));
        let r = arrange::win::Reduction { reduite: true, rouvrira_agrandie: Some(false) };
        assert!(ligne_de_remise(true, false, r, Some(7), Some(7), 3).contains("rendue comme avant") && ligne_de_remise(true, false, arrange::win::Reduction { reduite: false, ..r }, Some(7), Some(7), 3).starts_with("attention"));
        for (sans_action, capture) in [(true, false), (true, true), (false, true)] {
            match que_faire_si_reduite(true, sans_action, capture, clic, false) {
                Reduite::Refus(l) => {
                    assert!(l.contains("réduite") && l.contains("rien n'a été fait") && !l.to_lowercase().contains("défiler"), "{l}");
                    assert!(if capture { l.contains("capture") } else { l.contains("sans --sans-action") }, "{l}");
                }
                autre => panic!("{autre:?}"),
            }
        }
        assert!(LIGNE_REDUITE_NON_AFFICHEE.contains("rien n'a été fait") && !LIGNE_REDUITE_NON_AFFICHEE.contains("défiler"));
        // Défaut E : plusieurs homonymes, conseil de la capture numérotée puis --numero.
        assert_eq!(
            conseil_ambigu(GesteSouris::Clic, "chrome", false),
            "Préciser le nom ou --role, ou désigner le bon sur une capture numérotée : pilote-ecran --reperes --fenetre chrome, puis pilote-souris clic chrome --capture <image> --numero <k> (l'image de la ligne « image : », le numéro [k] du bon élément)."
        );
        let d = conseil_ambigu(GesteSouris::Defiler, "Boîte de réception", false);
        assert!(d.contains("--fenetre \"Boîte de réception\", puis pilote-souris defiler \"Boîte de réception\" --capture <image> --numero <k> --crans <n>"), "{d}");
        assert!(conseil_ambigu(GesteSouris::Droit, "x", false).contains("pilote-souris droit x --capture"));
        // Fenêtre réduite de nouveau : le conseil dit d'abord de la faire afficher.
        let r = conseil_ambigu(GesteSouris::Clic, "excel", true);
        assert!(r.contains("réduite de nouveau") && r.contains("demande d'abord à l'utilisateur de l'afficher") && r.contains("pilote-ecran --reperes --fenetre excel"), "{r}");
        assert_eq!(conseil_hors_vue("chrome"), "Fais défiler la fenêtre : pilote-souris defiler chrome --crans 3 (négatif : vers le haut), puis relance.");
        assert!(conseil_hors_vue("Boîte de réception").contains("defiler \"Boîte de réception\" --crans 3"));
    }

    #[test]
    fn sortie_du_survol() {
        let mut s = Sortie::default();
        assert_eq!(rendre_le_survol(true, &["  Menu « Ouvrir »".to_string()], &mut s), CODE_FAIT);
        assert_eq!(s.lignes, ["constaté :", "  le curseur est sur l'élément", "apparu :", "  Menu « Ouvrir »"]);
        let mut s = Sortie::default();
        assert_eq!(rendre_le_survol(true, &[], &mut s), CODE_FAIT);
        assert!(s.lignes[2].starts_with("apparu : rien de nommé"));
        let mut s = Sortie::default();
        assert_eq!(rendre_le_survol(false, &[], &mut s), CODE_ECHEC);
        assert!(s.lignes[0].starts_with("effet non constaté"));
        // La ligne « geste : » reste « fait » : le geste est parti.
        assert_eq!(ligne_geste(s.non_fait.as_deref(), s.en_partie), "geste : fait");
    }

    #[test]
    fn sortie_du_defilement() {
        let mut s = Sortie::default();
        let c = defile::ConstatDefilement { preuves: vec!["position de la zone : 40 % → 65 %".into()], entres: vec!["  Lien « Suivant »".into()] };
        assert_eq!(rendre_le_defilement(&c, Some(40.0), Some(65.0), 3, &mut s), CODE_FAIT);
        assert_eq!(s.lignes, ["défilement : 40 % → 65 %", "fin atteinte : non", "entrés dans la vue :", "  Lien « Suivant »", "constaté :", "  position de la zone : 40 % → 65 %"]);
        let mut s = Sortie::default();
        assert_eq!(rendre_le_defilement(&defile::ConstatDefilement::default(), None, None, -2, &mut s), CODE_ECHEC);
        assert!(s.lignes[1].starts_with("fin atteinte : inconnue") && s.lignes[2].starts_with("effet non constaté"), "{:?}", s.lignes);
        assert_eq!(ligne_valeur_sous_le_point("une liste déroulante"), "échec : sous le point, une liste déroulante : la molette changerait sa valeur au lieu de faire défiler ; rien n'a défilé. Désigne la zone à faire défiler par son nom, ou une autre zone.");
    }

    #[test]
    fn chaine_decrite() {
        let m = |t: i32, n: &str| Maillon { type_id: t, nom: n.into(), ..Default::default() };
        let c = [m(50006, ""), m(50000, ""), m(50005, "Exporter le rapport"), m(50030, "Page")];
        assert_eq!(decrire_chaine(&c, 2), "Image « » dans Bouton « » dans Lien « Exporter le rapport »");
    }

    #[test]
    fn fenetre_titree_infobulle_par_le_type() {
        // Relecture : infobulle WinUI dans une fenêtre titrée « PopupHost » (Xaml_WindowedPopupClass) :
        // son type lu (50022, ou une enveloppe qui en porte une) en fait une infobulle, jamais une preuve.
        assert!(titree_infobulle("Xaml_WindowedPopupClass", Some(ui::TYPE_INFOBULLE)));
        assert!(titree_infobulle("Qt5QWindowToolTipSaveBits", ui::type_d_infobulle(Some(50033), &[ui::TYPE_INFOBULLE])));
        assert!(titree_infobulle("tooltips_class32", None));
        // Un dialogue au type lu (fenêtre 50032) ou illisible : jugé par sa classe, il reste une preuve.
        assert!(!titree_infobulle("#32770", Some(50032)));
        assert!(!titree_infobulle("#32770", None));
        // Au constat : la fenêtre titrée surgie qui est une infobulle ne prouve rien.
        let f = |h: isize, infobulle: bool| ui::FenetreVue { hwnd: h, pid: 5, libelle: format!("p « {h} »"), infobulle };
        let avant = ui::Instantane { titre: Some("Paramètres".into()), fenetres: vec![f(1, false)], ..Default::default() };
        let bulle = ui::Instantane { fenetres: vec![f(1, false), f(9, titree_infobulle("Xaml_WindowedPopupClass", Some(ui::TYPE_INFOBULLE)))], ..avant.clone() };
        assert!(ui::constat(&avant, &avant, &bulle, 5).preuves.is_empty());
        let dialogue = ui::Instantane { fenetres: vec![f(1, false), f(9, titree_infobulle("#32770", None))], ..avant.clone() };
        assert!(!ui::constat(&avant, &avant, &dialogue, 5).preuves.is_empty());
    }

    #[test]
    fn surgissante_au_type_illisible_sans_preuve() {
        // Relecture A : infobulle de Chromium sans titre (classe des menus), type UI Automation
        // illisible (délai, fenêtre fugace) : « inconnue », jamais une preuve.
        let (l, sans_preuve) = surgissante_vue("Chrome_WidgetWin_1", None, "chrome.exe");
        assert!(sans_preuve && l.contains("inconnue") && !l.contains("menu"), "{l}");
        assert_eq!(surgissante_vue("Chrome_WidgetWin_1", Some(ui::TYPE_INFOBULLE), "chrome.exe"), ("infobulle de chrome.exe".to_string(), true));
        assert_eq!(surgissante_vue("tooltips_class32", None, ""), ("infobulle de ?".to_string(), true));
        // Un type lu qui n'est pas celui d'une infobulle (menu 50009) : un menu, qui prouve.
        assert_eq!(surgissante_vue("Chrome_WidgetWin_1", Some(50009), "chrome.exe"), ("menu ou liste de chrome.exe".to_string(), false));
        // Au constat : apparue ou fermée, elle ne compte pas en preuve.
        let (libelle, infobulle) = surgissante_vue("Chrome_WidgetWin_1", None, "chrome.exe");
        let vue = ui::FenetreVue { hwnd: 9, pid: 5, libelle, infobulle };
        let base = ui::Instantane { titre: Some("Page".into()), ..Default::default() };
        let avec = ui::Instantane { fenetres: vec![vue], ..base.clone() };
        for (avant, apres) in [(&base, &avec), (&avec, &base)] {
            let e = ui::constat(avant, avant, apres, 5);
            assert!(e.preuves.is_empty(), "{e:?}");
            assert!(e.autres.iter().any(|a| a.contains("inconnue") && a.contains("dans le doute")), "{e:?}");
        }
    }

    #[test]
    fn remise_en_reduction_et_premier_plan() {
        // Relecture D : le premier plan n'est rendu que s'il est resté à la fenêtre réduite (3) ou à
        // aucune ; une fenêtre prise entre-temps par l'utilisateur (8) n'est pas reprise.
        assert!(rendre_le_premier_plan(Some(7), Some(3), 3));
        assert!(rendre_le_premier_plan(Some(7), None, 3));
        assert!(!rendre_le_premier_plan(Some(7), Some(7), 3));
        assert!(!rendre_le_premier_plan(Some(7), Some(8), 3));
        assert!(!rendre_le_premier_plan(None, Some(3), 3));
        assert!(!rendre_le_premier_plan(Some(3), Some(3), 3));
        // « Rendue comme avant » seulement si c'est vrai.
        use arrange::win::Reduction;
        let reduite = Reduction { reduite: true, rouvrira_agrandie: Some(false) };
        let pas_reduite = Reduction { reduite: false, rouvrira_agrandie: Some(false) };
        let remise = |devant, apres| ligne_de_remise(true, false, reduite, devant, apres, 3);
        assert!(remise(Some(7), Some(7)).contains("rendue comme avant"));
        let reste = remise(Some(7), Some(3));
        assert!(reste.starts_with("attention") && reste.contains("encore le premier plan") && !reste.contains("comme avant"), "{reste}");
        let autre = remise(Some(7), Some(8));
        assert!(autre.contains("n'est plus celui d'avant") && !autre.contains("comme avant"), "{autre}");
        assert!(!remise(Some(7), None).contains("comme avant"));
        // Premier plan d'avant illisible, et illisible après : ne pas dire « rendu à la fenêtre d'avant ».
        let inconnu = remise(None, None);
        assert!(!inconnu.contains("comme avant") && !inconnu.contains("rendu à la fenêtre d'avant") && inconnu.contains("pas pu être lu"), "{inconnu}");
        assert!(ligne_de_remise(true, false, pas_reduite, Some(7), Some(7), 3).starts_with("attention"));
        // Relecture, ligne 142 : agrandie avant sa réduction, « se rouvrira agrandie » et « comme
        // avant » seulement si le placement relu après la remise le dit.
        let agrandie = ligne_de_remise(true, true, Reduction { reduite: true, rouvrira_agrandie: Some(true) }, Some(7), Some(7), 3);
        assert!(agrandie.contains("rendue comme avant") && agrandie.contains("se rouvrira agrandie (placement relu)"), "{agrandie}");
        for relu in [Some(false), None] {
            let l = ligne_de_remise(true, true, Reduction { reduite: true, rouvrira_agrandie: relu }, Some(7), Some(7), 3);
            assert!(!l.contains("comme avant") && !l.contains("se rouvrira agrandie") && l.contains("attention : elle était agrandie"), "{l}");
        }
        // Relecture, ligne 859 : jamais affichée, jamais « affichée le temps de la lecture ».
        for (devant, apres) in [(Some(7), Some(7)), (None, None), (Some(7), Some(8)), (Some(7), Some(3))] {
            let l = ligne_de_remise(false, false, reduite, devant, apres, 3);
            assert!(!l.contains("affichée le temps de la lecture") && !l.contains("comme avant") && !l.contains("premier plan rendu") && l.contains("n'a pas pu être affichée"), "{l}");
        }
        let l = ligne_de_remise(false, false, pas_reduite, Some(7), Some(7), 3);
        assert!(l.starts_with("attention") && !l.contains("affichée le temps de la lecture"), "{l}");
        // Affichage : une fenêtre agrandie avant sa réduction, rendue en taille normale, le dit.
        use arrange::win::Affichage;
        let normale = Affichage { affichee: true, agrandie_avant: true, agrandie: false };
        assert!(ligne_d_affichage(normale, Some(7), Some(7), 3).contains("taille normale"));
        assert!(!ligne_d_affichage(normale, Some(7), Some(7), 3).contains("se rouvrira agrandie"), "pas de promesse avant d'avoir relu le placement");
        assert!(ligne_d_affichage(Affichage { affichee: true, agrandie_avant: true, agrandie: true }, Some(7), Some(7), 3).contains("à sa place d'avant"));
        assert!(ligne_d_affichage(Affichage { affichee: true, agrandie_avant: false, agrandie: false }, Some(7), Some(7), 3).contains("à sa place d'avant"));
        // Relecture, ligne 164 : « sans changer le premier plan » seulement s'il a été relu inchangé.
        for a in [normale, Affichage { affichee: true, agrandie_avant: false, agrandie: false }] {
            assert!(ligne_d_affichage(a, Some(7), Some(7), 3).contains("sans changer le premier plan (relu)"));
            for (devant, apres) in [(Some(7), Some(3)), (None, Some(3)), (Some(7), Some(8)), (Some(7), None), (None, None), (None, Some(7))] {
                let l = ligne_d_affichage(a, devant, apres, 3);
                assert!(!l.contains("sans changer le premier plan"), "{l}");
            }
            assert!(ligne_d_affichage(a, Some(7), Some(3), 3).contains("attention : elle a pris le premier plan"));
            assert!(ligne_d_affichage(a, Some(7), Some(8), 3).contains("attention : le premier plan n'est plus celui d'avant"));
            assert!(ligne_d_affichage(a, Some(7), None, 3).contains("n'a pas pu être relu"));
            assert!(ligne_d_affichage(a, None, Some(7), 3).contains("n'avait pas pu être lu"));
            assert!(!ligne_d_affichage(a, None, Some(3), 3).contains("elle a pris le premier plan"), "premier plan d'avant inconnu : pas d'affirmation");
        }
    }
}

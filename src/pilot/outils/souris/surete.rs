//! `pilote-souris`, partie pure de la sûreté : refus propres à la souris, verrou des gestes sur
//! l'élément relu, accord pour un élément sans nom, calme de l'utilisateur, premier plan et point,
//! textes de sortie des refus, constat limité. Testé sur un bureau fictif.

use std::time::Duration;

use super::super::super::arrange::Rect;
use super::super::ui::{self, Effet, Instantane};
use super::super::{Categorie, GesteSouris, categorie_du_cadre, geste_verrouille_dans, tronque};
use crate::voicecmd::normalize;

/// Résumé d'un accord pour un élément verrouillé (journal de l'application).
pub const RESUME_VERROUILLE: &str = "geste de souris verrouillé (pilote-souris)";
/// Résumé d'un accord pour un élément sans nom.
pub const RESUME_SANS_NOM: &str = "élément sans nom (pilote-souris)";

/// Sortie, mot pour mot, d'un accord non donné pour un élément sans nom.
pub const REFUS_SANS_NOM: &str = "refusé : accord non donné pour un élément sans nom ; rien n'a été fait. Ne le fais par aucun autre moyen, ni par Freefall, ni par clic par référence, ni par script, et dis-le à l'utilisateur.";
/// Sortie, mot pour mot, d'un double clic sur un élément verrouillé ou sans nom en contexte sensible.
pub const REFUS_CLIC_SIMPLE: &str = "refusé : fais un clic simple ; rien n'a été fait";

/// Sortie de tous les autres codes 3, mot pour mot.
pub fn sortie_refus(motif: &str) -> String {
    format!("refusé : {motif} ; rien n'a été fait, ne le fais par aucun autre moyen.")
}

/// Éditeurs dont le terminal intégré n'est pas reconnu par `foreground::is_terminal` : un clic
/// droit y colle, et un collage de plusieurs lignes y exécute des commandes.
const EDITEURS_A_TERMINAL: &[&str] = &[
    "code", "code - insiders", "cursor", "windsurf", "idea64", "idea", "pycharm64", "pycharm", "webstorm64", "rider64", "clion64", "goland64", "phpstorm64",
    "rubymine64", "datagrip64", "studio64", "fleet",
];

/// Programme sans « .exe » (casse gardée) ; vide : « cette fenêtre ».
pub fn programme_dit(exe: &str) -> String {
    let p = exe.trim();
    let nu = if p.len() > 4 && p.is_char_boundary(p.len() - 4) && p[p.len() - 4..].eq_ignore_ascii_case(".exe") { &p[..p.len() - 4] } else { p };
    if nu.is_empty() { "cette fenêtre".to_string() } else { nu.to_string() }
}

/// Question pour un élément sans nom, construite par Sooavoice seul : le programme et le texte
/// voisin qu'il a lus (jamais un texte venu de Claude).
pub fn question_sans_nom(programme: &str, texte_voisin: Option<&str>) -> String {
    let p = programme_dit(programme);
    match texte_voisin.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => format!("Je dois cliquer sur un élément sans nom dans {p}, près de « {} ». D'accord ?", tronque(t, super::cherche::VOISIN_MAX_CARACTERES)),
        None => format!("Je dois cliquer sur un élément sans nom dans {p}, aucun texte lisible autour. D'accord ?"),
    }
}

/// Fenêtre sensible pour un élément sans nom : navigateur, messagerie, application du Store,
/// programme illisible (`PROGRAMMES_SENSIBLES` du verrou), ou un programme de
/// `toujours_demander_apps`, ou un titre qui contient un mot de `titres_messagerie`.
pub fn fenetre_sensible(exe: &str, titre: &str, toujours_demander: &[String], titres_messagerie: &[String]) -> bool {
    crate::pilot::verrou::programme_sensible(exe) || crate::pilot::confirm::exe_in(exe, toujours_demander) || crate::pilot::confirm::messaging_title(titre, titres_messagerie).is_some()
}

/// Ce que la sûreté sait du geste, lu par Sooavoice au moment du geste.
pub struct Situation<'a> {
    pub geste: GesteSouris,
    /// Programme de la fenêtre (« chrome.exe »).
    pub exe: &'a str,
    /// Classe de la fenêtre (terminaux).
    pub classe: &'a str,
    /// Nom de l'élément vu sous le point.
    pub nom: &'a str,
    pub porteurs: &'a [String],
    pub cadre: &'a [String],
    /// Un champ mot de passe sous le point (ou la cible).
    pub mot_de_passe: bool,
    /// Fenêtre sensible (`fenetre_sensible`).
    pub sensible: bool,
    /// Texte voisin lu autour du point (`cherche::texte_voisin`).
    pub texte_voisin: Option<&'a str>,
    /// Le presse-papiers contient un texte de plusieurs lignes (lu seulement si besoin).
    pub presse_papiers_multiligne: &'a dyn Fn() -> bool,
}

/// Verdict de la sûreté sur le geste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Libre,
    /// Un oui à voix haute est exigé ; `sans_nom` : élément sans nom en contexte sensible.
    Accord { categorie: Categorie, question: String, resume: &'static str, sans_nom: bool },
    /// Code 3 : la ligne de sortie entière.
    Refus(String),
}

/// Le nom désigne une ouverture ou un lancement (menu de l'Explorateur).
fn ouvre(nom: &str) -> bool {
    let n = normalize(nom);
    let premier = n.split(' ').next().unwrap_or_default();
    matches!(premier, "ouvrir" | "open") || n.starts_with("executer en tant") || n.starts_with("run as")
}

/// Juge le geste (pur), dans l'ordre : mot de passe, refus propres à la souris (Explorateur,
/// clic droit qui collerait), puis verrou des gestes sur l'élément relu, puis accord pour un
/// élément sans nom. `droit` ne valide rien : seulement ses refus ; `survol` et `defiler` non
/// plus (ils montrent ou font défiler), seul le mot de passe les arrête.
pub fn juger(s: &Situation) -> Verdict {
    if s.mot_de_passe {
        return Verdict::Refus(sortie_refus("Sooavoice ne clique pas dans un champ mot de passe"));
    }
    let explorateur = s.exe.eq_ignore_ascii_case("explorer.exe");
    let noms = || std::iter::once(s.nom).chain(s.porteurs.iter().map(String::as_str));
    if explorateur && s.geste == GesteSouris::Double {
        return Verdict::Refus(sortie_refus("un double clic dans l'Explorateur ouvre ou lance ; pour ouvrir un fichier, pilote-fichier ouvrir"));
    }
    if explorateur && s.geste == GesteSouris::Clic && noms().any(ouvre) {
        return Verdict::Refus(sortie_refus("ouvrir ou lancer depuis l'Explorateur ne se fait pas à la souris ; pour ouvrir un fichier, pilote-fichier ouvrir"));
    }
    if matches!(s.geste, GesteSouris::Survol | GesteSouris::Defiler) {
        return Verdict::Libre;
    }
    if s.geste == GesteSouris::Droit {
        if crate::win::foreground::is_terminal(s.exe, s.classe) {
            return Verdict::Refus(sortie_refus("un clic droit dans un terminal y colle le presse-papiers"));
        }
        let prog = normalize(&programme_dit(s.exe));
        let terminal_nomme = noms().any(|n| normalize(n).starts_with("terminal"));
        if (EDITEURS_A_TERMINAL.contains(&prog.as_str()) || terminal_nomme) && (s.presse_papiers_multiligne)() {
            return Verdict::Refus(sortie_refus("un clic droit collerait plusieurs lignes dans un terminal intégré"));
        }
        return Verdict::Libre;
    }
    if let Some((categorie, question)) = geste_verrouille_dans(s.nom, s.exe, s.porteurs, s.cadre) {
        if s.geste == GesteSouris::Double {
            return Verdict::Refus(REFUS_CLIC_SIMPLE.to_string());
        }
        return Verdict::Accord { categorie, question, resume: RESUME_VERROUILLE, sans_nom: false };
    }
    // Jugé comme le verrou juge les noms (lettres et chiffres seulement) : un nom fait d'un seul
    // symbole ou d'un glyphe d'icône (« ➤ », « ✓ », « × ») ne dit rien, il vaut « sans nom ».
    let sans_nom = normalize(s.nom).is_empty() && s.porteurs.iter().all(|p| normalize(p).is_empty());
    let cadre_grave = categorie_du_cadre(s.cadre);
    if sans_nom && (s.sensible || cadre_grave.is_some()) {
        if s.geste == GesteSouris::Double {
            return Verdict::Refus(REFUS_CLIC_SIMPLE.to_string());
        }
        // Catégorie dite au canal : celle du dialogue, sinon l'envoi (navigateur, messagerie).
        let categorie = cadre_grave.unwrap_or(Categorie::Envoi);
        return Verdict::Accord { categorie, question: question_sans_nom(s.exe, s.texte_voisin), resume: RESUME_SANS_NOM, sans_nom: true };
    }
    Verdict::Libre
}

/// Issue d'une demande d'accord (`demander_accord`) : `Ok` seulement sur un oui ; sinon les lignes à
/// imprimer (la première est la sortie de refus, mot pour mot).
pub fn issue_de_l_accord(categorie: Categorie, sans_nom: bool, r: Result<bool, String>) -> Result<(), Vec<String>> {
    let c = categorie.nom();
    match (r, sans_nom) {
        (Ok(true), _) => Ok(()),
        (Ok(false), true) => Err(vec![REFUS_SANS_NOM.to_string()]),
        (Err(e), true) => Err(vec![REFUS_SANS_NOM.to_string(), format!("(accord impossible à demander : {})", tronque(&e, 160))]),
        (Ok(false), false) => Err(vec![sortie_refus(&format!("l'utilisateur n'a pas donné son accord ({c})"))]),
        (Err(e), false) => Err(vec![sortie_refus(&format!("geste verrouillé ({c}), {}", tronque(&e, 160)))]),
    }
}

// ------------------------------------------------------------------ session, calme, premier plan

/// État de la session avant un geste (contrôle 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EtatSession {
    /// Bureau d'entrée normal (ni session verrouillée ni bureau sécurisé).
    pub bureau_normal: bool,
    /// La souris est sur ce PC (pas sur un autre par Synergy).
    pub souris_locale: bool,
    /// Témoin Freefall de l'application présent et vivant.
    pub freefall: bool,
}

/// Raison d'un refus pendant une tâche Freefall (code 1 : il suffit d'attendre).
pub const RAISON_FREEFALL: &str = "une tâche Freefall est en cours : attendre sa fin";

/// Contrôle 2 : `Err` : la raison (code 1, rien n'est fait).
pub fn controle_session(e: EtatSession) -> Result<(), &'static str> {
    if !e.bureau_normal {
        return Err("session verrouillée ou bureau sécurisé");
    }
    if !e.souris_locale {
        return Err("la souris est sur un autre ordinateur (Synergy)");
    }
    if e.freefall {
        return Err(RAISON_FREEFALL);
    }
    Ok(())
}

/// Calme exigé de l'utilisateur avant le geste (décision de Florent) : aucune saisie depuis 1 s.
pub const CALME: Duration = Duration::from_secs(1);
/// Attente du calme au plus, puis renoncement.
pub const CALME_MAX: Duration = Duration::from_secs(3);
/// Pas de l'attente du calme.
const PAS_CALME: Duration = Duration::from_millis(100);

/// Décision du contrôle 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Calme {
    Pret,
    Attendre(Duration),
    Renoncer,
}

/// `depuis_saisie` : temps depuis la dernière saisie de l'utilisateur ; `attendu` : temps déjà
/// passé à attendre ; `occupe` : un bouton de souris ou Ctrl, Alt, Maj, Win enfoncé.
pub fn calme(depuis_saisie: Duration, attendu: Duration, occupe: bool) -> Calme {
    if depuis_saisie >= CALME && !occupe {
        return Calme::Pret;
    }
    if attendu >= CALME_MAX {
        return Calme::Renoncer;
    }
    let manque = if occupe { PAS_CALME } else { CALME - depuis_saisie };
    Calme::Attendre(manque.min(CALME_MAX - attendu).min(PAS_CALME).max(Duration::from_millis(10)))
}

/// Raison du renoncement (code 1).
pub const RAISON_CALME: &str = "l'utilisateur se sert de la souris";

/// Contrôle 5 : la fenêtre visée (ou une de ses surgissantes) est au premier plan.
pub fn controle_premier_plan(premier_plan: Option<isize>, hwnd: isize, surgissantes: &[isize]) -> Result<(), &'static str> {
    match premier_plan {
        Some(f) if f == hwnd || surgissantes.contains(&f) => Ok(()),
        _ => Err("la fenêtre au premier plan n'est pas celle visée"),
    }
}

/// Contrôle 6 : la fenêtre racine au point est la fenêtre visée ou une de ses surgissantes ; sinon
/// quelque chose la recouvre (bulle de Sooavoice, barre des tâches, notification…).
pub fn controle_du_point(racine: Option<isize>, hwnd: isize, surgissantes: &[isize]) -> Result<(), &'static str> {
    match racine {
        Some(r) if r == hwnd || surgissantes.contains(&r) => Ok(()),
        _ => Err("quelque chose cache l'élément"),
    }
}

/// Surgissantes admises au point et au premier plan (pur, testé) : pour un point de capture
/// (`--point`), seulement celles qui figurent dans l'image de la fiche (aucune pour une fiche
/// dessinée, qui ne montre jamais les menus ouverts) : un menu ou une liste ouverts depuis sur le
/// point cacheraient un élément que Claude n'a jamais vu. Sinon (nom, numéro), toutes.
pub fn surgissantes_admises(menus: &[isize], de_la_fiche: Option<&[i64]>) -> Vec<isize> {
    menus.iter().copied().filter(|m| de_la_fiche.is_none_or(|f| f.contains(&(*m as i64)))).collect()
}

/// Surgissante d'une fenêtre (pur) : fenêtre visible du même processus, sans titre (menu Win32,
/// menus et listes de Chrome, liste déroulante native), qui recouvre la fenêtre ou la touche.
pub fn surgissante(fenetre: (isize, u32, Rect), autre: (isize, u32, &str, Rect, bool)) -> bool {
    let (hwnd, pid, rect) = fenetre;
    let (h, p, titre, r, montree) = autre;
    let touche = r.left <= rect.right + 8 && r.right >= rect.left - 8 && r.top <= rect.bottom + 8 && r.bottom >= rect.top - 8;
    h != hwnd && p == pid && montree && titre.trim().is_empty() && r.width() >= 4 && r.height() >= 4 && touche
}

// ------------------------------------------------------------------ constat

/// Constat limité d'un geste de souris (pur). Premier regard (`second` faux) : toutes les preuves
/// de `ui::constat`. Second regard : seulement ce que rien d'autre ne produit (état ou disparition
/// de l'élément, fenêtre du programme apparue ou fermée, focus), jamais le titre ni le contenu.
/// `focus` : (avant, après) pour l'élément visé.
pub fn constat_souris(temoin: &Instantane, avant: &Instantane, apres: &Instantane, pid: u32, second: bool, focus: (bool, bool)) -> Effet {
    let mut vu = apres.clone();
    if second && vu.titre.is_some() {
        vu.titre = avant.titre.clone();
        vu.empreinte = avant.empreinte;
        vu.tronque = avant.tronque;
    }
    let mut e = ui::constat(temoin, avant, &vu, pid);
    if !focus.0 && focus.1 {
        e.preuves.push("l'élément a pris le focus du clavier".to_string());
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pilot::outils::ui::{FenetreVue, Noeud, Role};

    fn situation<'a>(geste: GesteSouris, exe: &'a str, nom: &'a str, porteurs: &'a [String], cadre: &'a [String], multi: &'a dyn Fn() -> bool) -> Situation<'a> {
        Situation {
            geste,
            exe,
            classe: "Classe",
            nom,
            porteurs,
            cadre,
            mot_de_passe: false,
            sensible: fenetre_sensible(exe, "", &[], &[]),
            texte_voisin: Some("Rechercher"),
            presse_papiers_multiligne: multi,
        }
    }

    const NON: &dyn Fn() -> bool = &|| false;
    const OUI: &dyn Fn() -> bool = &|| true;

    fn juge(geste: GesteSouris, exe: &str, nom: &str, porteurs: &[&str], cadre: &[&str]) -> Verdict {
        let p: Vec<String> = porteurs.iter().map(|s| s.to_string()).collect();
        let c: Vec<String> = cadre.iter().map(|s| s.to_string()).collect();
        juger(&situation(geste, exe, nom, &p, &c, NON))
    }

    fn accord_sans_nom(v: &Verdict) -> bool {
        matches!(v, Verdict::Accord { sans_nom: true, resume: RESUME_SANS_NOM, .. })
    }

    /// Faux canal : la réponse donnée ; le code de sortie qui en découle.
    fn code_apres(v: &Verdict, reponse: Result<bool, String>) -> i32 {
        match v {
            Verdict::Libre => 0,
            Verdict::Refus(_) => 3,
            Verdict::Accord { categorie, sans_nom, .. } => match issue_de_l_accord(*categorie, *sans_nom, reponse) {
                Ok(()) => 0,
                Err(_) => 3,
            },
        }
    }

    use GesteSouris::{Clic, Defiler, Double, Droit, Survol};

    #[test]
    fn menus_admis_pour_un_point_de_capture() {
        let menus = [11isize, 22];
        // Nom ou numéro : tous les menus du programme.
        assert_eq!(surgissantes_admises(&menus, None), vec![11, 22]);
        // Fiche dessinée (aucun menu dans l'image) : aucun ; un menu ouvert depuis sur le point
        // fait échouer les contrôles du point et du premier plan (code 1).
        assert!(surgissantes_admises(&menus, Some(&[])).is_empty());
        assert_eq!(controle_du_point(Some(22), 5, &surgissantes_admises(&menus, Some(&[]))), Err("quelque chose cache l'élément"));
        assert!(controle_premier_plan(Some(22), 5, &surgissantes_admises(&menus, Some(&[]))).is_err());
        // Fiche à l'écran : seulement les menus de l'image.
        assert_eq!(surgissantes_admises(&menus, Some(&[22, 33])), vec![22]);
        assert_eq!(controle_du_point(Some(22), 5, &surgissantes_admises(&menus, Some(&[22]))), Ok(()));
    }

    #[test]
    fn verrou_sur_l_element_relu() {
        // Envoi dans Outlook : accord ; dans ChatGPT : libre.
        let v = juge(Clic, "OUTLOOK.EXE", "Envoyer", &[], &[]);
        assert!(matches!(&v, Verdict::Accord { categorie: Categorie::Envoi, resume: RESUME_VERROUILLE, sans_nom: false, question } if question.starts_with("Je dois cliquer sur « Envoyer »")), "{v:?}");
        assert_eq!(code_apres(&v, Ok(false)), 3);
        assert_eq!(code_apres(&v, Ok(true)), 0);
        assert_eq!(juge(Clic, "ChatGPT.exe", "Envoyer", &[], &[]), Verdict::Libre);
        // Texte dans un lien « Payer » : accord par le porteur.
        assert!(matches!(juge(Clic, "chrome.exe", "12,90 €", &["Payer"], &[]), Verdict::Accord { categorie: Categorie::Paiement, sans_nom: false, .. }));
        // « Oui » d'un dialogue de suppression définitive.
        assert!(matches!(juge(Clic, "explorer.exe", "Oui", &[], &["Supprimer définitivement ce fichier ?"]), Verdict::Accord { categorie: Categorie::Suppression, .. }));
        // « Supprimer » seul : libre, comme pilote-ui cliquer.
        assert_eq!(juge(Clic, "chrome.exe", "Supprimer", &[], &[]), Verdict::Libre);
        // Double clic sur « Envoyer » : clic simple exigé, sans question.
        assert_eq!(juge(Double, "OUTLOOK.EXE", "Envoyer", &[], &[]), Verdict::Refus(REFUS_CLIC_SIMPLE.into()));
        // Clic droit : rien à valider.
        assert_eq!(juge(Droit, "OUTLOOK.EXE", "Envoyer", &[], &[]), Verdict::Libre);
        // Survol et défilement ne valident rien, même sur « Envoyer », un élément sans nom dans
        // Chrome, ou dans un dialogue de suppression définitive ; ni l'Explorateur.
        for g in [Survol, Defiler] {
            assert_eq!(juge(g, "OUTLOOK.EXE", "Envoyer", &[], &[]), Verdict::Libre, "{g:?}");
            assert_eq!(juge(g, "chrome.exe", "", &[], &[]), Verdict::Libre, "{g:?}");
            assert_eq!(juge(g, "mspaint.exe", "", &[], &["Supprimer définitivement ce fichier ?"]), Verdict::Libre, "{g:?}");
            assert_eq!(juge(g, "explorer.exe", "Ouvrir", &[], &[]), Verdict::Libre, "{g:?}");
            assert_eq!(juge(g, "WindowsTerminal.exe", "", &[], &[]), Verdict::Libre, "{g:?}");
            // Le mot de passe reste refusé.
            let (p, c): (Vec<String>, Vec<String>) = (vec![], vec![]);
            let s = Situation { mot_de_passe: true, ..situation(g, "chrome.exe", "Mot de passe", &p, &c, NON) };
            assert!(matches!(juger(&s), Verdict::Refus(_)), "{g:?}");
        }
    }

    #[test]
    fn question_jamais_vide() {
        // Élément vu sans nom, porteur verrouillé : la question nomme le porteur.
        let Verdict::Accord { question, .. } = juge(Clic, "chrome.exe", "", &["Payer"], &[]) else { panic!() };
        assert!(question.starts_with("Je dois cliquer sur « Payer »") && !question.contains("« »"), "{question}");
        let Verdict::Accord { question, .. } = juge(Clic, "chrome.exe", "12,90 €", &["Payer"], &[]) else { panic!() };
        assert!(question.starts_with("Je dois cliquer sur « 12,90 € »") && question.contains("il est dans « Payer »"), "{question}");
    }

    #[test]
    fn element_sans_nom_en_contexte_sensible() {
        for exe in ["chrome.exe", "msedge.exe", "WhatsApp.exe", "", "applicationframehost.exe"] {
            let v = juge(Clic, exe, "", &[], &[]);
            assert!(accord_sans_nom(&v), "{exe} : {v:?}");
            assert_eq!(code_apres(&v, Ok(false)), 3, "{exe}");
        }
        // Chaque programme de la liste du verrou.
        for p in crate::pilot::verrou::PROGRAMMES_SENSIBLES {
            let exe = format!("{p}.exe");
            let v = juge(Clic, &exe, "", &[], &[]);
            assert!(accord_sans_nom(&v), "{exe} : {v:?}");
            assert_eq!(code_apres(&v, Err("canal coupé".into())), 3, "{exe}");
        }
        // Gmail dans Chrome : sensible par le programme, et par le titre ailleurs.
        assert!(fenetre_sensible("mspaint.exe", "Boîte de réception - Gmail", &[], &["Gmail".into()]));
        assert!(fenetre_sensible("Code.exe", "x", &["Code.exe".into()], &[]));
        assert!(!fenetre_sensible("mspaint.exe", "Sans titre - Paint", &["Code.exe".into()], &["Gmail".into()]));
        // Paint : geste sans question ; dans un dialogue de suppression définitive : accord.
        assert_eq!(juge(Clic, "mspaint.exe", "", &[], &["Sans titre - Paint"]), Verdict::Libre);
        let v = juge(Clic, "mspaint.exe", "", &[], &["Supprimer définitivement ce fichier ?"]);
        assert!(matches!(&v, Verdict::Accord { categorie: Categorie::Suppression, sans_nom: true, .. }), "{v:?}");
        assert_eq!(code_apres(&v, Ok(false)), 3);
        // Un nom fait d'un seul symbole (glyphe d'icône) vaut « sans nom » : accord dans un
        // navigateur et dans un dialogue de suppression, sans question dans Paint.
        for nom in ["➤", "✓", "×", " … "] {
            assert!(accord_sans_nom(&juge(Clic, "chrome.exe", nom, &[], &[])), "{nom}");
            assert!(accord_sans_nom(&juge(Clic, "chrome.exe", "", &["✓"], &[])), "porteur");
            let v = juge(Clic, "mspaint.exe", nom, &[], &["Supprimer définitivement ce fichier ?"]);
            assert!(matches!(&v, Verdict::Accord { categorie: Categorie::Suppression, sans_nom: true, .. }), "{nom} : {v:?}");
            assert_eq!(juge(Clic, "mspaint.exe", nom, &[], &["Sans titre - Paint"]), Verdict::Libre, "{nom}");
        }
        // Double clic sur une icône sans nom dans Chrome : clic simple exigé.
        assert_eq!(juge(Double, "chrome.exe", "", &[], &[]), Verdict::Refus(REFUS_CLIC_SIMPLE.into()));
        assert_eq!(juge(Double, "mspaint.exe", "", &[], &[]), Verdict::Libre);
    }

    #[test]
    fn question_d_un_element_sans_nom() {
        assert_eq!(question_sans_nom("chrome.exe", Some("Rechercher")), "Je dois cliquer sur un élément sans nom dans chrome, près de « Rechercher ». D'accord ?");
        assert_eq!(question_sans_nom("WhatsApp.EXE", None), "Je dois cliquer sur un élément sans nom dans WhatsApp, aucun texte lisible autour. D'accord ?");
        assert_eq!(question_sans_nom("", Some("  ")), "Je dois cliquer sur un élément sans nom dans cette fenêtre, aucun texte lisible autour. D'accord ?");
        let long = "b".repeat(90);
        assert!(question_sans_nom("chrome.exe", Some(&long)).contains(&format!("« {}… »", "b".repeat(60))));
        // La question passe la barrière du canal telle quelle.
        let q = question_sans_nom("chrome.exe", Some("Rechercher"));
        assert_eq!(crate::pilot::verrou_hook::question_dicible(&q), q);
        // Seul le texte lu par Sooavoice y entre : la situation n'a pas d'autre texte que le sien.
        let v = juger(&Situation { texte_voisin: None, ..situation(Clic, "chrome.exe", "", &[], &[], NON) });
        assert!(matches!(v, Verdict::Accord { question, .. } if question.ends_with("aucun texte lisible autour. D'accord ?")));
    }

    #[test]
    fn refus_propres_a_la_souris() {
        // Explorateur : double clic et « Ouvrir ».
        for v in [juge(Double, "explorer.exe", "rapport.pdf", &[], &[]), juge(Clic, "explorer.exe", "Ouvrir", &[], &[]), juge(Clic, "explorer.exe", "Exécuter en tant qu'administrateur", &[], &[]), juge(Clic, "explorer.exe", "Run as administrator", &[], &[])] {
            assert!(matches!(&v, Verdict::Refus(l) if l.contains("pilote-fichier ouvrir") && l.ends_with("rien n'a été fait, ne le fais par aucun autre moyen.")), "{v:?}");
        }
        assert_eq!(juge(Clic, "explorer.exe", "Documents", &[], &[]), Verdict::Libre);
        // Clic droit dans un terminal.
        assert!(matches!(juge(Droit, "WindowsTerminal.exe", "", &[], &[]), Verdict::Refus(_)));
        // Dans VS Code : selon le presse-papiers.
        let (p, c): (Vec<String>, Vec<String>) = (vec![], vec![]);
        assert!(matches!(juger(&situation(Droit, "Code.exe", "Éditeur", &p, &c, OUI)), Verdict::Refus(l) if l.contains("plusieurs lignes")));
        assert_eq!(juger(&situation(Droit, "Code.exe", "Éditeur", &p, &c, NON)), Verdict::Libre);
        // Élément nommé « Terminal… » d'un autre programme.
        assert!(matches!(juger(&situation(Droit, "app.exe", "Terminal 1", &p, &c, OUI)), Verdict::Refus(_)));
        // Mot de passe : définitif.
        let s = Situation { mot_de_passe: true, ..situation(Clic, "chrome.exe", "Mot de passe", &p, &c, NON) };
        assert_eq!(juger(&s), Verdict::Refus("refusé : Sooavoice ne clique pas dans un champ mot de passe ; rien n'a été fait, ne le fais par aucun autre moyen.".into()));
    }

    #[test]
    fn textes_des_refus() {
        assert_eq!(
            issue_de_l_accord(Categorie::Envoi, true, Ok(false)).unwrap_err(),
            ["refusé : accord non donné pour un élément sans nom ; rien n'a été fait. Ne le fais par aucun autre moyen, ni par Freefall, ni par clic par référence, ni par script, et dis-le à l'utilisateur."]
        );
        let l = issue_de_l_accord(Categorie::Envoi, true, Err("application absente".into())).unwrap_err();
        assert_eq!(l[0], REFUS_SANS_NOM);
        assert_eq!(issue_de_l_accord(Categorie::Paiement, false, Ok(false)).unwrap_err(), ["refusé : l'utilisateur n'a pas donné son accord (paiement) ; rien n'a été fait, ne le fais par aucun autre moyen."]);
        assert!(issue_de_l_accord(Categorie::Paiement, false, Err("x".into())).unwrap_err()[0].starts_with("refusé : geste verrouillé (paiement), x ;"));
        assert_eq!(issue_de_l_accord(Categorie::Paiement, false, Ok(true)), Ok(()));
        assert_eq!(sortie_refus("Sooavoice ne pilote pas ses propres fenêtres"), "refusé : Sooavoice ne pilote pas ses propres fenêtres ; rien n'a été fait, ne le fais par aucun autre moyen.");
        // Le motif ne dit jamais qu'un élément sans nom « est refusé » : il demande l'accord.
        assert!(!REFUS_SANS_NOM.contains("sans nom est refusé"));
    }

    #[test]
    fn session_premier_plan_et_point() {
        let ok = EtatSession { bureau_normal: true, souris_locale: true, freefall: false };
        assert_eq!(controle_session(ok), Ok(()));
        assert!(controle_session(EtatSession { freefall: true, ..ok }).unwrap_err().contains("Freefall"));
        assert!(controle_session(EtatSession { bureau_normal: false, ..ok }).is_err());
        assert!(controle_session(EtatSession { souris_locale: false, ..ok }).unwrap_err().contains("Synergy"));
        // Premier plan pris par un dialogue : code 1.
        assert!(controle_premier_plan(Some(99), 10, &[11]).is_err());
        assert!(controle_premier_plan(None, 10, &[]).is_err());
        assert_eq!(controle_premier_plan(Some(11), 10, &[11]), Ok(()), "menu de la fenêtre");
        // Point sur la bulle de Sooavoice ou une autre fenêtre : code 1.
        assert_eq!(controle_du_point(Some(77), 10, &[11]), Err("quelque chose cache l'élément"));
        assert_eq!(controle_du_point(None, 10, &[]), Err("quelque chose cache l'élément"));
        assert_eq!(controle_du_point(Some(10), 10, &[]), Ok(()));
        // Surgissantes : même processus, sans titre, qui touche la fenêtre.
        let f = (10, 5, Rect::new(0, 0, 800, 600));
        assert!(surgissante(f, (11, 5, "", Rect::new(700, 500, 900, 700), true)));
        assert!(!surgissante(f, (11, 6, "", Rect::new(700, 500, 900, 700), true)), "autre processus");
        assert!(!surgissante(f, (11, 5, "Autre fenêtre Chrome", Rect::new(700, 500, 900, 700), true)), "fenêtre titrée");
        assert!(!surgissante(f, (11, 5, "", Rect::new(1000, 1000, 1100, 1100), true)), "loin");
        assert!(!surgissante(f, (10, 5, "", Rect::new(0, 0, 800, 600), true)), "elle-même");
    }

    #[test]
    fn calme_de_l_utilisateur() {
        let ms = Duration::from_millis;
        assert_eq!(calme(ms(1500), ms(0), false), Calme::Pret);
        // Saisie il y a 0,5 s : attente.
        assert!(matches!(calme(ms(500), ms(0), false), Calme::Attendre(_)));
        // Saisies continues pendant 3 s : renoncement.
        let mut attendu = Duration::ZERO;
        let issue = loop {
            match calme(ms(50), attendu, false) {
                Calme::Attendre(d) => attendu += d,
                autre => break autre,
            }
            assert!(attendu <= ms(3100));
        };
        assert_eq!(issue, Calme::Renoncer);
        assert!(attendu >= CALME_MAX);
        // Une touche enfoncée retient aussi le geste.
        assert!(matches!(calme(ms(5000), ms(0), true), Calme::Attendre(_)));
        assert_eq!(calme(ms(5000), ms(3000), true), Calme::Renoncer);
        assert_eq!(RAISON_CALME, "l'utilisateur se sert de la souris");
    }

    fn noeud(nom: &str) -> Noeud {
        Noeud { repere: 0, profondeur: 0, role: Role::Bouton, nom: nom.into(), valeur: None, desactive: false, mot_de_passe: false, coche: false, selectionne: false, actionnable: true, a_valeur: false }
    }

    fn inst(titre: &str, el: Option<Noeud>, empreinte: u64, fenetres: Vec<FenetreVue>) -> Instantane {
        Instantane { titre: Some(titre.into()), fenetres, premier_plan: Some(1), homonymes: el.iter().count(), element: el, empreinte, elements: 3, tronque: false }
    }

    #[test]
    fn constat_limite() {
        let f = |h: isize, pid: u32| FenetreVue { hwnd: h, pid, libelle: format!("p « {h} »"), infobulle: false };
        let t = inst("Page", Some(noeud("Exporter")), 1, vec![f(1, 5)]);
        // Titre stable puis changé : preuve au premier regard, jamais au second.
        let apres = inst("Rapport exporté", Some(noeud("Exporter")), 2, vec![f(1, 5)]);
        assert!(!constat_souris(&t, &t, &apres, 5, false, (false, false)).preuves.is_empty());
        assert!(constat_souris(&t, &t, &apres, 5, true, (false, false)).preuves.is_empty(), "second regard : ni titre ni contenu");
        // Menu apparu (fenêtre du même programme) : preuve aux deux regards.
        let menu = inst("Page", Some(noeud("Exporter")), 1, vec![f(1, 5), f(9, 5)]);
        assert!(constat_souris(&t, &t, &menu, 5, true, (false, false)).preuves.iter().any(|p| p.contains("nouvelle fenêtre du même programme")));
        // Fenêtre d'un autre programme : pas une preuve.
        let notif = inst("Page", Some(noeud("Exporter")), 1, vec![f(1, 5), f(9, 6)]);
        assert!(constat_souris(&t, &t, &notif, 5, false, (false, false)).preuves.is_empty());
        // Focus pris par l'élément : preuve.
        assert_eq!(constat_souris(&t, &t, &t, 5, true, (false, true)).preuves, ["l'élément a pris le focus du clavier"]);
        assert!(constat_souris(&t, &t, &t, 5, true, (true, true)).preuves.is_empty());
        // État de l'élément : preuve au second regard aussi.
        let mut coche = noeud("Exporter");
        coche.coche = true;
        let etat = inst("Page", Some(coche), 1, vec![f(1, 5)]);
        assert!(!constat_souris(&t, &t, &etat, 5, true, (false, false)).preuves.is_empty());
        // Infobulle du programme apparue au survol : pas une preuve, ni au premier ni au second regard.
        let bulle = inst("Page", Some(noeud("Exporter")), 1, vec![f(1, 5), FenetreVue { hwnd: 9, pid: 5, libelle: "infobulle de p".into(), infobulle: true }]);
        for second in [false, true] {
            assert!(constat_souris(&t, &t, &bulle, 5, second, (false, false)).preuves.is_empty(), "second : {second}");
        }
        // Titre qui changeait déjà avant : pas une preuve.
        let avant = inst("Page 2", Some(noeud("Exporter")), 1, vec![f(1, 5)]);
        assert!(constat_souris(&t, &avant, &apres, 5, false, (false, false)).preuves.is_empty());
    }
}

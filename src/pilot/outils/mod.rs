//! Outils du pilote pour Claude (le cerveau) : quatre sous-commandes courtes, sans l'application,
//! qui VÉRIFIENT leur effet et le disent sur la sortie standard.
//!
//! - `pilote-ecran` (`ecran`) : état des fenêtres en texte, puis capture PNG (numérotée pour
//!   `pilote-souris` avec `--reperes`, `reperes`) ;
//! - `pilote-ui` (`ui`) : UI Automation sur une fenêtre (lire, cliquer, écrire, attendre), sans
//!   souris ni clavier simulés et sans prendre le premier plan (sauf `pointer` : vrai clic dans
//!   un champ de saisie) ;
//! - `pilote-fichier` (`fichier`) : recherche d'un fichier par son nom, ouverture constatée ;
//! - `pilote-souris` (`souris`) : vrai geste de souris (clic, double clic, clic droit, survol) sur
//!   un élément nommé, jugé sur l'élément réellement sous le point ; la fenêtre passe au premier
//!   plan et le curseur revient où il était (sauf survol). Visée aussi par un numéro ou un point
//!   d'une capture `--reperes`. Défilement d'une zone par l'accessibilité d'abord, sinon par la
//!   molette.
//!
//! Codes de sortie communs : 0 fait et constaté ; 1 échec (motif sur la sortie) ; 2 ambigu ou
//! introuvable (candidats listés) ; 3 refusé (verrou, mot de passe, fichier exécutable).
//!
//! Rien n'est écrit au journal : la sortie standard, lue par Claude, porte les titres et les noms.

/// Écrit une ligne sur la sortie standard sans paniquer si elle est fermée (`… | head -n 3`) :
/// un geste déjà fait doit garder son code de sortie.
macro_rules! dire {
    ($($a:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($a)*);
    }};
}

pub mod ecran;
pub mod fichier;
pub mod reperes;
pub mod souris;
pub mod ui;

use std::path::PathBuf;

use super::arrange::{self, WinInfo};
use super::verrou_hook::{Demande, Issue};
use crate::voicecmd::normalize;

/// Fait et constaté.
pub const CODE_FAIT: i32 = 0;
/// Échec, ou effet non constaté.
pub const CODE_ECHEC: i32 = 1;
/// Ambigu ou introuvable.
pub const CODE_AMBIGU: i32 = 2;
/// Refusé par Sooavoice.
pub const CODE_REFUSE: i32 = 3;

// ------------------------------------------------------------------ ligne de commande

/// Arguments de `pilote-ecran`.
#[derive(clap::Args, Debug, Clone)]
pub struct EcranArgs {
    /// Capture seulement cette fenêtre : « active », un programme (chrome, terminal…) ou des mots du titre
    #[arg(long, conflicts_with = "ecran")]
    pub fenetre: Option<String>,
    /// Capture seulement cet écran (1 = le principal)
    #[arg(long)]
    pub ecran: Option<usize>,
    /// État en texte seulement, sans capture
    #[arg(long)]
    pub sans_image: bool,
    /// Capture numérotée pour pilote-souris (avec --fenetre) : chaque élément visible lisible porte un numéro de capture [k], listé aussi en texte
    #[arg(long, requires = "fenetre", conflicts_with_all = ["sans_image", "ecran"])]
    pub reperes: bool,
}

/// Actions de `pilote-ui`.
#[derive(clap::Subcommand, Debug, Clone)]
pub enum UiAction {
    /// Imprime les éléments de la fenêtre (rôle, nom, valeur, repère #n) ; pour Chrome et Edge, la page de l'onglet actif comprise
    Lire {
        /// Fenêtre : « active », un programme (chrome, terminal…) ou des mots du titre
        fenetre: String,
        /// Seulement les éléments dont le nom ou la valeur contient ce texte
        #[arg(long)]
        filtre: Option<String>,
        /// Lignes imprimées au plus
        #[arg(long, default_value_t = ui::MAX_LIGNES)]
        max: usize,
        /// Profondeur explorée au plus (les repères #n ne sont donnés qu'à la profondeur par défaut)
        #[arg(long, default_value_t = ui::PROFONDEUR)]
        profondeur: usize,
        /// Seulement ces rôles, séparés par des virgules : Bouton, Champ, Lien, Texte, Case, Onglet, Menu…
        #[arg(long)]
        roles: Option<String>,
    },
    /// Actionne un élément par son nom (jamais de clic souris) et dit ce qui a changé ; un candidat unique est exigé
    Cliquer {
        /// Fenêtre : « active », un programme (chrome, terminal…) ou des mots du titre
        fenetre: String,
        /// Nom de l'élément (sans accents ni casse ; exact d'abord, puis « contient »)
        nom: String,
        /// Seulement ce rôle (Bouton, Lien, Onglet…)
        #[arg(long)]
        role: Option<String>,
        /// Repère #n donné par « lire » ou par la liste des candidats (le nom doit correspondre aussi)
        #[arg(long)]
        n: Option<usize>,
    },
    /// Place le curseur dans un champ de saisie par un vrai clic au centre de son rectangle ; jamais dans un champ mot de passe
    Pointer {
        /// Fenêtre : « active », un programme (chrome, terminal…) ou des mots du titre
        fenetre: String,
        /// Nom du champ (« » avec --n pour un champ sans nom)
        champ: String,
        /// Repère #n donné par « lire »
        #[arg(long)]
        n: Option<usize>,
    },
    /// Écrit dans un champ (ValuePattern) puis relit ; jamais dans un champ mot de passe
    Ecrire {
        /// Fenêtre : « active », un programme (chrome, terminal…) ou des mots du titre
        fenetre: String,
        /// Nom du champ (« » avec --n pour un champ sans nom)
        champ: String,
        /// Texte à écrire (remplace le contenu du champ)
        texte: String,
        /// Seulement ce rôle (Champ, Choix, Document…)
        #[arg(long)]
        role: Option<String>,
        /// Repère #n donné par « lire »
        #[arg(long)]
        n: Option<usize>,
    },
    /// Attend qu'un élément dont le nom contient ce texte apparaisse (code 0), sinon code 1
    Attendre {
        /// Fenêtre : « active », un programme (chrome, terminal…) ou des mots du titre
        fenetre: String,
        /// Texte attendu dans le nom d'un élément (sans accents ni casse)
        texte: String,
        /// Attente au plus, en secondes
        #[arg(long, default_value_t = 15)]
        delai: u64,
    },
}

/// Geste de `pilote-souris` (lots 3 et 4 : clic, double clic, clic droit, survol, défilement).
#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum GesteSouris {
    /// Clic du bouton principal
    Clic,
    /// Double clic du bouton principal
    Double,
    /// Clic droit (menu contextuel)
    Droit,
    /// Survol : le curseur va sur l'élément et y reste (menu au survol, infobulle)
    Survol,
    /// Défilement vertical d'une zone, de --crans crans (sans souris si possible)
    Defiler,
}

/// Arguments de `pilote-souris`.
#[derive(clap::Args, Debug, Clone)]
#[command(group(clap::ArgGroup::new("visee").args(["numero", "point"])))]
pub struct SourisArgs {
    /// Geste : clic, double, droit, survol, defiler
    #[arg(value_enum)]
    pub geste: GesteSouris,
    /// Fenêtre : « active », un programme (chrome, terminal…) ou des mots du titre
    pub fenetre: String,
    /// Nom de l'élément (sans accents ni casse ; exact d'abord, puis mots entiers). Exigé, sauf avec --capture --numero et pour defiler (nom de la zone, facultatif : sans lui, la page ou le centre de la fenêtre)
    pub nom: Option<String>,
    /// Crans de défilement, pour defiler seulement : de -15 à 15, sans zéro ; négatif : vers le haut
    #[arg(long, allow_negative_numbers = true)]
    pub crans: Option<i32>,
    /// Seulement ce rôle (Bouton, Lien, Onglet…)
    #[arg(long)]
    pub role: Option<String>,
    /// Capture numérotée (ligne « image : » de pilote-ecran --reperes --fenetre <fenêtre>) où prendre le numéro --numero ou le point --point
    #[arg(long, value_name = "IMAGE", conflicts_with_all = ["nom", "role"], requires = "visee")]
    pub capture: Option<PathBuf>,
    /// Numéro de capture [k] de l'élément visé, sur l'image --capture (valable 60 s et pour un seul geste)
    #[arg(long, value_name = "K", requires = "capture")]
    pub numero: Option<usize>,
    /// Point visé x,y en pixels de l'image --capture (règle sur ses bords), pour un endroit sans numéro : dessin, image, canevas immobile (valable 60 s et pour un seul geste)
    #[arg(long, value_name = "X,Y", requires = "capture", allow_hyphen_values = true)]
    pub point: Option<String>,
    /// Essai à blanc : décrit la cible, l'élément sous le point et le verdict, sans geste, sans premier plan, sans accord demandé
    #[arg(long)]
    pub sans_action: bool,
}

/// Actions de `pilote-fichier`.
#[derive(clap::Subcommand, Debug, Clone)]
pub enum FichierAction {
    /// Cherche un fichier ou un dossier par les mots de son nom dans les dossiers de l'utilisateur (lecture seule)
    Chercher {
        /// Mots du nom (fautes de transcription tolérées)
        #[arg(required = true)]
        mots: Vec<String>,
        /// Dossier à parcourir en plus (en premier)
        #[arg(long)]
        dans: Option<PathBuf>,
        /// Extensions gardées, séparées par des virgules (pdf,docx) ; les dossiers sont alors exclus
        #[arg(long = "type")]
        types: Option<String>,
        /// Résultats imprimés au plus
        #[arg(long, default_value_t = 8)]
        max: usize,
    },
    /// Ouvre un fichier ou un dossier avec son application et constate la fenêtre ; refuse les exécutables et les scripts
    Ouvrir {
        /// Chemin entier du fichier ou du dossier (ligne « chemin : » de « chercher »)
        chemin: PathBuf,
    },
}

// ------------------------------------------------------------------ texte

/// Texte sur une ligne (fins de ligne et caractères de contrôle remplacés par un espace), coupé
/// à `max` caractères avec « … ».
pub fn tronque(s: &str, max: usize) -> String {
    let flat: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let flat = flat.trim();
    if flat.chars().count() <= max {
        return flat.to_string();
    }
    let mut out: String = flat.chars().take(max).collect();
    out.push('…');
    out
}

/// Libellé d'une fenêtre pour la sortie : programme et titre coupé à 80 caractères.
pub fn libelle(w: &WinInfo) -> String {
    format!("{} « {} »", if w.exe.is_empty() { "?" } else { &w.exe }, tronque(&w.title, 80))
}

// ------------------------------------------------------------------ choix de la fenêtre

/// Score minimal d'une fenêtre désignée (celui du rangement des fenêtres par défaut).
const SEUIL_FENETRE: f64 = 0.8;

/// Fenêtre retenue pour un nom.
#[derive(Debug, Clone, PartialEq)]
pub struct Choisie {
    pub fenetre: WinInfo,
    /// Fenêtres au même score (1 : seule) ; la plus haute dans la pile a été prise.
    pub egalite: usize,
    /// Libellés des fenêtres à égalité, celle retenue d'abord ; vide quand elle est seule.
    pub rivales: Vec<String>,
}

/// Fenêtre visible, titrée, qui répond, et qui n'est ni Sooavoice ni le shell (dialogues compris).
fn designable(w: &WinInfo, own_pid: u32) -> bool {
    w.visible && !w.cloaked && !w.tool && !w.hung && !w.title.trim().is_empty() && w.pid != own_pid && !crate::win::foreground::is_shell_class(&w.class)
}

/// Tous les mots de `q` (normalisé) présents en mots entiers dans le titre ou le programme.
fn tous_les_mots(q: &str, w: &WinInfo) -> bool {
    let hay = format!(" {} {} ", normalize(&w.title), normalize(w.exe.trim_end_matches(".exe").trim_end_matches(".EXE")));
    let mut mots = q.split(' ').filter(|m| !m.is_empty()).peekable();
    mots.peek().is_some() && mots.all(|m| hay.contains(&format!(" {m} ")))
}

/// Fenêtre désignée par `selecteur` parmi `wins` (ordre d'empilement, la plus haute d'abord) :
/// « active » (celle du premier plan), un programme ou des mots du titre. Classement du
/// rangement des fenêtres (`arrange::find_window`) sur les fenêtres utiles, réduites comprises,
/// puis sur les dialogues ; à défaut, tous les mots dits présents dans le titre. À égalité, la
/// plus haute dans la pile.
pub fn choisir_fenetre(selecteur: &str, wins: &[WinInfo], premier_plan: Option<isize>, own_pid: u32) -> Result<Choisie, String> {
    let q = normalize(selecteur);
    if q.is_empty() {
        return Err("fenêtre non désignée".into());
    }
    if matches!(q.as_str(), "active" | "actif" | "fenetre active" | "premier plan") {
        let f = premier_plan.ok_or("aucune fenêtre au premier plan")?;
        let w = wins.iter().find(|w| w.hwnd == f).ok_or("la fenêtre au premier plan n'est pas visible")?;
        return Ok(Choisie { fenetre: w.clone(), egalite: 1, rivales: Vec::new() });
    }
    let utiles: Vec<WinInfo> = wins.iter().filter(|w| arrange::useful(w, own_pid, true)).cloned().collect();
    let autres: Vec<WinInfo> = wins.iter().filter(|w| designable(w, own_pid) && !utiles.iter().any(|u| u.hwnd == w.hwnd)).cloned().collect();
    for groupe in [&utiles, &autres] {
        if let Some(w) = arrange::find_window(&q, &[], groupe, true, SEUIL_FENETRE, &[]) {
            let best = arrange::window_score(&q, &[], w, true);
            let egales: Vec<&WinInfo> = groupe.iter().filter(|o| (arrange::window_score(&q, &[], o, true) - best).abs() < 1e-9).collect();
            return Ok(Choisie { fenetre: w.clone(), egalite: egales.len().max(1), rivales: rivales(w, &egales) });
        }
    }
    for groupe in [&utiles, &autres] {
        let ok: Vec<&WinInfo> = groupe.iter().filter(|w| tous_les_mots(&q, w)).collect();
        if let Some(w) = ok.first() {
            return Ok(Choisie { fenetre: (*w).clone(), egalite: ok.len(), rivales: rivales(w, &ok) });
        }
    }
    Err(format!("aucune fenêtre ne correspond à « {} »", tronque(selecteur, 60)))
}

/// Libellés des fenêtres `egales`, `retenue` d'abord ; vide si elle est seule.
fn rivales(retenue: &WinInfo, egales: &[&WinInfo]) -> Vec<String> {
    if egales.len() < 2 {
        return Vec::new();
    }
    std::iter::once(retenue).chain(egales.iter().copied().filter(|o| o.hwnd != retenue.hwnd)).map(libelle).collect()
}

/// Nom de l'exécutable de ce processus (« sooavoice.exe »). Les sous-commandes tournent dans un
/// processus court : les fenêtres de l'application ne sont pas celles de son PID, elles se
/// reconnaissent à leur programme.
pub(crate) fn exe_propre() -> String {
    std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string())).unwrap_or_default()
}

/// Fenêtre de Sooavoice (réglages, bulle, accord) : jamais lue, actionnée ni comptée comme
/// l'effet d'un geste. `exe_propre` : programme de ce processus.
pub fn fenetre_de_sooavoice(w: &WinInfo, exe_propre: &str) -> bool {
    w.exe.eq_ignore_ascii_case("sooavoice.exe") || (!exe_propre.is_empty() && w.exe.eq_ignore_ascii_case(exe_propre))
}

/// Les fenêtres de `wins` qui ne sont pas à Sooavoice (ordre gardé).
pub fn hors_sooavoice(wins: Vec<WinInfo>, exe_propre: &str) -> Vec<WinInfo> {
    wins.into_iter().filter(|w| !fenetre_de_sooavoice(w, exe_propre)).collect()
}

/// Fenêtre désignée maintenant (lecture du bureau), avec la ligne « fenêtre : … » à imprimer.
/// Les fenêtres de Sooavoice ne sont jamais désignées. En cas d'échec : le motif et la liste des
/// fenêtres utiles (code 2). Le troisième élément : libellés des fenêtres à égalité avec celle
/// retenue (vide quand elle est seule) ; un geste ne se fait pas dans une fenêtre tirée au sort.
pub(crate) fn fenetre_designee(selecteur: &str) -> Result<(WinInfo, String, Vec<String>), String> {
    let propre = exe_propre();
    let toutes = arrange::win::list();
    let premier_plan = arrange::win::foreground_hwnd();
    if premier_plan.is_some_and(|f| toutes.iter().any(|w| w.hwnd == f && fenetre_de_sooavoice(w, &propre))) && choisir_fenetre(selecteur, &toutes, premier_plan, 0).is_ok_and(|c| Some(c.fenetre.hwnd) == premier_plan) {
        return Err("la fenêtre désignée est une fenêtre de Sooavoice : elle ne se pilote pas".into());
    }
    let wins = hors_sooavoice(toutes, &propre);
    let own = std::process::id();
    match choisir_fenetre(selecteur, &wins, premier_plan, own) {
        Ok(c) => {
            let mut ligne = format!("fenêtre : {}", libelle(&c.fenetre));
            if c.fenetre.minimized {
                ligne.push_str(" (réduite)");
            }
            if c.egalite > 1 {
                ligne.push_str(&format!(" ({} fenêtres à égalité : la plus haute dans la pile)", c.egalite));
            }
            Ok((c.fenetre, ligne, c.rivales))
        }
        Err(e) => {
            let mut msg = format!("{e}\nfenêtres ouvertes :");
            for w in wins.iter().filter(|w| arrange::useful(w, own, true)) {
                msg.push_str(&format!("\n  {}", libelle(w)));
            }
            Err(msg)
        }
    }
}

// ------------------------------------------------------------------ verrou des gestes

/// Geste qui demande un accord vocal avant d'être fait : les catégories du verrou.
pub use crate::pilot::verrou::Categorie;

/// Verbes (mots entiers, normalisés) qui paient, achètent, commandent ou abonnent par eux-mêmes.
/// « pay » compris, même dans « Google Pay » : sur une page de paiement, ce bouton paie.
const VERBES_PAIEMENT: &[&str] = &[
    "payer", "payez", "payons", "pay", "acheter", "achetez", "achetons", "buy", "purchase", "commander", "commandez", "commandons", "abonner", "abonnez", "subscribe",
    "checkout", "donate",
];

/// Locutions de paiement (mots consécutifs). Les formes « je … » sont ici : seules, « paie »
/// (bulletins de paie), « commande » ou « acheté » sont des noms ou des états.
const LOCUTIONS_PAIEMENT: &[&str] = &["je paie", "je paye", "j achete", "je commande", "je m abonne", "check out", "faire un don", "passer commande"];

/// Noms d'un paiement : ils n'engagent qu'avec un verbe d'action (« Valider ma commande »,
/// « Procéder au paiement », « Order now ») ; seuls, ce sont des rubriques.
const NOMS_PAIEMENT: &[&str] = &["paiement", "commande", "achat", "abonnement", "payment", "order"];

/// Verbes d'action qui, avec un nom de paiement, engagent.
const ACTIONS_PAIEMENT: &[&str] = &[
    "valider", "validez", "valide", "confirmer", "confirmez", "confirme", "finaliser", "finalisez", "finalise", "passer", "passez", "passe", "proceder", "procedez", "procede",
    "terminer", "terminez", "effectuer", "effectuez", "regler", "reglez", "complete", "confirm", "place", "finalize", "finish", "submit", "proceed", "now", "je",
];

/// Locutions (normalisées) d'une suppression définitive.
const LOCUTIONS_SUPPRESSION: &[&str] = &["vider la corbeille", "videz la corbeille", "empty trash", "empty the trash", "empty recycle bin", "empty the recycle bin", "empty bin"];

/// Verbes de suppression : ils ne sont verrouillés qu'avec un mot de `DEFINITIF` ou de `COMPTES`.
const VERBES_SUPPRESSION: &[&str] = &["supprimer", "supprimez", "supprime", "suppression", "effacer", "effacez", "efface", "delete", "erase", "remove"];
const DEFINITIF: &[&str] = &["definitivement", "definitive", "definitif", "permanently", "permanent", "forever", "irreversible"];
const COMPTES: &[&str] = &["compte", "account"];

/// Locutions qui, dans le texte d'un dialogue, disent qu'on ne reviendra pas en arrière.
const SANS_RETOUR: &[&str] = &["cannot be undone", "can t be undone", "can not be undone", "ne peut pas etre annulee", "ne pourra pas etre annulee", "ne peut pas etre annule", "ne pourra pas etre annule"];

/// Verbes (mots entiers, normalisés) d'un envoi ou d'une publication. « poste » n'y est pas
/// (« Poste de travail »), ni « envoyés » (dossier des messages envoyés).
const VERBES_ENVOI: &[&str] =
    &["envoyer", "envoyez", "envoie", "envoyons", "send", "publier", "publiez", "publie", "publish", "post", "poster", "postez", "transferer", "transferez", "soumettre", "soumettez", "submit"];

/// Envois non verrouillés dans la fenêtre d'un assistant (la demande y est le geste voulu).
const ENVOI_ASSISTANT: &[&str] = &["envoyer", "envoyez", "envoie", "send", "soumettre", "soumettez", "submit"];

/// Locutions où un mot d'envoi n'envoie rien.
const FAUX_ENVOIS: &[&str] = &["post it"];

/// Programmes d'assistant (sans « .exe », normalisés).
const ASSISTANTS: &[&str] = &["chatgpt", "claude"];

/// Au-delà de ce nombre de mots, un nom est un texte ou un titre de lien : le mot n'engage que
/// s'il est en tête. La marge est plus large pour un paiement ou une suppression (« Cliquez ici
/// pour confirmer et payer votre commande ») que pour un envoi.
const MOTS_NOM_COURT: usize = 6;
const MOTS_NOM_COURT_GRAVE: usize = 12;

/// Noms passe-partout d'un bouton de confirmation : ils ne disent pas ce qu'ils engagent, c'est
/// le cadre (titre de la fenêtre, dialogue, texte voisin) qui le dit.
const CONFIRMATIONS: &[&str] = &[
    "confirmer", "confirmez", "confirme", "valider", "validez", "valide", "oui", "yes", "ok", "confirm", "continuer", "continue", "terminer", "finish", "finaliser", "finalize",
    "complete", "accord",
];

/// Un nom passe-partout a au plus ce nombre de mots (« Oui, continuer »).
const MOTS_CONFIRMATION: usize = 4;

/// Mots du cadre qui disent une étape de paiement (les verbes d'achat n'y sont pas : le titre
/// d'une page de boutique les porte sans qu'on y paie).
const CADRE_PAIEMENT: &[&str] = &["paiement", "paiements", "payment", "payments", "checkout", "payer", "payez", "pay", "cryptogramme", "cvv", "cvc"];
const LOCUTIONS_CADRE_PAIEMENT: &[&str] = &[
    "ma commande", "votre commande", "la commande", "cette commande", "your order", "my order", "place order", "carte bancaire", "carte de credit", "credit card", "card number",
    "numero de carte", "numero de la carte", "n de carte", "no de carte", "check out",
];

/// Programme sans « .exe », normalisé.
fn programme_nu(programme: &str) -> String {
    let p = programme.trim();
    let nu = if p.len() > 4 && p.is_char_boundary(p.len() - 4) && p[p.len() - 4..].eq_ignore_ascii_case(".exe") { &p[..p.len() - 4] } else { p };
    normalize(nu)
}

/// Rang du premier mot de `mots` présent dans `liste`.
fn rang_mot(mots: &[&str], liste: &[&str]) -> Option<usize> {
    mots.iter().position(|m| liste.contains(m))
}

/// Rang de la première locution de `liste` présente dans `mots` (mots consécutifs).
fn rang_locution(mots: &[&str], liste: &[&str]) -> Option<usize> {
    liste.iter().filter_map(|l| {
        let l: Vec<&str> = l.split(' ').collect();
        mots.windows(l.len()).position(|w| w == l.as_slice())
    }).min()
}

/// Vrai si le rang trouvé engage : n'importe où dans un nom d'au plus `court` mots, seulement en
/// tête d'un nom plus long.
fn engage(mots: &[&str], rang: Option<usize>, court: usize) -> bool {
    rang.is_some_and(|r| mots.len() <= court || r == 0)
}

/// Paiement dit par les mots d'un nom.
fn paiement(mots: &[&str]) -> bool {
    let c = MOTS_NOM_COURT_GRAVE;
    if engage(mots, rang_mot(mots, VERBES_PAIEMENT), c) || engage(mots, rang_locution(mots, LOCUTIONS_PAIEMENT), c) || mots == ["order"] {
        return true;
    }
    // Nom de paiement et verbe d'action ensemble ; dans un nom long, tous deux en tête.
    match (rang_mot(mots, NOMS_PAIEMENT), rang_mot(mots, ACTIONS_PAIEMENT)) {
        (Some(n), Some(a)) => mots.len() <= c || (n.min(a) == 0 && n.max(a) < 5),
        _ => false,
    }
}

/// Suppression définitive dite par les mots d'un nom.
fn suppression(mots: &[&str]) -> bool {
    let c = MOTS_NOM_COURT_GRAVE;
    if engage(mots, rang_locution(mots, LOCUTIONS_SUPPRESSION), c) {
        return true;
    }
    match (rang_mot(mots, VERBES_SUPPRESSION), rang_mot(mots, DEFINITIF).or(rang_mot(mots, COMPTES))) {
        (Some(v), Some(d)) => mots.len() <= c || (v.min(d) == 0 && v.max(d) < 5),
        _ => false,
    }
}

/// Mots d'envoi d'un nom qui engagent (vide : aucun).
fn envois<'a>(mots: &[&'a str]) -> Vec<&'a str> {
    let faux: Vec<usize> = FAUX_ENVOIS.iter().filter_map(|l| rang_locution(mots, &[l])).collect();
    mots.iter()
        .enumerate()
        .filter(|(i, m)| VERBES_ENVOI.contains(m) && !faux.contains(i) && (mots.len() <= MOTS_NOM_COURT || *i == 0))
        .map(|(_, m)| *m)
        .collect()
}

/// Catégorie dite par le nom seul.
fn categorie_du_nom(n: &str, prog: &str) -> Option<Categorie> {
    let mots: Vec<&str> = n.split(' ').filter(|m| !m.is_empty()).collect();
    if paiement(&mots) {
        return Some(Categorie::Paiement);
    }
    if suppression(&mots) {
        return Some(Categorie::Suppression);
    }
    let e = envois(&mots);
    if e.is_empty() {
        return None;
    }
    // Assistant : exempté seulement si TOUS les mots d'envoi du nom sont ceux d'une demande
    // (« Envoyer et publier » reste verrouillé).
    if ASSISTANTS.contains(&prog) && e.iter().all(|m| ENVOI_ASSISTANT.contains(m)) {
        return None;
    }
    Some(Categorie::Envoi)
}

/// Le nom seul évoque un paiement, une suppression définitive ou un envoi, quel que soit le
/// programme : un conteneur ainsi nommé (un `div` sans rôle « Envoyer ») garde son nom pour le
/// verrou des gestes, même quand il n'est pas un porteur.
pub(crate) fn nom_verrouille(nom: &str) -> bool {
    categorie_du_nom(&normalize(nom), "").is_some()
}

/// Verbe de la question d'un clic (le seul geste de souris qu'un accord peut couvrir en v1 : le
/// double clic verrouillé est refusé ; le paramètre sert à la phase 2, à la voix).
const VERBE_CLIC: &str = "cliquer sur";

fn question(verbe: &str, nom: &str, prog: &str, categorie: Categorie, precision: &str) -> String {
    let ou = if prog.is_empty() { "cette fenêtre" } else { prog };
    let quoi = match categorie {
        Categorie::Paiement => "c'est un paiement",
        Categorie::Suppression => "c'est une suppression définitive",
        Categorie::Envoi => "cela envoie ou publie quelque chose",
    };
    format!("Je dois {verbe} « {} » dans {ou} : {quoi}{precision}. Je le fais ?", tronque(nom, 60))
}

/// Geste verrouillé : le NOM de l'élément à actionner évoque un paiement, une suppression
/// définitive ou un envoi. Rend la catégorie et la question à dire. `programme` : exécutable de
/// la fenêtre ; dans une fenêtre d'assistant (ChatGPT, Claude), « envoyer » n'est pas verrouillé.
///
/// Le nom est comparé en mots entiers, sans accents ni casse, sur les formes courantes des verbes
/// (« Payez », « Je paie », « Commandez », « Order now », « Valider ma commande »).
pub fn geste_verrouille(nom: &str, programme: &str) -> Option<(Categorie, String)> {
    let n = normalize(nom);
    let prog = programme_nu(programme);
    let categorie = categorie_du_nom(&n, &prog)?;
    Some((categorie, question(VERBE_CLIC, nom, &prog, categorie, "")))
}

/// Catégorie dite par le cadre d'un bouton de confirmation : étape de paiement ou suppression
/// définitive. (Pas d'envoi : un titre qui parle d'envoyer ne dit pas que « OK » envoie.)
pub(crate) fn categorie_du_cadre(cadre: &[String]) -> Option<Categorie> {
    match graves_du_cadre(cadre) {
        (true, _) => Some(Categorie::Paiement),
        (false, true) => Some(Categorie::Suppression),
        (false, false) => None,
    }
}

/// Ce que dit le cadre, les deux cas lus séparément : (paiement, suppression définitive). Un cadre
/// peut dire les deux (page « Paiements », dialogue « Supprimer définitivement cette carte ? ») :
/// le paiement ne masque pas la suppression, un « Supprimer » y reste verrouillé.
fn graves_du_cadre(cadre: &[String]) -> (bool, bool) {
    let (mut paiement, mut suppression) = (false, false);
    for texte in cadre {
        let n = normalize(texte);
        let mots: Vec<&str> = n.split(' ').filter(|m| !m.is_empty()).collect();
        if rang_mot(&mots, CADRE_PAIEMENT).is_some() || rang_locution(&mots, LOCUTIONS_CADRE_PAIEMENT).is_some() || rang_locution(&mots, LOCUTIONS_PAIEMENT).is_some() {
            paiement = true;
        }
        let definitif = rang_mot(&mots, DEFINITIF).is_some() || rang_locution(&mots, SANS_RETOUR).is_some();
        let compte = rang_mot(&mots, VERBES_SUPPRESSION).is_some() && rang_mot(&mots, COMPTES).is_some();
        if definitif || compte || rang_locution(&mots, LOCUTIONS_SUPPRESSION).is_some() {
            suppression = true;
        }
    }
    (paiement, suppression)
}

/// Geste verrouillé, en tenant compte de ce qui entoure l'élément :
/// - `porteurs` : noms des éléments actionnables qui le contiennent (un texte « 12,90 € » dans un
///   lien « Payer » : l'actionner, c'est actionner le lien) ;
/// - `cadre` : titre de la fenêtre, noms des éléments qui le contiennent, textes du dialogue. Un
///   bouton passe-partout (« Confirmer », « Valider », « Oui », « OK », ou « Supprimer » pour une
///   suppression) y est verrouillé si ce cadre dit un paiement ou une suppression définitive.
pub fn geste_verrouille_dans(nom: &str, programme: &str, porteurs: &[String], cadre: &[String]) -> Option<(Categorie, String)> {
    if let Some(v) = geste_verrouille(nom, programme) {
        return Some(v);
    }
    let prog = programme_nu(programme);
    for p in porteurs {
        if let Some(c) = categorie_du_nom(&normalize(p), &prog) {
            // La question nomme ce qui est vu : le nom de l'élément s'il en a un, sinon le porteur
            // (jamais « « » »).
            let (dit, precision) = if nom.trim().is_empty() { (p.as_str(), String::new()) } else { (nom, format!(" (il est dans « {} »)", tronque(p, 60))) };
            return Some((c, question(VERBE_CLIC, dit, &prog, c, &precision)));
        }
    }
    let n = normalize(nom);
    let mots: Vec<&str> = n.split(' ').filter(|m| !m.is_empty()).collect();
    if mots.is_empty() || mots.len() > MOTS_CONFIRMATION {
        return None;
    }
    let confirme = rang_mot(&mots, CONFIRMATIONS).is_some();
    let supprime = rang_mot(&mots, VERBES_SUPPRESSION).is_some() || mots.contains(&"vider");
    if !confirme && !supprime {
        return None;
    }
    // Un mot de confirmation est verrouillé par un paiement ou une suppression du cadre ; un verbe
    // de suppression (« Supprimer », « Delete ») par une suppression du cadre, même si le cadre dit
    // aussi un paiement (lu séparément : « Payments » ne libère pas « Delete this card permanently? »).
    let c = match graves_du_cadre(cadre) {
        (true, _) if confirme => Categorie::Paiement,
        (_, true) => Categorie::Suppression,
        _ => return None,
    };
    Some((c, question(VERBE_CLIC, nom, &prog, c, ", d'après ce qui l'entoure")))
}

/// Juste avant un geste fait hors du navigateur (`pilote-ui cliquer`, `pointer`, `ecrire`, et
/// `pilote-souris`) : le verrou oublie les onglets de Chrome de toutes les conversations
/// (`verrou_hook::oublier_les_onglets`). `Err(code)` : l'état n'a pas pu être écrit, la sortie le
/// dit et le geste ne doit pas partir (code 1).
pub fn oublier_les_onglets() -> Result<(), i32> {
    issue_de_l_oubli(crate::pilot::verrou_hook::oublier_les_onglets()).map_err(|(code, ligne)| {
        dire!("{ligne}");
        code
    })
}

/// Code et ligne de sortie d'un oubli des onglets avant le geste (pur, testé).
fn issue_de_l_oubli(r: Result<(), String>) -> Result<(), (i32, String)> {
    r.map_err(|e| (CODE_ECHEC, format!("échec : état du navigateur non mis à jour ({}) ; rien n'a été fait", tronque(&e, 120))))
}

/// Juste après le constat du geste : oubli de nouveau. Un relevé des onglets (`tabs_context_mcp`)
/// lancé en parallèle et arrivé entre le premier oubli et la fin de la navigation aurait noté
/// l'ancienne page ; la fenêtre de course se referme ici (sauf navigation plus lente que le
/// constat). Le geste a eu lieu : un échec est dit, sans changer le code de sortie.
pub fn oublier_les_onglets_apres() {
    if let Some(ligne) = ligne_de_l_oubli_apres(crate::pilot::verrou_hook::oublier_les_onglets()) {
        dire!("{ligne}");
    }
}

/// Ligne de sortie d'un oubli après le geste qui a échoué (pur, testé).
fn ligne_de_l_oubli_apres(r: Result<(), String>) -> Option<String> {
    r.err().map(|e| {
        format!("attention : état du navigateur non mis à jour après le geste ({}) ; relève les onglets (tabs_context_mcp) avant tout geste dans le navigateur", tronque(&e, 120))
    })
}

/// Point d'appel unique de l'accord vocal avant un geste verrouillé : la question est posée à la
/// voix par l'application, par le même canal que le hook du verrou. `Ok(true)` : accordé (un oui
/// venu du micro) ; `Ok(false)` : pas de oui ; `Err` : accord impossible à demander. `resume` :
/// pour le journal de l'application, sans donnée personnelle (« … (pilote-ui) », « … (pilote-souris) »).
fn demander_accord(categorie: Categorie, question: &str, resume: &str) -> Result<bool, String> {
    let d = Demande { categorie, question, resume, retenir: &[] };
    accord_en_resultat(crate::pilot::verrou_hook::accord_vocal(&d), categorie)
}

/// Seul `Issue::Accorde` vaut un accord.
fn accord_en_resultat(issue: Issue, categorie: Categorie) -> Result<bool, String> {
    match issue {
        Issue::Accorde => Ok(true),
        Issue::Non | Issue::SansReponse => Ok(false),
        autre => Err(autre.motif(categorie).trim_end_matches('.').to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pilot::arrange::Rect;

    #[test]
    fn cadre_sur_ensemble_du_lexique_de_0a4bf15() {
        // Oracle : la décision de 0a4bf15 pour un bouton passe-partout dans un cadre, avec son
        // lexique de paiement (copié ici). Tout ce qu'elle verrouillait l'est encore, y compris
        // quand un mot de paiement ajouté depuis (« Payments », « CVV », « Numéro de la carte »)
        // voisine avec une suppression définitive dans le même cadre.
        const CADRE_PAIEMENT_0A4BF15: &[&str] = &["paiement", "payment", "checkout", "payer", "payez", "pay"];
        const LOCUTIONS_CADRE_PAIEMENT_0A4BF15: &[&str] = &[
            "ma commande", "votre commande", "la commande", "cette commande", "your order", "my order", "place order", "carte bancaire", "carte de credit", "credit card", "card number",
            "numero de carte", "check out",
        ];
        let categorie_0a4bf15 = |cadre: &[String]| -> Option<Categorie> {
            let mut vue = None;
            for texte in cadre {
                let n = normalize(texte);
                let mots: Vec<&str> = n.split(' ').filter(|m| !m.is_empty()).collect();
                if rang_mot(&mots, CADRE_PAIEMENT_0A4BF15).is_some() || rang_locution(&mots, LOCUTIONS_CADRE_PAIEMENT_0A4BF15).is_some() || rang_locution(&mots, LOCUTIONS_PAIEMENT).is_some() {
                    return Some(Categorie::Paiement);
                }
                let definitif = rang_mot(&mots, DEFINITIF).is_some() || rang_locution(&mots, SANS_RETOUR).is_some();
                let compte = rang_mot(&mots, VERBES_SUPPRESSION).is_some() && rang_mot(&mots, COMPTES).is_some();
                if definitif || compte || rang_locution(&mots, LOCUTIONS_SUPPRESSION).is_some() {
                    vue = Some(Categorie::Suppression);
                }
            }
            vue
        };
        let verrou_0a4bf15 = |nom: &str, cadre: &[String]| -> bool {
            if geste_verrouille(nom, "chrome.exe").is_some() {
                return true;
            }
            let n = normalize(nom);
            let mots: Vec<&str> = n.split(' ').filter(|m| !m.is_empty()).collect();
            if mots.is_empty() || mots.len() > MOTS_CONFIRMATION {
                return false;
            }
            let confirme = rang_mot(&mots, CONFIRMATIONS).is_some();
            let supprime = rang_mot(&mots, VERBES_SUPPRESSION).is_some() || mots.contains(&"vider");
            if !confirme && !supprime {
                return false;
            }
            match categorie_0a4bf15(cadre) {
                None => false,
                Some(Categorie::Paiement) => confirme,
                Some(_) => true,
            }
        };
        let textes = [
            "Payments", "Paiements - Paramètres", "CVV", "CVC", "Cryptogramme visuel", "Numéro de la carte : 4242", "N° de carte", "Paiement", "Pay with card", "Votre commande",
            "Delete this card permanently?", "Supprimer définitivement cette carte ?", "This card will be permanently removed", "Cette action est irréversible.",
            "This action cannot be undone.", "Supprimer le compte", "Vider la corbeille", "Bienvenue", "Livraison",
        ];
        let gestes = ["OK", "Confirmer", "Continuer", "Supprimer", "Delete", "Remove", "Effacer", "Vider", "Oui, supprimer", "Annuler", "Fermer"];
        let mut cadres: Vec<Vec<String>> = textes.iter().map(|t| vec![t.to_string()]).collect();
        for a in textes {
            for b in textes {
                cadres.push(vec![a.to_string(), b.to_string()]);
            }
        }
        let (mut cas, mut verrouilles) = (0usize, 0usize);
        for cadre in &cadres {
            for geste in gestes {
                cas += 1;
                if verrou_0a4bf15(geste, cadre) {
                    verrouilles += 1;
                    assert!(geste_verrouille_dans(geste, "chrome.exe", &[], cadre).is_some(), "verrouillé à 0a4bf15, libre maintenant : {geste:?} dans {cadre:?}");
                }
            }
        }
        assert!(verrouilles > 100 && verrouilles < cas, "{cas} cas, {verrouilles} verrouillés");
        // Les quatre cas de la vérification : verrouillés, comme suppression.
        for (geste, cadre) in [
            ("Delete", ["Payments", "Delete this card permanently?"]),
            ("Supprimer", ["Supprimer définitivement cette carte ?", "Numéro de la carte : 4242"]),
            ("Remove", ["CVV", "This card will be permanently removed"]),
            ("Supprimer", ["Paiements - Paramètres", "Cette action est irréversible."]),
        ] {
            let cadre: Vec<String> = cadre.iter().map(|t| t.to_string()).collect();
            assert_eq!(geste_verrouille_dans(geste, "chrome.exe", &[], &cadre).map(|(c, _)| c), Some(Categorie::Suppression), "{geste} dans {cadre:?}");
        }
        // Un cadre de paiement seul ne verrouille pas « Supprimer » (retirer une carte du panier
        // n'est pas un paiement), mais verrouille « Confirmer ».
        let cadre = vec!["Payments".to_string()];
        assert_eq!(geste_verrouille_dans("Supprimer", "chrome.exe", &[], &cadre), None);
        assert_eq!(geste_verrouille_dans("Confirmer", "chrome.exe", &[], &cadre).map(|(c, _)| c), Some(Categorie::Paiement));
    }

    /// Oubli des onglets autour d'un geste (`cliquer`, `pointer`, `ecrire`) : avant, un échec
    /// arrête tout (code 1, « rien n'a été fait ») ; après, il est dit sans changer le code.
    #[test]
    fn oubli_des_onglets_code_et_message() {
        assert_eq!(issue_de_l_oubli(Ok(())), Ok(()));
        let (code, ligne) = issue_de_l_oubli(Err("fichier tenu par un autre".into())).unwrap_err();
        assert_eq!(code, CODE_ECHEC);
        assert_eq!(ligne, "échec : état du navigateur non mis à jour (fichier tenu par un autre) ; rien n'a été fait");
        // Motif borné : la ligne reste courte.
        let (_, ligne) = issue_de_l_oubli(Err("x".repeat(500))).unwrap_err();
        assert!(ligne.chars().count() < 200, "{ligne}");
        assert_eq!(ligne_de_l_oubli_apres(Ok(())), None);
        let apres = ligne_de_l_oubli_apres(Err("disque plein".into())).unwrap();
        assert!(apres.starts_with("attention : ") && apres.contains("(disque plein)") && apres.contains("tabs_context_mcp"), "{apres}");
        assert!(!apres.contains("rien n'a été fait"), "le geste a eu lieu");
    }

    fn fen(hwnd: isize, exe: &str, title: &str) -> WinInfo {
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
            monitor: 1,
            ..Default::default()
        }
    }

    #[test]
    fn texte_tronque_sur_une_ligne() {
        assert_eq!(tronque("  bonjour  ", 80), "bonjour");
        assert_eq!(tronque("abcdef", 3), "abc…");
        assert_eq!(tronque("ligne\r\nsuite", 80), "ligne  suite");
        assert_eq!(tronque("éàü", 2), "éà…");
    }

    #[test]
    fn fenetre_par_programme_titre_ou_active() {
        let wins = vec![
            fen(1, "WindowsTerminal.exe", "Console"),
            fen(2, "chrome.exe", "Recettes de saison - Google Chrome"),
            fen(3, "chrome.exe", "Horaires des marées - Google Chrome"),
            fen(4, "notepad.exe", "notes de réunion.txt - Bloc-notes"),
        ];
        // Programme : deux fenêtres à égalité, la plus haute est prise.
        let c = choisir_fenetre("Chrome", &wins, Some(1), 9).unwrap();
        assert_eq!((c.fenetre.hwnd, c.egalite), (2, 2));
        assert_eq!(c.rivales, ["chrome.exe « Recettes de saison - Google Chrome »", "chrome.exe « Horaires des marées - Google Chrome »"]);
        // Mots du titre.
        let c = choisir_fenetre("horaires des marées", &wins, Some(1), 9).unwrap();
        assert_eq!((c.fenetre.hwnd, c.egalite), (3, 1));
        assert!(c.rivales.is_empty());
        // Mots du titre dans le désordre : repli « tous les mots ».
        assert_eq!(choisir_fenetre("marées horaires", &wins, Some(1), 9).unwrap().fenetre.hwnd, 3);
        // Nom dit d'un programme de la table des ordres simples.
        assert_eq!(choisir_fenetre("bloc-notes", &wins, Some(1), 9).unwrap().fenetre.hwnd, 4);
        // Fenêtre active.
        assert_eq!(choisir_fenetre("active", &wins, Some(3), 9).unwrap().fenetre.hwnd, 3);
        assert!(choisir_fenetre("active", &wins, None, 9).is_err());
        assert!(choisir_fenetre("tableur", &wins, Some(1), 9).is_err());
        assert!(choisir_fenetre("  ", &wins, Some(1), 9).is_err());
    }

    #[test]
    fn fenetre_dialogue_apres_les_fenetres_utiles() {
        let mut dialogue = fen(1, "notepad.exe", "Enregistrer sous");
        dialogue.owned = true;
        let wins = vec![dialogue, fen(2, "notepad.exe", "Sans titre - Bloc-notes"), fen(3, "chrome.exe", "Enregistrer sous - aide")];
        // Le programme désigne la fenêtre utile, pas son dialogue pourtant plus haut.
        assert_eq!(choisir_fenetre("notepad", &wins, Some(1), 9).unwrap().fenetre.hwnd, 2);
        // Le dialogue reste atteignable par « active ».
        assert_eq!(choisir_fenetre("active", &wins, Some(1), 9).unwrap().fenetre.hwnd, 1);
    }

    #[test]
    fn fenetres_de_sooavoice_ecartees_par_leur_programme() {
        // Le processus court n'a pas le PID de l'application : c'est le programme qui compte.
        let wins = vec![fen(5, "Sooavoice.exe", "Réglages de Sooavoice"), fen(6, "sooavoice-essai.exe", "Accord"), fen(7, "chrome.exe", "Sooavoice - documentation")];
        assert!(choisir_fenetre("sooavoice", &wins, Some(5), 9).is_ok_and(|c| c.fenetre.hwnd == 5), "sans filtre, elle serait désignée");
        let reste = hors_sooavoice(wins.clone(), "sooavoice-essai.exe");
        assert_eq!(reste.iter().map(|w| w.hwnd).collect::<Vec<_>>(), [7]);
        // Ni par son nom, ni par « active ».
        assert_eq!(choisir_fenetre("sooavoice", &reste, Some(5), 9).unwrap().fenetre.hwnd, 7);
        assert!(choisir_fenetre("réglages", &reste, Some(5), 9).is_err());
        assert!(choisir_fenetre("active", &reste, Some(5), 9).is_err());
        // Programme inconnu de ce processus : « sooavoice.exe » reste écarté, pas les fenêtres sans programme.
        assert!(fenetre_de_sooavoice(&wins[0], "") && !fenetre_de_sooavoice(&fen(8, "", "Sans programme"), ""));
    }

    fn cat(nom: &str, programme: &str) -> Option<Categorie> {
        geste_verrouille(nom, programme).map(|(c, _)| c)
    }

    #[test]
    fn gestes_verrouilles() {
        let envoi = [
            ("Envoyer", "chrome.exe"),
            ("ENVOYER", "msedge.exe"),
            ("Envoyer le message", "OUTLOOK.EXE"),
            ("Envoyez", "chrome.exe"),
            ("J'envoie", "chrome.exe"),
            ("Send", "chrome.exe"),
            ("Send message", "slack.exe"),
            ("Répondre et envoyer", "chrome.exe"),
            ("Enregistrer et envoyer", "chrome.exe"),
            ("Publier", "chrome.exe"),
            ("Publish", "chrome.exe"),
            ("Post", "chrome.exe"),
            ("Poster", "chrome.exe"),
            ("Transférer", "OUTLOOK.EXE"),
            ("Soumettre", "chrome.exe"),
            ("Submit", "firefox.exe"),
            ("Publier", "ChatGPT.exe"),
            // Assistant : un seul mot d'envoi exempté ne couvre pas l'autre.
            ("Envoyer et publier", "ChatGPT.exe"),
            ("Envoyer", ""),
        ];
        for (nom, prog) in envoi {
            assert_eq!(cat(nom, prog), Some(Categorie::Envoi), "{nom} / {prog}");
        }
        let paiement = [
            "Payer",
            "Payer 12,90 €",
            "Pay now",
            "Acheter",
            "Acheter maintenant",
            "Buy now",
            "Commander",
            "Passer la commande",
            "Place order",
            "Checkout",
            "Valider le paiement",
            "S'abonner",
            "Subscribe",
            "Confirmer l'achat",
            "Valider et payer",
            // Formes conjuguées.
            "Payez maintenant",
            "Je paie",
            "Je paye",
            "Je commande",
            "Commandez",
            "Achetez",
            "J'achète",
            "Je m'abonne",
            "Abonnez-vous",
            "Passez la commande",
            // Nom de paiement et verbe d'action.
            "Procéder au paiement",
            "Valider ma commande",
            "Finaliser la commande",
            "Confirmer l'abonnement",
            "Order now",
            "Order",
            "Complete order",
            "Confirm payment",
            "Check out",
            // Nom long : le paiement engage au-delà de six mots.
            "Cliquez ici pour confirmer et payer votre commande",
            // Bouton d'un moyen de paiement : il paie sur une page de paiement.
            "Google Pay",
        ];
        for nom in paiement {
            assert_eq!(cat(nom, "chrome.exe"), Some(Categorie::Paiement), "{nom}");
        }
        let suppression = [
            "Supprimer définitivement",
            "Supprimez définitivement",
            "Suppression définitive",
            "Delete forever",
            "Delete permanently",
            "Permanently delete",
            "Vider la corbeille",
            "Empty Trash",
            "Supprimer le compte",
            "Supprimer mon compte",
            "Delete my account",
        ];
        for nom in suppression {
            assert_eq!(cat(nom, "explorer.exe"), Some(Categorie::Suppression), "{nom}");
        }
        // Le paiement l'emporte sur l'envoi.
        assert_eq!(cat("Envoyer et payer", "chrome.exe"), Some(Categorie::Paiement));
    }

    #[test]
    fn gestes_non_verrouilles() {
        // Assistants : la demande s'envoie sans accord.
        for (nom, prog) in [("Envoyer", "ChatGPT.exe"), ("Envoyer le message", "chatgpt.exe"), ("Send prompt", "ChatGPT.exe"), ("Envoyer", "Claude.exe"), ("Submit", "claude.exe")] {
            assert_eq!(cat(nom, prog), None, "{nom} / {prog}");
        }
        let libres = [
            "Répondre",
            "Répondre à tous",
            "Supprimer",
            "Delete",
            "Rechercher",
            "Recherche Google",
            "Annuler",
            "Fermer",
            "Suivant",
            "Enregistrer",
            "Confirmer",
            "Valider",
            "Oui",
            "Messages envoyés",
            "Sent",
            "PayPal",
            "Paiement",
            "Paiements",
            "Commande",
            "Commandes",
            "Mes commandes",
            "Order history",
            "Sort order",
            "Bulletins de paie",
            "Poste de travail",
            "Postuler",
            "Post-it",
            "Corbeille",
            "Compte",
            "Abonnements",
            "Nouveau message",
            "",
            "   ",
        ];
        for nom in libres {
            assert_eq!(cat(nom, "chrome.exe"), None, "{nom}");
        }
        // Texte long ou titre de lien : le mot n'engage qu'en tête.
        assert_eq!(cat("Comment bien envoyer un colis fragile par la poste en hiver", "chrome.exe"), None);
        assert_eq!(cat("Envoyer la réponse à tous les membres de la liste maintenant", "chrome.exe"), Some(Categorie::Envoi));
        assert_eq!(cat("Dix conseils pour bien choisir son vélo avant de l'acheter en ligne cette année", "chrome.exe"), None);
    }

    fn dans(nom: &str, prog: &str, porteurs: &[&str], cadre: &[&str]) -> Option<Categorie> {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        geste_verrouille_dans(nom, prog, &v(porteurs), &v(cadre)).map(|(c, _)| c)
    }

    #[test]
    fn gestes_verrouilles_par_ce_qui_les_entoure() {
        // Texte dans un lien ou un bouton d'un autre nom : c'est le porteur qui serait actionné.
        assert_eq!(dans("12,90 €", "chrome.exe", &["Payer"], &[]), Some(Categorie::Paiement));
        assert_eq!(dans("Message prêt", "chrome.exe", &["Carte", "Envoyer"], &[]), Some(Categorie::Envoi));
        assert_eq!(dans("Flèche", "ChatGPT.exe", &["Envoyer"], &[]), None);
        assert_eq!(dans("12,90 €", "chrome.exe", &["Voir le détail"], &[]), None);
        // Bouton passe-partout d'une étape de paiement.
        for nom in ["Confirmer", "Valider", "Oui", "OK", "Continuer", "Oui, continuer", "Confirm"] {
            assert_eq!(dans(nom, "chrome.exe", &[], &["Paiement sécurisé - Boutique"]), Some(Categorie::Paiement), "{nom}");
        }
        assert_eq!(dans("Valider", "chrome.exe", &[], &["Boutique", "Récapitulatif de votre commande"]), Some(Categorie::Paiement));
        assert_eq!(dans("Confirm", "chrome.exe", &[], &["Checkout"]), Some(Categorie::Paiement));
        // Suppression définitive dite par le dialogue : « Supprimer » y est verrouillé aussi.
        for nom in ["Oui", "Supprimer", "Delete", "OK", "Confirmer"] {
            assert_eq!(dans(nom, "explorer.exe", &[], &["Supprimer le fichier", "Voulez-vous vraiment supprimer définitivement ce fichier ?"]), Some(Categorie::Suppression), "{nom}");
        }
        assert_eq!(dans("Delete", "chrome.exe", &[], &["This action cannot be undone."]), Some(Categorie::Suppression));
        assert_eq!(dans("Oui", "chrome.exe", &[], &["Supprimer votre compte ?"]), Some(Categorie::Suppression));
        // Le paiement l'emporte.
        assert_eq!(dans("Confirmer", "chrome.exe", &[], &["Action irréversible", "Paiement"]), Some(Categorie::Paiement));
        // Non-déclenchements : cadre anodin, nom qui n'est pas une confirmation, suppression simple.
        assert_eq!(dans("Confirmer", "chrome.exe", &[], &["Réglages", "Changer de langue ?"]), None);
        assert_eq!(dans("Annuler", "chrome.exe", &[], &["Paiement sécurisé"]), None);
        assert_eq!(dans("Retour au panier", "chrome.exe", &[], &["Paiement sécurisé"]), None);
        assert_eq!(dans("Supprimer", "chrome.exe", &[], &["Paiement sécurisé"]), None);
        assert_eq!(dans("Supprimer", "explorer.exe", &[], &["Supprimer le fichier", "Déplacer ce fichier vers la corbeille ?"]), None);
        assert_eq!(dans("OK", "chrome.exe", &[], &["Acheter un vélo - Boutique", "Nous utilisons des cookies"]), None);
        assert_eq!(dans("OK", "chrome.exe", &[], &["Comment envoyer un colis"]), None);
        assert_eq!(dans("Confirmer la lecture de ce long message", "chrome.exe", &[], &["Paiement"]), None);
        // Le nom seul reste examiné d'abord.
        assert_eq!(dans("Payer", "chrome.exe", &[], &[]), Some(Categorie::Paiement));
    }

    #[test]
    fn question_et_accord() {
        let (c, q) = geste_verrouille("Payer 12,90 €", "chrome.exe").unwrap();
        assert_eq!(c, Categorie::Paiement);
        assert!(q.contains("« Payer 12,90 € »") && q.contains("dans chrome") && q.contains("paiement") && q.ends_with('?'), "{q}");
        let (_, q) = geste_verrouille("Envoyer", "").unwrap();
        assert!(q.contains("cette fenêtre"), "{q}");
        // Seul un oui réel actionne ; le reste refuse (le vrai canal n'est pas appelé ici).
        assert_eq!(accord_en_resultat(Issue::Accorde, c), Ok(true));
        assert_eq!(accord_en_resultat(Issue::Non, c), Ok(false));
        assert_eq!(accord_en_resultat(Issue::SansReponse, c), Ok(false));
        for i in [Issue::Muet, Issue::Occupe, Issue::Absente, Issue::Erreur("canal coupé".into())] {
            let e = accord_en_resultat(i.clone(), c).unwrap_err();
            assert!(e.contains("paiement") && !e.ends_with('.'), "{i:?} : {e}");
        }
        // La question passe telle quelle la barrière du canal (caractères que la voix dit).
        assert_eq!(crate::pilot::verrou_hook::question_dicible(&q), q);
        // Question d'un geste verrouillé par ce qui l'entoure.
        let (_, q) = geste_verrouille_dans("12,90 €", "chrome.exe", &["Payer".to_string()], &[]).unwrap();
        assert!(q.contains("« 12,90 € »") && q.contains("il est dans « Payer »"), "{q}");
        let (_, q) = geste_verrouille_dans("Oui", "explorer.exe", &[], &["Supprimer définitivement ce fichier ?".to_string()]).unwrap();
        assert!(q.contains("suppression définitive") && q.contains("d'après ce qui l'entoure"), "{q}");
    }
}

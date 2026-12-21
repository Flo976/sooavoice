//! `pilote-ui` : UI Automation sur n'importe quelle fenêtre, sans souris ni clavier simulés et
//! sans prendre le premier plan. Seule exception : `pointer`, vrai clic dans un champ de saisie
//! (fenêtre mise au premier plan), pour le remplissage automatique d'un navigateur.
//!
//! - `lire` : l'arbre utile de la fenêtre, une ligne par élément (rôle, nom, valeur, états,
//!   repère #n). Pour Chrome et Edge, le contenu de la page de l'onglet actif en fait partie.
//! - `cliquer` : élément trouvé par son nom (candidat unique exigé), actionné par UN motif UI
//!   Automation (le premier qu'il possède : Invoke, SelectionItem, Toggle, ExpandCollapse, action
//!   par défaut), puis ce qui a changé est imprimé. Seul un changement lié à la cible vaut
//!   « constaté » (état ou disparition de l'élément, titre ou contenu de la fenêtre s'ils ne
//!   bougeaient pas avant le geste, fenêtre du même programme) ; une notification, un autre
//!   programme ou un changement de premier plan sont dits, sans valoir preuve (code 1).
//!   Le verrou des gestes regarde le nom de l'élément, ceux des éléments actionnables qui le
//!   contiennent, et, pour un bouton passe-partout (« Confirmer », « Oui »), ce qui l'entoure.
//! - `ecrire` : ValuePattern.SetValue puis relecture ; jamais dans un champ mot de passe.
//! - `attendre` : jusqu'à l'apparition d'un élément dont le nom contient un texte.
//!
//! Le repère #n est le rang de l'élément dans le parcours (profondeur par défaut) : il ne vaut
//! que tant que la fenêtre n'a pas changé, c'est pourquoi `cliquer --n` exige aussi le nom.
//! La valeur d'un champ mot de passe n'est jamais lue. Les fenêtres de Sooavoice ne se pilotent pas.
//!
//! La partie pure (rôles, rendu, choix du candidat, constat) est testée sans fenêtre ; `uia`
//! parle à Windows.

use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use super::super::arrange::{self, WinInfo};
use super::{CODE_AMBIGU, CODE_ECHEC, CODE_FAIT, CODE_REFUSE, UiAction, tronque};
use crate::voicecmd::normalize;

/// Lignes imprimées au plus par `lire`.
pub const MAX_LIGNES: usize = 250;
/// Profondeur explorée par défaut (celle des repères #n).
pub const PROFONDEUR: usize = 25;
/// Éléments visités au plus par parcours.
const MAX_NOEUDS: usize = 8000;
/// Durée d'un parcours au plus.
const DUREE_PARCOURS: Duration = Duration::from_secs(4);
/// Valeur imprimée au plus.
const MAX_VALEUR: usize = 120;
/// Nom imprimé au plus (texte d'une page).
const MAX_NOM: usize = 300;
/// Attente avant de constater l'effet d'un clic, puis seconde lecture si rien n'a changé.
const ATTENTE_EFFET: Duration = Duration::from_millis(600);
const ATTENTE_EFFET_LENT: Duration = Duration::from_millis(900);
/// Attente entre les deux lectures d'avant le geste (une fenêtre qui change seule s'y trahit) :
/// aussi longue que l'observation d'après le geste, sinon un contenu qui bouge moins vite que le
/// témoin (compteur, message entrant) passerait pour stable.
const ATTENTE_TEMOIN: Duration = Duration::from_millis(1500);
/// Résumé d'un accord demandé par `cliquer`, pour le journal de l'application.
pub(super) const RESUME_ACCORD: &str = "geste verrouillé dans une fenêtre (pilote-ui)";
/// Attente du retour de l'application actionnée (un dialogue modal retient l'appel).
const ATTENTE_ACTION: Duration = Duration::from_secs(3);
/// Attente avant de relire un champ écrit.
const ATTENTE_RELECTURE: Duration = Duration::from_millis(300);
/// Délai de `attendre` au plus, en secondes.
const DELAI_MAX: u64 = 600;
/// Période de `attendre`.
const PERIODE_ATTENTE: Duration = Duration::from_millis(400);

// ------------------------------------------------------------------ rôles

/// Rôle d'un élément, en français court.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    Bouton,
    Champ,
    Lien,
    Texte,
    Case,
    Option,
    Choix,
    Liste,
    Element,
    Menu,
    Onglet,
    Onglets,
    Image,
    Document,
    Groupe,
    Volet,
    Fenetre,
    Tableau,
    Ligne,
    Arbre,
    Noeud,
    Barre,
    Curseur,
    Entete,
    /// Barre de défilement, poignée, séparateur : ni imprimé ni exploré.
    Decor,
    Autre,
}

impl Role {
    /// Rôle d'un type de contrôle UI Automation (UIA_*ControlTypeId).
    pub fn de_type(id: i32) -> Role {
        match id {
            50000 | 50031 => Role::Bouton,
            50002 => Role::Case,
            50003 => Role::Choix,
            50004 | 50016 => Role::Champ,
            50005 => Role::Lien,
            50006 => Role::Image,
            50007 => Role::Element,
            50008 => Role::Liste,
            50009 | 50011 => Role::Menu,
            50010 | 50017 | 50021 | 50037 | 50040 => Role::Barre,
            50012 | 50015 => Role::Curseur,
            50013 => Role::Option,
            50014 | 50027 | 50038 => Role::Decor,
            50018 => Role::Onglets,
            50019 => Role::Onglet,
            50020 => Role::Texte,
            50023 => Role::Arbre,
            50024 => Role::Noeud,
            50026 => Role::Groupe,
            50028 | 50036 => Role::Tableau,
            50029 => Role::Ligne,
            50030 => Role::Document,
            50032 => Role::Fenetre,
            50033 => Role::Volet,
            50034 | 50035 => Role::Entete,
            _ => Role::Autre,
        }
    }

    pub fn nom(self) -> &'static str {
        match self {
            Role::Bouton => "Bouton",
            Role::Champ => "Champ",
            Role::Lien => "Lien",
            Role::Texte => "Texte",
            Role::Case => "Case",
            Role::Option => "Option",
            Role::Choix => "Choix",
            Role::Liste => "Liste",
            Role::Element => "Élément",
            Role::Menu => "Menu",
            Role::Onglet => "Onglet",
            Role::Onglets => "Onglets",
            Role::Image => "Image",
            Role::Document => "Document",
            Role::Groupe => "Groupe",
            Role::Volet => "Volet",
            Role::Fenetre => "Fenêtre",
            Role::Tableau => "Tableau",
            Role::Ligne => "Ligne",
            Role::Arbre => "Arbre",
            Role::Noeud => "Nœud",
            Role::Barre => "Barre",
            Role::Curseur => "Curseur",
            Role::Entete => "En-tête",
            Role::Decor => "Décor",
            Role::Autre => "Autre",
        }
    }

    const TOUS: [Role; 25] = [
        Role::Bouton,
        Role::Champ,
        Role::Lien,
        Role::Texte,
        Role::Case,
        Role::Option,
        Role::Choix,
        Role::Liste,
        Role::Element,
        Role::Menu,
        Role::Onglet,
        Role::Onglets,
        Role::Image,
        Role::Document,
        Role::Groupe,
        Role::Volet,
        Role::Fenetre,
        Role::Tableau,
        Role::Ligne,
        Role::Arbre,
        Role::Noeud,
        Role::Barre,
        Role::Curseur,
        Role::Entete,
        Role::Autre,
    ];

    /// Rôle dit (« bouton », « Liens », « en-tête », « noeud ») ; `None` : inconnu.
    pub fn depuis_nom(texte: &str) -> Option<Role> {
        let n = normalize(&texte.replace('œ', "oe").replace('Œ', "oe"));
        if n.is_empty() {
            return None;
        }
        let cle = |r: Role| normalize(&r.nom().replace('œ', "oe"));
        Role::TOUS.iter().copied().find(|r| cle(*r) == n).or_else(|| {
            // Pluriel (« Boutons », « Liens »).
            let singulier = n.strip_suffix('s')?;
            Role::TOUS.iter().copied().find(|r| cle(*r) == singulier)
        })
    }

    /// Rôle imprimé même sans nom (on peut agir dessus).
    fn interactif(self) -> bool {
        matches!(self, Role::Bouton | Role::Champ | Role::Lien | Role::Case | Role::Option | Role::Choix | Role::Onglet | Role::Curseur)
    }
}

/// Rôles d'une liste « Bouton,Champ,Lien ». `Err` : le premier nom inconnu.
pub fn roles_depuis(liste: &str) -> Result<Vec<Role>, String> {
    liste
        .split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| Role::depuis_nom(s).ok_or_else(|| s.to_string()))
        .collect()
}

pub(super) fn role_inconnu(nom: &str) -> String {
    let connus: Vec<&str> = Role::TOUS.iter().map(|r| r.nom()).collect();
    format!("rôle inconnu : « {} ». Rôles : {}", tronque(nom, 30), connus.join(", "))
}

// ------------------------------------------------------------------ arbre simplifié

/// Élément lu (structure simplifiée : celle des tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Noeud {
    /// Rang dans le parcours, à partir de 1 (#n).
    pub repere: usize,
    pub profondeur: usize,
    pub role: Role,
    pub nom: String,
    /// Valeur (jamais celle d'un champ mot de passe).
    pub valeur: Option<String>,
    pub desactive: bool,
    pub mot_de_passe: bool,
    pub coche: bool,
    pub selectionne: bool,
    /// A un motif d'action (Invoke, Toggle, SelectionItem, ExpandCollapse).
    pub actionnable: bool,
    /// A le motif Value (champ où l'on peut écrire).
    pub a_valeur: bool,
}

impl Noeud {
    fn affichable(&self) -> bool {
        self.role != Role::Decor && (!self.nom.trim().is_empty() || (!self.mot_de_passe && self.valeur.as_deref().is_some_and(|v| !v.trim().is_empty())) || self.role.interactif())
    }

    /// Ligne sans indentation : rôle, nom, valeur, états, repère.
    pub fn ligne(&self, repere: bool) -> String {
        let mut l = String::from(self.role.nom());
        if self.nom.trim().is_empty() {
            l.push_str(" (sans nom)");
        } else {
            l.push_str(&format!(" « {} »", tronque(&self.nom, MAX_NOM)));
        }
        if !self.mot_de_passe
            && let Some(v) = self.valeur.as_deref().filter(|v| !v.trim().is_empty())
        {
            l.push_str(&format!(" = « {} »", tronque(v, MAX_VALEUR)));
        }
        if self.desactive {
            l.push_str(" [désactivé]");
        }
        if self.mot_de_passe {
            l.push_str(" [mot de passe]");
        }
        if self.coche {
            l.push_str(" [coché]");
        }
        if self.selectionne {
            l.push_str(" [sélectionné]");
        }
        if repere {
            l.push_str(&format!(" #{}", self.repere));
        }
        l
    }
}

/// Options du rendu de `lire`.
#[derive(Debug, Clone, Default)]
pub struct Rendu {
    /// Seulement les éléments dont le nom ou la valeur contient ce texte.
    pub filtre: Option<String>,
    /// Seulement ces rôles (vide : tous).
    pub roles: Vec<Role>,
    /// Lignes au plus.
    pub max: usize,
    /// Imprimer les repères #n.
    pub reperes: bool,
}

/// Indentation au plus (niveaux).
const MAX_INDENT: usize = 12;

/// Lignes de l'arbre utile, et nombre de lignes omises au-delà de `max`. Sont omis : le décor,
/// les éléments de structure sans nom ni valeur, et un texte qui répète le nom de l'élément qui
/// le contient (« Lien « X » » puis « Texte « X » »). Avec un filtre ou des rôles : liste à plat.
pub fn rendre(noeuds: &[Noeud], o: &Rendu) -> (Vec<String>, usize) {
    let filtre = o.filtre.as_deref().map(normalize).filter(|f| !f.is_empty());
    let plat = filtre.is_some() || !o.roles.is_empty();
    // Ancêtres imprimables de l'élément courant.
    let mut pile: Vec<&Noeud> = Vec::new();
    let mut lignes = Vec::new();
    let mut omises = 0;
    // Profondeur du décor en cours : tout ce qu'il contient est omis.
    let mut decor: Option<usize> = None;
    for n in noeuds {
        if decor.is_some_and(|d| n.profondeur > d) {
            continue;
        }
        decor = (n.role == Role::Decor).then_some(n.profondeur);
        while pile.last().is_some_and(|p| p.profondeur >= n.profondeur) {
            pile.pop();
        }
        if !n.affichable() {
            continue;
        }
        let echo = n.role == Role::Texte && pile.last().is_some_and(|p| normalize(&p.nom) == normalize(&n.nom));
        let indent = pile.len().min(MAX_INDENT);
        pile.push(n);
        if echo {
            continue;
        }
        if !o.roles.is_empty() && !o.roles.contains(&n.role) {
            continue;
        }
        if let Some(f) = &filtre {
            let dans_valeur = !n.mot_de_passe && n.valeur.as_deref().is_some_and(|v| normalize(v).contains(f.as_str()));
            if !normalize(&n.nom).contains(f.as_str()) && !dans_valeur {
                continue;
            }
        }
        if lignes.len() >= o.max {
            omises += 1;
            continue;
        }
        lignes.push(format!("{}{}", "  ".repeat(if plat { 0 } else { indent }), n.ligne(o.reperes)));
    }
    (lignes, omises)
}

/// Résultat de la recherche d'un élément par son nom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choix {
    /// Indice dans la liste des éléments.
    Unique(usize),
    Aucun,
    Plusieurs(Vec<usize>),
    /// `--n` ne désigne pas (ou plus) un élément qui convient.
    RepereInvalide(String),
}

/// Élément désigné par `nom` (comparaison normalisée : exact d'abord, puis « contient »), parmi
/// ceux du `role` demandé. `n` : repère exigé (le nom doit correspondre aussi). Pour cliquer, les
/// éléments actionnables passent devant ceux qui ne le sont pas (un texte dans un lien du même
/// nom) ; `pour_ecrire` : seulement les éléments à valeur, et le nom peut être vide avec `n`.
pub fn candidats(noeuds: &[Noeud], nom: &str, role: Option<Role>, n: Option<usize>, pour_ecrire: bool) -> Choix {
    let q = normalize(nom);
    let convient = |x: &Noeud| x.role != Role::Decor && role.is_none_or(|r| x.role == r) && (!pour_ecrire || x.a_valeur);
    if let Some(rep) = n {
        let Some(i) = noeuds.iter().position(|x| x.repere == rep) else {
            return Choix::RepereInvalide(format!("le repère #{rep} n'existe pas (ou plus) dans cette fenêtre"));
        };
        let x = &noeuds[i];
        if !convient(x) {
            return Choix::RepereInvalide(format!("le repère #{rep} désigne {}, qui ne convient pas", x.ligne(false)));
        }
        if q.is_empty() {
            return if pour_ecrire { Choix::Unique(i) } else { Choix::RepereInvalide("un nom est exigé avec le repère".into()) };
        }
        return if normalize(&x.nom).contains(&q) {
            Choix::Unique(i)
        } else {
            Choix::RepereInvalide(format!("le repère #{rep} désigne maintenant {}, pas « {} » : la fenêtre a changé, relire", x.ligne(false), tronque(nom, 60)))
        };
    }
    if q.is_empty() {
        return Choix::Aucun;
    }
    let pool: Vec<usize> = (0..noeuds.len()).filter(|i| convient(&noeuds[*i])).collect();
    let mut trouves: Vec<usize> = pool.iter().copied().filter(|i| normalize(&noeuds[*i].nom) == q).collect();
    if trouves.is_empty() {
        trouves = pool.iter().copied().filter(|i| normalize(&noeuds[*i].nom).contains(&q)).collect();
    }
    if !pour_ecrire && trouves.iter().any(|i| noeuds[*i].actionnable) {
        trouves.retain(|i| noeuds[*i].actionnable);
    }
    match trouves.len() {
        0 => Choix::Aucun,
        1 => Choix::Unique(trouves[0]),
        _ => Choix::Plusieurs(trouves),
    }
}

/// Premier élément dont le nom contient `texte` (normalisé).
pub fn premier_contenant<'a>(noeuds: &'a [Noeud], texte: &str) -> Option<&'a Noeud> {
    let q = normalize(texte);
    if q.is_empty() {
        return None;
    }
    noeuds.iter().find(|n| n.role != Role::Decor && normalize(&n.nom).contains(&q))
}

/// Empreinte du contenu d'une fenêtre (rôles, noms, valeurs, états), pour constater un changement.
pub fn empreinte(noeuds: &[Noeud]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for n in noeuds.iter().filter(|n| n.role != Role::Decor) {
        (n.role, &n.nom, n.coche, n.selectionne, n.desactive).hash(&mut h);
        if !n.mot_de_passe {
            n.valeur.hash(&mut h);
        }
    }
    h.finish()
}

// ------------------------------------------------------------------ ce qui entoure un élément

/// Taille au plus du voisinage d'un élément (dialogue, encart) dont les textes sont lus.
const VOISINAGE: usize = 80;
/// Textes du voisinage gardés au plus.
const TEXTES_VOISINAGE: usize = 60;

/// Indice qui suit le dernier descendant de l'élément `j`.
fn fin_du_sous_arbre(noeuds: &[Noeud], j: usize) -> usize {
    (j + 1..noeuds.len()).find(|k| noeuds[*k].profondeur <= noeuds[j].profondeur).unwrap_or(noeuds.len())
}

/// Ce qui entoure l'élément d'indice `i`, pour le verrou des gestes (`geste_verrouille_dans`) :
/// - les porteurs : noms des éléments actionnables qui le contiennent (lien, bouton, élément de
///   liste) ; actionner un texte par son action par défaut, c'est actionner son porteur ;
/// - le cadre : le titre de la fenêtre, les noms de tous les éléments qui le contiennent, et les
///   textes de son voisinage (textes, en-têtes, champs, cases, options, onglets, éléments) — le plus
///   grand ensemble qui le contient sans dépasser 80 éléments (un dialogue entier, un encart d'une
///   page) ; 60 noms au plus, dans l'ordre de l'arbre, sauf ceux qui disent un paiement ou une
///   suppression définitive : ils entrent tous, hors de ce plafond. Borné par la structure de l'arbre (`pilote-ui` ne lit pas les rectangles), là où
///   `pilote-souris` borne par la distance au point.
pub fn contexte_de(noeuds: &[Noeud], i: usize, titre: &str) -> (Vec<String>, Vec<String>) {
    let mut porteurs = Vec::new();
    let mut cadre: Vec<String> = Vec::new();
    if !titre.trim().is_empty() {
        cadre.push(titre.to_string());
    }
    let Some(cible) = noeuds.get(i) else { return (porteurs, cadre) };
    let mut profondeur = cible.profondeur;
    let mut boite = i;
    for j in (0..i).rev() {
        let a = &noeuds[j];
        if a.profondeur >= profondeur {
            continue;
        }
        profondeur = a.profondeur;
        if !a.nom.trim().is_empty() {
            cadre.push(a.nom.clone());
            if a.actionnable || matches!(a.role, Role::Bouton | Role::Lien | Role::Element | Role::Option | Role::Onglet | Role::Menu | Role::Noeud | Role::Case) {
                porteurs.push(a.nom.clone());
            }
        }
        if fin_du_sous_arbre(noeuds, j) - j <= VOISINAGE {
            boite = j;
        }
        if profondeur == 0 {
            break;
        }
    }
    let textes = (boite..fin_du_sous_arbre(noeuds, boite))
        .filter(|k| *k != i)
        .map(|k| &noeuds[k])
        // Textes, en-têtes, champs, et les états de la page (case, option, onglet, élément d'étape) ;
        // pas un autre bouton ou lien (le cadre de `pilote-souris`, lui, prend tous les rôles).
        .filter(|n| matches!(n.role, Role::Texte | Role::Entete | Role::Champ | Role::Case | Role::Option | Role::Onglet | Role::Element) && !n.nom.trim().is_empty());
    // Les noms porteurs d'un mot grave (paiement, suppression définitive, comme le verrou des
    // gestes les reconnaît) entrent tous, hors du plafond : une liste de 30 fichiers ne doit pas
    // éjecter « Ces éléments seront supprimés définitivement. ». Le plafond ne borne que le reste.
    // L'ordre de l'arbre est gardé.
    let mut autres = 0usize;
    for n in textes {
        if super::categorie_du_cadre(std::slice::from_ref(&n.nom)).is_some() {
            cadre.push(n.nom.clone());
        } else if autres < TEXTES_VOISINAGE {
            autres += 1;
            cadre.push(n.nom.clone());
        }
    }
    (porteurs, cadre)
}

// ------------------------------------------------------------------ constat

/// Fenêtre visible du bureau, pour le constat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FenetreVue {
    pub hwnd: isize,
    /// Processus de la fenêtre : seule une fenêtre du programme actionné est liée au geste.
    pub pid: u32,
    pub libelle: String,
    /// Infobulle (ToolTip) : le survol seul la fait apparaître ; elle ne prouve jamais un geste.
    pub infobulle: bool,
}

/// Classes de fenêtre des infobulles (Win32 et variantes) ; comparées sans casse.
const CLASSES_INFOBULLE: &[&str] = &["tooltips_class32", "tooltips_class"];

/// Type de contrôle UI Automation d'une infobulle (UIA_ToolTipControlTypeId).
pub const TYPE_INFOBULLE: i32 = 50022;

/// Fenêtre d'infobulle (pur, testé) : sa classe Win32, ou le type de contrôle UI Automation de
/// sa racine quand il a été lu (`None` : non lu). Une infobulle de Chrome a la classe des menus
/// (`Chrome_WidgetWin_1`) : seul son type la distingue.
pub fn est_infobulle(classe: &str, type_id: Option<i32>) -> bool {
    CLASSES_INFOBULLE.iter().any(|c| classe.trim().eq_ignore_ascii_case(c)) || type_id == Some(TYPE_INFOBULLE)
}

/// Une infobulle est apparue entre `avant` et `apres` (pur, testé) : un changement de l'écran
/// autour du point peut alors venir d'elle seule. Seulement pour les tests : le vrai chemin juge
/// par `infobulle_en_jeu` (apparue, mais aussi déjà là ou fermée).
#[cfg(test)]
pub fn infobulle_apparue(avant: &Instantane, apres: &Instantane) -> bool {
    apres.fenetres.iter().any(|f| f.infobulle && !avant.fenetres.iter().any(|a| a.hwnd == f.hwnd))
}

/// Une infobulle est à l'écran dans l'un des instantanés (pur, testé) : apparue, mais aussi déjà
/// là avant le geste (laissée par un survol) et fermée par lui ou par son délai. Dans tous ces cas
/// un changement des pixels autour du point peut venir d'elle seule : les pixels ne prouvent rien.
pub fn infobulle_en_jeu(instantanes: &[&Instantane]) -> bool {
    instantanes.iter().any(|i| i.fenetres.iter().any(|f| f.infobulle))
}

/// Type de racine qui peut envelopper une infobulle (volet, fenêtre, élément personnalisé) : ses
/// enfants directs sont lus pour la reconnaître.
pub fn enveloppe_d_infobulle(type_racine: i32) -> bool {
    matches!(type_racine, 50033 | 50032 | 50025)
}

/// Type à retenir pour une fenêtre surgissante (pur, testé) : celui de sa racine, ou
/// `TYPE_INFOBULLE` si une racine d'enveloppe a une infobulle pour enfant direct (dans le doute,
/// une infobulle : jamais une preuve).
pub fn type_d_infobulle(racine: Option<i32>, enfants: &[i32]) -> Option<i32> {
    match racine {
        Some(r) if enveloppe_d_infobulle(r) && enfants.contains(&TYPE_INFOBULLE) => Some(TYPE_INFOBULLE),
        r => r,
    }
}

/// Ce qu'on observe d'une fenêtre et de l'élément actionné, avant ou après le geste.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Instantane {
    /// Titre de la fenêtre ; `None` : elle n'existe plus.
    pub titre: Option<String>,
    /// Fenêtres visibles et titrées du bureau, hors Sooavoice.
    pub fenetres: Vec<FenetreVue>,
    pub premier_plan: Option<isize>,
    /// L'élément actionné (au même repère, même rôle et même nom) ; `None` : il n'y est plus.
    pub element: Option<Noeud>,
    /// Éléments de même rôle et de même nom dans la fenêtre.
    pub homonymes: usize,
    pub empreinte: u64,
    pub elements: usize,
    /// Le parcours a été interrompu (temps, nombre d'éléments).
    pub tronque: bool,
}

/// Ce qui a changé après un geste.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Effet {
    /// Changements liés à la cible : eux seuls valent « constaté ».
    pub preuves: Vec<String>,
    /// Changements vus sur le bureau que rien ne lie au geste (notification, autre programme,
    /// fenêtre qui changeait déjà seule).
    pub autres: Vec<String>,
}

/// Changements observables entre `avant` et `apres` le geste fait dans une fenêtre du processus
/// `pid`. `temoin` : lecture antérieure à `avant`, sans geste entre les deux ; ce qui a bougé de
/// l'une à l'autre (titre animé, horloge, page encore en construction) change seul et ne prouve
/// rien. Sont des preuves : l'état de l'élément, sa disparition, la fermeture de la fenêtre, son
/// titre s'il était stable, une fenêtre du même programme apparue ou fermée. Une fenêtre d'un
/// autre programme et un changement de premier plan n'en sont pas. Le contenu de la fenêtre qui
/// change (empreinte), même stable avant, n'appuie qu'une autre preuve : seul, rien ne le lie à
/// la cible (un message entrant, une page qui finit de charger le changent aussi).
pub fn constat(temoin: &Instantane, avant: &Instantane, apres: &Instantane, pid: u32) -> Effet {
    let mut e = Effet::default();
    let connue = |h: isize| avant.fenetres.iter().chain(&temoin.fenetres).any(|f| f.hwnd == h);
    for f in apres.fenetres.iter().filter(|f| !connue(f.hwnd)) {
        // Une infobulle apparaît au simple survol (le curseur arrive sur l'élément) : jamais une
        // preuve, même du programme actionné.
        if f.infobulle && !f.libelle.starts_with("infobulle") {
            // Surgissante au type illisible (`souris::surgissante_vue`) : dans le doute, pas de preuve.
            e.autres.push(format!("{} apparue : dans le doute, elle ne prouve pas le geste", f.libelle));
        } else if f.infobulle {
            e.autres.push(format!("infobulle apparue ({}) : le survol seul la montre, cela ne prouve pas le geste", f.libelle));
        } else if f.pid == pid {
            e.preuves.push(format!("nouvelle fenêtre du même programme : {}", f.libelle));
        } else {
            e.autres.push(format!("nouvelle fenêtre d'un autre programme : {}", f.libelle));
        }
    }
    let Some(titre) = &apres.titre else {
        e.preuves.insert(0, "la fenêtre s'est fermée".to_string());
        return e;
    };
    if avant.titre.as_deref() != Some(titre.as_str()) {
        if temoin.titre == avant.titre {
            e.preuves.push(format!("le titre de la fenêtre est maintenant « {} »", tronque(titre, 80)));
        } else {
            e.autres.push("le titre de la fenêtre a changé, mais il changeait déjà avant le geste".to_string());
        }
    }
    for f in avant.fenetres.iter().filter(|f| !apres.fenetres.iter().any(|a| a.hwnd == f.hwnd)) {
        // Une infobulle se ferme seule (délai, curseur parti) : pas une preuve non plus.
        if f.infobulle && !f.libelle.starts_with("infobulle") {
            e.autres.push(format!("{} fermée : dans le doute, elle ne prouve pas le geste", f.libelle));
        } else if f.infobulle {
            e.autres.push(format!("infobulle fermée ({})", f.libelle));
        } else if f.pid == pid {
            e.preuves.push(format!("fenêtre du même programme fermée : {}", f.libelle));
        } else {
            e.autres.push(format!("fenêtre d'un autre programme fermée : {}", f.libelle));
        }
    }
    if avant.premier_plan != apres.premier_plan {
        match apres.premier_plan.and_then(|p| apres.fenetres.iter().find(|f| f.hwnd == p)) {
            Some(f) => e.autres.push(format!("le premier plan est passé à {}", f.libelle)),
            None => e.autres.push("le premier plan a changé".to_string()),
        }
    }
    match (&avant.element, &apres.element) {
        (Some(a), Some(b)) => {
            if a.coche != b.coche {
                e.preuves.push(if b.coche { "l'élément est maintenant coché" } else { "l'élément n'est plus coché" }.to_string());
            }
            if a.selectionne != b.selectionne {
                e.preuves.push(if b.selectionne { "l'élément est maintenant sélectionné" } else { "l'élément n'est plus sélectionné" }.to_string());
            }
            if a.desactive != b.desactive {
                e.preuves.push(if b.desactive { "l'élément est maintenant désactivé" } else { "l'élément est maintenant activé" }.to_string());
            }
            if !a.mot_de_passe && !b.mot_de_passe && a.valeur != b.valeur {
                e.preuves.push("la valeur de l'élément a changé".to_string());
            }
        }
        (Some(_), None) if apres.homonymes < avant.homonymes && !apres.tronque => e.preuves.push("l'élément a disparu".to_string()),
        _ => {}
    }
    if avant.empreinte != apres.empreinte && !(avant.tronque || apres.tronque) {
        if temoin.empreinte == avant.empreinte && !temoin.tronque {
            let l = format!("le contenu de la fenêtre a changé ({} éléments avant, {} après ; il ne bougeait pas avant le geste)", avant.elements, apres.elements);
            if e.preuves.is_empty() {
                e.autres.push(format!("{l} : cela seul ne prouve pas le geste"));
            } else {
                e.preuves.push(l);
            }
        } else {
            e.autres.push("le contenu de la fenêtre a changé, mais il changeait déjà avant le geste".to_string());
        }
    }
    e
}

/// Même texte, aux espaces et fins de ligne près (un éditeur en ajoute).
fn meme_texte(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

/// Vrai si le premier Document du parcours n'a aucun descendant.
fn premier_document_vide(noeuds: &[Noeud]) -> bool {
    noeuds.iter().position(|n| n.role == Role::Document).is_some_and(|i| noeuds.get(i + 1).is_none_or(|s| s.profondeur <= noeuds[i].profondeur))
}

// ------------------------------------------------------------------ UI Automation

pub(super) mod uia {
    use std::time::Instant;

    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, ExpandCollapseState_Collapsed, ExpandCollapseState_LeafNode, IUIAutomation, IUIAutomationCacheRequest, IUIAutomationElement,
        IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern, IUIAutomationSelectionItemPattern,
        IUIAutomationTogglePattern, IUIAutomationTreeWalker, IUIAutomationValuePattern, UIA_ControlTypePropertyId, UIA_ExpandCollapsePatternId,
        UIA_InvokePatternId, UIA_IsEnabledPropertyId, UIA_IsExpandCollapsePatternAvailablePropertyId, UIA_IsInvokePatternAvailablePropertyId,
        UIA_IsPasswordPropertyId, UIA_IsSelectionItemPatternAvailablePropertyId, UIA_IsTogglePatternAvailablePropertyId,
        UIA_IsValuePatternAvailablePropertyId, UIA_LegacyIAccessiblePatternId, UIA_NamePropertyId, UIA_PROPERTY_ID, UIA_SelectionItemIsSelectedPropertyId,
        UIA_SelectionItemPatternId, UIA_TogglePatternId, UIA_ToggleToggleStatePropertyId, UIA_ValuePatternId, UIA_ValueValuePropertyId,
    };
    use windows::core::BSTR;

    use super::super::super::arrange::tabs::Com;
    use super::{Noeud, Role};

    /// Client UI Automation avec sa demande de cache (un appel inter-processus par élément).
    /// Ordre des champs : les interfaces sont libérées avant `CoUninitialize`.
    pub struct Session {
        pub(in crate::pilot::outils) auto: IUIAutomation,
        walker: IUIAutomationTreeWalker,
        cache: IUIAutomationCacheRequest,
        _com: Com,
    }

    /// Bornes d'un parcours.
    pub struct Limites {
        pub profondeur: usize,
        pub noeuds: usize,
        pub fin: Instant,
    }

    /// Arbre lu : les éléments simplifiés et, au même indice, leur élément UI Automation.
    #[derive(Default)]
    pub struct Arbre {
        pub noeuds: Vec<Noeud>,
        pub elements: Vec<IUIAutomationElement>,
        /// Parcours interrompu par le temps ou le nombre d'éléments.
        pub coupe: Option<&'static str>,
        /// Des éléments existent sous la profondeur explorée.
        pub plus_profond: bool,
    }

    impl Arbre {
        pub fn tronque(&self) -> bool {
            self.coupe.is_some()
        }

        /// Vrai si le premier document de la fenêtre (la page d'un navigateur) est vide. Les
        /// documents suivants (cadres vides, encarts) ne comptent pas.
        pub fn page_vide(&self) -> bool {
            super::premier_document_vide(&self.noeuds)
        }
    }

    /// Propriétés mises en cache à chaque pas du parcours. La valeur n'y est PAS : elle est lue à
    /// part, jamais pour un champ mot de passe.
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
    ];

    impl Session {
        pub fn ouvrir() -> Result<Self, String> {
            let com = Com::init();
            let err = |e: windows::core::Error| format!("UI Automation indisponible ({e})");
            // SAFETY : création d'objets COM du système.
            unsafe {
                let auto: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).map_err(err)?;
                let walker = auto.ControlViewWalker().map_err(err)?;
                let cache = auto.CreateCacheRequest().map_err(err)?;
                for p in PROPRIETES {
                    cache.AddProperty(*p).map_err(err)?;
                }
                Ok(Self { auto, walker, cache, _com: com })
            }
        }

        /// Session bornée, réservée à la souris (`pilote-souris`) : `CUIAutomation8` et
        /// `IUIAutomation2`, transaction de 1,2 s et connexion de 1 s au plus par appel (une
        /// application qui ne répond pas ne retient pas le geste). Repli sur `CUIAutomation` si
        /// `CUIAutomation8` manque (Windows ancien) : délais par défaut.
        pub fn ouvrir_bornee() -> Result<Self, String> {
            use windows::Win32::UI::Accessibility::{CUIAutomation8, IUIAutomation2};
            use windows::core::Interface;
            let com = Com::init();
            let err = |e: windows::core::Error| format!("UI Automation indisponible ({e})");
            // SAFETY : création d'objets COM du système.
            unsafe {
                let auto: IUIAutomation = match CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) {
                    Ok(a) => a,
                    Err(_) => CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).map_err(err)?,
                };
                if let Ok(a2) = auto.cast::<IUIAutomation2>() {
                    let _ = a2.SetTransactionTimeout(1200);
                    let _ = a2.SetConnectionTimeout(1000);
                }
                let walker = auto.ControlViewWalker().map_err(err)?;
                let cache = auto.CreateCacheRequest().map_err(err)?;
                for p in PROPRIETES {
                    cache.AddProperty(*p).map_err(err)?;
                }
                Ok(Self { auto, walker, cache, _com: com })
            }
        }

        /// Élément simplifié d'un élément dont le cache est rempli.
        fn noeud(&self, el: &IUIAutomationElement, profondeur: usize, repere: usize) -> Noeud {
            // SAFETY : lectures du cache d'un élément valide ; une erreur donne la valeur neutre.
            unsafe {
                let dispo = |id: UIA_PROPERTY_ID| el.GetCachedPropertyValue(id).ok().and_then(|v| bool::try_from(&v).ok()).unwrap_or(false);
                let entier = |id: UIA_PROPERTY_ID| el.GetCachedPropertyValueEx(id, true).ok().and_then(|v| i32::try_from(&v).ok());
                let role = el.CachedControlType().map(|t| Role::de_type(t.0)).unwrap_or(Role::Autre);
                // Illisible : traité comme un mot de passe (la valeur n'est ni lue ni imprimée).
                let mot_de_passe = el.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(true);
                let a_valeur = dispo(UIA_IsValuePatternAvailablePropertyId);
                // Lue hors cache, et jamais pour un mot de passe.
                let valeur = if a_valeur && !mot_de_passe && role != Role::Decor {
                    el.GetCurrentPropertyValueEx(UIA_ValueValuePropertyId, true)
                        .ok()
                        .and_then(|v| BSTR::try_from(&v).ok())
                        .map(|b| b.to_string())
                        .filter(|s| !s.trim().is_empty())
                } else {
                    None
                };
                Noeud {
                    repere,
                    profondeur,
                    role,
                    nom: el.CachedName().map(|b| b.to_string()).unwrap_or_default(),
                    valeur,
                    desactive: el.CachedIsEnabled().is_ok_and(|b| !b.as_bool()),
                    mot_de_passe,
                    // ToggleState_On.
                    coche: entier(UIA_ToggleToggleStatePropertyId) == Some(1),
                    selectionne: el
                        .GetCachedPropertyValueEx(UIA_SelectionItemIsSelectedPropertyId, true)
                        .ok()
                        .and_then(|v| bool::try_from(&v).ok())
                        .unwrap_or(false),
                    actionnable: dispo(UIA_IsInvokePatternAvailablePropertyId)
                        || dispo(UIA_IsTogglePatternAvailablePropertyId)
                        || dispo(UIA_IsSelectionItemPatternAvailablePropertyId)
                        || dispo(UIA_IsExpandCollapsePatternAvailablePropertyId),
                    a_valeur,
                }
            }
        }

        fn visiter(&self, el: &IUIAutomationElement, profondeur: usize, a: &mut Arbre, l: &Limites) {
            let n = self.noeud(el, profondeur, a.noeuds.len() + 1);
            let decor = n.role == Role::Decor;
            a.noeuds.push(n);
            a.elements.push(el.clone());
            if decor {
                return;
            }
            // SAFETY : appels COM ; un échec (élément disparu, pas d'enfant) arrête la branche.
            let mut enfant = unsafe { self.walker.GetFirstChildElementBuildCache(el, &self.cache) }.ok();
            if profondeur >= l.profondeur {
                a.plus_profond |= enfant.is_some();
                return;
            }
            while let Some(c) = enfant {
                if a.noeuds.len() >= l.noeuds {
                    a.coupe = Some("nombre d'éléments");
                    return;
                }
                if Instant::now() >= l.fin {
                    a.coupe = Some("temps");
                    return;
                }
                self.visiter(&c, profondeur + 1, a, l);
                if a.coupe.is_some() {
                    return;
                }
                // SAFETY : voir plus haut.
                enfant = unsafe { self.walker.GetNextSiblingElementBuildCache(&c, &self.cache) }.ok();
            }
        }

        /// Arbre de la fenêtre `hwnd`, borné.
        pub fn arbre(&self, hwnd: isize, l: &Limites) -> Result<Arbre, String> {
            // SAFETY : appel COM ; la fenêtre peut avoir disparu (erreur rendue).
            let racine = unsafe { self.auto.ElementFromHandleBuildCache(super::arrange::win_handle(hwnd), &self.cache) }
                .map_err(|e| format!("fenêtre illisible par UI Automation ({e})"))?;
            let mut a = Arbre::default();
            self.visiter(&racine, 0, &mut a, l);
            Ok(a)
        }
    }

    /// Élément passé au fil qui l'actionne.
    struct Passe(IUIAutomationElement);
    // SAFETY : COM est initialisé en appartement multifil (`Com::init`) : une interface peut y
    // être appelée depuis n'importe quel fil du processus.
    unsafe impl Send for Passe {}

    /// Issue d'un geste lancé.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Geste {
        /// Le motif a rendu la main sans erreur.
        Fait(&'static str),
        /// Le motif a rendu une erreur : le geste a pu agir quand même (dialogue modal, élément
        /// détruit par son propre clic). Aucun autre motif n'est essayé.
        Inconnu(&'static str),
    }

    /// Actionne l'élément par le PREMIER motif qu'il possède, et par lui seul : une erreur de
    /// l'appel ne fait pas essayer le motif suivant (le geste serait fait deux fois).
    fn actionner_ici(el: &IUIAutomationElement) -> Result<Geste, String> {
        let issue = |r: windows::core::Result<()>, motif: &'static str| if r.is_ok() { Geste::Fait(motif) } else { Geste::Inconnu(motif) };
        // SAFETY : appels COM sur un élément valide ; un motif absent passe au suivant.
        unsafe {
            if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) {
                return Ok(issue(p.Invoke(), "Invoke"));
            }
            if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId) {
                return Ok(issue(p.Select(), "SelectionItem"));
            }
            if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) {
                return Ok(issue(p.Toggle(), "Toggle"));
            }
            if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
                && let Ok(etat) = p.CurrentExpandCollapseState()
                && etat != ExpandCollapseState_LeafNode
            {
                let r = if etat == ExpandCollapseState_Collapsed { p.Expand() } else { p.Collapse() };
                return Ok(issue(r, "ExpandCollapse"));
            }
            if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
                && p.CurrentDefaultAction().is_ok_and(|a| !a.to_string().trim().is_empty())
            {
                return Ok(issue(p.DoDefaultAction(), "action par défaut"));
            }
        }
        Err("l'élément n'accepte aucune action sans souris (ni Invoke, ni sélection, ni bascule, ni action par défaut)".into())
    }

    /// Actionne l'élément sur un autre fil et attend son retour au plus `attente` : une
    /// application qui ouvre un dialogue modal peut retenir l'appel. `Ok(None)` : pas de retour
    /// dans le délai (le geste est parti).
    pub fn actionner(el: &IUIAutomationElement, attente: std::time::Duration) -> Result<Option<Geste>, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let passe = Passe(el.clone());
        std::thread::spawn(move || {
            let _com = Com::init();
            let passe = passe;
            let _ = tx.send(actionner_ici(&passe.0));
        });
        match rx.recv_timeout(attente) {
            Ok(r) => r.map(Some),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(_) => Err("le geste n'a pas pu être lancé".into()),
        }
    }

    /// Centre du rectangle de l'élément à l'écran ; `None` s'il est hors écran ou sans surface.
    pub fn centre(el: &IUIAutomationElement) -> Option<(i32, i32)> {
        // SAFETY : lectures COM sur un élément valide.
        unsafe {
            if el.CurrentIsOffscreen().map(|b| b.as_bool()).unwrap_or(true) {
                return None;
            }
            let r = el.CurrentBoundingRectangle().ok()?;
            (r.right - r.left >= 4 && r.bottom - r.top >= 4).then(|| (r.left + (r.right - r.left) / 2, r.top + (r.bottom - r.top) / 2))
        }
    }

    /// L'élément a le focus du clavier (lu en direct).
    pub fn a_le_focus(el: &IUIAutomationElement) -> bool {
        // SAFETY : lecture COM sur un élément valide.
        unsafe { el.CurrentHasKeyboardFocus() }.is_ok_and(|b| b.as_bool())
    }

    /// Champ mot de passe, lu en direct ; illisible : traité comme tel.
    pub fn est_un_mot_de_passe(el: &IUIAutomationElement) -> bool {
        // SAFETY : lecture COM sur un élément valide.
        unsafe { el.CurrentIsPassword() }.map(|b| b.as_bool()).unwrap_or(true)
    }

    impl Session {
        /// L'élément que Windows voit au point (x, y) est `el`, ou un descendant proche et inerte
        /// (texte d'invite, groupe sans action : jamais un bouton, un lien ni un mot de passe).
        /// Faux dès qu'une lecture échoue.
        pub fn est_sous_le_point(&self, el: &IUIAutomationElement, x: i32, y: i32) -> bool {
            // SAFETY : appels COM sur des éléments valides.
            unsafe {
                let Ok(mut vu) = self.auto.ElementFromPoint(windows::Win32::Foundation::POINT { x, y }) else {
                    return false;
                };
                for _ in 0..4 {
                    if self.auto.CompareElements(el, &vu).is_ok_and(|b| b.as_bool()) {
                        return true;
                    }
                    let inerte = vu.CurrentControlType().is_ok_and(|t| super::descendant_inerte(t.0))
                        && !vu.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(true)
                        && vu.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).is_err()
                        && vu.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId).is_err()
                        && vu.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId).is_err();
                    if !inerte {
                        return false;
                    }
                    match self.walker.GetParentElement(&vu) {
                        Ok(parent) => vu = parent,
                        Err(_) => return false,
                    }
                }
                false
            }
        }
    }

    /// Champ prêt à être écrit.
    pub struct Champ(IUIAutomationValuePattern);

    /// Erreur d'écriture : refus (mot de passe) ou échec.
    pub enum Refus {
        MotDePasse,
        Echec(String),
    }

    impl Champ {
        /// Motif Value de l'élément, après vérification EN DIRECT qu'il n'est ni un champ mot de
        /// passe ni en lecture seule.
        pub fn de(el: &IUIAutomationElement) -> Result<Self, Refus> {
            // SAFETY : appels COM sur un élément valide.
            unsafe {
                // Illisible : traité comme un mot de passe (rien n'est écrit).
                if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(true) {
                    return Err(Refus::MotDePasse);
                }
                if !el.CurrentIsEnabled().is_ok_and(|b| b.as_bool()) {
                    return Err(Refus::Echec("le champ est désactivé".into()));
                }
                let p = el
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .map_err(|_| Refus::Echec("cet élément n'accepte pas l'écriture directe (pas de motif Value)".into()))?;
                if p.CurrentIsReadOnly().map(|b| b.as_bool()).unwrap_or(true) {
                    return Err(Refus::Echec("le champ est en lecture seule".into()));
                }
                Ok(Champ(p))
            }
        }

        pub fn ecrire(&self, texte: &str) -> Result<(), String> {
            // SAFETY : appel COM sur un motif valide.
            unsafe { self.0.SetValue(&BSTR::from(texte)) }.map_err(|e| format!("écriture refusée par l'application ({e})"))
        }

        pub fn lire(&self) -> Option<String> {
            // SAFETY : appel COM sur un motif valide.
            unsafe { self.0.CurrentValue() }.ok().map(|b| b.to_string())
        }
    }
}

// ------------------------------------------------------------------ sous-commande

fn limites(profondeur: usize) -> uia::Limites {
    uia::Limites { profondeur, noeuds: MAX_NOEUDS, fin: Instant::now() + DUREE_PARCOURS }
}

/// Arbre de la fenêtre ; pour un navigateur dont la page n'est pas encore exposée (l'accessibilité
/// de la page s'active à la première lecture), nouveaux essais pendant deux secondes.
fn lire_arbre(s: &uia::Session, w: &WinInfo, profondeur: usize) -> Result<uia::Arbre, String> {
    let fin = Instant::now() + Duration::from_secs(2);
    loop {
        let a = s.arbre(w.hwnd, &limites(profondeur))?;
        if !(w.is_browser() && a.page_vide() && !a.plus_profond) || Instant::now() >= fin {
            return Ok(a);
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// Fenêtre désignée, lisible par UI Automation ; sinon le code et le motif.
/// `pour_agir` (cliquer, écrire) : plusieurs fenêtres à égalité valent un refus, le geste ne se
/// fait pas dans une fenêtre prise par son rang dans la pile.
fn fenetre(selecteur: &str, pour_agir: bool) -> Result<WinInfo, i32> {
    if !crate::win::foreground::input_desktop_is_default() {
        dire!("échec : session verrouillée ou bureau sécurisé, rien n'a été fait");
        return Err(CODE_ECHEC);
    }
    let (w, ligne, rivales) = match super::fenetre_designee(selecteur) {
        Ok(x) => x,
        Err(e) => {
            dire!("introuvable : {e}");
            return Err(CODE_AMBIGU);
        }
    };
    if pour_agir && rivales.len() > 1 {
        dire!("ambigu : {} fenêtres correspondent à « {} », rien n'a été fait :", rivales.len(), tronque(selecteur, 60));
        for l in &rivales {
            dire!("  {l}");
        }
        dire!("Préciser par des mots du titre, ou désigner « active » la fenêtre au premier plan.");
        return Err(CODE_AMBIGU);
    }
    dire!("{ligne}");
    if super::fenetre_de_sooavoice(&w, &super::exe_propre()) {
        dire!("refusé : Sooavoice ne pilote pas ses propres fenêtres ; rien n'a été fait");
        return Err(CODE_REFUSE);
    }
    if w.elevated == Some(true) && !crate::win::foreground::current_process_elevated() {
        dire!("échec : fenêtre administrateur, illisible pour Sooavoice ; rien n'a été fait");
        return Err(CODE_ECHEC);
    }
    if w.hung {
        dire!("échec : la fenêtre ne répond plus ; rien n'a été fait");
        return Err(CODE_ECHEC);
    }
    Ok(w)
}

fn session() -> Result<uia::Session, i32> {
    uia::Session::ouvrir().map_err(|e| {
        dire!("échec : {e}");
        CODE_ECHEC
    })
}

fn note_coupe(a: &uia::Arbre) {
    if let Some(c) = a.coupe {
        dire!("(tronqué : parcours arrêté par la limite de {c}, {} éléments lus)", a.noeuds.len());
    }
}

fn lire(sel: &str, filtre: Option<&str>, max: usize, profondeur: usize, roles: Option<&str>) -> i32 {
    let roles = match roles.map(roles_depuis).transpose() {
        Ok(r) => r.unwrap_or_default(),
        Err(inconnu) => {
            dire!("échec : {}", role_inconnu(&inconnu));
            return CODE_ECHEC;
        }
    };
    let w = match fenetre(sel, false) {
        Ok(w) => w,
        Err(c) => return c,
    };
    let s = match session() {
        Ok(s) => s,
        Err(c) => return c,
    };
    let a = match lire_arbre(&s, &w, profondeur) {
        Ok(a) => a,
        Err(e) => {
            dire!("échec : {e}");
            return CODE_ECHEC;
        }
    };
    let reperes = profondeur == PROFONDEUR;
    let (lignes, omises) = rendre(&a.noeuds, &Rendu { filtre: filtre.map(str::to_string), roles, max, reperes });
    for l in &lignes {
        dire!("{l}");
    }
    if lignes.is_empty() {
        dire!("(aucun élément à imprimer sur {} lus)", a.noeuds.len());
    }
    if omises > 0 {
        dire!("(tronqué : {omises} lignes de plus ; préciser --filtre ou --roles, ou augmenter --max)");
    }
    note_coupe(&a);
    if a.plus_profond {
        dire!("(tronqué : des éléments existent sous la profondeur {profondeur})");
    }
    if w.is_browser() && a.page_vide() {
        dire!("(le navigateur n'expose pas le contenu de la page : seule son interface est lue)");
    }
    if w.minimized {
        dire!("(fenêtre réduite : son contenu peut être incomplet)");
    }
    if !reperes {
        dire!("(repères #n non donnés : ils ne valent qu'à la profondeur par défaut)");
    }
    CODE_FAIT
}

/// Imprime les candidats (avec leur repère) ; code 2.
fn lister(noeuds: &[Noeud], indices: &[usize], pourquoi: &str) -> i32 {
    dire!("{pourquoi} Rien n'a été fait. Candidats :");
    for i in indices.iter().take(30) {
        dire!("  {}", noeuds[*i].ligne(true));
    }
    if indices.len() > 30 {
        dire!("  … et {} autres", indices.len() - 30);
    }
    dire!("Préciser le nom, --role ou --n <repère>.");
    CODE_AMBIGU
}

/// Cherche l'élément désigné dans la fenêtre ; sinon imprime le motif et rend le code.
fn trouver(s: &uia::Session, w: &WinInfo, nom: &str, role: Option<&str>, n: Option<usize>, pour_ecrire: bool) -> Result<(uia::Arbre, usize), i32> {
    let role = match role.map(|r| Role::depuis_nom(r).ok_or(r)).transpose() {
        Ok(r) => r,
        Err(inconnu) => {
            dire!("échec : {}", role_inconnu(inconnu));
            return Err(CODE_ECHEC);
        }
    };
    let a = lire_arbre(s, w, PROFONDEUR).map_err(|e| {
        dire!("échec : {e}");
        CODE_ECHEC
    })?;
    match candidats(&a.noeuds, nom, role, n, pour_ecrire) {
        Choix::Unique(i) => {
            if a.tronque() && n.is_none() {
                note_coupe(&a);
                return Err(lister(&a.noeuds, &[i], "ambigu : la fenêtre n'a pas été lue en entier, l'unicité de ce candidat n'est pas garantie."));
            }
            Ok((a, i))
        }
        Choix::Aucun => {
            note_coupe(&a);
            dire!("introuvable : aucun élément{} nommé « {} » parmi {} éléments. Rien n'a été fait.", if pour_ecrire { " inscriptible" } else { "" }, tronque(nom, 60), a.noeuds.len());
            Err(CODE_AMBIGU)
        }
        Choix::Plusieurs(v) => Err(lister(&a.noeuds, &v, &format!("ambigu : {} éléments correspondent à « {} ».", v.len(), tronque(nom, 60)))),
        Choix::RepereInvalide(m) => {
            dire!("introuvable : {m}. Rien n'a été fait.");
            Err(CODE_AMBIGU)
        }
    }
}

/// Fenêtres visibles et titrées de `wins`, hors Sooavoice (reconnu à son programme : ce
/// processus court n'a pas le PID de l'application), pour le constat.
fn fenetres_visibles(wins: &[WinInfo]) -> Vec<FenetreVue> {
    let propre = super::exe_propre();
    wins.iter()
        .filter(|w| w.visible && !w.cloaked && !w.title.trim().is_empty() && !super::fenetre_de_sooavoice(w, &propre))
        .map(|w| FenetreVue { hwnd: w.hwnd, pid: w.pid, libelle: super::libelle(w), infobulle: est_infobulle(&w.class, None) })
        .collect()
}

/// Ce qu'on observe maintenant de la fenêtre `hwnd` et de l'élément `cible`.
fn instantane(hwnd: isize, arbre: Option<&uia::Arbre>, cible: &Noeud) -> Instantane {
    let wins = arrange::win::list();
    let titre = wins.iter().find(|w| w.hwnd == hwnd).map(|w| w.title.clone());
    let meme = |n: &Noeud| n.role == cible.role && normalize(&n.nom) == normalize(&cible.nom);
    let noeuds: &[Noeud] = arbre.map(|a| a.noeuds.as_slice()).unwrap_or(&[]);
    Instantane {
        titre,
        fenetres: fenetres_visibles(&wins),
        premier_plan: arrange::win::foreground_hwnd(),
        element: noeuds.iter().find(|n| n.repere == cible.repere && meme(n)).cloned(),
        homonymes: noeuds.iter().filter(|n| meme(n)).count(),
        empreinte: empreinte(noeuds),
        elements: noeuds.len(),
        tronque: arbre.is_none_or(|a| a.tronque()),
    }
}

/// Juste avant un geste de `cliquer`, `pointer` ou `ecrire` : l'instant en est noté pour la fenêtre,
/// ce qui consomme ses captures numérotées (`pilote-ecran --reperes`) faites avant : une ligne
/// remontée après « Archiver » ne doit pas être touchée par un `--numero` d'avant. Échec : rien
/// n'est fait (code 1).
fn noter_le_geste(hwnd: isize) -> Result<(), i32> {
    super::souris::capture::noter_geste_maintenant(hwnd).map_err(|e| {
        dire!("échec : {e} ; rien n'a été fait");
        CODE_ECHEC
    })
}

fn cliquer(sel: &str, nom: &str, role: Option<&str>, n: Option<usize>) -> i32 {
    if normalize(nom).is_empty() {
        dire!("échec : un nom d'élément est exigé (Sooavoice n'actionne pas un élément sans savoir ce qu'il est)");
        return CODE_ECHEC;
    }
    let w = match fenetre(sel, true) {
        Ok(w) => w,
        Err(c) => return c,
    };
    let s = match session() {
        Ok(s) => s,
        Err(c) => return c,
    };
    let (a, i) = match trouver(&s, &w, nom, role, n, false) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let cible = a.noeuds[i].clone();
    dire!("élément : {}", cible.ligne(true));
    if cible.desactive {
        dire!("échec : l'élément est désactivé ; rien n'a été fait");
        return CODE_ECHEC;
    }
    // Le verrou regarde le nom, mais aussi ce qui porte l'élément et ce qui l'entoure.
    let (porteurs, cadre) = contexte_de(&a.noeuds, i, &w.title);
    if let Some((categorie, question)) = super::geste_verrouille_dans(&cible.nom, &w.exe, &porteurs, &cadre) {
        match super::demander_accord(categorie, &question, RESUME_ACCORD) {
            Ok(true) => dire!("accord vocal donné"),
            Ok(false) => {
                dire!("refusé : l'utilisateur n'a pas donné son accord ({categorie:?}). Rien n'a été fait ; ne le fais par aucun autre moyen.");
                return CODE_REFUSE;
            }
            Err(e) => {
                dire!("refusé : geste verrouillé ({categorie:?}), {e}. Rien n'a été fait ; demande à l'utilisateur de le faire lui-même.");
                return CODE_REFUSE;
            }
        }
    }
    // Deux lectures avant le geste, aussi espacées que l'observation qui le suit : ce qui change
    // de l'une à l'autre change seul.
    let temoin = instantane(w.hwnd, Some(&a), &cible);
    std::thread::sleep(ATTENTE_TEMOIN);
    let Ok(relu) = s.arbre(w.hwnd, &limites(PROFONDEUR)) else {
        dire!("échec : la fenêtre n'est plus lisible ; rien n'a été fait");
        return CODE_ECHEC;
    };
    let avant = instantane(w.hwnd, Some(&relu), &cible);
    drop(relu);
    if let Err(code) = super::oublier_les_onglets() {
        return code;
    }
    if let Err(code) = noter_le_geste(w.hwnd) {
        return code;
    }
    let motif = match uia::actionner(&a.elements[i], ATTENTE_ACTION) {
        Ok(m) => m,
        Err(e) => {
            dire!("échec : {e} ; rien n'a été fait");
            return CODE_ECHEC;
        }
    };
    match motif {
        Some(uia::Geste::Fait(m)) => dire!("actionné par {m}"),
        Some(uia::Geste::Inconnu(m)) => dire!("geste parti par {m}, mais l'application a rendu une erreur : résultat inconnu"),
        None => dire!("actionné, sans retour de l'application après {} s (un dialogue s'est peut-être ouvert)", ATTENTE_ACTION.as_secs()),
    }
    std::thread::sleep(ATTENTE_EFFET);
    let mut vu = Effet::default();
    for essai in 0..2 {
        if essai > 0 {
            std::thread::sleep(ATTENTE_EFFET_LENT);
        }
        let apres_arbre = s.arbre(w.hwnd, &limites(PROFONDEUR)).ok();
        vu = constat(&temoin, &avant, &instantane(w.hwnd, apres_arbre.as_ref(), &cible), w.pid);
        if !vu.preuves.is_empty() {
            break;
        }
    }
    // Oubli de nouveau, après le constat : un relevé des onglets fait pendant le geste ne vaut plus.
    super::oublier_les_onglets_apres();
    if vu.preuves.is_empty() {
        if vu.autres.is_empty() {
            dire!("effet non constaté : rien d'observable n'a changé. Le geste a pu agir quand même : vérifier avant de recommencer.");
        } else {
            dire!("effet non constaté : des changements ont été vus, mais rien ne les lie au geste :");
            for l in &vu.autres {
                dire!("  {l}");
            }
            dire!("Le geste a pu agir quand même : vérifier avant de recommencer.");
        }
        return CODE_ECHEC;
    }
    dire!("constaté :");
    for l in &vu.preuves {
        dire!("  {l}");
    }
    if !vu.autres.is_empty() {
        dire!("vu aussi, sans lien établi avec le geste :");
        for l in &vu.autres {
            dire!("  {l}");
        }
    }
    CODE_FAIT
}

/// Types de contrôle qu'un champ peut porter au-dessus de lui sans que le clic change de sens :
/// texte (50020), groupe (50026), volet (50033).
fn descendant_inerte(type_de_controle: i32) -> bool {
    matches!(type_de_controle, 50020 | 50026 | 50033)
}

/// `pilote-ui pointer` : vrai clic au centre d'un champ de saisie, pour y placer le curseur (et
/// laisser le navigateur proposer son remplissage automatique). Réservé aux champs, jamais un mot
/// de passe ; rien n'est cliqué si l'élément sous le point n'est pas ce champ. Ce geste ne passe
/// pas par le verrou : ses garde-fous (rôle, mot de passe, élément sous le point) le remplacent.
fn pointer(sel: &str, champ: &str, n: Option<usize>) -> i32 {
    let w = match fenetre(sel, true) {
        Ok(w) => w,
        Err(c) => return c,
    };
    let s = match session() {
        Ok(s) => s,
        Err(c) => return c,
    };
    let (a, i) = match trouver(&s, &w, champ, Some("Champ"), n, true) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let cible = a.noeuds[i].clone();
    let el = &a.elements[i];
    dire!("champ : {}", cible.ligne(true));
    if cible.role != Role::Champ {
        dire!("refusé : « pointer » ne clique que dans un champ de saisie ; rien n'a été fait");
        return CODE_REFUSE;
    }
    if cible.mot_de_passe || uia::est_un_mot_de_passe(el) {
        dire!("refusé : Sooavoice ne clique pas dans un champ mot de passe ; rien n'a été fait");
        return CODE_REFUSE;
    }
    if cible.desactive {
        dire!("échec : le champ est désactivé ; rien n'a été fait");
        return CODE_ECHEC;
    }
    // Souris partie sur une autre machine (Synergy) : le clic n'arriverait pas ici.
    if crate::win::synergy::active_screen().screen != crate::types::ActiveScreen::Local {
        dire!("échec : la souris est sur un autre ordinateur (Synergy) ; rien n'a été fait");
        return CODE_ECHEC;
    }
    if !arrange::win::activate(w.hwnd) {
        dire!("échec : la fenêtre n'a pas pu être mise au premier plan ; rien n'a été cliqué");
        return CODE_ECHEC;
    }
    std::thread::sleep(ATTENTE_RELECTURE);
    // Deux lectures concordantes du centre et de ce qui s'y trouve, la seconde juste avant le
    // clic : une page qui finit de se charger ou un bandeau qui s'insère fait abandonner.
    let vise = |s: &uia::Session| uia::centre(el).filter(|(x, y)| arrange::win::foreground_hwnd() == Some(w.hwnd) && s.est_sous_le_point(el, *x, *y));
    let Some((x, y)) = vise(&s) else {
        dire!("échec : le champ n'est pas visible à son emplacement (hors de la vue, fenêtre recouverte, page déplacée) ; rien n'a été cliqué");
        return CODE_ECHEC;
    };
    // Ce qui écrit sur le disque (oubli des onglets, note du geste) passe AVANT la seconde lecture :
    // entre elle et le clic, rien qui puisse durer.
    if let Err(code) = super::oublier_les_onglets() {
        return code;
    }
    if let Err(code) = noter_le_geste(w.hwnd) {
        return code;
    }
    let focus_avant = uia::a_le_focus(el);
    let valeur_avant = cible.valeur.clone().unwrap_or_default();
    std::thread::sleep(Duration::from_millis(150));
    if vise(&s) != Some((x, y)) {
        dire!("échec : la page bouge encore à l'emplacement du champ ; rien n'a été cliqué. Relire la fenêtre puis recommencer.");
        return CODE_ECHEC;
    }
    // Curseur remis 60 ms après le clic, comme avant ; sans le mutex de pilote-souris (comportement
    // de pointer inchangé en v1).
    let sur_le_point = match crate::win::souris::geste_sans_verrou(x, y, crate::win::souris::Geste::Clic, true) {
        Ok(e) => e.sur_le_point,
        Err(e) => {
            dire!("échec : {e} ; rien n'a été cliqué");
            return CODE_ECHEC;
        }
    };
    std::thread::sleep(ATTENTE_EFFET);
    let focus = uia::a_le_focus(el);
    let valeur_apres = uia::Champ::de(el).ok().and_then(|c| c.lire()).unwrap_or_default();
    super::oublier_les_onglets_apres();
    if valeur_apres != valeur_avant {
        dire!("le contenu du champ a changé ({} caractères maintenant)", valeur_apres.chars().count());
    }
    // Preuve : le curseur était sur le champ au moment du clic, et le champ a le focus.
    match (sur_le_point, focus, focus_avant) {
        (true, true, false) => {
            dire!("constaté : clic fait au centre du champ, qui a pris le focus du clavier. Relire la fenêtre pour voir ce que l'application propose.");
            CODE_FAIT
        }
        (true, true, true) => {
            dire!("constaté : clic fait au centre du champ (il avait déjà le focus du clavier, et le garde). Relire la fenêtre pour voir ce que l'application propose.");
            CODE_FAIT
        }
        (false, _, _) => {
            dire!("effet non constaté : le curseur n'était pas sur le champ au moment du clic (souris déplacée ou retenue). Le clic a pu partir ailleurs : relire la fenêtre avant toute autre action.");
            CODE_ECHEC
        }
        (true, false, _) => {
            dire!("effet non constaté : clic fait au centre du champ, mais il n'a pas le focus. Relire la fenêtre avant de recommencer.");
            CODE_ECHEC
        }
    }
}

fn ecrire(sel: &str, champ: &str, texte: &str, role: Option<&str>, n: Option<usize>) -> i32 {
    let w = match fenetre(sel, true) {
        Ok(w) => w,
        Err(c) => return c,
    };
    let s = match session() {
        Ok(s) => s,
        Err(c) => return c,
    };
    let (a, i) = match trouver(&s, &w, champ, role, n, true) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let cible = &a.noeuds[i];
    // La ligne ne porte jamais la valeur d'un champ mot de passe.
    dire!("champ : {}", cible.ligne(true));
    if cible.mot_de_passe {
        dire!("refusé : Sooavoice ne tape jamais de mot de passe");
        return CODE_REFUSE;
    }
    let champ = match uia::Champ::de(&a.elements[i]) {
        Ok(c) => c,
        Err(uia::Refus::MotDePasse) => {
            dire!("refusé : Sooavoice ne tape jamais de mot de passe");
            return CODE_REFUSE;
        }
        Err(uia::Refus::Echec(e)) => {
            dire!("échec : {e} ; rien n'a été écrit");
            return CODE_ECHEC;
        }
    };
    if let Err(code) = super::oublier_les_onglets() {
        return code;
    }
    if let Err(code) = noter_le_geste(w.hwnd) {
        return code;
    }
    if let Err(e) = champ.ecrire(texte) {
        // L'écriture a pu partir en partie.
        super::oublier_les_onglets_apres();
        dire!("échec : {e}");
        return CODE_ECHEC;
    }
    std::thread::sleep(ATTENTE_RELECTURE);
    let relu = champ.lire();
    super::oublier_les_onglets_apres();
    match relu {
        Some(v) if meme_texte(&v, texte) => {
            dire!("écrit et relu : le champ contient le texte ({} caractères)", texte.chars().count());
            CODE_FAIT
        }
        Some(v) => {
            dire!("échec : après écriture, le champ contient autre chose ({} caractères au lieu de {})", v.chars().count(), texte.chars().count());
            CODE_ECHEC
        }
        None => {
            dire!("échec : écrit, mais le champ n'a pas pu être relu (non vérifié)");
            CODE_ECHEC
        }
    }
}

fn attendre(sel: &str, texte: &str, delai: u64) -> i32 {
    if normalize(texte).is_empty() {
        dire!("échec : texte à attendre vide");
        return CODE_ECHEC;
    }
    let w = match fenetre(sel, false) {
        Ok(w) => w,
        Err(c) => return c,
    };
    let s = match session() {
        Ok(s) => s,
        Err(c) => return c,
    };
    let debut = Instant::now();
    let fin = debut + Duration::from_secs(delai.min(DELAI_MAX));
    if delai > DELAI_MAX {
        dire!("(délai ramené à {DELAI_MAX} s)");
    }
    loop {
        let a = match s.arbre(w.hwnd, &limites(PROFONDEUR)) {
            Ok(a) => a,
            Err(e) => {
                dire!("échec : {e}");
                return CODE_ECHEC;
            }
        };
        if let Some(n) = premier_contenant(&a.noeuds, texte) {
            dire!("apparu après {:.1} s : {}", debut.elapsed().as_secs_f64(), n.ligne(true));
            return CODE_FAIT;
        }
        if Instant::now() >= fin {
            dire!("non apparu après {:.1} s : aucun élément dont le nom contient « {} »", debut.elapsed().as_secs_f64(), tronque(texte, 60));
            // Fenêtre lue incomplètement : l'élément peut exister au-delà de ce qui a été lu.
            note_coupe(&a);
            return CODE_ECHEC;
        }
        std::thread::sleep(PERIODE_ATTENTE);
    }
}

/// `sooavoice pilote-ui <action>`.
pub fn executer(a: &UiAction) -> i32 {
    match a {
        UiAction::Lire { fenetre, filtre, max, profondeur, roles } => lire(fenetre, filtre.as_deref(), *max, *profondeur, roles.as_deref()),
        UiAction::Cliquer { fenetre, nom, role, n } => cliquer(fenetre, nom, role.as_deref(), *n),
        UiAction::Ecrire { fenetre, champ, texte, role, n } => ecrire(fenetre, champ, texte, role.as_deref(), *n),
        UiAction::Pointer { fenetre, champ, n } => pointer(fenetre, champ, *n),
        UiAction::Attendre { fenetre, texte, delai } => attendre(fenetre, texte, *delai),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Corps de la fonction `fn <nom>(` de ce fichier (jusqu'à la fonction suivante).
    fn corps(source: &str, nom: &str) -> String {
        let debut = source.find(&format!("\nfn {nom}(")).unwrap_or_else(|| panic!("fn {nom} absente"));
        let reste = &source[debut + 1..];
        let fin = reste[1..].find("\nfn ").map_or(reste.len(), |i| i + 1);
        reste[..fin].to_string()
    }

    #[test]
    fn cliquer_pointer_ecrire_consomment_les_captures() {
        // L'instant du geste est noté (captures numérotées de la fenêtre consommées) avant le geste.
        let source = include_str!("ui.rs");
        for (f, geste) in [("cliquer", "uia::actionner("), ("pointer", "geste_sans_verrou("), ("ecrire", "champ.ecrire(texte)")] {
            let c = corps(source, f);
            let note = c.find("noter_le_geste(w.hwnd)").unwrap_or_else(|| panic!("{f} ne note pas le geste"));
            let part = c.find(geste).unwrap_or_else(|| panic!("{f} : geste {geste} absent"));
            assert!(note < part, "{f} : instant noté après le geste");
        }
    }

    fn n(repere: usize, profondeur: usize, role: Role, nom: &str) -> Noeud {
        Noeud {
            repere,
            profondeur,
            role,
            nom: nom.into(),
            valeur: None,
            desactive: false,
            mot_de_passe: false,
            coche: false,
            selectionne: false,
            actionnable: matches!(role, Role::Bouton | Role::Lien | Role::Case | Role::Onglet | Role::Menu),
            a_valeur: matches!(role, Role::Champ | Role::Choix),
        }
    }

    /// Fenêtre fictive : barre d'outils, formulaire de connexion, page.
    fn arbre() -> Vec<Noeud> {
        vec![
            n(1, 0, Role::Fenetre, "Boutique - Navigateur"),
            n(2, 1, Role::Volet, ""),
            n(3, 2, Role::Barre, "Outils"),
            n(4, 3, Role::Bouton, "Précédent"),
            Noeud { desactive: true, ..n(5, 3, Role::Bouton, "Suivant") },
            Noeud { valeur: Some("https://boutique.example/panier".into()), ..n(6, 3, Role::Champ, "Barre d'adresse") },
            n(7, 3, Role::Decor, "Défilement"),
            n(8, 4, Role::Bouton, "Ligne suivante"),
            Noeud { valeur: Some("https://boutique.example/panier".into()), a_valeur: true, ..n(9, 2, Role::Document, "Panier") },
            n(10, 3, Role::Groupe, ""),
            n(11, 4, Role::Lien, "Continuer mes achats"),
            n(12, 5, Role::Texte, "Continuer mes achats"),
            Noeud { valeur: Some("utilisateur1".into()), ..n(13, 4, Role::Champ, "Identifiant") },
            Noeud { mot_de_passe: true, valeur: Some("secret-jamais-imprime".into()), ..n(14, 4, Role::Champ, "Mot de passe") },
            Noeud { coche: true, ..n(15, 4, Role::Case, "Rester connecté") },
            n(16, 4, Role::Champ, ""),
            n(17, 4, Role::Bouton, "Valider"),
            n(18, 4, Role::Texte, "Valider votre panier avant minuit"),
            Noeud { selectionne: true, ..n(19, 4, Role::Onglet, "Livraison") },
            n(20, 4, Role::Bouton, "Payer"),
        ]
    }

    #[test]
    fn roles_et_noms() {
        assert_eq!(Role::de_type(50000), Role::Bouton);
        assert_eq!(Role::de_type(50004), Role::Champ);
        assert_eq!(Role::de_type(50005), Role::Lien);
        assert_eq!(Role::de_type(50020), Role::Texte);
        assert_eq!(Role::de_type(50030), Role::Document);
        assert_eq!(Role::de_type(50014), Role::Decor);
        assert_eq!(Role::de_type(12), Role::Autre);
        assert_eq!(Role::depuis_nom("bouton"), Some(Role::Bouton));
        assert_eq!(Role::depuis_nom("Liens"), Some(Role::Lien));
        assert_eq!(Role::depuis_nom("EN-TÊTE"), Some(Role::Entete));
        assert_eq!(Role::depuis_nom("noeud"), Some(Role::Noeud));
        assert_eq!(Role::depuis_nom("Nœud"), Some(Role::Noeud));
        assert_eq!(Role::depuis_nom("élément"), Some(Role::Element));
        assert_eq!(Role::depuis_nom("fenêtre"), Some(Role::Fenetre));
        assert_eq!(Role::depuis_nom("décor"), None);
        assert_eq!(Role::depuis_nom("bidule"), None);
        // Chaque rôle imprimé se relit.
        for r in Role::TOUS {
            assert_eq!(Role::depuis_nom(r.nom()), Some(r), "{}", r.nom());
        }
        assert_eq!(roles_depuis("Bouton, champ;Liens,"), Ok(vec![Role::Bouton, Role::Champ, Role::Lien]));
        assert_eq!(roles_depuis("Bouton,truc"), Err("truc".to_string()));
    }

    #[test]
    fn rendu_de_l_arbre() {
        let (lignes, omises) = rendre(&arbre(), &Rendu { max: 250, reperes: true, ..Default::default() });
        assert_eq!(omises, 0);
        let attendu = [
            "Fenêtre « Boutique - Navigateur » #1",
            "  Barre « Outils » #3",
            "    Bouton « Précédent » #4",
            "    Bouton « Suivant » [désactivé] #5",
            "    Champ « Barre d'adresse » = « https://boutique.example/panier » #6",
            "  Document « Panier » = « https://boutique.example/panier » #9",
            "    Lien « Continuer mes achats » #11",
            "    Champ « Identifiant » = « utilisateur1 » #13",
            "    Champ « Mot de passe » [mot de passe] #14",
            "    Case « Rester connecté » [coché] #15",
            "    Champ (sans nom) #16",
            "    Bouton « Valider » #17",
            "    Texte « Valider votre panier avant minuit » #18",
            "    Onglet « Livraison » [sélectionné] #19",
            "    Bouton « Payer » #20",
        ];
        assert_eq!(lignes, attendu);
        // Jamais la valeur d'un champ mot de passe, quel que soit le rendu.
        assert!(!lignes.iter().any(|l| l.contains("secret")));
        let (tout, _) = rendre(&arbre(), &Rendu { max: 250, filtre: Some("secret".into()), ..Default::default() });
        assert!(tout.is_empty());
    }

    #[test]
    fn rendu_filtre_roles_et_limite() {
        let a = arbre();
        // Filtre sans accents ni casse, sur le nom ou la valeur ; liste à plat, sans repères.
        let (l, _) = rendre(&a, &Rendu { max: 250, filtre: Some("VALIDER".into()), ..Default::default() });
        assert_eq!(l, ["Bouton « Valider »", "Texte « Valider votre panier avant minuit »"]);
        let (l, _) = rendre(&a, &Rendu { max: 250, filtre: Some("panier".into()), reperes: true, ..Default::default() });
        assert_eq!(l.len(), 3, "{l:?}");
        assert!(l[0].starts_with("Champ « Barre d'adresse »") && l[1].starts_with("Document « Panier »"));
        // Rôles.
        let (l, _) = rendre(&a, &Rendu { max: 250, roles: vec![Role::Bouton, Role::Lien], reperes: true, ..Default::default() });
        assert_eq!(l, ["Bouton « Précédent » #4", "Bouton « Suivant » [désactivé] #5", "Lien « Continuer mes achats » #11", "Bouton « Valider » #17", "Bouton « Payer » #20"]);
        // Limite de lignes : le reste est compté.
        let (l, omises) = rendre(&a, &Rendu { max: 4, reperes: true, ..Default::default() });
        assert_eq!((l.len(), omises), (4, 11));
        // Valeur longue coupée à 120 caractères, sur une ligne.
        let long = Noeud { valeur: Some(format!("{}\nfin", "v".repeat(200))), ..n(1, 0, Role::Champ, "Note") };
        let (l, _) = rendre(&[long], &Rendu { max: 10, ..Default::default() });
        assert_eq!(l, [format!("Champ « Note » = « {}… »", "v".repeat(120))]);
    }

    #[test]
    fn candidat_unique_exige() {
        let a = arbre();
        // Exact d'abord : « Valider » ne désigne pas le texte qui le contient.
        assert_eq!(candidats(&a, "valider", None, None, false), Choix::Unique(16));
        // Sans accents ni casse.
        assert_eq!(candidats(&a, "PRECEDENT", None, None, false), Choix::Unique(3));
        // Le lien passe devant le texte du même nom qu'il contient.
        assert_eq!(candidats(&a, "Continuer mes achats", None, None, false), Choix::Unique(10));
        assert_eq!(candidats(&a, "suivant", None, None, false), Choix::Unique(4));
        assert_eq!(candidats(&a, "panier", None, None, false), Choix::Unique(8));
        // « Contient » : plusieurs candidats actionnables, rien n'est choisi.
        assert_eq!(candidats(&a, "er", None, None, false), Choix::Plusieurs(vec![10, 14, 16, 19]));
        assert_eq!(candidats(&a, "er", Some(Role::Bouton), None, false), Choix::Plusieurs(vec![16, 19]));
        assert_eq!(candidats(&a, "er", Some(Role::Case), None, false), Choix::Unique(14));
        assert_eq!(candidats(&a, "introuvable", None, None, false), Choix::Aucun);
        assert_eq!(candidats(&a, "", None, None, false), Choix::Aucun);
        // Le décor n'est jamais candidat.
        assert_eq!(candidats(&a, "Défilement", None, None, false), Choix::Aucun);
    }

    #[test]
    fn candidat_par_repere_et_nom() {
        let a = arbre();
        assert_eq!(candidats(&a, "Valider", None, Some(17), false), Choix::Unique(16));
        // Le repère lève l'ambiguïté du « contient ».
        assert_eq!(candidats(&a, "panier", None, Some(18), false), Choix::Unique(17));
        // Le repère ne désigne plus le nom dit : rien n'est fait.
        assert!(matches!(candidats(&a, "Valider", None, Some(20), false), Choix::RepereInvalide(_)));
        assert!(matches!(candidats(&a, "Valider", None, Some(99), false), Choix::RepereInvalide(_)));
        assert!(matches!(candidats(&a, "Valider", Some(Role::Lien), Some(17), false), Choix::RepereInvalide(_)));
        // Cliquer exige un nom, même avec un repère.
        assert!(matches!(candidats(&a, "", None, Some(17), false), Choix::RepereInvalide(_)));
    }

    #[test]
    fn candidat_pour_ecrire() {
        let a = arbre();
        assert_eq!(candidats(&a, "identifiant", None, None, true), Choix::Unique(12));
        // Seulement les éléments à valeur : le bouton n'est pas un champ.
        assert_eq!(candidats(&a, "Valider", None, None, true), Choix::Aucun);
        // Champ sans nom : par son repère.
        assert_eq!(candidats(&a, "", None, Some(16), true), Choix::Unique(15));
        assert!(matches!(candidats(&a, "", None, Some(17), true), Choix::RepereInvalide(_)));
        // Le champ mot de passe est trouvé (pour être refusé avec le bon message).
        assert_eq!(candidats(&a, "mot de passe", None, None, true), Choix::Unique(13));
    }

    #[test]
    fn attente_d_un_texte() {
        let a = arbre();
        assert_eq!(premier_contenant(&a, "avant minuit").map(|n| n.repere), Some(18));
        assert_eq!(premier_contenant(&a, "LIVRAISON").map(|n| n.repere), Some(19));
        assert_eq!(premier_contenant(&a, "commande expédiée"), None);
        assert_eq!(premier_contenant(&a, "  "), None);
        assert_eq!(premier_contenant(&a, "défilement"), None);
    }

    /// Processus de la fenêtre actionnée dans les tests.
    const PID: u32 = 40;

    fn vue(hwnd: isize, pid: u32, libelle: &str) -> FenetreVue {
        FenetreVue { hwnd, pid, libelle: libelle.into(), infobulle: false }
    }

    fn photo(a: &[Noeud], cible: &Noeud, titre: Option<&str>) -> Instantane {
        let meme = |x: &Noeud| x.role == cible.role && normalize(&x.nom) == normalize(&cible.nom);
        Instantane {
            titre: titre.map(str::to_string),
            fenetres: vec![vue(1, PID, "navigateur.exe « Boutique »")],
            premier_plan: Some(1),
            element: a.iter().find(|x| x.repere == cible.repere && meme(x)).cloned(),
            homonymes: a.iter().filter(|x| meme(x)).count(),
            empreinte: empreinte(a),
            elements: a.len(),
            tronque: false,
        }
    }

    #[test]
    fn pointer_calculs() {
        // Coordonnées absolues et boutons, maintenant dans crate::win::souris (même calcul).
        use crate::win::souris::{absolu, bouton_principal};
        // Bureau virtuel de deux écrans, le premier à gauche de l'origine.
        assert_eq!(absolu(-2560, -2560, 5120), 0);
        assert_eq!(absolu(2559, -2560, 5120), 65535);
        assert!((32760..=32775).contains(&absolu(0, -2560, 5120)));
        assert_eq!(absolu(99999, 0, 1920), 65535);
        assert_eq!(absolu(5, 0, 0), 65535);
        // Souris de gaucher : le bouton principal est le droit.
        assert_eq!(bouton_principal(false), (0x0002, 0x0004));
        assert_eq!(bouton_principal(true), (0x0008, 0x0010));
        // Seuls un texte, un groupe ou un volet peuvent recouvrir le champ visé.
        assert!(descendant_inerte(50020) && descendant_inerte(50026) && descendant_inerte(50033));
        for t in [50000, 50004, 50005, 50002, 50011, 50025] {
            assert!(!descendant_inerte(t), "{t}");
        }
    }

    #[test]
    fn pointer_dans_la_ligne_de_commande() {
        use clap::Parser;
        #[derive(Parser)]
        struct C {
            #[command(subcommand)]
            a: UiAction,
        }
        let c = C::try_parse_from(["x", "pointer", "chrome", "Identifiant", "--n", "13"]).unwrap();
        assert!(matches!(c.a, UiAction::Pointer { ref fenetre, ref champ, n: Some(13) } if fenetre == "chrome" && champ == "Identifiant"));
        // Pas de rôle à choisir : toujours un champ.
        assert!(C::try_parse_from(["x", "pointer", "chrome", "Payer", "--role", "Bouton"]).is_err());
        let consigne = include_str!("../consigne_claude.md");
        assert!(consigne.contains("pilote-ui pointer") && consigne.contains("jamais pour un paiement, une suppression ou un envoi"));
    }

    #[test]
    fn constat_de_l_effet() {
        let a = arbre();
        let cible = a[14].clone();
        let avant = photo(&a, &cible, Some("Boutique"));
        let vu = |apres: &Instantane| constat(&avant, &avant, apres, PID);
        // Rien n'a changé : effet non constaté.
        assert_eq!(vu(&photo(&a, &cible, Some("Boutique"))), Effet::default());
        // La case a été décochée.
        let mut b = a.clone();
        b[14].coche = false;
        let e = vu(&photo(&b, &cible, Some("Boutique")));
        assert_eq!(e.preuves[0], "l'élément n'est plus coché");
        assert!(e.preuves[1].starts_with("le contenu de la fenêtre a changé (20 éléments avant, 20 après"));
        assert!(e.autres.is_empty());
        // Le contenu seul a changé (message entrant, page qui finit de charger) : pas une preuve.
        let mut seul = a.clone();
        seul[5].valeur = Some("https://boutique.example/suite".into());
        let e = vu(&photo(&seul, &cible, Some("Boutique")));
        assert!(e.preuves.is_empty(), "{e:?}");
        assert_eq!(e.autres, ["le contenu de la fenêtre a changé (20 éléments avant, 20 après ; il ne bougeait pas avant le geste) : cela seul ne prouve pas le geste"]);
        // Le titre a changé.
        let e = vu(&photo(&a, &cible, Some("Paiement")));
        assert_eq!(e.preuves, ["le titre de la fenêtre est maintenant « Paiement »"]);
        // L'élément a disparu.
        let mut c = a.clone();
        c.remove(14);
        let e = vu(&photo(&c, &cible, Some("Boutique")));
        assert!(e.preuves.contains(&"l'élément a disparu".to_string()), "{e:?}");
        // La fenêtre s'est fermée, une autre du même programme est apparue.
        let mut ferme = photo(&[], &cible, None);
        ferme.fenetres = vec![vue(2, PID, "navigateur.exe « Merci »")];
        assert_eq!(vu(&ferme).preuves, ["la fenêtre s'est fermée", "nouvelle fenêtre du même programme : navigateur.exe « Merci »"]);
        // Dialogue du même programme : preuve ; le premier plan seul n'en est pas une.
        let mut dialogue = photo(&a, &cible, Some("Boutique"));
        dialogue.fenetres.push(vue(7, PID, "navigateur.exe « Enregistrer sous »"));
        dialogue.premier_plan = Some(7);
        let e = vu(&dialogue);
        assert_eq!(e.preuves, ["nouvelle fenêtre du même programme : navigateur.exe « Enregistrer sous »"]);
        assert_eq!(e.autres, ["le premier plan est passé à navigateur.exe « Enregistrer sous »"]);
        // Parcours tronqué : ni disparition ni changement de contenu ne sont affirmés.
        let mut coupe = photo(&c, &cible, Some("Boutique"));
        coupe.tronque = true;
        assert_eq!(vu(&coupe), Effet::default());
    }

    #[test]
    fn infobulle_jamais_preuve() {
        // Défaut A : une infobulle du programme actionné, apparue au survol, n'est pas une preuve.
        assert!(est_infobulle("tooltips_class32", None) && est_infobulle("TOOLTIPS_CLASS32", None));
        assert!(est_infobulle("Chrome_WidgetWin_1", Some(TYPE_INFOBULLE)), "infobulle de Chrome, par son type");
        assert!(!est_infobulle("Chrome_WidgetWin_1", Some(50009)) && !est_infobulle("#32768", None), "un menu reste un menu");
        let a = arbre();
        let cible = a[16].clone();
        let avant = photo(&a, &cible, Some("Boutique"));
        let mut apres = avant.clone();
        apres.fenetres.push(FenetreVue { hwnd: 8, pid: PID, libelle: "infobulle de navigateur.exe".into(), infobulle: true });
        let e = constat(&avant, &avant, &apres, PID);
        assert!(e.preuves.is_empty(), "{e:?}");
        assert!(e.autres[0].starts_with("infobulle apparue"), "{e:?}");
        assert!(infobulle_apparue(&avant, &apres) && !infobulle_apparue(&apres, &apres));
        // Son départ non plus.
        let e = constat(&apres, &apres, &avant, PID);
        assert!(e.preuves.is_empty() && e.autres == ["infobulle fermée (infobulle de navigateur.exe)"], "{e:?}");
        // Un vrai dialogue du même programme, avec l'infobulle, reste une preuve.
        apres.fenetres.push(vue(7, PID, "navigateur.exe « Enregistrer sous »"));
        assert_eq!(constat(&avant, &avant, &apres, PID).preuves, ["nouvelle fenêtre du même programme : navigateur.exe « Enregistrer sous »"]);
    }

    #[test]
    fn infobulle_fermee_ni_preuve_par_les_pixels() {
        // Défaut A, côté pixels : une infobulle laissée par un survol, déjà là dans les témoins et
        // avant le geste, puis fermée par le clic, coupe la preuve par les pixels.
        let a = arbre();
        let cible = a[16].clone();
        let sans = photo(&a, &cible, Some("Boutique"));
        let mut avec = sans.clone();
        avec.fenetres.push(FenetreVue { hwnd: 8, pid: PID, libelle: "infobulle de navigateur.exe".into(), infobulle: true });
        assert!(!infobulle_apparue(&avec, &sans), "une fermeture n'est pas une apparition");
        assert!(infobulle_en_jeu(&[&avec, &avec, &sans]), "fermée par le clic");
        assert!(infobulle_en_jeu(&[&sans, &sans, &avec]), "apparue");
        assert!(infobulle_en_jeu(&[&avec, &sans, &sans]), "fermée seule entre les témoins et le geste");
        assert!(!infobulle_en_jeu(&[&sans, &sans, &sans]), "sans infobulle, les pixels comptent");
        // Infobulle de Chrome dans un volet : reconnue par son enfant direct.
        assert_eq!(type_d_infobulle(Some(50033), &[50020, TYPE_INFOBULLE]), Some(TYPE_INFOBULLE));
        assert_eq!(type_d_infobulle(Some(50033), &[50020]), Some(50033), "un volet sans infobulle reste un volet");
        assert_eq!(type_d_infobulle(Some(50009), &[TYPE_INFOBULLE]), Some(50009), "un menu reste un menu");
        assert_eq!(type_d_infobulle(None, &[]), None);
        assert!(est_infobulle("Chrome_WidgetWin_1", type_d_infobulle(Some(50032), &[TYPE_INFOBULLE])));
    }

    #[test]
    fn constat_sans_lien_avec_le_geste() {
        let a = arbre();
        let cible = a[16].clone();
        let avant = photo(&a, &cible, Some("Boutique"));
        // Notification d'un autre programme, et l'utilisateur qui change de fenêtre : pas des preuves.
        let mut apres = photo(&a, &cible, Some("Boutique"));
        apres.fenetres.push(vue(9, 77, "messagerie.exe « Nouveau message »"));
        apres.premier_plan = Some(9);
        let e = constat(&avant, &avant, &apres, PID);
        assert!(e.preuves.is_empty(), "{e:?}");
        assert_eq!(e.autres, ["nouvelle fenêtre d'un autre programme : messagerie.exe « Nouveau message »", "le premier plan est passé à messagerie.exe « Nouveau message »"]);
        // Fenêtre d'un autre programme qui se ferme.
        let mut avec = avant.clone();
        avec.fenetres.push(vue(9, 77, "messagerie.exe « Nouveau message »"));
        let e = constat(&avec, &avec, &photo(&a, &cible, Some("Boutique")), PID);
        assert!(e.preuves.is_empty() && e.autres == ["fenêtre d'un autre programme fermée : messagerie.exe « Nouveau message »"], "{e:?}");
        // Fenêtre déjà vue à la première lecture d'avant le geste : pas nouvelle.
        let e = constat(&avec, &avant, &avec, PID);
        assert_eq!(e, Effet::default());
        // Contenu qui changeait déjà avant le geste (horloge, page en construction) : pas une preuve.
        let mut b = a.clone();
        b[5].valeur = Some("https://boutique.example/suite".into());
        let mut c = a.clone();
        c[5].valeur = Some("https://boutique.example/fin".into());
        let (temoin, avant2, apres2) = (photo(&a, &cible, Some("Boutique")), photo(&b, &cible, Some("Boutique")), photo(&c, &cible, Some("Boutique")));
        let e = constat(&temoin, &avant2, &apres2, PID);
        assert!(e.preuves.is_empty() && e.autres == ["le contenu de la fenêtre a changé, mais il changeait déjà avant le geste"], "{e:?}");
        // Titre animé : pas une preuve non plus.
        let e = constat(&photo(&a, &cible, Some("Lecture 0:01")), &photo(&a, &cible, Some("Lecture 0:02")), &photo(&a, &cible, Some("Lecture 0:03")), PID);
        assert!(e.preuves.is_empty() && e.autres == ["le titre de la fenêtre a changé, mais il changeait déjà avant le geste"], "{e:?}");
        // L'état de l'élément reste une preuve, même dans une fenêtre qui change seule.
        let mut d = c.clone();
        d[16].desactive = true;
        let e = constat(&temoin, &avant2, &photo(&d, &cible, Some("Boutique")), PID);
        assert_eq!(e.preuves, ["l'élément est maintenant désactivé"]);
    }

    #[test]
    fn contexte_d_un_element() {
        // Page : un lien « Payer » qui contient un prix, puis un dialogue de suppression.
        let mut a = vec![
            n(1, 0, Role::Fenetre, "Boutique - Navigateur"),
            n(2, 1, Role::Document, "Panier"),
            n(3, 2, Role::Lien, "Payer"),
            n(4, 3, Role::Groupe, ""),
            n(5, 4, Role::Texte, "12,90 €"),
            n(6, 2, Role::Groupe, "Confirmation"),
            n(7, 3, Role::Texte, "Supprimer définitivement cet article ?"),
            n(8, 3, Role::Bouton, "Oui"),
            n(9, 3, Role::Bouton, "Non"),
        ];
        let (porteurs, cadre) = contexte_de(&a, 4, "Boutique");
        assert_eq!(porteurs, ["Payer"]);
        // Titre, ancêtres du plus proche au plus lointain, puis textes du voisinage (toute la fenêtre ici).
        assert_eq!(cadre, ["Boutique", "Payer", "Panier", "Boutique - Navigateur", "Supprimer définitivement cet article ?"]);
        let (porteurs, cadre) = contexte_de(&a, 7, "Boutique");
        assert!(porteurs.is_empty());
        assert_eq!(cadre, ["Boutique", "Confirmation", "Panier", "Boutique - Navigateur", "12,90 €", "Supprimer définitivement cet article ?"]);
        // Le verrou s'en sert : texte dans un lien de paiement, « Oui » d'une suppression définitive.
        use super::super::{Categorie, geste_verrouille_dans};
        let verrou = |a: &[Noeud], i: usize| {
            let (p, c) = contexte_de(a, i, "Boutique");
            geste_verrouille_dans(&a[i].nom, "chrome.exe", &p, &c).map(|(c, _)| c)
        };
        assert_eq!(verrou(&a, 4), Some(Categorie::Paiement));
        assert_eq!(verrou(&a, 7), Some(Categorie::Suppression));
        assert_eq!(verrou(&a, 8), None);
        // Grande page : le voisinage se limite au dialogue, les textes lointains ne comptent pas.
        for k in 0..100 {
            a.push(n(10 + k, 2, Role::Texte, "Paiement en trois fois"));
        }
        let (_, cadre) = contexte_de(&a, 7, "Boutique");
        assert_eq!(cadre, ["Boutique", "Confirmation", "Panier", "Boutique - Navigateur", "Supprimer définitivement cet article ?"]);
        // Indice hors de l'arbre : seulement le titre.
        assert_eq!(contexte_de(&a, 999, "Boutique"), (vec![], vec!["Boutique".to_string()]));
        // Défaut B, aussi pour `pilote-ui cliquer` : une case ou une option voisine dit ce
        // qu'engage un « OK » ou un « Continuer » ; un autre bouton, non.
        let dialogue = |etat: Noeud| vec![n(1, 0, Role::Fenetre, "Explorateur"), n(2, 1, Role::Groupe, "Confirmation"), etat, n(4, 2, Role::Bouton, "OK")];
        assert_eq!(verrou(&dialogue(n(3, 2, Role::Case, "Je comprends que cette suppression est définitive")), 3), Some(Categorie::Suppression));
        assert_eq!(verrou(&dialogue(n(3, 2, Role::Option, "Carte bancaire")), 3), Some(Categorie::Paiement));
        assert_eq!(verrou(&dialogue(n(3, 2, Role::Bouton, "Supprimer définitivement")), 3), None);
    }

    #[test]
    fn contexte_garde_les_textes_graves_apres_une_longue_liste() {
        // Relecture B, côté `pilote-ui cliquer` : dialogue de 64 nœuds, une liste de 30 fichiers
        // (30 éléments et leurs 30 textes : 60 noms), puis l'avertissement, puis « OK » et « Annuler ».
        use super::super::{Categorie, geste_verrouille_dans};
        let mut d = vec![n(1, 0, Role::Fenetre, "Explorateur")];
        for k in 0..30 {
            d.push(n(2 + 2 * k, 1, Role::Element, &format!("fichier{k}.txt")));
            d.push(n(3 + 2 * k, 2, Role::Texte, &format!("fichier{k}.txt")));
        }
        d.push(n(70, 1, Role::Texte, "Ces éléments seront supprimés définitivement."));
        d.push(n(71, 1, Role::Bouton, "OK"));
        d.push(n(72, 1, Role::Bouton, "Annuler"));
        let ok = d.len() - 2;
        let (p, c) = contexte_de(&d, ok, "");
        assert!(c.iter().any(|t| t.contains("définitivement")), "{c:?}");
        assert_eq!(geste_verrouille_dans("OK", "explorer.exe", &p, &c).map(|(c, _)| c), Some(Categorie::Suppression));
        // Même chose avec 70 options avant un texte « Paiement » : le plafond ne borne que le reste.
        let mut e = vec![n(1, 0, Role::Fenetre, "Boutique")];
        e.extend((0..70).map(|k| n(2 + k, 1, Role::Option, &format!("taille {k}"))));
        e.push(n(80, 1, Role::Texte, "Paiement"));
        e.push(n(81, 1, Role::Bouton, "Continuer"));
        let i = e.len() - 1;
        let (p, c) = contexte_de(&e, i, "");
        assert_eq!(c.len(), 1 + 60 + 1, "titre de la fenêtre (ancêtre), 60 options, le texte grave : {c:?}");
        assert_eq!(geste_verrouille_dans("Continuer", "chrome.exe", &p, &c).map(|(c, _)| c), Some(Categorie::Paiement));
    }

    #[test]
    fn page_vide_seulement_le_premier_document() {
        let page = |suite: Vec<Noeud>| [vec![n(1, 0, Role::Fenetre, "Navigateur"), n(2, 1, Role::Document, "Page")], suite].concat();
        assert!(premier_document_vide(&page(vec![])));
        assert!(premier_document_vide(&page(vec![n(3, 1, Role::Barre, "Outils")])));
        assert!(!premier_document_vide(&page(vec![n(3, 2, Role::Texte, "Bonjour")])));
        // Un cadre vide dans une page remplie ne la rend pas « vide ».
        assert!(!premier_document_vide(&page(vec![n(3, 2, Role::Texte, "Bonjour"), n(4, 2, Role::Document, "Encart")])));
        assert!(!premier_document_vide(&[n(1, 0, Role::Fenetre, "Éditeur")]));
    }

    #[test]
    fn empreinte_sans_mot_de_passe() {
        let a = arbre();
        let mut b = a.clone();
        b[13].valeur = Some("autre-secret".into());
        assert_eq!(empreinte(&a), empreinte(&b));
        b[12].valeur = Some("utilisateur2".into());
        assert_ne!(empreinte(&a), empreinte(&b));
        assert!(meme_texte("Bonjour\u{a0}à tous\r\n", "Bonjour à  tous") && !meme_texte("Bonjour", "Bonjour à tous"));
    }

    /// Lecture réelle de la fenêtre au premier plan par UI Automation. À lancer à la main.
    #[test]
    #[ignore = "lit une fenêtre réelle du bureau"]
    fn lecture_reelle_de_la_fenetre_active() {
        let f = arrange::win::foreground_hwnd().expect("une fenêtre au premier plan");
        let s = uia::Session::ouvrir().unwrap();
        let a = s.arbre(f, &limites(PROFONDEUR)).unwrap();
        assert!(!a.noeuds.is_empty() && a.noeuds.len() == a.elements.len());
        assert_eq!(a.noeuds[0].repere, 1);
    }
}

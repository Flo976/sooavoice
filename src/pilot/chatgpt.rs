//! ChatGPT Desktop par UI Automation : saisie vérifiée, puis lecture de la réponse.
//!
//! **Envoi** ([`send_marked`]) : la demande est écrite dans la zone de saisie, relue,
//! envoyée par le bouton, et l'envoi n'est annoncé que si la zone s'est vidée ET qu'une seconde
//! preuve existe (bouton d'arrêt apparu, demande visible dans la conversation, ou réponse
//! commencée). Une fenêtre d'accueil qui couvre la page donne donc un échec (repris par Claude),
//! jamais un faux succès.
//!
//! **Lecture** ([`read_reply_until`]) : l'arbre de la fenêtre est photographié d'un coup
//! (requête en cache) dans une structure simple ([`Noeud`]) ; la réponse en est extraite par des
//! fonctions pures, essayées dans l'ordre :
//! 1. les tours de l'assistant, reconnus par leur titre (« ChatGPT a dit : ») ou par la classe ou
//!    l'identifiant de leur conteneur ;
//! 2. le texte entre la demande envoyée (dernier message de l'utilisateur) et la zone de saisie ;
//! 3. le texte du document (TextPattern), après la demande.
//!
//! La réponse n'est rendue qu'une fois finie : bouton d'arrêt absent et texte stable. L'arbre réel
//! de ChatGPT change d'une version à l'autre : [`dump`] l'imprime pour ajuster les marques.
//!
//! Journal : ni la demande ni le contenu de l'écran, seulement des durées, des longueurs et des
//! catégories. Seule l'erreur « réponse encore en cours » cite le début de la réponse (bulle et
//! reprise par Claude) : elle n'est jamais écrite au journal par ce module.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tracing::{info, warn};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern, IUIAutomationTextPattern, IUIAutomationValuePattern,
    TreeScope_Descendants, TreeScope_Subtree, UIA_AriaRolePropertyId, UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId,
    UIA_CONTROLTYPE_ID, UIA_ClassNamePropertyId, UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_InvokePatternId, UIA_NamePropertyId,
    UIA_TextPatternId, UIA_ValuePatternId,
};
use windows::core::BSTR;

use crate::voicecmd::normalize;

/// Attente de la zone de saisie (application tout juste ouverte).
const FIELD_WAIT: Duration = Duration::from_secs(10);
/// Attente du bouton Envoyer, qui n'apparaît qu'avec du texte.
const BUTTON_WAIT: Duration = Duration::from_secs(3);
/// Attente de la preuve d'envoi.
const SENT_WAIT: Duration = Duration::from_secs(6);
/// Attente de la fin d'une réponse en cours avant d'écrire.
const GENERATION_WAIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(150);
/// Classe de l'éditeur de ChatGPT.
const EDITOR_CLASS: &str = "ProseMirror";

/// Attente au plus de la réponse.
pub const REPLY_WAIT: Duration = Duration::from_secs(120);
/// Écart entre deux lectures de la conversation.
const READ_POLL: Duration = Duration::from_millis(400);
/// Lectures identiques de suite qui font une réponse finie.
const STABLE: u32 = 3;
/// Si le bouton d'arrêt n'a jamais été vu (son nom a pu changer), il ne prouve rien : stabilité
/// bien plus longue (8 s), pour ne pas prendre une pause de la réponse (recherche, outil) pour sa
/// fin. Une pause plus longue encore donnerait une réponse partielle : le journal dit `arret_vu`.
const STABLE_SANS_ARRET: u32 = 20;
/// Sans début de réponse après ce délai : « ChatGPT réfléchit… ».
const PATIENCE: Duration = Duration::from_secs(8);
/// Page de connexion vue sans réponse depuis ce délai : échec sans attendre la limite.
const CONNEXION_WAIT: Duration = Duration::from_secs(5);
/// Éléments lus au plus dans la fenêtre, et profondeur.
const MAX_NOEUDS: usize = 30_000;
const MAX_PROFONDEUR: usize = 96;
/// Zone vidée sans seconde preuve : la demande est sans doute partie. Le motif va à Claude, qui ne
/// doit pas la renvoyer à l'aveugle (elle partirait deux fois).
const SANS_SECONDE_PREUVE: &str = "la zone de saisie de ChatGPT s'est vidée, mais ni réponse en cours ni demande visible dans la conversation : \
     envoi non vérifié. La demande est probablement partie : ne pas la renvoyer, regarder d'abord la conversation de ChatGPT";
/// Rendu par la lecture quand l'attente est abandonnée (« Ajanony »).
pub const ABANDON: &str = "lecture abandonnée";
/// Rendu par la lecture quand la fenêtre dépasse ce qui se lit ([`MAX_NOEUDS`], [`MAX_PROFONDEUR`]) :
/// le texte relevé peut s'arrêter au milieu de la réponse, il n'est jamais rendu comme entier.
const TROP_LONGUE: &str = "conversation trop longue pour être lue en entier : réponse non rendue, la lire dans la fenêtre de ChatGPT";

/// Texte comparable : l'éditeur ajoute des fins de ligne et des espaces insécables.
fn same_text(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

/// Bouton d'envoi, en français ou en anglais.
fn is_send(name: &str) -> bool {
    let n = normalize(name);
    matches!(n.as_str(), "envoyer" | "envoyer le message" | "envoyer le prompt" | "send" | "send message" | "send prompt")
}

// ------------------------------------------------------------------ arbre simplifié (pur)

/// Élément de la fenêtre, réduit à ce qui sert à reconnaître la conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Noeud {
    /// Type de contrôle (« Button », « Edit », « Text », « Group », « Document »…).
    pub role: String,
    /// Rôle ARIA (« article », « heading »…), s'il est exposé.
    pub aria: String,
    pub nom: String,
    /// Classe : pour une page web, l'attribut `class`.
    pub classe: String,
    /// Identifiant d'automatisation : pour une page web, l'attribut `id`.
    pub id: String,
    pub enfants: Vec<Noeud>,
}

/// Nom d'un type de contrôle UI Automation.
fn role_name(t: i32) -> String {
    match t {
        50000 => "Button",
        50002 => "CheckBox",
        50003 => "ComboBox",
        50004 => "Edit",
        50005 => "Hyperlink",
        50006 => "Image",
        50007 => "ListItem",
        50008 => "List",
        50009 => "Menu",
        50010 => "MenuBar",
        50011 => "MenuItem",
        50012 => "ProgressBar",
        50013 => "RadioButton",
        50014 => "ScrollBar",
        50015 => "Slider",
        50018 => "Tab",
        50019 => "TabItem",
        50020 => "Text",
        50021 => "ToolBar",
        50025 => "Custom",
        50026 => "Group",
        50030 => "Document",
        50031 => "SplitButton",
        50032 => "Window",
        50033 => "Pane",
        50036 => "Table",
        50037 => "TitleBar",
        _ => return format!("Type{t}"),
    }
    .to_string()
}

fn est_editeur(n: &Noeud) -> bool {
    n.classe.contains(EDITOR_CLASS)
}

/// Commande ou image : son nom est un libellé, jamais du texte de la conversation.
fn est_commande(n: &Noeud) -> bool {
    matches!(
        n.role.as_str(),
        "Button" | "SplitButton" | "CheckBox" | "ComboBox" | "RadioButton" | "Menu" | "MenuBar" | "MenuItem" | "ToolBar" | "Tab" | "TabItem"
            | "Image" | "Edit" | "ScrollBar" | "Slider" | "ProgressBar" | "TitleBar"
    )
}

fn contient(n: &Noeud, f: &dyn Fn(&Noeud) -> bool) -> bool {
    n.enfants.iter().any(|e| f(e) || contient(e, f))
}

/// Place de la zone de saisie parmi les lignes.
const SAISIE: &str = "\u{0}saisie";
/// Ligne qui ouvre et ferme un bloc de code parmi les lignes : la fenêtre rend du texte affiché,
/// sans Markdown ; ces barrières le rétablissent (la voix ne dit pas le code, Claude le reçoit).
const BARRIERE: &str = "```";

/// Bloc de code d'une réponse : classe posée par la coloration (`language-…`, `hljs`), ou rôle
/// ARIA `code` hors d'une phrase.
fn est_bloc_de_code(n: &Noeud, en_ligne: bool) -> bool {
    let c = n.classe.to_lowercase();
    let classe = c.split_whitespace().any(|m| m.starts_with("language-") || m == "hljs" || m == "code-block" || m == "whitespace-pre" || m == "whitespace-pre!");
    !n.enfants.is_empty() && (classe || (!en_ligne && matches!(n.aria.to_lowercase().as_str(), "code" | "pre")))
}

/// Texte d'un bloc de code : ses morceaux (un par mot coloré) mis bout à bout, tels quels.
fn texte_brut(n: &Noeud, out: &mut String) {
    if est_commande(n) {
        return;
    }
    if n.enfants.is_empty() {
        out.push_str(&n.nom);
    }
    for e in &n.enfants {
        texte_brut(e, out);
    }
}

/// Texte de l'arbre, ligne par ligne, dans l'ordre de l'écran : sans les commandes ; la zone de
/// saisie est remplacée par [`SAISIE`]. Les morceaux d'un même paragraphe (gras, lien) sont réunis.
/// Un bloc de code est rendu entre deux lignes [`BARRIERE`].
fn lignes(arbre: &Noeud) -> Vec<String> {
    fn finir(out: &mut Vec<String>, cur: &mut String) {
        let l = cur.trim();
        if !l.is_empty() {
            out.push(l.to_string());
        }
        cur.clear();
    }
    fn ecrire(n: &Noeud, parent_mixte: bool, out: &mut Vec<String>, cur: &mut String) {
        if est_editeur(n) {
            finir(out, cur);
            out.push(SAISIE.into());
            return;
        }
        if est_commande(n) {
            return;
        }
        if est_bloc_de_code(n, parent_mixte) {
            finir(out, cur);
            let mut code = String::new();
            texte_brut(n, &mut code);
            out.push(BARRIERE.into());
            out.extend(code.lines().map(str::trim_end).filter(|l| !l.is_empty() && *l != BARRIERE).map(String::from));
            out.push(BARRIERE.into());
            return;
        }
        if n.enfants.is_empty() {
            // Deux morceaux collés sans espace : des éléments distincts, pas un mot coupé.
            let colle = cur.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | '»'))
                && n.nom.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '(' | '«'));
            if colle {
                cur.push(' ');
            }
            cur.push_str(&n.nom);
            return;
        }
        // Gras, lien… au milieu d'un texte : même ligne. Entre blocs seulement : sa propre ligne.
        let en_ligne = parent_mixte && matches!(n.role.as_str(), "Text" | "Hyperlink");
        if !en_ligne {
            finir(out, cur);
        }
        let mixte = n.enfants.iter().any(|e| e.enfants.is_empty() && !est_commande(e) && !e.nom.trim().is_empty());
        for e in &n.enfants {
            ecrire(e, mixte, out, cur);
        }
        if !en_ligne {
            finir(out, cur);
        }
    }
    let (mut out, mut cur) = (Vec::new(), String::new());
    ecrire(arbre, false, &mut out, &mut cur);
    finir(&mut out, &mut cur);
    out
}

/// Titres (lus par les lecteurs d'écran) qui ouvrent un tour de conversation.
const DIT_ASSISTANT: &[&str] = &["chatgpt a dit", "chatgpt said", "chatgpt dit", "l assistant a dit", "assistant said"];
const DIT_UTILISATEUR: &[&str] = &["vous avez dit", "you said", "tu as dit"];

/// Libellés de boutons et mentions de la page, jamais du texte de réponse (formes normalisées).
const LIBELLES: &[&str] = &[
    "copier", "copy", "copier le code", "copy code", "bonne reponse", "mauvaise reponse", "good response", "bad response",
    "lire a voix haute", "read aloud", "modifier", "edit", "modifier le message", "edit message", "partager", "share", "regenerer",
    "regenerate", "reessayer", "try again", "retry", "plus d actions", "more actions", "changer de modele", "switch model", "sources",
    "citer", "quote", "j aime", "je n aime pas", "like", "dislike", "poser une question", "ask anything", "message chatgpt",
    "envoyer un message a chatgpt", "demandez n importe quoi", "joindre", "attach", "rechercher", "search", "dicter", "dictate",
    "mode vocal", "voice mode", "utiliser le mode vocal", "use voice mode", "nouveau chat", "new chat", "nouvelle conversation",
];
const DEBUTS_DE_LIBELLES: &[&str] = &[
    "chatgpt peut commettre des erreurs", "chatgpt peut faire des erreurs", "chatgpt can make mistakes", "reflexion durant",
    "a reflechi pendant", "reflechi pendant", "thought for",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Auteur {
    Assistant,
    Utilisateur,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Tour {
    auteur: Auteur,
    texte: String,
}

/// Titre de tour : son auteur, et le texte qui le suit sur la même ligne (« ChatGPT a dit : Oui »).
fn titre(ligne: &str) -> Option<(Auteur, &str)> {
    let n = normalize(ligne);
    for (auteur, liste) in [(Auteur::Assistant, DIT_ASSISTANT), (Auteur::Utilisateur, DIT_UTILISATEUR)] {
        for t in liste {
            if n == *t {
                return Some((auteur, ""));
            }
            // « Vous avez dit vouloir… : » dans une réponse n'est pas un titre.
            if let Some((debut, reste)) = ligne.split_once(':')
                && normalize(debut) == *t
            {
                return Some((auteur, reste.trim()));
            }
        }
    }
    None
}

fn est_libelle(ligne: &str) -> bool {
    let n = normalize(ligne);
    n.is_empty() || LIBELLES.contains(&n.as_str()) || DEBUTS_DE_LIBELLES.iter().any(|d| n.starts_with(d)) || titre(ligne).is_some()
}

/// Lignes de texte sans les libellés ; entre deux [`BARRIERE`], tout est gardé tel quel.
fn sans_libelles<'a>(lignes: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut code = false;
    let mut out = Vec::new();
    for l in lignes {
        if l == BARRIERE {
            code = !code;
            out.push(l);
        } else if code {
            out.push(l);
        } else if !est_libelle(l) {
            out.push(l.trim());
        }
    }
    out
}

/// Stratégie 1a : tours ouverts par un titre, jusqu'au titre suivant ou à la zone de saisie.
fn tours_par_titres(lignes: &[String]) -> Vec<Tour> {
    let mut out: Vec<Tour> = Vec::new();
    let mut ouvert = false;
    // Dans un bloc de code, rien n'est un titre ni un libellé.
    let mut code = false;
    for l in lignes {
        if l == BARRIERE {
            code = !code;
        }
        if l == SAISIE {
            ouvert = false;
            code = false;
        } else if let Some((auteur, reste)) = titre(l).filter(|_| !code) {
            out.push(Tour { auteur, texte: reste.to_string() });
            ouvert = true;
        } else if ouvert
            && (code || l == BARRIERE || !est_libelle(l))
            && let Some(t) = out.last_mut()
        {
            if !t.texte.is_empty() {
                t.texte.push('\n');
            }
            t.texte.push_str(l);
        }
    }
    out
}

/// Auteur d'un conteneur d'après sa classe, son identifiant ou son nom.
fn marque(n: &Noeud) -> Option<Auteur> {
    const ASSISTANT: &[&str] = &[
        "author-role-assistant", "role-assistant", "assistant-message", "assistant-turn", "message-assistant", "turn-assistant",
        "agent-turn", "agent-message", "author-role=\"assistant\"",
    ];
    const UTILISATEUR: &[&str] =
        &["author-role-user", "role-user", "user-message", "user-turn", "message-user", "turn-user", "author-role=\"user\""];
    if n.enfants.is_empty() {
        return None;
    }
    let c = format!("{} {}", n.classe, n.id).to_lowercase();
    if ASSISTANT.iter().any(|m| c.contains(m)) || c.split_whitespace().any(|m| m == "markdown") {
        return Some(Auteur::Assistant);
    }
    if UTILISATEUR.iter().any(|m| c.contains(m)) {
        return Some(Auteur::Utilisateur);
    }
    // Groupe nommé « ChatGPT a dit : … » : seulement s'il porte autre chose que ce titre.
    let (auteur, _) = titre(&n.nom)?;
    lignes(n).iter().any(|l| l != SAISIE && !est_libelle(l)).then_some(auteur)
}

/// Stratégie 1b : conteneurs marqués. Un conteneur qui englobe la zone de saisie ou un tour de
/// l'autre auteur est une enveloppe : on descend.
fn tours_par_marques(n: &Noeud, out: &mut Vec<Tour>) {
    if est_editeur(n) || est_commande(n) {
        return;
    }
    if let Some(auteur) = marque(n)
        && !contient(n, &|x| est_editeur(x) || marque(x).is_some_and(|a| a != auteur))
    {
        let texte: Vec<String> = lignes(n).into_iter().filter(|l| titre(l).is_none()).collect();
        out.push(Tour { auteur, texte: texte.join("\n") });
        return;
    }
    for e in &n.enfants {
        tours_par_marques(e, out);
    }
}

fn tours(arbre: &Noeud, lignes: &[String]) -> Vec<Tour> {
    let t = tours_par_titres(lignes);
    if !t.is_empty() {
        return t;
    }
    let mut out = Vec::new();
    tours_par_marques(arbre, &mut out);
    out
}

/// La ligne est la demande envoyée (précédée au plus d'un court titre).
fn correspond(ligne: &str, demande: &str) -> bool {
    let join = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let (l, d) = (join(ligne), join(demande));
    !d.is_empty() && (l == d || (l.ends_with(&d) && l.chars().count() - d.chars().count() <= 30))
}

/// Stratégies 2 et 3 : nombre de fois où la demande figure dans les lignes, et texte qui suit sa
/// dernière occurrence jusqu'à la zone de saisie, sans les libellés.
fn apres_demande<S: AsRef<str>>(lignes: &[S], demande: &str) -> (usize, Option<String>) {
    let places: Vec<usize> = lignes.iter().enumerate().filter(|(_, l)| l.as_ref() != SAISIE && correspond(l.as_ref(), demande)).map(|(i, _)| i).collect();
    let Some(&derniere) = places.last() else { return (0, None) };
    let suite = sans_libelles(lignes[derniere + 1..].iter().map(|l| -> &str { l.as_ref() }).take_while(|l| *l != SAISIE));
    (places.len(), Some(suite.join("\n")).filter(|t| !t.is_empty()))
}

fn lignes_du_document(texte: &str) -> Vec<&str> {
    texte.lines().map(str::trim).filter(|l| !l.is_empty()).collect()
}

/// État de la conversation juste avant l'envoi : ce qui s'y trouvait déjà n'est pas la réponse.
#[derive(Debug, Clone, Default)]
pub struct Repere {
    /// Messages de l'assistant visibles avant l'envoi.
    pub reponses: usize,
    /// Texte du dernier.
    pub dernier: String,
    /// Demande envoyée : elle situe le dernier message de l'utilisateur (vide : inconnue).
    pub demande: String,
    lignes: Vec<String>,
    document: Option<String>,
}

impl Repere {
    fn de(arbre: &Noeud, document: Option<String>) -> Self {
        let lignes = lignes(arbre);
        let assistants: Vec<Tour> = tours(arbre, &lignes).into_iter().filter(|t| t.auteur == Auteur::Assistant).collect();
        Self {
            reponses: assistants.len(),
            dernier: assistants.last().map(|t| t.texte.clone()).unwrap_or_default(),
            demande: String::new(),
            lignes,
            document,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    /// Nouvelle réponse (peut-être encore en cours), et la stratégie qui l'a trouvée.
    Reponse(String, &'static str),
    /// La conversation est lisible, la réponse n'y est pas encore.
    Attente,
    /// Rien de reconnu dans l'arbre : le texte du document peut encore servir.
    Inconnu,
}

/// Réponse apparue depuis `avant` (pur). `document` : texte du document, pour la stratégie 3.
fn nouvelle(avant: &Repere, arbre: &Noeud, document: Option<&str>) -> Verdict {
    let l = lignes(arbre);
    let t = tours(arbre, &l);
    let assistants: Vec<&Tour> = t.iter().filter(|x| x.auteur == Auteur::Assistant).collect();
    // Des tours sont reconnus (ou l'étaient avant l'envoi) : eux seuls font foi.
    if !t.is_empty() || avant.reponses > 0 {
        let dernier = assistants.last().map_or("", |x| x.texte.as_str());
        let change = assistants.len() != avant.reponses || dernier != avant.dernier;
        // La réponse suit le message de l'utilisateur : elle est le dernier tour.
        let en_dernier = t.last().is_some_and(|x| x.auteur == Auteur::Assistant);
        return if change && en_dernier && !dernier.trim().is_empty() { Verdict::Reponse(dernier.to_string(), "tours") } else { Verdict::Attente };
    }
    if avant.demande.trim().is_empty() {
        return Verdict::Inconnu;
    }
    let (n, texte) = apres_demande(&l, &avant.demande);
    if n > 0 {
        let (n0, texte0) = apres_demande(&avant.lignes, &avant.demande);
        return match texte {
            Some(x) if n > n0 || Some(&x) != texte0.as_ref() => Verdict::Reponse(x, "apres_demande"),
            _ => Verdict::Attente,
        };
    }
    let Some(doc) = document else { return Verdict::Inconnu };
    let (n, texte) = apres_demande(&lignes_du_document(doc), &avant.demande);
    let (n0, texte0) = avant.document.as_deref().map_or((0, None), |d| apres_demande(&lignes_du_document(d), &avant.demande));
    match texte {
        Some(x) if n > n0 || Some(&x) != texte0.as_ref() => Verdict::Reponse(x, "document"),
        _ if n > 0 => Verdict::Attente,
        _ => Verdict::Inconnu,
    }
}

/// Bouton d'arrêt de la réponse en cours (pas celui de la dictée, du mode vocal ou de la lecture).
fn est_arret(nom: &str) -> bool {
    let n = normalize(nom);
    const AUTRES: &[&str] = &["dict", "vocal", "voice", "voix", "enregistr", "record", "partage", "shar", "lecture", "read", "audio", "micro"];
    ["arreter", "stop", "interrompre"].iter().any(|d| n == *d || n.starts_with(&format!("{d} "))) && !AUTRES.iter().any(|a| n.contains(a))
}

fn generation_en_cours(n: &Noeud) -> bool {
    (n.role == "Button" && est_arret(&n.nom)) || n.enfants.iter().any(generation_en_cours)
}

/// Page de connexion : un bouton ou un lien pour se connecter, et pas de zone de saisie.
fn demande_connexion(arbre: &Noeud) -> bool {
    const CONNEXION: &[&str] = &[
        "se connecter", "connexion", "log in", "login", "sign in", "s inscrire", "s inscrire gratuitement", "sign up", "sign up for free",
        "continuer avec google", "continue with google",
    ];
    let bouton = |n: &Noeud| matches!(n.role.as_str(), "Button" | "Hyperlink") && CONNEXION.contains(&normalize(&n.nom).as_str());
    !est_editeur(arbre) && !contient(arbre, &est_editeur) && (bouton(arbre) || contient(arbre, &bouton))
}

/// « Réflexion… », « Recherche sur le Web » : une étape affichée à la place de la réponse.
fn provisoire(texte: &str) -> bool {
    const ETAPES: &[&str] = &[
        "reflexion", "thinking", "recherche", "searching", "analyse", "analyzing", "raisonnement", "reasoning", "un instant", "generation",
        "generating", "navigation", "browsing",
    ];
    let t = texte.trim();
    let n = normalize(t);
    !t.contains('\n')
        && ETAPES.iter().any(|e| n.starts_with(e))
        && (t.ends_with('…') || t.ends_with("...") || (t.chars().count() <= 40 && !t.ends_with(['.', '!', '?'])))
}

/// Ce qu'une lecture de la fenêtre apprend.
#[derive(Debug, Clone, Default)]
struct Observation {
    /// Bouton d'arrêt présent : la réponse s'écrit encore.
    arret: bool,
    /// Nouvelle réponse (en l'état) et stratégie.
    texte: Option<(String, &'static str)>,
    connexion: bool,
    /// Le parcours de la fenêtre a été coupé (nombre d'éléments ou profondeur).
    tronque: bool,
    /// Cause de la coupe ([`Coupe::cause`]), pour le journal ; vide sans coupe.
    coupe: &'static str,
}

/// Ce qui a coupé le parcours de la fenêtre.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Coupe {
    /// [`MAX_NOEUDS`] atteint.
    nombre: bool,
    /// [`MAX_PROFONDEUR`] atteinte sur un élément qui a des enfants.
    profondeur: bool,
}

impl Coupe {
    fn coupe(self) -> bool {
        self.nombre || self.profondeur
    }

    /// Cause, pour le journal (aucun texte de l'écran) ; vide sans coupe.
    fn cause(self) -> &'static str {
        match (self.nombre, self.profondeur) {
            (true, true) => "nombre et profondeur",
            (true, false) => "nombre",
            (false, true) => "profondeur",
            (false, false) => "",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Pas {
    Encore,
    /// Rien n'est encore arrivé : à signaler une fois (« ChatGPT réfléchit… »).
    Patience,
    Fini(Result<String, String>),
}

/// Suivi de l'attente d'une réponse, lecture après lecture (pur).
#[derive(Debug, Default)]
struct Suivi {
    texte: String,
    stable: u32,
    arret_vu: bool,
    /// Dernier état de la réponse, finie ou non.
    debut: Option<String>,
    strategie: &'static str,
    connexion: bool,
    /// La fenêtre a pu être lue au moins une fois.
    vue: bool,
    patience_dite: bool,
    /// La dernière lecture était coupée.
    tronque: bool,
    /// Cause de la dernière coupe vue (journal).
    coupe: &'static str,
}

impl Suivi {
    fn pas(&mut self, obs: Option<Observation>, ecoule: Duration, limite: Duration) -> Pas {
        if let Some(o) = obs {
            self.vue = true;
            self.connexion = o.connexion;
            self.tronque = o.tronque;
            if o.tronque {
                self.coupe = o.coupe;
            }
            self.arret_vu |= o.arret;
            match o.texte {
                Some((t, s)) if !o.arret && !provisoire(&t) => {
                    if t == self.texte {
                        self.stable += 1;
                    } else {
                        self.stable = 1;
                        self.texte = t.clone();
                    }
                    self.debut = Some(t);
                    self.strategie = s;
                    if self.stable >= if self.arret_vu { STABLE } else { STABLE_SANS_ARRET } {
                        // Lecture coupée : le texte stable n'est peut-être que le début.
                        if self.tronque {
                            return Pas::Fini(Err(TROP_LONGUE.into()));
                        }
                        return Pas::Fini(Ok(self.texte.clone()));
                    }
                }
                Some((t, _)) => {
                    self.debut = Some(t);
                    self.stable = 0;
                    self.texte.clear();
                }
                None => {
                    self.stable = 0;
                    self.texte.clear();
                }
            }
        }
        let s = limite.as_secs();
        if self.debut.is_none() && self.connexion && ecoule >= CONNEXION_WAIT.min(limite) {
            return Pas::Fini(Err("ChatGPT demande une connexion".into()));
        }
        if ecoule >= limite {
            return Pas::Fini(Err(match &self.debut {
                // Jamais un succès partiel : le début seulement, pour que Claude sache où regarder.
                Some(d) => {
                    let debut: String = d.chars().take(80).collect();
                    format!("réponse encore en cours après {s} s (début : {}…)", debut.trim())
                }
                None if !self.vue => format!("fenêtre de ChatGPT illisible pendant {s} s"),
                None if self.tronque => TROP_LONGUE.to_string(),
                None => format!("aucune réponse en {s} s"),
            }));
        }
        if !self.patience_dite && self.debut.is_none() && ecoule >= PATIENCE {
            self.patience_dite = true;
            return Pas::Patience;
        }
        Pas::Encore
    }
}

/// Catégorie d'un échec de lecture, pour le journal (jamais le message : il peut citer la réponse).
pub fn categorie(erreur: &str) -> &'static str {
    match erreur {
        e if e.starts_with("aucune réponse") => "aucune réponse",
        e if e.starts_with("réponse encore en cours") => "réponse inachevée",
        e if e.contains("connexion") => "connexion demandée",
        e if e.starts_with(ABANDON) => "abandon",
        e if e.starts_with("conversation trop longue") => "conversation trop longue",
        e if e.contains("illisible") => "fenêtre illisible",
        _ => "autre",
    }
}

/// Seconde preuve d'envoi lue dans l'arbre (pur) : la demande figure une fois de plus dans la
/// conversation, ou une réponse a commencé.
fn preuve_par_arbre(avant: &Repere, arbre: &Noeud) -> Option<&'static str> {
    let l = lignes(arbre);
    if apres_demande(&l, &avant.demande).0 > apres_demande(&avant.lignes, &avant.demande).0 {
        return Some("demande visible");
    }
    matches!(nouvelle(avant, arbre, None), Verdict::Reponse(..)).then_some("réponse commencée")
}

/// Arbre imprimé : profondeur, rôle, nom (40 caractères), classe, identifiant.
#[cfg(test)]
fn dump_arbre(n: &Noeud, profondeur: usize, reste: &mut usize, out: &mut String) {
    if *reste == 0 {
        return;
    }
    *reste -= 1;
    let court = |s: &str, max: usize| -> String {
        let t: String = s.chars().take(max).map(|c| if c.is_control() { ' ' } else { c }).collect();
        if s.chars().count() > max { format!("{t}…") } else { t }
    };
    let aria = if n.aria.is_empty() { String::new() } else { format!("/{}", n.aria) };
    out.push_str(&format!("{:indent$}{profondeur} {}{aria} « {} »", "", n.role, court(&n.nom, 40), indent = profondeur.min(40)));
    if !n.classe.is_empty() {
        out.push_str(&format!(" classe={}", court(&n.classe, 60)));
    }
    if !n.id.is_empty() {
        out.push_str(&format!(" id={}", court(&n.id, 40)));
    }
    out.push('\n');
    for e in &n.enfants {
        dump_arbre(e, profondeur + 1, reste, out);
    }
}

// ------------------------------------------------------------------ fenêtre (UI Automation)

struct Page {
    auto: IUIAutomation,
    hwnd: isize,
}

/// Photographie de la fenêtre.
struct Vue {
    arbre: Noeud,
    /// Premier document de la page (TextPattern).
    document: Option<IUIAutomationElement>,
    /// Parcours coupé : tout n'a pas été lu.
    tronque: bool,
    /// Cause de la coupe, vide sans coupe.
    coupe: &'static str,
}

impl Page {
    fn open(hwnd: isize) -> Result<Self, String> {
        // SAFETY : création d'un objet COM du système.
        let auto: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.map_err(|e| format!("UI Automation indisponible ({e})"))?;
        Ok(Self { auto, hwnd })
    }

    fn find(&self, kind: UIA_CONTROLTYPE_ID, pick: impl Fn(&IUIAutomationElement) -> bool) -> Option<IUIAutomationElement> {
        // SAFETY : appels COM ; une fenêtre ou un élément disparu donne une erreur, donc `None`.
        unsafe {
            let root = self.auto.ElementFromHandle(super::arrange::win_handle(self.hwnd)).ok()?;
            let cond = self.auto.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0)).ok()?;
            let all = root.FindAll(TreeScope_Descendants, &cond).ok()?;
            (0..all.Length().ok()?).filter_map(|i| all.GetElement(i).ok()).find(|e| pick(e))
        }
    }

    fn field(&self) -> Option<IUIAutomationValuePattern> {
        // SAFETY : appels COM sur des éléments valides.
        let el = self.find(UIA_EditControlTypeId, |e| unsafe { e.CurrentClassName() }.is_ok_and(|c| c.to_string().contains(EDITOR_CLASS)))?;
        unsafe { el.GetCurrentPatternAs(UIA_ValuePatternId) }.ok()
    }

    /// Contenu de la zone de saisie ; `None` : zone introuvable.
    fn value(&self) -> Option<String> {
        // SAFETY : appel COM sur un élément valide.
        unsafe { self.field()?.CurrentValue() }.ok().map(|b| b.to_string())
    }

    /// Toute la fenêtre en un seul appel entre processus (propriétés mises en cache), vue brute :
    /// les `div` d'une page web ne sont pas des « contrôles ». `None` : fenêtre illisible.
    fn capture(&self) -> Option<Vue> {
        // SAFETY : appels COM ; toute erreur (fenêtre disparue) donne `None`.
        unsafe {
            let req = self.auto.CreateCacheRequest().ok()?;
            for p in [UIA_ControlTypePropertyId, UIA_NamePropertyId, UIA_ClassNamePropertyId, UIA_AutomationIdPropertyId, UIA_AriaRolePropertyId] {
                req.AddProperty(p).ok()?;
            }
            req.SetTreeScope(TreeScope_Subtree).ok()?;
            req.SetTreeFilter(&self.auto.RawViewCondition().ok()?).ok()?;
            let root = self.auto.ElementFromHandleBuildCache(super::arrange::win_handle(self.hwnd), &req).ok()?;
            let (mut compte, mut document, mut coupe) = (0usize, None, Coupe::default());
            let arbre = noeud(&root, 0, &mut compte, &mut document, &mut coupe);
            Some(Vue { arbre, document, tronque: coupe.coupe(), coupe: coupe.cause() })
        }
    }

    /// État de la conversation maintenant (`demande` laissée vide) ; `None` : fenêtre illisible.
    fn repere(&self) -> Option<Repere> {
        self.capture().map(|v| Repere::de(&v.arbre, v.document.as_ref().and_then(texte_document)))
    }

    /// Lecture de la fenêtre pour l'attente de la réponse ; `None` : illisible cette fois.
    fn observer(&self, avant: &Repere) -> Option<Observation> {
        let vue = self.capture()?;
        let mut verdict = nouvelle(avant, &vue.arbre, None);
        if verdict == Verdict::Inconnu
            && let Some(doc) = vue.document.as_ref().and_then(texte_document)
        {
            verdict = nouvelle(avant, &vue.arbre, Some(&doc));
        }
        Some(Observation {
            arret: generation_en_cours(&vue.arbre),
            texte: if let Verdict::Reponse(t, s) = verdict { Some((t, s)) } else { None },
            connexion: demande_connexion(&vue.arbre),
            tronque: vue.tronque,
            coupe: vue.coupe,
        })
    }

    /// Seconde preuve d'envoi, la zone de saisie étant vide.
    fn preuve(&self, avant: &Repere) -> Option<&'static str> {
        let vue = self.capture()?;
        if generation_en_cours(&vue.arbre) {
            return Some("bouton d'arrêt");
        }
        if let Some(p) = preuve_par_arbre(avant, &vue.arbre) {
            return Some(p);
        }
        let doc = vue.document.as_ref().and_then(texte_document)?;
        let avant_doc = avant.document.as_deref().map_or(0, |d| apres_demande(&lignes_du_document(d), &avant.demande).0);
        (apres_demande(&lignes_du_document(&doc), &avant.demande).0 > avant_doc).then_some("demande visible (document)")
    }

    /// Vide la zone de saisie que l'on vient de remplir, pour ne pas bloquer l'ordre suivant. Rend
    /// l'état constaté, pour le message d'erreur.
    fn vider(&self) -> &'static str {
        match self.value() {
            None => "zone de saisie disparue",
            Some(v) if v.trim().is_empty() => "zone de saisie déjà vide : la demande est peut-être partie, vérifier avant de renvoyer",
            Some(_) => {
                // SAFETY : appel COM sur un élément valide.
                let ecrit = self.field().is_some_and(|f| unsafe { f.SetValue(&BSTR::new()) }.is_ok());
                if ecrit && wait(Duration::from_secs(1), || self.value().filter(|v| v.trim().is_empty())).is_some() {
                    "zone de saisie vidée"
                } else {
                    "la demande est restée dans la zone de saisie"
                }
            }
        }
    }
}

/// Élément mis en cache → [`Noeud`], avec ses descendants.
///
/// SAFETY : `el` vient d'une requête en cache qui porte les cinq propriétés lues et le sous-arbre.
/// `coupe` : dit si des descendants sont laissés de côté, et pourquoi (nombre ou profondeur).
unsafe fn noeud(el: &IUIAutomationElement, profondeur: usize, compte: &mut usize, document: &mut Option<IUIAutomationElement>, coupe: &mut Coupe) -> Noeud {
    let texte = |r: windows::core::Result<BSTR>| r.map(|b| b.to_string()).unwrap_or_default();
    // SAFETY : lectures du cache ; une propriété absente donne une erreur, donc une valeur vide.
    let mut n = unsafe {
        Noeud {
            role: el.CachedControlType().map(|t| role_name(t.0)).unwrap_or_default(),
            aria: texte(el.CachedAriaRole()),
            nom: texte(el.CachedName()),
            classe: texte(el.CachedClassName()),
            id: texte(el.CachedAutomationId()),
            enfants: Vec::new(),
        }
    };
    if n.role == "Document" && document.is_none() {
        *document = Some(el.clone());
    }
    // SAFETY : enfants du cache ; sans enfant, l'appel rend une erreur.
    let Ok(enfants) = (unsafe { el.GetCachedChildren() }) else { return n };
    // SAFETY : tableau COM valide.
    let nombre = unsafe { enfants.Length() }.unwrap_or(0);
    if profondeur >= MAX_PROFONDEUR {
        coupe.profondeur |= nombre > 0;
        return n;
    }
    for i in 0..nombre {
        if *compte >= MAX_NOEUDS {
            coupe.nombre = true;
            break;
        }
        *compte += 1;
        // SAFETY : indice dans les bornes.
        if let Ok(e) = unsafe { enfants.GetElement(i) } {
            // SAFETY : même requête en cache.
            n.enfants.push(unsafe { noeud(&e, profondeur + 1, compte, document, coupe) });
        }
    }
    n
}

/// Texte entier du document (TextPattern), s'il l'offre.
fn texte_document(el: &IUIAutomationElement) -> Option<String> {
    // SAFETY : appels COM sur un élément vivant ; toute erreur donne `None`.
    unsafe {
        let p: IUIAutomationTextPattern = el.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        p.DocumentRange().ok()?.GetText(-1).ok().map(|b| b.to_string()).filter(|t| !t.trim().is_empty())
    }
}

fn wait_pas<T>(limit: Duration, pas: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + limit;
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(pas);
    }
}

fn wait<T>(limit: Duration, f: impl FnMut() -> Option<T>) -> Option<T> {
    wait_pas(limit, POLL, f)
}

// ------------------------------------------------------------------ envoi

/// Écrit et envoie `text` dans la fenêtre ChatGPT `hwnd`. `Err` : pas envoyé, ou pas de preuve.
/// Rend l'état de la conversation juste avant l'envoi, pour [`read_reply_until`].
pub fn send_marked(hwnd: isize, text: &str) -> Result<Repere, String> {
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let text = text.trim();
    if text.is_empty() {
        return Err("demande vide".into());
    }
    // Déclaré avant `page` : les interfaces sont libérées avant COM.
    let _com = super::arrange::tabs::Com::init();
    let page = Page::open(hwnd)?;
    let t0 = Instant::now();
    let Some(draft) = wait(FIELD_WAIT, || page.value()) else {
        return Err(if page.capture().is_some_and(|v| demande_connexion(&v.arbre)) {
            "ChatGPT demande une connexion ; rien écrit".into()
        } else {
            "zone de saisie de ChatGPT introuvable, sans doute cachée par une autre page ou une fenêtre d'accueil ; rien écrit".into()
        });
    };
    let champ_ms = t0.elapsed().as_millis() as u64;
    if !draft.trim().is_empty() && !same_text(&draft, text) {
        return Err("un brouillon est déjà dans la zone de saisie de ChatGPT ; rien écrit".into());
    }
    // Réponse précédente encore en cours : le bouton d'envoi est alors celui d'arrêt.
    let t = Instant::now();
    if wait_pas(GENERATION_WAIT, READ_POLL, || page.capture().is_none_or(|v| !generation_en_cours(&v.arbre)).then_some(())).is_none() {
        return Err(format!("ChatGPT répond encore à la demande précédente après {} s ; rien écrit", GENERATION_WAIT.as_secs()));
    }
    let attente_ms = t.elapsed().as_millis() as u64;
    // Conversation illisible : aucune seconde preuve ne serait possible après l'envoi. Mieux vaut
    // ne rien écrire qu'envoyer sans pouvoir le prouver.
    let Some(mut avant) = page.repere() else {
        warn!(champ_ms, attente_ms, "pilote : conversation de ChatGPT illisible avant l'envoi");
        return Err("conversation de ChatGPT illisible par UI Automation : l'envoi ne pourrait pas être vérifié ; rien écrit".into());
    };
    avant.demande = text.to_string();
    let t = Instant::now();
    let ecrit = !same_text(&draft, text);
    if ecrit {
        let field = page.field().ok_or("zone de saisie de ChatGPT disparue ; rien écrit")?;
        // SAFETY : appel COM sur un élément valide.
        unsafe { field.SetValue(&BSTR::from(text)) }.map_err(|e| format!("écriture refusée par ChatGPT ({e})"))?;
    }
    // Écrit puis pas envoyé : la zone est vidée (si c'est nous qui l'avons remplie).
    let echec = |motif: String| format!("{motif} ; {}", if ecrit { page.vider() } else { "la demande est restée dans la zone de saisie" });
    if wait(BUTTON_WAIT, || page.value().filter(|v| same_text(v, text))).is_none() {
        return Err(echec("la demande n'est pas apparue dans la zone de saisie de ChatGPT, rien envoyé".into()));
    }
    let Some(button) = wait(BUTTON_WAIT, || {
        // SAFETY : appels COM sur des éléments valides.
        page.find(UIA_ButtonControlTypeId, |e| unsafe { e.CurrentName().is_ok_and(|n| is_send(&n.to_string())) && e.CurrentIsEnabled().is_ok_and(|b| b.as_bool()) })
    }) else {
        return Err(echec("bouton Envoyer de ChatGPT introuvable, rien envoyé".into()));
    };
    let ecriture_ms = t.elapsed().as_millis() as u64;
    let t = Instant::now();
    // SAFETY : appels COM sur un élément valide.
    if let Err(e) = unsafe { button.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke()) } {
        return Err(echec(format!("bouton Envoyer de ChatGPT refusé ({e})")));
    }
    // Preuve : la zone s'est vidée ET la conversation a bougé (arrêt possible, demande ou réponse).
    let mut vide = false;
    let preuve = wait(SENT_WAIT, || {
        vide = page.value().is_some_and(|v| v.trim().is_empty());
        if vide { page.preuve(&avant) } else { None }
    });
    let envoi_ms = t.elapsed().as_millis() as u64;
    let total_ms = t0.elapsed().as_millis() as u64;
    match preuve {
        Some(preuve) => {
            info!(champ_ms, attente_ms, ecriture_ms, envoi_ms, total_ms, preuve, caracteres = text.chars().count(), "pilote : demande envoyée à ChatGPT");
            Ok(avant)
        }
        None if vide => {
            warn!(champ_ms, attente_ms, ecriture_ms, envoi_ms, total_ms, "pilote : envoi à ChatGPT sans seconde preuve");
            Err(SANS_SECONDE_PREUVE.into())
        }
        None => {
            warn!(champ_ms, attente_ms, ecriture_ms, envoi_ms, total_ms, "pilote : envoi à ChatGPT sans preuve");
            Err(echec("aucune preuve d'envoi : la zone de saisie de ChatGPT ne s'est pas vidée".into()))
        }
    }
}

/// Avant Ctrl+Maj+O : des messages sont-ils reconnus dans la fenêtre ? `None` : illisible.
pub fn messages_visibles(hwnd: isize) -> Option<bool> {
    let _com = super::arrange::tabs::Com::init();
    Page::open(hwnd).ok()?.capture().map(|v| !conversation_vide(&v.arbre))
}

/// Le vide vu après Ctrl+Maj+O prouve-t-il la nouvelle conversation (pur) ? Seulement si des
/// messages étaient reconnus avant (`avant`, de [`messages_visibles`]) : ils ont disparu. Sans
/// aucun message reconnu avant, « aucun message » ne dit rien : conversation déjà vide, ou
/// messages que cette version de ChatGPT ne laisse pas reconnaître.
fn vide_prouve(avant: Option<bool>) -> bool {
    avant == Some(true)
}

/// Après Ctrl+Maj+O : attend que plus aucun message ne soit visible. `Err` : des messages sont
/// encore là à l'échéance (la nouvelle conversation ne s'est pas ouverte), ou la fenêtre est
/// illisible. `Ok(true)` : nouvelle conversation constatée (des messages étaient reconnus avant
/// le raccourci, plus aucun après). `Ok(false)` : aucun message reconnu ni avant ni après, le
/// vide n'est pas prouvé ; l'appelant laisse partir la demande et le dit.
pub fn new_conversation(hwnd: isize, limite: Duration, avant: Option<bool>) -> Result<bool, String> {
    let _com = super::arrange::tabs::Com::init();
    let page = Page::open(hwnd)?;
    let mut lisible = false;
    let vide = || {
        let v = page.capture();
        lisible = v.is_some();
        v.and_then(|v| conversation_vide(&v.arbre).then_some(()))
    };
    let r = wait_pas(limite, READ_POLL, vide);
    let prouve = r.is_some() && vide_prouve(avant);
    info!(lisible, vide = r.is_some(), prouve, "pilote : contrôle de la nouvelle conversation de ChatGPT");
    r.map(|()| prouve).ok_or_else(|| if lisible { "nouvelle conversation non ouverte ; rien écrit" } else { "conversation de ChatGPT illisible par UI Automation ; rien écrit" }.to_string())
}

/// Aucun message reconnu dans la fenêtre (pur).
fn conversation_vide(arbre: &Noeud) -> bool {
    tours(arbre, &lignes(arbre)).is_empty()
}

// ------------------------------------------------------------------ lecture de la réponse

/// Attend la réponse à la demande envoyée après `avant` et la rend une fois finie (bouton d'arrêt
/// absent et texte stable). `Err` : « aucune réponse en N s », « ChatGPT demande une connexion »,
/// « réponse encore en cours après N s (début : …) » — jamais un succès partiel. `abandon` mis à
/// vrai arrête l'attente ([`ABANDON`]) ; `patience` est appelé une fois si rien n'est arrivé après 8 s.
pub fn read_reply_until(hwnd: isize, avant: &Repere, limite: Duration, abandon: &AtomicBool, patience: &dyn Fn()) -> Result<String, String> {
    let _com = super::arrange::tabs::Com::init();
    let page = Page::open(hwnd)?;
    let t0 = Instant::now();
    let mut suivi = Suivi::default();
    loop {
        if abandon.load(Ordering::SeqCst) {
            info!(duree_ms = t0.elapsed().as_millis() as u64, "pilote : lecture de la réponse de ChatGPT abandonnée");
            return Err(ABANDON.into());
        }
        match suivi.pas(page.observer(avant), t0.elapsed(), limite) {
            Pas::Encore => {}
            Pas::Patience => patience(),
            Pas::Fini(r) => {
                let duree_ms = t0.elapsed().as_millis() as u64;
                match &r {
                    Ok(t) => info!(
                        duree_ms,
                        caracteres = t.chars().count(),
                        strategie = suivi.strategie,
                        arret_vu = suivi.arret_vu,
                        "pilote : réponse de ChatGPT lue"
                    ),
                    // `coupe` : ce qui a coupé la lecture (nombre d'éléments ou profondeur), vide sinon.
                    Err(e) => warn!(duree_ms, motif = categorie(e), coupe = suivi.coupe, arret_vu = suivi.arret_vu, "pilote : réponse de ChatGPT non lue"),
                }
                return r;
            }
        }
        std::thread::sleep(READ_POLL);
    }
}

/// Diagnostic : l'arbre de la fenêtre (rôle, nom tronqué à 40 caractères, classe, identifiant,
/// profondeur), `max` éléments au plus, puis ce que les stratégies y reconnaissent (en nombres).
/// Ne met pas la fenêtre au premier plan. Contient du texte de l'écran : jamais au journal.
/// Outil de mise au point seulement : lancé à la main par le test ignoré `arbre_chatgpt`.
#[cfg(test)]
pub fn dump(hwnd: isize, max: usize) -> String {
    let _com = super::arrange::tabs::Com::init();
    let Some(vue) = Page::open(hwnd).ok().and_then(|p| p.capture()) else { return "fenêtre illisible par UI Automation\n".into() };
    let mut out = String::new();
    let mut reste = max;
    dump_arbre(&vue.arbre, 0, &mut reste, &mut out);
    let l = lignes(&vue.arbre);
    let t = tours(&vue.arbre, &l);
    let doc = vue.document.as_ref().and_then(texte_document);
    out.push_str(&format!(
        "--- lignes : {} ; zone de saisie : {} ; tours par titres : {} ; tours (assistant/utilisateur) : {}/{} ; bouton d'arrêt : {} ; connexion : {} ; document : {}\n",
        l.len(),
        l.iter().any(|x| x == SAISIE),
        tours_par_titres(&l).len(),
        t.iter().filter(|x| x.auteur == Auteur::Assistant).count(),
        t.iter().filter(|x| x.auteur == Auteur::Utilisateur).count(),
        generation_en_cours(&vue.arbre),
        demande_connexion(&vue.arbre),
        doc.map_or("absent".to_string(), |d| format!("{} caractères", d.chars().count())),
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texte_relu_et_bouton() {
        assert!(same_text("Bonjour\u{a0}à tous\n", "Bonjour à  tous"));
        assert!(!same_text("Bonjour", "Bonjour à tous"));
        assert!(is_send("Envoyer") && is_send("Send prompt"));
        assert!(!is_send("Dicter") && !is_send("Arrêter") && !is_send("Envoyer des commentaires"));
    }

    fn n(role: &str, nom: &str, enfants: Vec<Noeud>) -> Noeud {
        Noeud { role: role.into(), nom: nom.into(), enfants, ..Default::default() }
    }
    fn t(nom: &str) -> Noeud {
        n("Text", nom, vec![])
    }
    fn g(enfants: Vec<Noeud>) -> Noeud {
        n("Group", "", enfants)
    }
    fn classe(mut x: Noeud, c: &str) -> Noeud {
        x.classe = c.into();
        x
    }
    fn bouton(nom: &str) -> Noeud {
        n("Button", nom, vec![t(nom)])
    }
    fn saisie() -> Noeud {
        classe(n("Edit", "", vec![g(vec![t("Poser une question")])]), "ProseMirror ProseMirror-focused")
    }
    /// Fenêtre : barre latérale, conversation, zone de saisie, mention de bas de page.
    fn fenetre(conversation: Vec<Noeud>, bas: Vec<Noeud>) -> Noeud {
        let mut pied = vec![saisie()];
        pied.extend(bas);
        pied.push(t("ChatGPT peut commettre des erreurs. Vérifiez les informations importantes."));
        n(
            "Window",
            "ChatGPT",
            vec![n("Document", "ChatGPT", vec![g(vec![bouton("Nouveau chat"), n("Hyperlink", "Recette de crêpes", vec![t("Recette de crêpes")])]), g(conversation), g(pied)])],
        )
    }
    /// Tour à la façon du site : article avec un titre pour lecteur d'écran, puis le contenu.
    fn article(titre: &str, contenu: Vec<Noeud>) -> Noeud {
        let mut e = vec![n("Text", titre, vec![t(titre)])];
        e.extend(contenu);
        e.push(g(vec![bouton("Copier"), bouton("Bonne réponse"), bouton("Lire à voix haute")]));
        Noeud { role: "Group".into(), aria: "article".into(), enfants: e, ..Default::default() }
    }
    fn paragraphe(morceaux: Vec<Noeud>) -> Noeud {
        g(morceaux)
    }
    fn avant(arbre: &Noeud, demande: &str) -> Repere {
        Repere { demande: demande.into(), ..Repere::de(arbre, None) }
    }

    #[test]
    fn lignes_de_l_arbre() {
        let a = fenetre(
            vec![g(vec![
                paragraphe(vec![t("Le "), n("Text", "devis", vec![t("devis")]), t(" est prêt, voir "), n("Hyperlink", "la page", vec![t("la page")]), t(".")]),
                n("List", "", vec![n("ListItem", "", vec![t("• "), t("un")]), n("ListItem", "", vec![t("• "), t("deux")])]),
                g(vec![n("Text", "Titre", vec![t("Titre")]), g(vec![t("Suite")])]),
                g(vec![t("collé"), t("ensuite")]),
            ])],
            vec![],
        );
        assert_eq!(
            lignes(&a),
            ["Recette de crêpes", "Le devis est prêt, voir la page.", "• un", "• deux", "Titre", "Suite", "collé ensuite", SAISIE, "ChatGPT peut commettre des erreurs. Vérifiez les informations importantes."]
        );
    }

    /// Bloc de code : rendu entre barrières, tel quel ; la voix ne le dit pas, Claude le reçoit.
    #[test]
    fn bloc_de_code() {
        let code = classe(g(vec![t("x"), t(" = "), t("{"), t("\n    1"), t("\n}"), t("\n")]), "whitespace-pre! language-python");
        let bloc = g(vec![g(vec![t("python")]), bouton("Copier le code"), g(vec![code])]);
        let en_ligne = Noeud { aria: "code".into(), ..n("Text", "cargo", vec![t("cargo")]) };
        let reponse = article("ChatGPT a dit :", vec![g(vec![paragraphe(vec![t("Lance "), en_ligne, t(" ainsi :")]), bloc, paragraphe(vec![t("C'est tout.")])])]);
        let question = article("Vous avez dit :", vec![g(vec![t("Un script ?")])]);
        let a = fenetre(vec![question, reponse], vec![]);
        let attendu = "Lance cargo ainsi :\npython\n```\nx = {\n    1\n}\n```\nC'est tout.";
        let r0 = avant(&fenetre(vec![], vec![]), "Un script ?");
        assert_eq!(nouvelle(&r0, &a, None), Verdict::Reponse(attendu.into(), "tours"));
        // Sans titres ni marques : même texte par la demande.
        let nu = fenetre(vec![g(vec![g(vec![t("Un script ?")]), g(vec![t("Lance cargo ainsi :")]), g(vec![t("python")]), Noeud { aria: "code".into(), ..g(vec![t("x = {\n    1\n}")]) }, g(vec![t("C'est tout.")])])], vec![]);
        assert_eq!(nouvelle(&r0, &nu, None), Verdict::Reponse(attendu.into(), "apres_demande"));
        // À voix haute : le code n'est pas dit.
        let dit = crate::pilot::parole::lecture(attendu).unwrap();
        assert!(dit.contains("Lance cargo ainsi") && dit.ends_with("C'est tout.\nUne partie du texte ne se lit pas à voix haute : elle est à l'écran.") && !dit.contains("x =") && !dit.contains('`'), "{dit}");
        // Le texte d'un message (« whitespace-pre-wrap ») n'est pas du code.
        assert!(!est_bloc_de_code(&classe(g(vec![t("Bonjour")]), "whitespace-pre-wrap"), false));
        // Une réponse qui n'est que du code : rien à dire.
        assert_eq!(crate::pilot::parole::lecture("```\nx = 1\n```"), None);
        // Conversation vide ou non, pour le contrôle après Ctrl+Maj+O.
        assert!(conversation_vide(&fenetre(vec![], vec![])) && !conversation_vide(&a));
        // Le vide n'est une preuve que si des messages étaient reconnus avant le raccourci.
        assert!(vide_prouve(Some(true)) && !vide_prouve(Some(false)) && !vide_prouve(None));
    }

    #[test]
    fn strategie_des_titres() {
        let question = article("Vous avez dit :", vec![g(vec![t("Capitale du Pérou ?")])]);
        let vide = fenetre(vec![], vec![]);
        let r0 = avant(&vide, "Capitale du Pérou ?");
        assert_eq!((r0.reponses, r0.dernier.as_str()), (0, ""));
        // Rien, puis la demande seule, puis la réponse qui s'écrit.
        assert_eq!(nouvelle(&r0, &vide, None), Verdict::Inconnu);
        let a = fenetre(vec![question.clone()], vec![bouton("Arrêter la diffusion")]);
        assert_eq!(nouvelle(&r0, &a, None), Verdict::Attente);
        assert!(generation_en_cours(&a) && preuve_par_arbre(&r0, &a) == Some("demande visible"));
        let reponse = article("ChatGPT a dit :", vec![g(vec![paragraphe(vec![t("C'est "), n("Text", "Lima", vec![t("Lima")]), t(".")]), paragraphe(vec![t("Autre chose ?")])])]);
        let b = fenetre(vec![question.clone(), reponse.clone()], vec![]);
        assert_eq!(nouvelle(&r0, &b, None), Verdict::Reponse("C'est Lima.\nAutre chose ?".into(), "tours"));
        assert!(!generation_en_cours(&b));
        // Conversation en cours : l'ancienne réponse n'est jamais prise pour la nouvelle.
        let r1 = avant(&b, "Et du Chili ?");
        assert_eq!((r1.reponses, r1.dernier.as_str()), (1, "C'est Lima.\nAutre chose ?"));
        assert_eq!(nouvelle(&r1, &b, None), Verdict::Attente);
        assert_eq!(preuve_par_arbre(&r1, &b), None);
        let q2 = article("Vous avez dit :", vec![g(vec![t("Et du Chili ?")])]);
        let c = fenetre(vec![question.clone(), reponse.clone(), q2.clone()], vec![]);
        assert_eq!(nouvelle(&r1, &c, None), Verdict::Attente);
        let d = fenetre(vec![question, reponse.clone(), q2, article("ChatGPT a dit :", vec![g(vec![t("Santiago.")])])], vec![]);
        assert_eq!(nouvelle(&r1, &d, None), Verdict::Reponse("Santiago.".into(), "tours"));
        assert_eq!(preuve_par_arbre(&r1, &d), Some("demande visible"));
        // Titre et texte sur une même ligne (anglais).
        assert_eq!(tours_par_titres(&["You said: Hi".into(), "ChatGPT said:".into(), "Hello".into(), "Copy".into()]).last().unwrap().texte, "Hello");
    }

    #[test]
    fn strategie_des_marques() {
        // Aucun titre : la classe du contenu (« markdown ») ou l'identifiant du tour.
        let q = classe(g(vec![g(vec![t("Capitale du Pérou ?")])]), "user-message-bubble-color rounded");
        let rep = |texte: &str| classe(g(vec![g(vec![t(texte)]), bouton("Copier")]), "markdown prose w-full");
        let a0 = fenetre(vec![g(vec![q.clone()])], vec![]);
        let r0 = avant(&fenetre(vec![], vec![]), "Capitale du Pérou ?");
        assert_eq!(nouvelle(&r0, &a0, None), Verdict::Attente, "demande visible, pas encore de réponse");
        let a = fenetre(vec![g(vec![q.clone(), rep("Lima.")])], vec![]);
        assert_eq!(nouvelle(&r0, &a, None), Verdict::Reponse("Lima.".into(), "tours"));
        let mut tour = g(vec![g(vec![t("Lima, bien sûr.")])]);
        tour.id = "conversation-turn-assistant-3".into();
        assert_eq!(nouvelle(&r0, &fenetre(vec![g(vec![q.clone(), tour])], vec![]), None), Verdict::Reponse("Lima, bien sûr.".into(), "tours"));
        // Une enveloppe marquée qui contient la zone de saisie ou l'autre auteur n'est pas un tour.
        let enveloppe = classe(g(vec![q, rep("Lima.")]), "assistant-message-list");
        let mut v = Vec::new();
        tours_par_marques(&enveloppe, &mut v);
        assert_eq!(v.iter().map(|x| x.auteur).collect::<Vec<_>>(), [Auteur::Utilisateur, Auteur::Assistant]);
        // Groupe nommé par son titre.
        let nomme = n("Group", "ChatGPT a dit : Lima.", vec![g(vec![t("Lima.")])]);
        assert_eq!(marque(&nomme), Some(Auteur::Assistant));
        assert_eq!(marque(&n("Text", "ChatGPT a dit :", vec![t("ChatGPT a dit :")])), None, "un titre seul n'est pas un tour");
    }

    #[test]
    fn strategie_du_texte_apres_la_demande() {
        // Ni titre ni marque : le texte entre la demande et la zone de saisie, sans les libellés.
        let d = "Capitale du Pérou ?";
        let conv = |reponse: Vec<Noeud>| {
            let mut e = vec![g(vec![t("Bonjour")]), g(vec![t("Capitale  du Pérou\u{a0}?")])];
            e.extend(reponse);
            fenetre(vec![g(e)], vec![t("Modifier")])
        };
        let r0 = avant(&fenetre(vec![g(vec![g(vec![t("Bonjour")])])], vec![]), d);
        assert_eq!(nouvelle(&r0, &conv(vec![]), None), Verdict::Attente);
        assert_eq!(preuve_par_arbre(&r0, &conv(vec![])), Some("demande visible"));
        let a = conv(vec![g(vec![t("C'est Lima.")]), g(vec![bouton("Copier"), t("Sources")]), g(vec![t("Et voilà.")])]);
        assert_eq!(nouvelle(&r0, &a, None), Verdict::Reponse("C'est Lima.\nEt voilà.".into(), "apres_demande"));
        // Même demande posée une seconde fois : l'ancienne réponse ne compte pas.
        let r1 = avant(&a, d);
        assert_eq!(nouvelle(&r1, &a, None), Verdict::Attente);
        assert_eq!(preuve_par_arbre(&r1, &a), None);
        let mut e = vec![g(vec![t(d)]), g(vec![t("C'est Lima.")]), g(vec![t(d)])];
        assert_eq!(nouvelle(&r1, &fenetre(vec![g(e.clone())], vec![]), None), Verdict::Attente);
        e.push(g(vec![t("C'est Lima.")]));
        assert_eq!(nouvelle(&r1, &fenetre(vec![g(e)], vec![]), None), Verdict::Reponse("C'est Lima.".into(), "apres_demande"));
        // Sans demande connue, rien n'est deviné.
        assert_eq!(nouvelle(&avant(&a, ""), &a, None), Verdict::Inconnu);
        assert_eq!(apres_demande(&["Vous : Capitale du Pérou ?", "Lima."], d), (1, Some("Lima.".into())));
        assert_eq!(apres_demande(&["Quelle est la capitale du Pérou ? Je ne sais plus du tout, aide-moi vite"], "aide-moi vite"), (0, None));
    }

    #[test]
    fn strategie_du_document() {
        let d = "Capitale du Pérou ?";
        let arbre = n("Window", "ChatGPT", vec![n("Pane", "", vec![])]);
        let r0 = Repere { demande: d.into(), document: Some("ChatGPT\nNouveau chat\nPoser une question".into()), ..Default::default() };
        assert_eq!(nouvelle(&r0, &arbre, None), Verdict::Inconnu);
        assert_eq!(nouvelle(&r0, &arbre, Some("ChatGPT\nNouveau chat\nPoser une question")), Verdict::Inconnu);
        assert_eq!(nouvelle(&r0, &arbre, Some("ChatGPT\nVous avez dit :\n Capitale du Pérou ? \nPoser une question\n")), Verdict::Attente);
        let doc = "ChatGPT\r\nVous avez dit :\r\nCapitale du Pérou ?\r\nChatGPT a dit :\r\nC'est Lima.\r\n\r\nAutre chose ?\r\nCopier\r\nBonne réponse\r\nPoser une question\r\nChatGPT peut commettre des erreurs.";
        assert_eq!(nouvelle(&r0, &arbre, Some(doc)), Verdict::Reponse("C'est Lima.\nAutre chose ?".into(), "document"));
        let r1 = Repere { demande: d.into(), document: Some(doc.into()), ..Default::default() };
        assert_eq!(nouvelle(&r1, &arbre, Some(doc)), Verdict::Attente, "déjà là avant l'envoi");
    }

    #[test]
    fn boutons_et_etats() {
        for nom in ["Arrêter la diffusion", "Arrêter la génération", "Stop streaming", "Stop generating", "Arrêter", "Stop", "Interrompre la réponse"] {
            assert!(est_arret(nom), "{nom}");
        }
        for nom in ["Arrêter la dictée", "Stop dictation", "Arrêter le mode vocal", "Arrêter la lecture", "Stop recording", "Envoyer", "Stopper"] {
            assert!(!est_arret(nom), "{nom}");
        }
        // Connexion : un bouton pour se connecter, et pas de zone de saisie.
        let accueil = n("Window", "ChatGPT", vec![n("Document", "", vec![t("Bon retour"), bouton("Se connecter"), bouton("S'inscrire")])]);
        assert!(demande_connexion(&accueil));
        assert!(!demande_connexion(&fenetre(vec![bouton("Se connecter")], vec![])));
        assert!(!demande_connexion(&n("Window", "", vec![t("Se connecter")])));
        for x in ["Réflexion…", "Thinking", "Recherche sur le Web", "Analyse en cours..."] {
            assert!(provisoire(x), "{x}");
        }
        for x in ["Réflexion faite, la réponse est non.", "Lima.", "Recherche\nsur deux lignes", "Analyse : le marché recule de 3 % cette année, surtout en Europe du Nord"] {
            assert!(!provisoire(x), "{x}");
        }
        assert!(est_libelle("Copier") && est_libelle("Réflexion durant 12 s") && est_libelle("ChatGPT a dit :") && !est_libelle("Copier ce texte dans Word."));
    }

    fn obs(texte: Option<&str>, arret: bool) -> Option<Observation> {
        Some(Observation { arret, texte: texte.map(|x| (x.to_string(), "tours")), connexion: false, tronque: false, coupe: "" })
    }

    #[test]
    fn suivi_de_la_reponse() {
        let s = Duration::from_secs;
        let limite = s(120);
        // Réponse qui s'écrit, bouton d'arrêt vu : finie après trois lectures identiques sans lui.
        let mut v = Suivi::default();
        assert_eq!(v.pas(obs(None, true), s(1), limite), Pas::Encore);
        assert_eq!(v.pas(obs(Some("C'est"), true), s(2), limite), Pas::Encore);
        assert_eq!(v.pas(obs(Some("C'est Lima."), true), s(3), limite), Pas::Encore);
        assert_eq!(v.pas(obs(Some("C'est Lima."), false), s(4), limite), Pas::Encore);
        assert_eq!(v.pas(obs(Some("C'est Lima. Oui."), false), s(4), limite), Pas::Encore, "le texte a encore bougé");
        assert_eq!(v.pas(obs(Some("C'est Lima. Oui."), false), s(5), limite), Pas::Encore);
        assert_eq!(v.pas(obs(Some("C'est Lima. Oui."), false), s(5), limite), Pas::Fini(Ok("C'est Lima. Oui.".into())));
        // Bouton d'arrêt jamais vu : stabilité bien plus longue (8 s), une pause courte ne finit rien.
        assert!(STABLE_SANS_ARRET as u128 * READ_POLL.as_millis() >= 8_000);
        let mut v = Suivi::default();
        for _ in 0..STABLE_SANS_ARRET - 1 {
            assert_eq!(v.pas(obs(Some("Lima."), false), s(3), limite), Pas::Encore);
        }
        assert_eq!(v.pas(obs(Some("Lima."), false), s(3), limite), Pas::Fini(Ok("Lima.".into())));
        // Rien : bulle de patience une fois, puis échec à la limite.
        let mut v = Suivi::default();
        assert_eq!(v.pas(obs(None, false), s(7), limite), Pas::Encore);
        assert_eq!(v.pas(obs(None, false), s(8), limite), Pas::Patience);
        assert_eq!(v.pas(obs(None, false), s(9), limite), Pas::Encore);
        assert_eq!(v.pas(obs(None, false), limite, limite), Pas::Fini(Err("aucune réponse en 120 s".into())));
        // Encore en cours à la limite : une erreur avec le début, jamais un succès partiel.
        let mut v = Suivi::default();
        assert_eq!(v.pas(obs(Some("Le début de la réponse"), true), s(100), limite), Pas::Encore);
        assert_eq!(v.pas(obs(Some("Le début de la réponse, plus long"), true), limite, limite), Pas::Fini(Err("réponse encore en cours après 120 s (début : Le début de la réponse, plus long…)".into())));
        // Une étape (« Réflexion… ») n'est pas une réponse, même stable.
        let mut v = Suivi::default();
        for _ in 0..20 {
            assert_eq!(v.pas(obs(Some("Réflexion…"), false), s(3), limite), Pas::Encore);
        }
        // Page de connexion ; fenêtre illisible.
        let mut v = Suivi::default();
        let connexion = || Some(Observation { connexion: true, ..Default::default() });
        assert_eq!(v.pas(connexion(), s(1), limite), Pas::Encore);
        assert_eq!(v.pas(connexion(), s(5), limite), Pas::Fini(Err("ChatGPT demande une connexion".into())));
        let mut v = Suivi::default();
        assert_eq!(v.pas(None, s(8), limite), Pas::Patience);
        assert_eq!(v.pas(None, limite, limite), Pas::Fini(Err("fenêtre de ChatGPT illisible pendant 120 s".into())));
        // Fenêtre lue en partie (conversation très longue) : un texte stable n'est jamais rendu
        // comme la réponse entière ; sans texte du tout, le motif le dit aussi.
        let coupe = |texte: Option<&str>| obs(texte, false).map(|o| Observation { tronque: true, coupe: Coupe { nombre: false, profondeur: true }.cause(), ..o });
        let mut v = Suivi::default();
        for _ in 0..STABLE_SANS_ARRET - 1 {
            assert_eq!(v.pas(coupe(Some("Le début seulement")), s(3), limite), Pas::Encore);
        }
        assert_eq!(v.pas(coupe(Some("Le début seulement")), s(3), limite), Pas::Fini(Err(TROP_LONGUE.into())));
        // La cause de la coupe est gardée pour le journal.
        assert_eq!(v.coupe, "profondeur");
        assert_eq!(Coupe { nombre: true, profondeur: false }.cause(), "nombre");
        assert_eq!(Coupe { nombre: true, profondeur: true }.cause(), "nombre et profondeur");
        assert!(Coupe::default().cause().is_empty() && !Coupe::default().coupe());
        let mut v = Suivi::default();
        assert_eq!(v.pas(coupe(None), limite, limite), Pas::Fini(Err(TROP_LONGUE.into())));
        // Lue en entier à la dernière lecture : rendue.
        let mut v = Suivi { arret_vu: true, ..Default::default() };
        assert_eq!(v.pas(coupe(Some("Lima.")), s(3), limite), Pas::Encore);
        assert_eq!(v.pas(obs(Some("Lima."), false), s(3), limite), Pas::Encore);
        assert_eq!(v.pas(obs(Some("Lima."), false), s(3), limite), Pas::Fini(Ok("Lima.".into())));
        for (e, c) in [
            (TROP_LONGUE, "conversation trop longue"),
            ("aucune réponse en 120 s", "aucune réponse"),
            ("réponse encore en cours après 120 s (début : x…)", "réponse inachevée"),
            ("ChatGPT demande une connexion", "connexion demandée"),
            (ABANDON, "abandon"),
            ("fenêtre de ChatGPT illisible pendant 120 s", "fenêtre illisible"),
        ] {
            assert_eq!(categorie(e), c);
        }
    }

    #[test]
    fn arbre_imprime() {
        let a = n("Window", "ChatGPT", vec![classe(n("Group", &"x".repeat(50), vec![t("ligne\ncoupée")]), "markdown"), bouton("Copier")]);
        let mut out = String::new();
        dump_arbre(&a, 0, &mut 3, &mut out);
        assert_eq!(out, format!("0 Window « ChatGPT »\n 1 Group « {}… » classe=markdown\n  2 Text « ligne coupée »\n", "x".repeat(40)));
    }

    /// Imprime l'arbre de la fenêtre ChatGPT ouverte, sans la mettre au premier plan : sert à
    /// ajuster les marques des stratégies. `cargo test --release --bin sooavoice arbre_chatgpt -- --ignored --nocapture`
    #[test]
    #[ignore = "lit la fenêtre ChatGPT de ce PC (contenu de l'écran imprimé)"]
    fn arbre_chatgpt() {
        let fenetres = crate::pilot::arrange::win::list();
        match crate::pilot::delegate::chatgpt_window(&fenetres) {
            Some(hwnd) => println!("{}", dump(hwnd, 4000)),
            None => println!("aucune fenêtre ChatGPT ouverte"),
        }
    }
}

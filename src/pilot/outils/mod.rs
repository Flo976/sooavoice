//! Outils du pilote pour Claude (le cerveau) : trois sous-commandes courtes, sans l'application,
//! qui VÉRIFIENT leur effet et le disent sur la sortie standard.
//!
//! - `pilote-ecran` (`ecran`) : état des fenêtres en texte, puis capture PNG ;
//! - `pilote-ui` (`ui`) : UI Automation sur une fenêtre (lire, cliquer, écrire, attendre), sans
//!   souris ni clavier simulés et sans prendre le premier plan ;
//! - `pilote-fichier` (`fichier`) : recherche d'un fichier par son nom, ouverture constatée.
//!
//! Codes de sortie communs : 0 fait et constaté ; 1 échec (motif sur la sortie) ; 2 ambigu ou
//! introuvable (candidats listés) ; 3 refusé (verrou, mot de passe, fichier exécutable).
//!
//! Rien n'est écrit au journal : la sortie standard, lue par Claude, porte les titres et les noms.

pub mod ecran;
pub mod fichier;
pub mod ui;

use std::path::PathBuf;

use super::arrange::{self, WinInfo};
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
        return Ok(Choisie { fenetre: w.clone(), egalite: 1 });
    }
    let utiles: Vec<WinInfo> = wins.iter().filter(|w| arrange::useful(w, own_pid, true)).cloned().collect();
    let autres: Vec<WinInfo> = wins.iter().filter(|w| designable(w, own_pid) && !utiles.iter().any(|u| u.hwnd == w.hwnd)).cloned().collect();
    for groupe in [&utiles, &autres] {
        if let Some(w) = arrange::find_window(&q, &[], groupe, true, SEUIL_FENETRE, &[]) {
            let best = arrange::window_score(&q, &[], w, true);
            let egalite = groupe.iter().filter(|o| (arrange::window_score(&q, &[], o, true) - best).abs() < 1e-9).count();
            return Ok(Choisie { fenetre: w.clone(), egalite: egalite.max(1) });
        }
    }
    for groupe in [&utiles, &autres] {
        let ok: Vec<&WinInfo> = groupe.iter().filter(|w| tous_les_mots(&q, w)).collect();
        if let Some(w) = ok.first() {
            return Ok(Choisie { fenetre: (*w).clone(), egalite: ok.len() });
        }
    }
    Err(format!("aucune fenêtre ne correspond à « {} »", tronque(selecteur, 60)))
}

/// Fenêtre désignée maintenant (lecture du bureau), avec la ligne « fenêtre : … » à imprimer.
/// En cas d'échec : le motif et la liste des fenêtres utiles (code 2).
pub(crate) fn fenetre_designee(selecteur: &str) -> Result<(WinInfo, String), String> {
    let wins = arrange::win::list();
    let own = std::process::id();
    match choisir_fenetre(selecteur, &wins, arrange::win::foreground_hwnd(), own) {
        Ok(c) => {
            let mut ligne = format!("fenêtre : {}", libelle(&c.fenetre));
            if c.fenetre.minimized {
                ligne.push_str(" (réduite)");
            }
            if c.egalite > 1 {
                ligne.push_str(&format!(" ({} fenêtres à égalité : la plus haute dans la pile)", c.egalite));
            }
            Ok((c.fenetre, ligne))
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

/// Geste qui demande un accord vocal avant d'être fait. (Définie ici le temps de la fusion avec
/// le canal d'accord de l'application.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Categorie {
    Paiement,
    Suppression,
    Envoi,
}

/// Noms (normalisés) qui évoquent un paiement.
const MOTS_PAIEMENT: &[&str] = &[
    "payer",
    "pay",
    "acheter",
    "buy",
    "purchase",
    "commander",
    "passer la commande",
    "passer commande",
    "valider la commande",
    "confirmer la commande",
    "place order",
    "confirm order",
    "checkout",
    "valider le paiement",
    "confirmer le paiement",
    "s abonner",
    "subscribe",
    "confirmer l achat",
];

/// Noms (normalisés) qui évoquent une suppression définitive.
const MOTS_SUPPRESSION: &[&str] = &[
    "supprimer definitivement",
    "effacer definitivement",
    "delete forever",
    "delete permanently",
    "permanently delete",
    "vider la corbeille",
    "empty trash",
    "empty recycle bin",
    "supprimer le compte",
    "supprimer mon compte",
    "delete account",
    "delete my account",
];

/// Noms (normalisés) qui évoquent un envoi ou une publication.
const MOTS_ENVOI: &[&str] = &["repondre et envoyer", "envoyer", "send", "publier", "publish", "post", "poster", "transferer", "soumettre", "submit"];

/// Envois non verrouillés dans la fenêtre d'un assistant (la demande y est le geste voulu).
const ENVOI_ASSISTANT: &[&str] = &["envoyer", "send", "soumettre", "submit"];

/// Programmes d'assistant (sans « .exe », normalisés).
const ASSISTANTS: &[&str] = &["chatgpt", "claude"];

/// Au-delà de ce nombre de mots, un nom est un texte ou un titre de lien : le mot n'engage que
/// s'il est en tête.
const MOTS_NOM_COURT: usize = 6;

/// Programme sans « .exe », normalisé.
fn programme_nu(programme: &str) -> String {
    let p = programme.trim();
    let nu = if p.len() > 4 && p.is_char_boundary(p.len() - 4) && p[p.len() - 4..].eq_ignore_ascii_case(".exe") { &p[..p.len() - 4] } else { p };
    normalize(nu)
}

/// Mot ou locution de `liste` présent dans le nom normalisé `n` : en mots entiers, n'importe où
/// dans un nom court, seulement en tête d'un nom long.
fn evoque(n: &str, liste: &[&'static str]) -> Option<&'static str> {
    let court = n.split(' ').count() <= MOTS_NOM_COURT;
    liste.iter().copied().find(|m| {
        if court {
            format!(" {n} ").contains(&format!(" {m} "))
        } else {
            n == *m || n.starts_with(&format!("{m} "))
        }
    })
}

/// Geste verrouillé : le NOM de l'élément à actionner évoque un paiement, une suppression
/// définitive ou un envoi. Rend la catégorie et la question à dire. `programme` : exécutable de
/// la fenêtre ; dans une fenêtre d'assistant (ChatGPT, Claude), « envoyer » n'est pas verrouillé.
pub fn geste_verrouille(nom: &str, programme: &str) -> Option<(Categorie, String)> {
    let n = normalize(nom);
    if n.is_empty() {
        return None;
    }
    let prog = programme_nu(programme);
    let categorie = if evoque(&n, MOTS_PAIEMENT).is_some() {
        Categorie::Paiement
    } else if evoque(&n, MOTS_SUPPRESSION).is_some() {
        Categorie::Suppression
    } else {
        let mot = evoque(&n, MOTS_ENVOI)?;
        if ASSISTANTS.contains(&prog.as_str()) && ENVOI_ASSISTANT.contains(&mot) {
            return None;
        }
        Categorie::Envoi
    };
    let ou = if prog.is_empty() { "cette fenêtre".to_string() } else { prog };
    let quoi = match categorie {
        Categorie::Paiement => "c'est un paiement",
        Categorie::Suppression => "c'est une suppression définitive",
        Categorie::Envoi => "cela envoie ou publie quelque chose",
    };
    Some((categorie, format!("Je dois cliquer sur « {} » dans {ou} : {quoi}. Je le fais ?", tronque(nom, 60))))
}

/// Point d'appel unique de l'accord vocal avant un geste verrouillé. Le canal vers l'application
/// n'existe pas encore dans cette version : refuse toujours. `Ok(true)` : accordé ; `Ok(false)` :
/// refusé par l'utilisateur ; `Err` : accord impossible à demander.
fn demander_accord(_categorie: Categorie, _question: &str) -> Result<bool, String> {
    Err("accord vocal indisponible dans cette version".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pilot::arrange::Rect;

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
        // Mots du titre.
        let c = choisir_fenetre("horaires des marées", &wins, Some(1), 9).unwrap();
        assert_eq!((c.fenetre.hwnd, c.egalite), (3, 1));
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
        // Sooavoice lui-même n'est jamais désigné.
        let own = fen(5, "sooavoice.exe", "Sooavoice");
        assert!(choisir_fenetre("sooavoice", std::slice::from_ref(&own), None, own.pid).is_err());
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
        ];
        for nom in paiement {
            assert_eq!(cat(nom, "chrome.exe"), Some(Categorie::Paiement), "{nom}");
        }
        let suppression = ["Supprimer définitivement", "Delete forever", "Vider la corbeille", "Empty Trash", "Supprimer le compte", "Supprimer mon compte"];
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
            "Messages envoyés",
            "Sent",
            "PayPal",
            "Paiements",
            "Commandes",
            "Mes commandes",
            "Poste de travail",
            "Postuler",
            "Corbeille",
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
    }

    #[test]
    fn question_et_accord() {
        let (c, q) = geste_verrouille("Payer 12,90 €", "chrome.exe").unwrap();
        assert_eq!(c, Categorie::Paiement);
        assert!(q.contains("« Payer 12,90 € »") && q.contains("dans chrome") && q.contains("paiement") && q.ends_with('?'), "{q}");
        let (_, q) = geste_verrouille("Envoyer", "").unwrap();
        assert!(q.contains("cette fenêtre"), "{q}");
        // Dans cette version, l'accord ne peut pas être demandé : toujours refusé.
        assert_eq!(demander_accord(c, &q), Err("accord vocal indisponible dans cette version".to_string()));
    }
}

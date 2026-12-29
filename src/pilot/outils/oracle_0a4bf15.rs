//! Oracles d'égalité avec 0a4bf15 (tests seulement). Le verrou des gestes hors du navigateur
//! doit rendre, en v1, exactement les décisions de 0a4bf15 : ni question en moins, ni question en
//! plus (règle de l'utilisateur ; tout changement lui est d'abord proposé, contrat « Proposition à
//! soumettre à l'utilisateur »). Les trois modules ci-dessous sont des copies TELLES QUELLES du code
//! de 0a4bf15 (`git show 0a4bf15:<chemin>`), sans retouche, hormis les `use` en tête de chaque
//! module et, dans `cherche`, la structure `Voisin` retirée (celle d'aujourd'hui sert, pour donner
//! les mêmes voisins aux deux calculs). Les tests comparent, sur des cas générés par boucles, la
//! décision actuelle à celle de 0a4bf15 : égalité, pas seulement inclusion.
#![allow(dead_code)]

/// `src/voicecmd.rs` de 0a4bf15 : `normalize` et `fold_accent`, copiés tels quels, pour que les
/// oracles ne partagent pas la normalisation d'aujourd'hui (une retouche de `normalize` ferait
/// bouger les deux côtés à la fois ; `normalize_egal_a_0a4bf15` la compare à cette copie).
mod voicecmd {
    pub fn normalize(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut space = true;
        for ch in text.chars().flat_map(char::to_lowercase) {
            let folded = fold_accent(ch);
            for c in folded.chars() {
                if c.is_alphanumeric() {
                    out.push(c);
                    space = false;
                } else if !space {
                    out.push(' ');
                    space = true;
                }
            }
        }
        if out.ends_with(' ') {
            out.pop();
        }
        out
    }

    fn fold_accent(c: char) -> std::borrow::Cow<'static, str> {
        use std::borrow::Cow;
        let base = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            'š' | 'ș' | 'ş' => 's',
            'č' | 'ć' => 'c',
            'ž' => 'z',
            'œ' => return Cow::Borrowed("oe"),
            'æ' => return Cow::Borrowed("ae"),
            c => return Cow::Owned(c.to_string()),
        };
        Cow::Owned(base.to_string())
    }
}

/// `src/pilot/outils/mod.rs` de 0a4bf15 : lexique du verrou, `categorie_du_cadre`,
/// `geste_verrouille_dans` (et ce dont elles dépendent dans la même section).
mod verrou {
    use super::super::{Categorie, tronque};
    use super::voicecmd::normalize;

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
    const CADRE_PAIEMENT: &[&str] = &["paiement", "payment", "checkout", "payer", "payez", "pay"];
    const LOCUTIONS_CADRE_PAIEMENT: &[&str] = &[
        "ma commande", "votre commande", "la commande", "cette commande", "your order", "my order", "place order", "carte bancaire", "carte de credit", "credit card", "card number",
        "numero de carte", "check out",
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
        let mut vue = None;
        for texte in cadre {
            let n = normalize(texte);
            let mots: Vec<&str> = n.split(' ').filter(|m| !m.is_empty()).collect();
            if rang_mot(&mots, CADRE_PAIEMENT).is_some() || rang_locution(&mots, LOCUTIONS_CADRE_PAIEMENT).is_some() || rang_locution(&mots, LOCUTIONS_PAIEMENT).is_some() {
                return Some(Categorie::Paiement);
            }
            let definitif = rang_mot(&mots, DEFINITIF).is_some() || rang_locution(&mots, SANS_RETOUR).is_some();
            let compte = rang_mot(&mots, VERBES_SUPPRESSION).is_some() && rang_mot(&mots, COMPTES).is_some();
            if definitif || compte || rang_locution(&mots, LOCUTIONS_SUPPRESSION).is_some() {
                vue = Some(Categorie::Suppression);
            }
        }
        vue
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
        let c = match categorie_du_cadre(cadre)? {
            Categorie::Paiement if !confirme => return None,
            c => c,
        };
        Some((c, question(VERBE_CLIC, nom, &prog, c, ", d'après ce qui l'entoure")))
    }
}

/// `src/pilot/outils/ui.rs` de 0a4bf15 : `contexte_de` de `pilote-ui` (rôles, plafond, ordre).
mod ui {
    use super::super::ui::{Noeud, Role};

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
    ///   textes de son voisinage — le plus grand ensemble qui le contient sans dépasser 80 éléments
    ///   (un dialogue entier, un encart d'une page).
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
            .filter(|n| matches!(n.role, Role::Texte | Role::Entete) && !n.nom.trim().is_empty())
            .take(TEXTES_VOISINAGE);
        cadre.extend(textes.map(|n| n.nom.clone()));
        (porteurs, cadre)
    }
}

/// `src/pilot/outils/souris/cherche.rs` de 0a4bf15 : le cadre de `pilote-souris`.
mod cherche {
    use super::super::souris::cherche::{Maillon, Voisin};
    use super::super::ui::Role;
    use super::verrou::nom_verrouille;
    use crate::pilot::arrange::Rect;

    /// Noms du voisinage gardés au plus dans le cadre du verrou.
    pub const VOISINAGE: usize = 80;

    /// Porteur pour le verrou : élément qui serait actionné avec ce qu'il contient (lien, bouton,
    /// élément de liste avec motif d'action…), comme `ui::contexte_de`.
    pub(super) fn porteur(m: &Maillon) -> bool {
        m.actionnable || matches!(m.role(), Role::Bouton | Role::Lien | Role::Element | Role::Option | Role::Onglet | Role::Menu | Role::Noeud | Role::Case)
    }

    /// Distance d'un point à un rectangle (0 dedans), en pixels.
    pub fn distance(r: &Rect, (x, y): (i32, i32)) -> i64 {
        let dx = i64::from((r.left - x).max(0).max(x - (r.right - 1)));
        let dy = i64::from((r.top - y).max(0).max(y - (r.bottom - 1)));
        ((dx * dx + dy * dy) as f64).sqrt().round() as i64
    }

    /// Ce qui entoure l'élément sous le point, pour `geste_verrouille_dans` (pur) :
    /// - `nom` : celui de l'élément vu sous le point ;
    /// - porteurs : les parents nommés actionnables ou d'un rôle porteur (bouton, lien, élément…),
    ///   du plus proche au plus lointain. La cible désignée n'en est un qu'à ce titre : un conteneur
    ///   nommé (document, groupe, volet) visé par Claude ne prête pas son nom à l'icône sans nom qui
    ///   est à son centre ; son nom va au cadre ;
    /// - cadre : le titre de la fenêtre, les noms des simples ancêtres (document, groupe, barre), puis
    ///   les noms du voisinage (lus à plat dans le plus proche ancêtre fenêtre ou dialogue), les 80
    ///   plus proches du point (choix : un voisinage borné par la distance plutôt que par l'ordre).
    pub fn contexte_plat(chaine: &[Maillon], voisins: &[Voisin], point: (i32, i32), titre: &str) -> (String, Vec<String>, Vec<String>) {
        let nom = chaine.first().map(|m| m.nom.clone()).unwrap_or_default();
        let mut porteurs = Vec::new();
        let mut cadre = Vec::new();
        if !titre.trim().is_empty() {
            cadre.push(titre.to_string());
        }
        for m in chaine.iter().skip(1) {
            if m.nom.trim().is_empty() {
                continue;
            }
            // La cible désignée par son nom garde ce nom s'il est verrouillé (un groupe « Envoyer »
            // avec une icône sans nom à son centre) : sinon le verrou ne le verrait pas.
            if porteur(m) || (m.est_cible && nom_verrouille(&m.nom)) {
                porteurs.push(m.nom.clone());
            } else {
                cadre.push(m.nom.clone());
            }
        }
        let mut proches: Vec<&Voisin> = voisins.iter().filter(|v| !v.nom.trim().is_empty()).collect();
        proches.sort_by_key(|v| distance(&v.rect, point));
        cadre.extend(proches.into_iter().take(VOISINAGE).map(|v| v.nom.clone()));
        (nom, porteurs, cadre)
    }

    /// Conteneur vu sous un point désigné sur une capture (`--point`) : document, volet, groupe,
    /// fenêtre, élément personnalisé, barre, liste, arbre, tableau…, sans motif d'action ni rôle
    /// porteur. Son nom est celui d'une région, pas de ce qui est visé.
    pub fn conteneur_au_point(m: &Maillon) -> bool {
        !porteur(m) && matches!(m.type_id, 50030 | 50033 | 50026 | 50032 | 50025 | 50021 | 50037 | 50017 | 50010 | 50008 | 50023 | 50036 | 50028 | 50034)
    }

    /// Ce qui entoure un point désigné sur une capture, pour le verrou (pur, testé) : comme
    /// `contexte_plat`, mais un conteneur vu sous le point (une page, un canevas, un volet) ne prête
    /// pas son nom au geste : son nom va au cadre, et ce qui est visé est jugé « sans nom » (dans un
    /// navigateur ou une messagerie, la question est posée). Sauf un nom que le verrou des gestes
    /// verrouille (un groupe « Envoyer », « Acheter maintenant ») : il passe en porteur, et le geste est
    /// jugé comme visé par ce nom. Un nom qui vient de Claude n'existe pas ici.
    pub fn contexte_d_un_point(chaine: &[Maillon], voisins: &[Voisin], point: (i32, i32), titre: &str) -> (String, Vec<String>, Vec<String>) {
        let (mut nom, mut porteurs, mut cadre) = contexte_plat(chaine, voisins, point, titre);
        if chaine.first().is_some_and(conteneur_au_point) {
            if nom_verrouille(&nom) {
                porteurs.insert(0, std::mem::take(&mut nom));
            } else if !nom.trim().is_empty() {
                cadre.insert(usize::from(!titre.trim().is_empty()), std::mem::take(&mut nom));
            }
            nom.clear();
        }
        (nom, porteurs, cadre)
    }

}

#[cfg(test)]
mod tests {
    use super::super::souris::cherche::{self, Maillon, Voisin};
    use super::super::ui::{self, Noeud, Role};
    use super::super::{Categorie, categorie_du_cadre, geste_verrouille_dans};
    use crate::pilot::arrange::Rect;

    /// Noms d'éléments éprouvés : passe-partout, verbes de suppression, noms verrouillés par
    /// eux-mêmes, anodins, vide et symboles.
    const NOMS: &[&str] = &[
        "OK", "Ok", "Confirmer", "Valider", "Oui", "Yes", "Continuer", "Terminer", "Finaliser", "Supprimer", "Delete", "Remove", "Effacer", "Vider", "Oui, supprimer",
        "Oui, continuer maintenant", "Annuler", "Fermer", "Payer", "Envoyer", "Supprimer définitivement", "Acheter maintenant", "Valider ma commande", "Je paie", "", "→", "Paiements",
    ];

    /// Textes de cadre éprouvés : ceux de 0a4bf15, les mots ajoutés depuis (puis retirés), les cas
    /// où un paiement et une suppression définitive se côtoient, et des textes anodins.
    const TEXTES: &[&str] = &[
        "Paiement", "Payments", "Paiements et abonnements", "CVV", "CVC", "Cryptogramme visuel", "Numéro de la carte : 4242", "N° de carte", "No de carte", "Numéro de carte",
        "Pay with card", "Votre commande", "Carte bancaire", "Delete this card permanently?", "Supprimer définitivement cette carte ?",
        "Supprimer définitivement cette carte de paiement ?", "This card will be permanently removed", "Cette action est irréversible.", "This action cannot be undone.",
        "Supprimer le compte", "Vider la corbeille", "Envoyer le message", "Bienvenue", "Livraison", "Résultat définitif des élections",
    ];

    const PROGRAMMES: &[&str] = &["chrome.exe", "explorer.exe", "ChatGPT.exe"];

    fn v(textes: &[&str]) -> Vec<String> {
        textes.iter().map(|t| t.to_string()).collect()
    }

    /// Lexique de 0a4bf15 de la suppression définitive dans un cadre, lu SANS le paiement (la copie
    /// `verrou` le masque par un mot de paiement et garde ses constantes privées). Copié de
    /// `categorie_du_cadre` de 0a4bf15 ; `suppression_lue_comme_a_0a4bf15` vérifie qu'il dit, sur
    /// chaque texte sans paiement, exactement ce que dit la copie.
    fn suppression_definitive_0a4bf15(cadre: &[String]) -> bool {
        use super::voicecmd::normalize;
        const LOCUTIONS_SUPPRESSION: &[&str] = &["vider la corbeille", "videz la corbeille", "empty trash", "empty the trash", "empty recycle bin", "empty the recycle bin", "empty bin"];
        const VERBES_SUPPRESSION: &[&str] = &["supprimer", "supprimez", "supprime", "suppression", "effacer", "effacez", "efface", "delete", "erase", "remove"];
        const DEFINITIF: &[&str] = &["definitivement", "definitive", "definitif", "permanently", "permanent", "forever", "irreversible"];
        const COMPTES: &[&str] = &["compte", "account"];
        const SANS_RETOUR: &[&str] = &["cannot be undone", "can t be undone", "can not be undone", "ne peut pas etre annulee", "ne pourra pas etre annulee", "ne peut pas etre annule", "ne pourra pas etre annule"];
        let mot = |mots: &[&str], liste: &[&str]| mots.iter().any(|m| liste.contains(m));
        let locution = |mots: &[&str], liste: &[&str]| {
            liste.iter().any(|l| {
                let l: Vec<&str> = l.split(' ').collect();
                mots.windows(l.len()).any(|w| w == l.as_slice())
            })
        };
        cadre.iter().any(|texte| {
            let n = normalize(texte);
            let mots: Vec<&str> = n.split(' ').filter(|m| !m.is_empty()).collect();
            mot(&mots, DEFINITIF) || locution(&mots, SANS_RETOUR) || (mot(&mots, VERBES_SUPPRESSION) && mot(&mots, COMPTES)) || locution(&mots, LOCUTIONS_SUPPRESSION)
        })
    }

    /// Le lexique ci-dessus est celui de la copie de 0a4bf15 : sur chaque texte que la copie ne
    /// lit pas comme un paiement, il voit une suppression définitive exactement quand elle la voit.
    #[test]
    fn suppression_lue_comme_a_0a4bf15() {
        use super::verrou::categorie_du_cadre as cadre_0a4bf15;
        let mut lus = 0;
        for t in TEXTES.iter().chain(NOMS) {
            let c = v(&[t]);
            match cadre_0a4bf15(&c) {
                Some(Categorie::Paiement) => {}
                avant => {
                    lus += 1;
                    assert_eq!(suppression_definitive_0a4bf15(&c), avant == Some(Categorie::Suppression), "{t:?}");
                }
            }
        }
        assert!(lus > 10, "{lus}");
    }

    /// Le trou de 0a4bf15, montré sur sa copie : un mot de paiement dans le cadre libère un verbe
    /// de suppression, même devant une suppression définitive.
    #[test]
    fn trou_de_0a4bf15_paiement_libere_une_suppression_definitive() {
        use super::verrou::geste_verrouille_dans as avant;
        let cadre = v(&["Paiement – Paramètres", "Supprimer définitivement cette carte ?"]);
        assert_eq!(avant("Supprimer", "chrome.exe", &[], &cadre), None, "le trou existe à 0a4bf15");
        // Sans le mot de paiement, 0a4bf15 le verrouillait.
        let sans_paiement = v(&["Paramètres", "Supprimer définitivement cette carte ?"]);
        assert_eq!(avant("Supprimer", "chrome.exe", &[], &sans_paiement).map(|(c, _)| c), Some(Categorie::Suppression));
        for (geste, cadre) in [
            ("Delete", v(&["Payment settings", "Delete your account"])),
            ("Remove", v(&["Checkout", "This card will be permanently removed"])),
            ("Effacer", v(&["Votre commande", "Cette action est irréversible."])),
            ("Vider", v(&["Paiement", "Vider la corbeille"])),
        ] {
            assert_eq!(avant(geste, "chrome.exe", &[], &cadre), None, "{geste} dans {cadre:?}");
        }
    }

    /// Le trou est fermé : le même cadre verrouille « Supprimer » (suppression définitive), sans
    /// rien changer d'autre (« OK » y reste un paiement, « Supprimer » sous un paiement seul reste libre).
    #[test]
    fn paiement_ne_libere_plus_une_suppression_definitive() {
        for (geste, cadre) in [
            ("Supprimer", v(&["Paiement – Paramètres", "Supprimer définitivement cette carte ?"])),
            ("Delete", v(&["Payment settings", "Delete your account"])),
            ("Remove", v(&["Checkout", "This card will be permanently removed"])),
            ("Effacer", v(&["Votre commande", "Cette action est irréversible."])),
            ("Vider", v(&["Paiement", "Vider la corbeille"])),
            ("Supprimer", v(&["Supprimer définitivement cette carte de paiement ?"])),
        ] {
            let (c, q) = geste_verrouille_dans(geste, "chrome.exe", &[], &cadre).unwrap_or_else(|| panic!("libre : {geste} dans {cadre:?}"));
            assert_eq!(c, Categorie::Suppression, "{geste} dans {cadre:?}");
            assert!(q.contains("suppression définitive") && q.contains(geste), "{q}");
        }
        let cadre = v(&["Paiement – Paramètres", "Supprimer définitivement cette carte ?"]);
        for geste in ["OK", "Confirmer", "Oui, supprimer"] {
            assert_eq!(geste_verrouille_dans(geste, "chrome.exe", &[], &cadre).map(|(c, _)| c), Some(Categorie::Paiement), "{geste}");
        }
        assert_eq!(categorie_du_cadre(&cadre), Some(Categorie::Paiement), "categorie_du_cadre comme à 0a4bf15");
        assert_eq!(geste_verrouille_dans("Supprimer", "chrome.exe", &[], &v(&["Paiement sécurisé"])), None);
        assert_eq!(geste_verrouille_dans("Annuler", "chrome.exe", &[], &cadre), None);
    }

    /// Compare la décision actuelle à celle de 0a4bf15 pour un geste : égales, rend faux ; sinon,
    /// échoue sauf pour le seul écart admis (le trou fermé), et rend vrai. Écart admis : 0a4bf15
    /// libre, maintenant la question que 0a4bf15 posait pour ce geste sous une suppression
    /// définitive seule ; le geste est un verbe de suppression (0a4bf15 : libre seul et sous un
    /// paiement seul, Suppression sous une suppression seule) ; le cadre dit, pour 0a4bf15, un
    /// paiement qui masque une suppression définitive de son lexique.
    fn ecart_admis(nom: &str, prog: &str, p: &[String], cadre: &[String], maintenant: &Option<(Categorie, String)>, avant: &Option<(Categorie, String)>) -> bool {
        if maintenant == avant {
            return false;
        }
        use super::verrou::{categorie_du_cadre as cadre_0a4bf15, geste_verrouille_dans as geste_0a4bf15};
        let masque = cadre_0a4bf15(cadre) == Some(Categorie::Paiement) && suppression_definitive_0a4bf15(cadre);
        let sous_suppression = geste_0a4bf15(nom, prog, p, &v(&["Cette action est irréversible."]));
        let verbe_de_suppression = geste_0a4bf15(nom, prog, p, &[]).is_none()
            && geste_0a4bf15(nom, prog, p, &v(&["Paiement"])).is_none()
            && sous_suppression.as_ref().is_some_and(|(c, _)| *c == Categorie::Suppression);
        assert!(
            masque && verbe_de_suppression && avant.is_none() && *maintenant == sous_suppression,
            "écart non admis : {nom:?} dans {prog}, porteurs {p:?}, cadre {cadre:?} : 0a4bf15 {avant:?}, maintenant {maintenant:?}"
        );
        true
    }

    /// Lexique, `categorie_du_cadre` et `geste_verrouille_dans` : même décision (catégorie ET
    /// question) qu'à 0a4bf15, pour chaque nom × porteurs × programme × cadre d'un ou deux textes,
    /// SAUF exactement le trou fermé : 0a4bf15 libre, maintenant Suppression, pour un verbe de
    /// suppression (libre sous un paiement seul à 0a4bf15, verrouillé sous une suppression seule)
    /// dans un cadre où 0a4bf15 lit un paiement qui masque une suppression définitive de son lexique.
    #[test]
    fn verrou_egal_a_0a4bf15() {
        let mut cadres: Vec<Vec<String>> = vec![vec![]];
        cadres.extend(TEXTES.iter().map(|t| v(&[t])));
        for a in TEXTES {
            for b in TEXTES {
                cadres.push(v(&[a, b]));
            }
        }
        let porteurs = [v(&[]), v(&["Payer"]), v(&["Envoyer"]), v(&["Menu"]), v(&["Supprimer définitivement"])];
        let (mut cas, mut verrouilles, mut ecarts) = (0usize, 0usize, 0usize);
        for cadre in &cadres {
            assert_eq!(categorie_du_cadre(cadre), super::verrou::categorie_du_cadre(cadre), "cadre {cadre:?}");
            for nom in NOMS {
                for p in &porteurs {
                    for prog in PROGRAMMES {
                        let maintenant = geste_verrouille_dans(nom, prog, p, cadre);
                        let avant = super::verrou::geste_verrouille_dans(nom, prog, p, cadre);
                        cas += 1;
                        verrouilles += usize::from(avant.is_some());
                        ecarts += usize::from(ecart_admis(nom, prog, p, cadre, &maintenant, &avant));
                    }
                }
            }
        }
        // Le test éprouve des cas verrouillés et des cas libres.
        assert!(verrouilles > 1_000 && verrouilles < cas, "{cas} cas, {verrouilles} verrouillés");
        // Le trou fermé est bien éprouvé par les boucles.
        assert!(ecarts > 100, "{ecarts} écarts");
    }

    fn noeud(profondeur: usize, role: Role, nom: &str) -> Noeud {
        Noeud {
            repere: 0,
            profondeur,
            role,
            nom: nom.into(),
            valeur: None,
            desactive: false,
            mot_de_passe: false,
            coche: false,
            selectionne: false,
            actionnable: matches!(role, Role::Bouton | Role::Lien),
            a_valeur: false,
        }
    }

    const ROLES: &[Role] = &[
        Role::Texte, Role::Entete, Role::Champ, Role::Case, Role::Option, Role::Onglet, Role::Element, Role::Groupe, Role::Document, Role::Image, Role::Bouton, Role::Lien,
        Role::Menu, Role::Noeud, Role::Decor, Role::Autre,
    ];

    /// `contexte_de` de `pilote-ui` : même cadre, mêmes porteurs, même décision qu'à 0a4bf15.
    /// Fenêtre > dialogue > n voisins anodins d'un rôle, le voisin éprouvé (rôle × texte) avant ou
    /// après eux, puis le bouton visé ; aussi dans une boîte de plus de 80 éléments.
    #[test]
    fn contexte_de_pilote_ui_egal_a_0a4bf15() {
        let nombres = [0usize, 1, 59, 60, 61, 79, 85];
        let noms = ["OK", "Continuer", "Supprimer", "Annuler", "", "Payer"];
        let (mut cas, mut verrouilles, mut ecarts) = (0usize, 0usize, 0usize);
        for role in ROLES {
            for texte in TEXTES {
                for n in nombres {
                    for anodin in [Role::Texte, Role::Element] {
                        for avant_les_autres in [true, false] {
                            for nom in noms {
                                let mut a = vec![noeud(0, Role::Fenetre, "Explorateur"), noeud(1, Role::Groupe, "Confirmation")];
                                let eprouve = noeud(2, *role, texte);
                                if avant_les_autres {
                                    a.push(eprouve.clone());
                                }
                                a.extend((0..n).map(|k| noeud(2, anodin, &format!("fichier{k}.txt"))));
                                if !avant_les_autres {
                                    a.push(eprouve);
                                }
                                a.push(noeud(2, Role::Bouton, nom));
                                let i = a.len() - 1;
                                for titre in ["", "Explorateur de fichiers"] {
                                    let maintenant = ui::contexte_de(&a, i, titre);
                                    let avant = super::ui::contexte_de(&a, i, titre);
                                    assert_eq!(maintenant, avant, "{role:?} « {texte} », {n} × {anodin:?}, avant : {avant_les_autres}, « {nom} »");
                                    let d0 = super::verrou::geste_verrouille_dans(nom, "explorer.exe", &avant.0, &avant.1);
                                    let d1 = geste_verrouille_dans(nom, "explorer.exe", &maintenant.0, &maintenant.1);
                                    cas += 1;
                                    verrouilles += usize::from(d0.is_some());
                                    // Même décision, sauf le trou fermé (`ecart_admis`).
                                    ecarts += usize::from(ecart_admis(nom, "explorer.exe", &avant.0, &avant.1, &d1, &d0));
                                }
                                // Le voisin éprouvé lui-même et le dialogue (autres indices de l'arbre).
                                for j in [0, 1, 2] {
                                    assert_eq!(ui::contexte_de(&a, j, "x"), super::ui::contexte_de(&a, j, "x"));
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(verrouilles > 1_000 && verrouilles < cas, "{cas} cas, {verrouilles} verrouillés");
        assert!(ecarts > 0, "le trou fermé est éprouvé : {ecarts} écarts");
        // Trou de 0a4bf15, gardé tel quel en v1 (proposé à l'utilisateur, contrat) : 60 textes
        // anodins avant l'avertissement l'éjectent du cadre, « OK » part sans question.
        let mut a = vec![noeud(0, Role::Fenetre, "Explorateur")];
        a.extend((0..60).map(|k| noeud(1, Role::Texte, &format!("fichier{k}.txt"))));
        a.push(noeud(1, Role::Texte, "Ces éléments seront supprimés définitivement."));
        a.push(noeud(1, Role::Bouton, "OK"));
        let (p, c) = ui::contexte_de(&a, a.len() - 1, "");
        assert_eq!(geste_verrouille_dans("OK", "explorer.exe", &p, &c), None, "comme à 0a4bf15");
    }

    fn rect(x: i32, y: i32) -> Rect {
        Rect { left: x, top: y, right: x + 40, bottom: y + 20 }
    }

    fn maillon(type_id: i32, nom: &str) -> Maillon {
        Maillon { type_id, nom: nom.into(), actionnable: matches!(type_id, 50000 | 50005), rect: rect(10, 10), ..Default::default() }
    }

    /// Chaînes sous le point : bouton désigné par son nom (texte dans bouton dans document), élément
    /// sans nom, conteneur nommé sous le point (document, groupe), groupe désigné au nom verrouillé.
    fn chaines(nom: &str) -> Vec<Vec<Maillon>> {
        let mut b = maillon(50000, nom);
        b.est_cible = true;
        let mut g = maillon(50026, "Envoyer");
        g.est_cible = true;
        vec![
            vec![maillon(50020, nom), b, maillon(50030, "Console")],
            vec![maillon(50006, "")],
            vec![maillon(50030, nom), maillon(50032, "Fenêtre")],
            vec![maillon(50026, nom)],
            vec![maillon(50006, ""), g, maillon(50030, "Console")],
        ]
    }

    /// Cadre de `pilote-souris` (`contexte_plat`, `contexte_d_un_point`) : même nom, mêmes
    /// porteurs, même cadre, même décision qu'à 0a4bf15 (rôles × distances × textes × nombre de
    /// voisins × chaînes × noms).
    #[test]
    fn cadre_pilote_souris_egal_a_0a4bf15() {
        let distances = [0, 650, 3000];
        let nombres = [0usize, 79, 80, 120];
        let noms = ["OK", "Supprimer", ""];
        let point = (1500, 900);
        // Le rôle d'un voisin ne change rien au cadre de `pilote-souris` (tous les rôles y entrent) :
        // trois rôles suffisent, le test reste court.
        let (mut cas, mut verrouilles, mut ecarts) = (0usize, 0usize, 0usize);
        for role in [Role::Texte, Role::Case, Role::Bouton] {
            for d in distances {
                for texte in TEXTES {
                    for n in nombres {
                        let mut voisins: Vec<Voisin> = (0..n).map(|i| Voisin { role: Role::Texte, nom: format!("Ligne {i}"), rect: rect(point.0 - (i as i32) * 3, point.1) }).collect();
                        voisins.push(Voisin { role, nom: texte.to_string(), rect: rect(point.0 - d, point.1) });
                        for nom in noms {
                            for chaine in chaines(nom) {
                                for par_point in [false, true] {
                                    let (maintenant, avant) = if par_point {
                                        (cherche::contexte_d_un_point(&chaine, &voisins, point, "Console - Chrome"), super::cherche::contexte_d_un_point(&chaine, &voisins, point, "Console - Chrome"))
                                    } else {
                                        (cherche::contexte_plat(&chaine, &voisins, point, "Console - Chrome"), super::cherche::contexte_plat(&chaine, &voisins, point, "Console - Chrome"))
                                    };
                                    assert_eq!(maintenant, avant, "{role:?} « {texte} » à {d} px, {n} voisins, « {nom} », {chaine:?}");
                                    let d0 = super::verrou::geste_verrouille_dans(&avant.0, "chrome.exe", &avant.1, &avant.2);
                                    let d1 = geste_verrouille_dans(&maintenant.0, "chrome.exe", &maintenant.1, &maintenant.2);
                                    // Même décision, sauf le trou fermé (`ecart_admis`).
                                    ecarts += usize::from(ecart_admis(&avant.0, "chrome.exe", &avant.1, &avant.2, &d1, &d0));
                                    // Élément sans nom ou fait de symboles : `surete::juger` décide par le cadre.
                                    assert_eq!(categorie_du_cadre(&maintenant.2), super::verrou::categorie_du_cadre(&avant.2));
                                    cas += 1;
                                    verrouilles += usize::from(d0.is_some());
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(verrouilles > 1_000 && verrouilles < cas, "{cas} cas, {verrouilles} verrouillés");
        assert!(ecarts > 0, "le trou fermé est éprouvé : {ecarts} écarts");
    }

    /// Le trou fermé par les chemins réels du geste : `pilote-ui` (`contexte_de`) et
    /// `pilote-souris` (`contexte_plat`, `contexte_d_un_point`), titre de fenêtre de paiement et
    /// dialogue de suppression définitive, majuscules, accents et formes des verbes compris.
    /// 0a4bf15 laissait chacun de ces gestes libre ; « OK » et « Confirmer » restent un paiement.
    #[test]
    fn trou_ferme_par_pilote_ui_et_pilote_souris_quelle_que_soit_la_casse() {
        let gestes = [
            "Supprimer", "SUPPRIMER", "supprimer", "Supprimez", "Delete", "DELETE", "delete", "Remove", "REMOVE", "Effacer", "EFFACER", "Effacez", "Vider", "VIDER",
            "vider", "Supprimer la carte", "Delete card",
        ];
        let dialogues = [
            ("Paiement – Paramètres", "Supprimer définitivement cette carte ?"),
            ("PAIEMENT – PARAMÈTRES", "SUPPRIMER DÉFINITIVEMENT CETTE CARTE ?"),
            ("Payment settings", "This card will be PERMANENTLY removed"),
            ("Checkout", "This action cannot be undone."),
            ("Votre commande", "Cette action est IRRÉVERSIBLE."),
            ("Paiement", "Vider la corbeille"),
        ];
        let point = (1500, 900);
        for (titre, texte) in dialogues {
            for nom in gestes.iter().copied().chain(["OK", "Confirmer"]) {
                // pilote-ui : fenêtre > dialogue > texte du dialogue, bouton visé.
                let a = vec![noeud(0, Role::Fenetre, titre), noeud(1, Role::Groupe, "Confirmation"), noeud(2, Role::Texte, texte), noeud(2, Role::Bouton, nom)];
                let (p, c) = ui::contexte_de(&a, 3, titre);
                let par_ui = (geste_verrouille_dans(nom, "chrome.exe", &p, &c), super::verrou::geste_verrouille_dans(nom, "chrome.exe", &p, &c));
                // pilote-souris : bouton désigné par son nom, le texte du dialogue tout près.
                let voisins = [Voisin { role: Role::Texte, nom: texte.to_string(), rect: rect(point.0 - 100, point.1 - 100) }];
                let mut par_souris = Vec::new();
                for chaine in chaines(nom).into_iter().take(1) {
                    for (n, p, c) in [cherche::contexte_plat(&chaine, &voisins, point, titre), cherche::contexte_d_un_point(&chaine, &voisins, point, titre)] {
                        par_souris.push((geste_verrouille_dans(&n, "chrome.exe", &p, &c), super::verrou::geste_verrouille_dans(&n, "chrome.exe", &p, &c)));
                    }
                }
                for (maintenant, avant) in std::iter::once(par_ui).chain(par_souris) {
                    let maintenant = maintenant.map(|(c, _)| c);
                    let avant = avant.map(|(c, _)| c);
                    if gestes.contains(&nom) {
                        assert_eq!(avant, None, "le trou existe à 0a4bf15 : « {nom} » sous « {titre} » / « {texte} »");
                        assert_eq!(maintenant, Some(Categorie::Suppression), "« {nom} » sous « {titre} » / « {texte} »");
                    } else {
                        assert_eq!((maintenant, avant), (Some(Categorie::Paiement), Some(Categorie::Paiement)), "« {nom} » sous « {titre} » / « {texte} »");
                    }
                }
            }
        }
    }

    /// Texte d'un élément de `src` qui commence à la ligne de `sig` : jusqu'à l'accolade qui ferme
    /// la première ouverte (fonction), ou jusqu'au premier « ;\n » (constante). Fins de ligne CRLF
    /// ramenées à LF.
    fn extrait(src: &str, sig: &str) -> Option<String> {
        let src = src.replace('\r', "");
        let i = src.find(sig)?;
        let debut = src[..i].rfind('\n').map_or(0, |k| k + 1);
        if sig.starts_with("const ") || sig.starts_with("pub const ") {
            let fin = i + src[i..].find(";\n")?;
            return Some(src[debut..=fin].to_string());
        }
        let ouverte = i + src[i..].find('{')?;
        let mut profondeur = 0usize;
        for (k, c) in src[ouverte..].char_indices() {
            match c {
                '{' => profondeur += 1,
                '}' => {
                    profondeur -= 1;
                    if profondeur == 0 {
                        return Some(src[debut..=ouverte + k].to_string());
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Relecture de 1c3cb30 : `surete::juger` (élément sans nom, fenêtre sensible, double clic,
    /// Explorateur), `verdict_au_point`, `lecture::voisins` (le vrai cadre), le bloc du verrou de
    /// `pilote-ui cliquer`, et ce que partagent copie et production (`normalize`, `tronque`,
    /// `Maillon::role`, `Role::de_type`, `distance`, bornes du voisinage) n'ont pas d'oracle de
    /// comportement : leur texte est figé tel qu'à 0a4bf15.
    /// Toute retouche fait échouer ce test ; elle doit d'abord être proposée à l'utilisateur.
    #[test]
    fn textes_figes_comme_a_0a4bf15() {
        let fige = include_str!("oracle_0a4bf15_textes.txt").replace('\r', "");
        let sources: &[(&str, &str)] = &[
            ("src/pilot/outils/souris/surete.rs", include_str!("souris/surete.rs")),
            ("src/pilot/outils/souris/mod.rs", include_str!("souris/mod.rs")),
            ("src/pilot/outils/souris/lecture.rs", include_str!("souris/lecture.rs")),
            ("src/pilot/outils/souris/cherche.rs", include_str!("souris/cherche.rs")),
            ("src/pilot/outils/mod.rs", include_str!("mod.rs")),
            ("src/pilot/outils/ui.rs", include_str!("ui.rs")),
            ("src/voicecmd.rs", include_str!("../../voicecmd.rs")),
            ("src/win/foreground.rs", include_str!("../../win/foreground.rs")),
        ];
        let mut vus = 0;
        for section in fige.split("@@@ ").skip(1) {
            let (tete, texte) = section.split_once('\n').expect("en-tête de section");
            let (chemin, quoi) = tete.split_once(" :: ").expect("chemin :: élément");
            let src = sources.iter().find(|(c, _)| *c == chemin).unwrap_or_else(|| panic!("source inconnue : {chemin}")).1.replace('\r', "");
            if quoi == "bloc du verrou de cliquer" {
                assert!(texte.contains("geste_verrouille_dans") && src.contains(texte), "bloc du verrou de pilote-ui cliquer retouché depuis 0a4bf15");
            } else {
                let avant = extrait(texte, quoi).unwrap_or_else(|| panic!("{quoi} absent du texte figé"));
                let maintenant = extrait(&src, quoi).unwrap_or_else(|| panic!("{quoi} absent de {chemin}"));
                assert_eq!(maintenant, avant, "{chemin} : {quoi} retouché depuis 0a4bf15");
            }
            vus += 1;
        }
        assert_eq!(vus, 26, "sections du texte figé");
    }

    /// La normalisation d'aujourd'hui (verrou, recherche des noms) rend, sur des textes générés
    /// (accents, majuscules accentuées, ligatures, ponctuation, chiffres, espaces), exactement ce
    /// que rend celle de 0a4bf15.
    #[test]
    fn normalize_egal_a_0a4bf15() {
        let lettres = [
            "a", "Z", "é", "É", "À", "ç", "Ç", "œ", "Œ", "æ", "ß", "İ", "ș", "Ș", "ñ", "ü", "Ÿ", "ÿ", "ž", "č", "1", "9", " ", "  ", "'", "’", "-", "_", ".", ",", "!", "«", "»", "\u{a0}", "\t", "➤", "×", "ǅ", "Ω", "я",
        ];
        let mut n = 0;
        for a in lettres {
            for b in lettres {
                for c in lettres {
                    let t = format!("{a}{b}{c}");
                    assert_eq!(crate::voicecmd::normalize(&t), super::voicecmd::normalize(&t), "{t:?}");
                    n += 1;
                }
            }
        }
        for t in ["Supprimer définitivement", "  ÉCRIRE À l’équipe ! ", "Payer 12,50 €", "Vider la corbeille", "CRÉER", "Œuvre", "Mot-de-passe"] {
            assert_eq!(crate::voicecmd::normalize(t), super::voicecmd::normalize(t), "{t:?}");
        }
        assert_eq!(n, lettres.len().pow(3));
    }
}

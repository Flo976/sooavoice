// Corpus et outils partagés par le test de propriété du crate (tests/propriete_vocabulaire.rs)
// et par son pendant contre le dictionnaire réel du poste (src/win/orthographe.rs, test ignoré
// par défaut), qui inclut ce fichier par `include!` : pas de commentaire de module ici.
//
// Troisième relecture (A0 à A3) : un mot inconnu n'est pas une preuve de faute, c'est le plus
// souvent un nom. Les prénoms et noms ci-dessous sont croisés avec des suites de mots dont le
// collage approche une forme du vocabulaire (« Soa cette » / « Sooacette », « malo gâche » /
// « malgache », « claudia code » / « Claude Code »), en tête de phrase, au milieu, en minuscules
// et en suite de morceau (la dictée met en minuscule le premier mot d'un morceau qui continue
// une phrase).

#[allow(unused_imports)]
use sooavoice_correcteur::{passe, verifier, Dictionnaire, DictionnaireListe, Origine, Vocab};

pub const CORPUS: &str = include_str!("../../testdata/phrases-ordinaires.txt");
pub const BASE: &str = include_str!("../../../../assets/vocabulaire-base.txt");
pub const PAIRES_BASE: &str = include_str!("../../../../assets/remplacements-base.tsv");
pub const PAIRES_VRAIS_MOTS: &str = include_str!("../../../../assets/remplacements-base-vrais-mots.tsv");

/// Prénoms français : le dictionnaire de Windows les connaît avec leur majuscule, pas en minuscules.
pub const PRENOMS_FRANCAIS: &[&str] = &["Claudia", "Claudie", "Claudio", "Claude", "Malo", "Paul", "Sophie", "Anne", "Léa", "Rémi", "Kévin", "Marion"];
/// Prénoms et noms malgaches : inconnus du dictionnaire sous toutes leurs formes.
pub const NOMS_MALGACHES: &[&str] = &["Soa", "Hery", "Rakoto", "Fara", "Tahina", "Manja", "Miora", "Fanja", "Rivo", "Lova", "Mamy", "Andry"];
/// Suites qui commencent par un mot dont le collage au nom approche une forme du vocabulaire.
pub const SUITES: &[&str] = &[
    "cette semaine est en congé",
    "code en Python",
    "gâche encore la fête",
    "net recul hier",
    // « soa tek » est une paire exacte de la table (→ « Sooatek ») : elle s'applique par choix
    // (limite écrite dans UTILISATION.md) ; « tech » vise « soatech » sans paire à deux mots.
    "tech arrive demain",
    "test passe bien",
    "botte les fesses",
    "à base de riz",
];

/// Entrées de l'utilisateur factices, faites de mots français ou de noms (troisième relecture, A2).
pub const FORMES_UTILISATEUR: &[&str] = &["Sonnet", "Vitest", "Malgache", "Mayotte", "Claude Code", "Supabase", "Sooacette"];
pub const PAIRES_UTILISATEUR: &[(&str, &str)] = &[("sonet", "Sonnet"), ("mayote", "Mayotte"), ("clode code", "Claude Code"), ("vi test", "Vitest")];

pub fn lignes(t: &str) -> Vec<&str> {
    t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect()
}

pub fn paires(t: &str) -> Vec<(String, String)> {
    lignes(t).iter().filter_map(|l| l.split_once('\t')).map(|(a, b)| (a.trim().to_string(), b.trim().to_string())).collect()
}

/// Les paires de base que l'appli donne au correcteur (voir src/correct.rs, `vocab_depuis`).
pub fn paires_du_correcteur() -> Vec<(String, String)> {
    let exclues = paires(PAIRES_VRAIS_MOTS);
    paires(PAIRES_BASE).into_iter().filter(|p| !exclues.iter().any(|e| e.0.eq_ignore_ascii_case(&p.0) && e.1 == p.1)).collect()
}

pub fn vocab_base() -> Vocab {
    Vocab::de_base(lignes(BASE), paires_du_correcteur())
}

/// Vocabulaire de l'utilisateur factice puis la base, dans l'ordre de l'appli (`vocab_depuis`) :
/// une forme de base que l'utilisateur ajoute devient la sienne.
pub fn vocab_utilisateur_et_base() -> Vocab {
    let mut v = Vocab::vide();
    v.ajouter(FORMES_UTILISATEUR.iter().copied(), PAIRES_UTILISATEUR.iter().copied(), Origine::Utilisateur);
    v.ajouter(lignes(BASE), paires_du_correcteur(), Origine::Base);
    v
}

/// Les formes visées : mots et expressions de base, bonnes formes des paires, entrées de
/// l'utilisateur.
pub fn formes_visees() -> Vec<String> {
    let mut f: Vec<String> = lignes(BASE).into_iter().map(String::from).collect();
    for b in paires(PAIRES_BASE).into_iter().map(|p| p.1).chain(FORMES_UTILISATEUR.iter().map(|s| s.to_string())) {
        if !f.contains(&b) {
            f.push(b);
        }
    }
    f
}

/// Tous les mots du corpus, tels qu'écrits.
pub fn mots_du_corpus(phrases: &[&str]) -> Vec<String> {
    phrases.iter().flat_map(|p| p.split(|c: char| !c.is_alphanumeric())).filter(|m| !m.is_empty()).map(String::from).collect()
}

/// Les phrases aux noms : chaque nom devant chaque suite, en tête de phrase, au milieu avec sa
/// majuscule, en minuscules au milieu (suite de morceau) et en tête (morceau qui commence par une
/// minuscule).
pub fn phrases_avec_noms() -> Vec<String> {
    let mut out = Vec::new();
    for n in PRENOMS_FRANCAIS.iter().chain(NOMS_MALGACHES) {
        let bas = n.to_lowercase();
        for s in SUITES {
            out.push(format!("{n} {s}."));
            out.push(format!("Hier, {n} {s}."));
            out.push(format!("Depuis lundi, {bas} {s}."));
            out.push(format!("{bas} {s}."));
        }
    }
    out
}

/// Dictionnaire factice fidèle à Windows sur ce point : tous les mots du corpus ordinaire et des
/// suites, les prénoms français avec leur majuscule seulement, jamais les noms malgaches.
pub fn dictionnaire_comme_windows() -> DictionnaireListe {
    let suites: Vec<&str> = SUITES.to_vec();
    let mut mots = mots_du_corpus(&lignes(CORPUS));
    mots.extend(mots_du_corpus(&suites).into_iter().map(|m| m.to_lowercase()));
    mots.extend(["Hier", "Depuis", "lundi", "à", "riz"].map(String::from));
    mots.extend(PRENOMS_FRANCAIS.iter().map(|s| s.to_string()));
    let noms: Vec<String> = PRENOMS_FRANCAIS.iter().chain(NOMS_MALGACHES).map(|n| n.to_lowercase()).collect();
    DictionnaireListe::new(mots.into_iter().filter(|m| !noms.contains(m) || PRENOMS_FRANCAIS.contains(&m.as_str())))
}

pub fn sans_accent(c: char) -> char {
    match c {
        'à' | 'â' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'î' | 'ï' => 'i',
        'ô' | 'ö' => 'o',
        'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'œ' => 'o',
        _ => c,
    }
}

pub fn norme(s: &str) -> Vec<char> {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).map(sans_accent).collect()
}

pub fn distance(a: &[char], b: &[char]) -> usize {
    let mut prec: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut cour = vec![i + 1; b.len() + 1];
        for (j, y) in b.iter().enumerate() {
            cour[j + 1] = (prec[j] + usize::from(x != y)).min(prec[j + 1] + 1).min(cour[j] + 1);
        }
        prec = cour;
    }
    prec[b.len()]
}

/// Mots de la phrase séparés par des blancs (sans apostrophe ni trait), avec leurs bornes en octets,
/// ponctuation de fin retirée.
pub fn mots_espaces(p: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut debut = None;
    for (i, c) in p.char_indices().chain(std::iter::once((p.len(), ' '))) {
        if c.is_alphanumeric() {
            debut.get_or_insert(i);
        } else if let Some(d) = debut.take() {
            let colle = |k: Option<char>| k.is_some_and(|k| matches!(k, '\'' | '’' | '-'));
            if !colle(p[..d].chars().last()) && !colle(p[i..].chars().next()) {
                out.push((d, i));
            }
        }
    }
    out
}

/// Candidats : chaque fenêtre de 1 à 3 mots voisins (séparés par un blanc) remplacée par une forme
/// de base proche (mêmes lettres ou à quelques lettres près : tout ce qu'un rapprochement pourrait
/// viser), telle qu'écrite et avec une majuscule initiale.
pub fn candidats(p: &str, formes: &[String]) -> Vec<String> {
    let ms = mots_espaces(p);
    let mut out = Vec::new();
    for k in 0..ms.len() {
        for w in 1..=3 {
            if k + w > ms.len() {
                break;
            }
            let (d, f) = (ms[k].0, ms[k + w - 1].1);
            if !p[d..f].chars().all(|c| c.is_alphanumeric() || c == ' ') {
                break;
            }
            let ns = norme(&p[d..f]);
            for forme in formes {
                let nf = norme(forme);
                if ns.len().abs_diff(nf.len()) > 3 || distance(&ns, &nf) > (nf.len() / 4).max(3) {
                    continue;
                }
                let mut cap = forme.to_string();
                if let Some(c) = forme.chars().next() {
                    cap = c.to_uppercase().chain(forme.chars().skip(1)).collect();
                }
                for cible in [forme.to_string(), cap] {
                    let c = format!("{}{}{}", &p[..d], cible, &p[f..]);
                    if c != p && !out.contains(&c) {
                        out.push(c);
                    }
                }
            }
        }
    }
    out
}


/// Les fautes de la passe et du gardien sur ces phrases : toute sortie différente de la phrase.
pub fn fautes(phrases: &[String], v: &Vocab, formes: &[String]) -> (Vec<String>, usize) {
    let mut fautes = Vec::new();
    let mut essais = 0;
    for p in phrases {
        // Seule la majuscule de tête de phrase peut être remise (« claude code. » → « Claude code. »).
        let tete = |t: &str| {
            let mut cs = p.chars();
            cs.next().is_some_and(|c| t == format!("{}{}", c.to_uppercase(), cs.as_str()))
        };
        let sortie = passe(p, v);
        if sortie != *p && !tete(&sortie) {
            fautes.push(format!("passe : {p:?} → {sortie:?}"));
        }
        for c in candidats(p, formes) {
            essais += 1;
            if let Some(t) = verifier(p, &c, v).texte() {
                if t != *p && !tete(t) {
                    fautes.push(format!("gardien : {p:?} → {t:?} accepté"));
                }
            }
        }
    }
    (fautes, essais)
}

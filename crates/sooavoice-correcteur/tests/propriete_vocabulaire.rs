//! Test de propriété du vocabulaire (contre-relecture du 21/12/2026, défauts 1 à 3) : de vrais mots
//! français ne deviennent jamais une forme du vocabulaire de base, ni par la passe sans modèle, ni
//! par une proposition du modèle acceptée par le gardien. Corpus : testdata/phrases-ordinaires.txt
//! (phrases inventées), croisé avec tout assets/vocabulaire-base.txt et toute la table de base
//! assets/remplacements-base.tsv (hors assets/remplacements-base-vrais-mots.tsv, que l'appli ne donne
//! jamais au correcteur), sans dictionnaire (mode coupé) et avec un dictionnaire factice qui connaît
//! tous les mots du corpus. Suivent les classes de la contre-relecture A2 et A3 : une hésitation qui
//! est un nom, une répétition qui porte le sens, jamais retirées.

use std::sync::Arc;

use sooavoice_correcteur::{passe, verifier, DictionnaireListe, Origine, Vocab};

const CORPUS: &str = include_str!("../testdata/phrases-ordinaires.txt");
const BASE: &str = include_str!("../../../assets/vocabulaire-base.txt");
const PAIRES_BASE: &str = include_str!("../../../assets/remplacements-base.tsv");
const PAIRES_VRAIS_MOTS: &str = include_str!("../../../assets/remplacements-base-vrais-mots.tsv");
const DICO_TABLE: &str = include_str!("../testdata/dico-table-base.txt");

fn lignes(t: &str) -> Vec<&str> {
    t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect()
}

fn paires(t: &str) -> Vec<(String, String)> {
    lignes(t).iter().filter_map(|l| l.split_once('\t')).map(|(a, b)| (a.trim().to_string(), b.trim().to_string())).collect()
}

/// Les paires de base que l'appli donne au correcteur (voir src/correct.rs, `vocab_depuis`).
fn paires_du_correcteur() -> Vec<(String, String)> {
    let exclues = paires(PAIRES_VRAIS_MOTS);
    paires(PAIRES_BASE).into_iter().filter(|p| !exclues.iter().any(|e| e.0.eq_ignore_ascii_case(&p.0) && e.1 == p.1)).collect()
}

fn vocab_base() -> Vocab {
    Vocab::de_base(lignes(BASE), paires_du_correcteur())
}

/// Les formes visées : mots et expressions de base, et bonnes formes des paires.
fn formes_de_base() -> Vec<String> {
    let mut f: Vec<String> = lignes(BASE).into_iter().map(String::from).collect();
    for (_, b) in paires(PAIRES_BASE) {
        if !f.contains(&b) {
            f.push(b);
        }
    }
    f
}

/// Tous les mots du corpus, tels qu'écrits.
fn mots_du_corpus(phrases: &[&str]) -> Vec<String> {
    phrases.iter().flat_map(|p| p.split(|c: char| !c.is_alphanumeric())).filter(|m| !m.is_empty()).map(String::from).collect()
}

fn sans_accent(c: char) -> char {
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

fn norme(s: &str) -> Vec<char> {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).map(sans_accent).collect()
}

fn distance(a: &[char], b: &[char]) -> usize {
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
fn mots_espaces(p: &str) -> Vec<(usize, usize)> {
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
fn candidats(p: &str, formes: &[String]) -> Vec<String> {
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

fn verifier_corpus(v: &Vocab) {
    let phrases = lignes(CORPUS);
    assert!(phrases.len() >= 300, "corpus trop court : {}", phrases.len());
    let formes = formes_de_base();
    let mut fautes = Vec::new();
    let mut essais = 0;
    for p in &phrases {
        let sortie = passe(p, v);
        if sortie != *p {
            fautes.push(format!("passe : {p:?} → {sortie:?}"));
        }
        for c in candidats(p, &formes) {
            essais += 1;
            if let Some(t) = verifier(p, &c, v).texte() {
                if t != *p {
                    fautes.push(format!("gardien : {p:?} → {t:?} accepté"));
                }
            }
        }
    }
    assert!(essais > 1000, "trop peu de candidats : {essais}");
    assert!(fautes.is_empty(), "{} fautes sur {} phrases et {essais} candidats :\n{}", fautes.len(), phrases.len(), fautes.join("\n"));
}

#[test]
fn vrais_mots_jamais_vers_la_base_sans_dictionnaire() {
    verifier_corpus(&vocab_base());
}

#[test]
fn vrais_mots_jamais_vers_la_base_avec_dictionnaire() {
    let d = DictionnaireListe::new(mots_du_corpus(&lignes(CORPUS)));
    verifier_corpus(&vocab_base().avec_dictionnaire(Arc::new(d)));
}

/// Contre-relecture A1, sans Windows : chaque paire de base donnée au correcteur a, à gauche, un mot
/// que le dictionnaire de Windows ne connaît pas (testdata/dico-table-base.txt, relevé sur le poste) ;
/// les paires de vrais mots sont dans assets/remplacements-base-vrais-mots.tsv.
#[test]
fn paires_de_base_hors_vrais_mots() {
    let d = DictionnaireListe::new(lignes(DICO_TABLE));
    let v = vocab_base().avec_dictionnaire(Arc::new(d.clone()));
    assert_eq!(v.paires_de_vrais_mots(), Vec::<(String, String)>::new());
    // Et la liste d'exclusion n'est faite que de vrais mots (sinon elle retirerait une paire sûre),
    // « IA » compris (sigle courant que Windows ne connaît pas).
    let mut connus = lignes(DICO_TABLE).into_iter().map(String::from).collect::<Vec<_>>();
    connus.push("ia".into());
    let x = Vocab::de_base(Vec::<String>::new(), paires(PAIRES_VRAIS_MOTS)).avec_dictionnaire(Arc::new(DictionnaireListe::new(connus)));
    assert_eq!(x.paires_de_vrais_mots().len(), paires(PAIRES_VRAIS_MOTS).len());
    // Ajoutées par l'utilisateur, elles s'appliquent.
    let mut u = Vocab::vide();
    u.ajouter(Vec::<String>::new(), [("soit voix", "Sooavoice")], Origine::Utilisateur);
    assert_eq!(passe("Il choisit soit voix demain.", &u), "Il choisit Sooavoice demain.");
}

/// Mots qui, juste avant « hum », « bah »…, n'ouvrent pas une proposition : adjectifs,
/// déterminants hors liste, nombres, verbes, noms.
const AVANT_NOM: &[&str] = &[
    "léger", "petit", "grand", "long", "bref", "drôle", "vrai", "nouveau", "dernier", "premier", "seul", "chaque", "aucun",
    "plusieurs", "quelques", "certains", "trois", "deux", "dix", "mille", "écrit", "dit", "entend", "fait", "lance", "pousse",
    "imite", "note", "efface", "mot", "bruit", "son", "terme", "simple", "étrange", "faible", "fort",
];

/// Contre-relecture A2 : une hésitation qui peut être un nom (après un adjectif, un déterminant,
/// un nombre, un verbe, un nom) n'est jamais retirée, ni par la passe ni par le gardien.
#[test]
fn hesitations_noms_jamais_retirees() {
    let v = Vocab::vide();
    let mut fautes = Vec::new();
    for h in ["hum", "hm", "hmm", "bah", "beh", "ben"] {
        for a in AVANT_NOM {
            for p in [format!("Il y a {a} {h} dans le son."), format!("Elle a {a} {h} hier.")] {
                let sortie = passe(&p, &v);
                if sortie != p {
                    fautes.push(format!("passe : {p:?} → {sortie:?}"));
                }
                let sans = p.replace(&format!(" {h} "), " ");
                if let Some(t) = verifier(&p, &sans, &v).texte() {
                    if t != p {
                        fautes.push(format!("gardien : {p:?} → {t:?}"));
                    }
                }
            }
        }
    }
    assert!(fautes.is_empty(), "{} fautes :\n{}", fautes.len(), fautes.join("\n"));
    // L'hésitation en tête de proposition part toujours.
    assert_eq!(passe("Il est, hum, parti.", &v), "Il est parti.");
    assert_eq!(passe("Bah oui, je viens.", &v), "Oui, je viens.");
}

/// Contre-relecture A3 : une répétition qui porte le sens (titre ou nom à majuscule, trois copies
/// et plus) n'est jamais retirée, pour tout mot de la liste des bégaiements.
#[test]
fn repetitions_porteuses_jamais_retirees() {
    let v = Vocab::vide();
    let mut fautes = Vec::new();
    for w in ["je", "tu", "il", "on", "le", "la", "les", "des", "du", "de", "au", "ce", "mon", "ma", "sa", "que", "qui", "et", "mais", "en", "y", "dans", "sur", "pour", "par", "avec", "ne", "se", "me", "te"] {
        let cap: String = w.chars().next().unwrap().to_uppercase().chain(w.chars().skip(1)).collect();
        for p in [
            format!("J'ai vu {cap} {cap} Land hier."),
            format!("{cap} {cap} Land a gagné."),
            format!("Il chante {w} {w} {w} toute la journée."),
            format!("Il fredonne {w} {w} {w} doucement."),
        ] {
            let sortie = passe(&p, &v);
            if sortie != p {
                fautes.push(format!("passe : {p:?} → {sortie:?}"));
            }
            for (a, b) in [(format!("{cap} {cap} "), format!("{cap} ")), (format!("{w} {w} {w} "), format!("{w} {w} "))] {
                let c = p.replacen(&a, &b, 1);
                if c != p {
                    if let Some(t) = verifier(&p, &c, &v).texte() {
                        if t != p {
                            fautes.push(format!("gardien : {p:?} → {t:?}"));
                        }
                    }
                }
            }
        }
    }
    assert!(fautes.is_empty(), "{} fautes :\n{}", fautes.len(), fautes.join("\n"));
    // Le bégaiement simple part toujours.
    assert_eq!(passe("Je vois la la maison.", &v), "Je vois la maison.");
}

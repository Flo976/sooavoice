//! Test de propriété du vocabulaire (contre-relecture du 21/12/2026, défauts 1 à 3) : de vrais mots
//! français ne deviennent jamais une forme du vocabulaire de base, ni par la passe sans modèle, ni
//! par une proposition du modèle acceptée par le gardien. Corpus : testdata/phrases-ordinaires.txt
//! (phrases inventées), croisé avec tout assets/vocabulaire-base.txt et toute la table de base
//! assets/remplacements-base.tsv (hors assets/remplacements-base-vrais-mots.tsv, que l'appli ne donne
//! jamais au correcteur), sans dictionnaire (mode coupé) et avec un dictionnaire factice qui connaît
//! tous les mots du corpus. Troisième relecture : les mêmes classes avec des prénoms et noms
//! (français, malgaches, en minuscules), un dictionnaire factice fidèle à Windows et un
//! vocabulaire de l'utilisateur fait de mots français (testsdata dans tests/commun). Suivent les classes de la contre-relecture A2 et A3 : une hésitation qui
//! est un nom, une répétition qui porte le sens, jamais retirées.

use std::sync::Arc;

mod commun;

use commun::*;
use sooavoice_correcteur::{passe, verifier, DictionnaireListe, Origine, Vocab};

const DICO_TABLE: &str = include_str!("../testdata/dico-table-base.txt");

fn verifier_corpus(v: &Vocab) {
    let phrases = lignes(CORPUS);
    assert!(phrases.len() >= 300, "corpus trop court : {}", phrases.len());
    let formes = formes_visees();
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

fn sans_fautes(phrases: &[String], v: &Vocab) {
    let (f, essais) = fautes(phrases, v, &formes_visees());
    assert!(essais > 1000, "trop peu de candidats : {essais}");
    assert!(f.is_empty(), "{} fautes sur {} phrases et {essais} candidats :\n{}", f.len(), phrases.len(), f.join("\n"));
}

/// Troisième relecture (A0) : un nom inconnu du dictionnaire (prénom en minuscules, nom malgache)
/// ne rouvre jamais le rapprochement ni le collage vers la base, avec ou sans dictionnaire.
#[test]
fn noms_jamais_vers_la_base_sans_dictionnaire() {
    sans_fautes(&phrases_avec_noms(), &vocab_base());
}

#[test]
fn noms_jamais_vers_la_base_avec_dictionnaire() {
    sans_fautes(&phrases_avec_noms(), &vocab_base().avec_dictionnaire(Arc::new(dictionnaire_comme_windows())));
}

/// Troisième relecture (A2) : des entrées de l'utilisateur faites de mots français (« Sonnet »,
/// « Malgache », « Mayotte ») ne remplacent jamais de vrais mots ni un nom, avec ou sans
/// dictionnaire, sur les phrases aux noms et sur le corpus ordinaire.
#[test]
fn noms_et_vrais_mots_jamais_vers_l_utilisateur_sans_dictionnaire() {
    let v = vocab_utilisateur_et_base();
    sans_fautes(&phrases_avec_noms(), &v);
    sans_fautes(&lignes(CORPUS).into_iter().map(String::from).collect::<Vec<_>>(), &v);
}

#[test]
fn noms_et_vrais_mots_jamais_vers_l_utilisateur_avec_dictionnaire() {
    let v = vocab_utilisateur_et_base().avec_dictionnaire(Arc::new(dictionnaire_comme_windows()));
    sans_fautes(&phrases_avec_noms(), &v);
    sans_fautes(&lignes(CORPUS).into_iter().map(String::from).collect::<Vec<_>>(), &v);
}

/// Les phrases des constats A0 à A2, telles quelles : intactes, et la proposition fautive refusée.
#[test]
fn cas_fixes_de_la_troisieme_relecture() {
    let d = Arc::new(dictionnaire_comme_windows());
    let cas = [
        ("Soa cette semaine est en congé.", "Sooacette semaine est en congé."),
        ("Depuis lundi, claudia code en Python.", "Depuis lundi, Claude Code en Python."),
        ("Hier, malo gâche encore la fête.", "Hier, malgache encore la fête."),
        ("Il a fait maths sup à base de cours du soir.", "Il a fait maths Supabase de cours du soir."),
        ("J'ai acheté un support mobile à clip.", "J'ai acheté un support MobileCLIP."),
        ("Il a fait égal à pi.", "Il a fait égal API."),
        ("Malgré son net recul, il reste en tête.", "Malgré Sonnet recul, il reste en tête."),
        ("J'ai perdu ma botte.", "J'ai perdu Mayotte."),
        ("Depuis lundi, claude code en Python.", "Depuis lundi, Claude Code en Python."),
    ];
    let mut fautes = Vec::new();
    for v in [vocab_base(), vocab_base().avec_dictionnaire(d.clone()), vocab_utilisateur_et_base(), vocab_utilisateur_et_base().avec_dictionnaire(d.clone())] {
        for (s, c) in cas {
            if passe(s, &v) != s {
                fautes.push(format!("passe : {s:?} → {:?}", passe(s, &v)));
            }
            if verifier(s, c, &v).est_accepte() {
                fautes.push(format!("gardien : {s:?} → {c:?}"));
            }
        }
    }
    assert!(fautes.is_empty(), "{}", fautes.join("\n"));
    // Ce qui reste : une paire exacte de l'utilisateur, un mot seul à casse mêlée.
    let u = vocab_utilisateur_et_base().avec_dictionnaire(d);
    assert_eq!(passe("Il a écrit un sonet.", &u), "Il a écrit un Sonnet.");
    assert_eq!(passe("Le code est sur github.", &u), "Le code est sur GitHub.");
}

//! Questions posées sur des réunions inventées, et le passage attendu ; fichiers abîmés, fil à part,
//! mesure sur 500 réunions d'une heure. Aucune donnée réelle.

use super::*;
use crate::meeting::doc::{Generator, MeetingDoc, MeetingInfo, SCHEMA_VERSION, SELF_ID, Segment, Speaker, blocks};
use crate::meeting::output::{self, JSON_FILE};
use chrono::DateTime;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Dossier(PathBuf);
impl Dossier {
    fn nouveau(nom: &str) -> Self {
        let d = std::env::temp_dir().join(format!("sooavoice-recherche-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}
impl Drop for Dossier {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Mardi 29 décembre 2026.
fn aujourdhui() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 29).unwrap()
}

/// `lignes` : « Qui: phrase », toutes les 8 secondes ; « Moi » est l'utilisateur.
fn doc(titre: &str, debut: &str, lignes: &[&str]) -> MeetingDoc {
    let start = DateTime::parse_from_rfc3339(&format!("{debut}:00+03:00")).unwrap();
    let mut speakers: Vec<Speaker> = Vec::new();
    let mut segments = Vec::new();
    for (i, l) in lignes.iter().enumerate() {
        let (qui, texte) = l.split_once(": ").unwrap();
        let id = if qui == "Moi" { SELF_ID.to_string() } else { format!("s-{qui}") };
        if !speakers.iter().any(|s| s.id == id) {
            speakers.push(Speaker { is_self: qui == "Moi", id: id.clone(), name: qui.into(), voiceprint_matched: false, score: None });
        }
        segments.push(Segment { start: i as f64 * 8.0, end: i as f64 * 8.0 + 7.0, speaker_id: id, text: texte.into() });
    }
    let duree = lignes.len() as f64 * 8.0;
    MeetingDoc {
        schema_version: SCHEMA_VERSION,
        meeting: MeetingInfo { title: titre.into(), start, end: start, duration: duree, recorded_duration: duree, language: "fr".into() },
        speakers,
        segments,
        pauses: vec![],
        generator: Generator { app: "Sooavoice".into(), version: "0".into(), asr_model: String::new(), diarization: String::new(), final_pass_seconds: 0.0 },
    }
}

fn ecrire(racine: &Path, titre: &str, debut: &str, lignes: &[&str]) -> PathBuf {
    output::write(&doc(titre, debut, lignes), racine, None).unwrap()
}

fn lire_tout(racine: &Path) -> Index {
    let mut i = Index::default();
    i.balayer(racine);
    while i.a_lire() > 0 {
        i.lire_un_lot();
    }
    i
}

fn chercher(i: &Index, q: &str) -> Reponse {
    i.chercher(1, q, &[], aujourdhui())
}

/// Passages dans l'ordre où la page les montre : « titre | phrase ».
fn passages(r: &Reponse) -> Vec<String> {
    r.reunions.iter().flat_map(|g| g.passages.iter().map(|p| format!("{} | {}", g.titre.iter().map(|m| m.0.as_str()).collect::<String>(), p.texte.texte()))).collect()
}

/// Les mêmes, avec les phrases d'avant et d'après, elles aussi montrées.
fn passages_et_contexte(r: &Reponse) -> Vec<String> {
    let voisines = r.reunions.iter().flat_map(|g| &g.passages).map(|p| [&p.avant, &p.apres].into_iter().flatten().map(|v| format!(" / {}", v.texte.texte())).collect::<String>());
    passages(r).into_iter().zip(voisines).map(|(p, v)| p + &v).collect()
}

const REUNIONS: &[(&str, &str, &[&str])] = &[
    ("Point site Novalys", "2026-12-22T10:00", &[
        "Moi: Bonjour à tous, on commence par le site.",
        "Paul Ferrand: La page d'accueil est prête, il manque les photos.",
        "Odalie: Je les envoie demain matin.",
        "Moi: Et pour le devis, on en est où ?",
        "Paul Ferrand: Le devis de l'hébergement est à 1 200 euros par an, je l'ai envoyé vendredi.",
        "Odalie: Il faut que la direction le signe avant janvier.",
        "Moi: D'accord, je relance le client lundi pour la signature.",
        "Paul Ferrand: Le formulaire de contact ne marche pas sur téléphone.",
        "Odalie: C'est la priorité, les visiteurs s'en plaignent.",
        "Moi: Je corrige ça cette semaine.",
    ]),
    ("Point site Novalys", "2026-11-17T10:00", &[
        "Moi: On regarde les maquettes du site.",
        "Odalie: Je préfère la version bleue, la rouge est trop agressive.",
        "Paul Ferrand: Le logo doit être plus grand sur la page d'accueil.",
        "Moi: On garde donc la version bleue.",
        "Odalie: Il faudra aussi traduire le site en anglais.",
        "Paul Ferrand: La traduction, ça prend deux semaines avec Kervadeck.",
        "Moi: On demande un devis pour la traduction.",
    ]),
    ("Atelier facturation", "2026-12-08T14:00", &[
        "Tsiory: Les factures partent en retard tous les mois.",
        "Moi: Combien de factures impayées en ce moment ?",
        "Tsiory: Sept, dont trois de plus de soixante jours.",
        "Solenn Briand: Je propose d'envoyer une relance automatique au bout de trente jours.",
        "Moi: Bonne idée, avec un acompte de trente pour cent à la commande.",
        "Solenn Briand: L'acompte rassure tout le monde, on le met dans les conditions générales.",
        "Tsiory: Il faut aussi vérifier la TVA sur les prestations à l'étranger.",
        "Moi: Je demande au comptable pour la TVA.",
    ]),
    ("Préparation du séminaire", "2026-12-15T09:00", &[
        "Odalie: Le séminaire est prévu les 11 et 12 mars à Antsirabe.",
        "Moi: Combien de personnes ?",
        "Odalie: Vingt-cinq, il faut réserver l'hôtel avant la fin du mois.",
        "Rose: Le budget est de 15 000 euros, transport compris.",
        "Moi: C'est serré. On peut réduire le nombre de nuits.",
        "Rose: Je demande un devis à deux hôtels.",
        "Odalie: Le traiteur propose un menu à trente euros.",
        "Moi: On valide le traiteur mardi.",
    ]),
    ("Recrutement développeur", "2026-10-06T11:00", &[
        "Solenn Briand: On a reçu douze candidatures.",
        "Moi: Lesquelles sortent du lot ?",
        "Solenn Briand: Deux profils, dont une personne qui connaît bien Rust.",
        "Paul Ferrand: Je peux faire passer l'entretien technique.",
        "Moi: Le salaire proposé est de 42 000 euros.",
        "Solenn Briand: La période d'essai est de quatre mois.",
        "Paul Ferrand: Il faut prévoir un ordinateur et un bureau.",
    ]),
    ("Panne du serveur", "2026-12-28T16:00", &[
        "Paul Ferrand: Le serveur est tombé dimanche à trois heures.",
        "Moi: Pourquoi personne n'a été prévenu ?",
        "Paul Ferrand: L'alerte partait vers une ancienne adresse.",
        "Tsiory: On a perdu deux heures de commandes.",
        "Moi: Les sauvegardes sont bonnes ?",
        "Paul Ferrand: Oui, la restauration a pris vingt minutes.",
        "Tsiory: Je préviens les clients touchés et je propose un geste commercial.",
        "Moi: On change d'hébergeur si ça recommence.",
    ]),
    ("Contrat Maisonlune", "2026-09-15T15:00", &[
        "Rose: Le contrat arrive à échéance fin décembre.",
        "Moi: Ils veulent renouveler ?",
        "Rose: Oui, mais avec une remise de dix pour cent.",
        "Moi: On accepte cinq pour cent si l'engagement est de deux ans.",
        "Rose: La clause de résiliation doit être revue par l'avocate.",
        "Moi: Je lui écris ce soir.",
        "Rose: Ils demandent aussi des délais de paiement plus longs.",
    ]),
    ("Point hebdo", "2026-12-21T09:30", &[
        "Moi: Tour de table rapide.",
        "Tsiory: J'ai fini les affiches, l'imprimeur livre jeudi.",
        "Odalie: La newsletter part mercredi à dix heures.",
        "Paul Ferrand: Je suis en congé la première semaine de janvier.",
        "Moi: Qui te remplace pour les urgences ?",
        "Paul Ferrand: Tsiory a les accès et les mots de passe.",
        "Odalie: Le stand du salon de novembre nous a coûté trop cher.",
        "Moi: On en reparle pour le budget de l'an prochain.",
    ]),
];

/// (question, début du titre, morceau attendu : dans la phrase trouvée, ou celle d'avant ou d'après).
const QUESTIONS: &[(&str, &str, &str)] = &[
    ("qu'est-ce qu'on a dit sur le devis de l'hébergement ?", "Point site", "1 200 euros par an"),
    ("DEVIS HEBERGEMENT", "Point site", "1 200 euros par an"),
    ("combien coûte l'hébergement ?", "Point site", "1 200 euros par an"),
    ("quel est le montant de l'acompte ?", "Atelier", "acompte de trente pour cent"),
    ("facture impayée", "Atelier", "factures impayées"),
    ("relancer automatiquement les factures", "Atelier", "relance automatique"),
    ("qui s'occupe de la TVA ?", "Atelier", "comptable pour la TVA"),
    ("quelle est la date du séminaire ?", "Préparation", "11 et 12 mars"),
    ("budget du séminaire", "Préparation", "15 000 euros"),
    ("15000 euros", "Préparation", "15 000 euros"),
    ("réservation hôtel", "Préparation", "réserver l'hôtel"),
    ("salaire du développeur", "Recrutement", "42 000 euros"),
    ("candidat qui connaît Rust", "Recrutement", "connaît bien Rust"),
    ("pourquoi le serveur est tombé ?", "Panne", "tombé dimanche"),
    ("restaurer les sauvegardes", "Panne", "restauration a pris"),
    ("clause de résiliation", "Contrat", "clause de résiliation"),
    ("remise demandée pour le renouvellement", "Contrat", "remise de dix pour cent"),
    ("quand part la newsletter ?", "Point hebdo", "newsletter part mercredi"),
    ("congés de Paul", "Point hebdo", "en congé"),
    ("qui a les mots de passe ?", "Point hebdo", "mots de passe"),
    ("traduction par Kervadec", "Point site", "avec Kervadeck"),
    ("ébergement", "Point site", "1 200 euros par an"),
    ("quelle couleur pour le site, bleu ou rouge ?", "Point site", "version bleue, la rouge"),
    ("ce que Paul a dit sur le logo", "Point site", "logo doit être plus grand"),
    ("ce que Rose a dit sur le budget", "Préparation", "15 000 euros"),
    ("qu'est-ce que j'ai promis au comptable ?", "Atelier", "Je demande au comptable"),
    ("le devis en novembre", "Point site", "devis pour la traduction"),
    ("de quoi a-t-on parlé hier à propos des clients ?", "Panne", "préviens les clients"),
    ("budget la semaine dernière", "Point hebdo", "budget de l'an prochain"),
    ("le formulaire ne fonctionne pas sur téléphone", "Point site", "formulaire de contact"),
    // Écrites après les réglages, sans rien retoucher ensuite.
    ("est-ce que les photos ont été envoyées ?", "Point site", "envoie demain matin"),
    ("période d'essai", "Recrutement", "essai est de quatre mois"),
    ("combien de temps dure l'engagement avec Maisonlune", "Contrat", "engagement est de deux ans"),
    ("l'imprimeur livre quand ?", "Point hebdo", "l'imprimeur livre jeudi"),
    ("alerte non reçue", "Panne", "alerte partait"),
    ("menu du traiteur", "Préparation", "menu à trente euros"),
    ("d'après Tsiory, combien d'heures de commandes perdues ?", "Panne", "perdu deux heures"),
    ("traduire en anglais", "Point site", "traduire le site en anglais"),
    ("geste comercial", "Panne", "geste commercial"),
    ("conditions générales", "Atelier", "conditions générales"),
];

/// Réunions des essais de la page : celles-ci, une au texte hostile et deux pleines du même mot. Rend leur dossier,
/// à supprimer par l'appelant.
pub(crate) fn tests_page(nom: &str, hostile: &str) -> PathBuf {
    let d = std::mem::ManuallyDrop::new(Dossier::nouveau(nom));
    for (titre, debut, lignes) in REUNIONS {
        ecrire(&d.0, titre, debut, lignes);
    }
    ecrire(&d.0, hostile, "2026-12-20T10:00", &["Moi: Bonjour.", &format!("{hostile}: {hostile}")]);
    let phrase = |i: usize| format!("Moi: Le mot commun numéro {i}, {}", "avec une phrase qui dure et un-mot-très-long-sans-espace-pour-la-mise-en-page ".repeat(i % 5));
    let lignes: Vec<String> = (0..40).map(phrase).collect();
    let l: Vec<&str> = lignes.iter().map(String::as_str).collect();
    ecrire(&d.0, "Réunion très longue sur un sujet dont le titre ne tient pas sur une ligne de la page", "2026-12-19T10:00", &l);
    ecrire(&d.0, "Suite", "2026-12-18T10:00", &l);
    d.0.clone()
}

fn corpus(nom: &str) -> (Dossier, Index) {
    let d = Dossier::nouveau(nom);
    for (titre, debut, lignes) in REUNIONS {
        ecrire(&d.0, titre, debut, lignes);
    }
    let i = lire_tout(&d.0);
    assert_eq!((i.reunions().count(), i.ignorees()), (REUNIONS.len(), 0));
    (d, i)
}

#[test]
fn bon_passage_dans_les_trois_premiers() {
    let (_d, i) = corpus("questions");
    let mut rates = Vec::new();
    let mut premiers = 0;
    for (q, titre, phrase) in QUESTIONS {
        let vus = passages_et_contexte(&chercher(&i, q));
        match vus.iter().position(|p| p.starts_with(titre) && p.contains(phrase)) {
            Some(rang) if rang < 3 => premiers += usize::from(rang == 0),
            rang => rates.push(format!("{q} : attendu « {phrase} », rang {rang:?}\n  {}", vus.iter().take(4).cloned().collect::<Vec<_>>().join("\n  "))),
        }
    }
    eprintln!("bon passage dans les 3 premiers : {} sur {} ; en premier : {premiers}", QUESTIONS.len() - rates.len(), QUESTIONS.len());
    assert!(rates.is_empty(), "{}", rates.join("\n"));
    assert!(premiers * 10 >= QUESTIONS.len() * 8, "{premiers} en premier");
}

#[test]
fn personne_periode_et_filtre_retire() {
    let (_d, i) = corpus("filtres");
    let r = chercher(&i, "ce que Paul a dit sur le devis");
    assert_eq!(r.filtres, ["Paul Ferrand"]);
    assert!(!r.reunions.is_empty() && r.reunions.iter().flat_map(|g| &g.passages).all(|p| p.qui == "Paul Ferrand"));
    let tous = i.chercher(2, "ce que Paul a dit sur le devis", &["Paul Ferrand".into()], aujourdhui());
    assert!(tous.filtres.is_empty() && tous.passages > r.passages && tous.n == 2);
    // Réponse à une question : la phrase d'après, sans le mot, compte pour la personne demandée.
    let r = chercher(&i, "ce que Paul a dit sur les sauvegardes");
    assert!(passages(&r)[0].contains("la restauration a pris"), "{r:?}");

    let r = chercher(&i, "devis en novembre");
    assert_eq!(r.filtres, ["Novembre 2026"]);
    assert_eq!(r.reunions.iter().map(|g| g.quand.as_str()).collect::<Vec<_>>(), ["Mardi 17 novembre, 10:00"]);
    // Que des filtres : les réunions, sans passage inventé.
    let r = chercher(&i, "qu'est-ce que Rose a dit ?");
    assert_eq!((r.trouvees, r.passages, r.vague), (2, 0, false));
    assert!(r.reunions[0].quand.starts_with("Mardi 15 décembre"), "la plus récente d'abord");
    assert_eq!(chercher(&i, "devis en mars").trouvees, 0);
}

#[test]
fn rien_a_montrer() {
    let (_d, i) = corpus("rien");
    assert!(chercher(&i, "est-ce que ?").vague && chercher(&i, "").vague);
    let r = chercher(&i, "girafe");
    assert_eq!((r.vague, r.trouvees, r.absents), (false, 0, vec!["girafe".to_string()]));
    // Un mot inconnu n'empêche pas de trouver les autres.
    let r = chercher(&i, "girafe acompte");
    assert!(r.trouvees == 1 && r.absents == ["girafe"]);
    // Début de mot pendant la frappe ; terminé par une espace, c'est un mot entier.
    assert!(passages(&chercher(&i, "newsl"))[0].contains("newsletter"));
    assert_eq!(chercher(&i, "newsl ").trouvees, 0);
}

/// Mot rare d'abord, mots proches d'abord, petite faute acceptée dans un mot long seulement.
#[test]
fn rarete_proximite_et_fautes() {
    let d = Dossier::nouveau("notes");
    let loin = format!("Moi: Le budget {} du marketing.", "reste à voir avec chacun des services concernés ".repeat(4));
    let mut lignes = vec!["Moi: Parlons du budget marketing de cette année.", "Moi: Rien.", "Moi: Rien."];
    lignes.extend(["Moi: Le devis de la grande salle blanche arrive lundi matin.", "Moi: Rien."].repeat(30));
    lignes.extend(["Moi: Rien.", "Moi: La girafe dort."]);
    ecrire(&d.0, "Ancienne", "2026-12-01T10:00", &lignes);
    ecrire(&d.0, "Récente", "2026-12-28T10:00", &[&loin, "Moi: Rien.", "Moi: Rien.", "Moi: La restauration est terminée."]);
    let i = lire_tout(&d.0);
    let premier = |q: &str| passages(&chercher(&i, q)).first().cloned().unwrap_or_default();
    assert!(premier("devis girafe").contains("La girafe dort"), "{}", premier("devis girafe"));
    assert!(premier("budget marketing").contains("budget marketing"), "{}", premier("budget marketing"));
    assert!(premier("restaurapion").contains("restauration"));
    assert_eq!(premier("devos"), "", "trop court pour deviner");
}

#[test]
fn titre_seul_et_mots_mis_en_valeur() {
    let (_d, i) = corpus("titre");
    let r = chercher(&i, "recrutement");
    assert_eq!((r.trouvees, r.passages), (1, 0));
    assert_eq!(r.reunions[0].titre, [("Recrutement".to_string(), true), (" développeur".to_string(), false)]);
    let r = chercher(&i, "acompte");
    let p = &r.reunions[0].passages[0];
    assert!(p.texte.morceaux.contains(&("acompte".into(), true)) && p.avant.is_some() && p.apres.is_some());
    assert_eq!(p.texte.morceaux.iter().filter(|m| m.1).count(), 1);
}

/// La place envoyée est celle de la phrase dans le compte rendu que la page affiche.
#[test]
fn place_dans_le_compte_rendu() {
    let d = Dossier::nouveau("place");
    let lignes = ["Moi: Été 😀 début.", "Moi: Suite.", "Moi: Voici la girafe.", "Paul: Oui.", "Moi: Encore une fin.", "Moi: La girafe, 😀 la girafe !"];
    let mut x = doc("Zoo", "2026-12-28T10:00", &lignes);
    x.pauses.push(crate::meeting::doc::Pause { start: 30.0, end: 31.0 });
    x.segments.push(Segment { start: 48.0, end: 49.0, speaker_id: SELF_ID.into(), text: String::new() });
    x.segments.push(Segment { start: 49.0, end: 50.0, speaker_id: "inconnu".into(), text: "Une girafe sans nom.".into() });
    let nom = output::write(&x, &d.0, None).unwrap();
    let nom = nom.file_name().unwrap().to_str().unwrap();
    let c = crate::ui::principale::donnees::compte_rendu(&d.0, nom, aujourdhui()).unwrap();
    assert_eq!(c.tours.len(), blocks(&x).len());
    let r = chercher(&lire_tout(&d.0), "girafe");
    let ps = &r.reunions[0].passages;
    assert!(ps.len() >= 2, "{ps:?}");
    for p in ps {
        let u: Vec<u16> = c.tours[p.tour as usize].texte.encode_utf16().collect();
        let t = p.texte.texte();
        let n = t.encode_utf16().count();
        assert_eq!(String::from_utf16(&u[p.debut..p.debut + n]).unwrap(), t);
    }
    // Une phrase longue est coupée autour du mot, et sa place suit.
    let long = format!("Moi: {} girafe {}", "é😀 mot ".repeat(200), "suite ".repeat(200));
    let nom = ecrire(&d.0, "Long", "2026-12-29T10:00", &["Moi: Avant.", &long]);
    let c = crate::ui::principale::donnees::compte_rendu(&d.0, nom.file_name().unwrap().to_str().unwrap(), aujourdhui()).unwrap();
    let r = chercher(&lire_tout(&d.0), "girafe");
    let p = &r.reunions.iter().find(|g| g.dossier.contains("Long")).unwrap().passages[0];
    let t = p.texte.texte();
    assert!(t.contains("girafe") && t.chars().count() <= PHRASE_MAX && p.texte.coupe == (true, true));
    let u: Vec<u16> = c.tours[p.tour as usize].texte.encode_utf16().collect();
    assert_eq!(String::from_utf16(&u[p.debut..p.debut + t.encode_utf16().count()]).unwrap(), t);
}

#[test]
fn fichiers_abimes_changes_supprimes() {
    let d = Dossier::nouveau("fichiers");
    let bon = ecrire(&d.0, "Bonne", "2026-12-28T10:00", &["Moi: La girafe est là."]);
    std::fs::write(bon.join("resume.json"), "{ pas du json").unwrap();
    std::fs::create_dir_all(d.0.join("Autre dossier")).unwrap();
    std::fs::write(d.0.join("note.txt"), "x").unwrap();
    for (nom, contenu) in [("a", ""), ("b", "{"), ("c", "[]"), ("d", "\u{0}\u{1}")] {
        std::fs::create_dir_all(d.0.join(nom)).unwrap();
        std::fs::write(d.0.join(nom).join(JSON_FILE), contenu).unwrap();
    }
    // Trop gros, bien que lisible : ignoré.
    std::fs::create_dir_all(d.0.join("gros")).unwrap();
    let gros = doc("Grosse", "2026-12-27T10:00", &["Moi: Une girafe de trop."]).to_json() + &" ".repeat(31 * 1024 * 1024);
    std::fs::write(d.0.join("gros").join(JSON_FILE), gros).unwrap();
    // Un dossier à la place du fichier.
    std::fs::create_dir_all(d.0.join("faux").join(JSON_FILE)).unwrap();

    let mut i = lire_tout(&d.0);
    let r = chercher(&i, "girafe");
    assert_eq!((r.trouvees, r.ignorees, r.a_lire, r.dossier_absent), (1, 5, 0, false));
    // Rien n'a changé : rien à relire, même les abîmés.
    assert!(!i.balayer(&d.0) && i.a_lire() == 0);
    // Un seul fichier changé : un seul relu.
    std::fs::write(d.0.join("a").join(JSON_FILE), doc("Réparée", "2026-12-27T10:00", &["Moi: Une autre girafe."]).to_json()).unwrap();
    assert!(i.balayer(&d.0));
    assert_eq!(i.a_lire(), 1);
    i.lire_un_lot();
    assert_eq!(chercher(&i, "girafe").trouvees, 2);
    // Fichier disparu entre le regard et la lecture, puis dossier supprimé.
    std::fs::write(d.0.join("b").join(JSON_FILE), "{ }").unwrap();
    assert!(i.balayer(&d.0));
    std::fs::remove_dir_all(d.0.join("b")).unwrap();
    i.lire_un_lot();
    std::fs::remove_dir_all(&bon).unwrap();
    assert!(i.balayer(&d.0));
    assert_eq!(chercher(&i, "girafe").trouvees, 1);
    // Tout le dossier disparu (clé USB retirée), puis un autre dossier.
    let ailleurs = d.0.join("absent");
    assert!(i.balayer(&ailleurs));
    let r = chercher(&i, "girafe");
    assert!(r.dossier_absent && r.trouvees == 0 && r.ignorees == 0);
}

/// Question hostile ou énorme : aucune panique, réponse bornée.
#[test]
fn questions_hostiles() {
    let (_d, i) = corpus("hostile");
    for q in ["<img src=x onerror=alert(1)>", "\"'\\ {}[]%s", "ʼʼ’’", "日本語", "😀", "e\u{301}", "0", "-1", "99999999999999999999 000", "il y a 99 mois", "/", "\u{202e}devis"] {
        let _ = chercher(&i, q);
    }
    assert_eq!(chercher(&i, &"devis ".repeat(5000)).question.chars().count(), QUESTION_MAX);
    // Un compte rendu d'une seule phrase démesurée.
    let d = Dossier::nouveau("enorme");
    ecrire(&d.0, "Énorme", "2026-12-28T10:00", &[&format!("Moi: {}", "girafe lion ".repeat(60_000))]);
    let i = lire_tout(&d.0);
    let t = Instant::now();
    let r = chercher(&i, "girafe lion");
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(r.reunions[0].passages[0].texte.texte().chars().count() <= PHRASE_MAX);
}

/// Fil à part : la dernière demande est servie, les réunions nouvelles arrivent d'elles-mêmes, et
/// l'oublier l'arrête.
#[test]
fn fil_de_recherche() {
    let d = Dossier::nouveau("fil");
    ecrire(&d.0, "Un", "2026-12-28T10:00", &["Moi: La girafe est là."]);
    let (tx, rx) = crossbeam_channel::unbounded::<Reponse>();
    let f = Fil::lancer(move |r| {
        let _ = tx.send(r.clone());
    })
    .unwrap();
    let demande = |n: u32, q: &str| Demande { racine: d.0.clone(), n, question: q.into(), sans: vec![] };
    let jusqua = |voulu: &dyn Fn(&Reponse) -> bool| loop {
        let r = rx.recv_timeout(Duration::from_secs(10)).expect("pas de réponse");
        if voulu(&r) {
            break r;
        }
    };
    assert!(f.preparer(d.0.clone()));
    for (n, q) in ["g", "gi", "gir", "girafe"].iter().enumerate() {
        assert!(f.chercher(demande(n as u32 + 1, q)));
    }
    assert_eq!(jusqua(&|r| r.n == 4 && r.a_lire == 0).trouvees, 1);
    // Compte rendu écrit pendant que les résultats sont affichés.
    ecrire(&d.0, "Deux", "2026-12-29T10:00", &["Moi: Encore une girafe."]);
    assert!(f.preparer(d.0.clone()));
    assert_eq!(jusqua(&|r| r.trouvees == 2).n, 4);
    // Dossier changé dans les réglages.
    let vide = d.0.join("vide");
    std::fs::create_dir_all(&vide).unwrap();
    assert!(f.chercher(Demande { racine: vide, ..demande(5, "girafe") }));
    assert_eq!(jusqua(&|r| r.n == 5).trouvees, 0);
    drop(f);
    let t = Instant::now();
    while !matches!(rx.try_recv(), Err(crossbeam_channel::TryRecvError::Disconnected)) {
        assert!(t.elapsed() < Duration::from_secs(5), "le fil tourne encore");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// 500 réunions d'une heure (environ 9 000 mots chacune), fabriquées. Temps affichés.
#[test]
#[ignore = "écrit environ 80 Mo dans le dossier temporaire ; à lancer pour mesurer"]
fn mesure_500_reunions() {
    let d = Dossier::nouveau("mesure");
    let mut n = 11u64;
    let mut hasard = |max: usize| {
        n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (n >> 33) as usize % max
    };
    // Vocabulaire de 30 000 mots prononçables, plus les phrases inventées ; peu de mots font l'essentiel.
    let syllabes = ["ba", "con", "di", "fa", "gou", "la", "mer", "ni", "pro", "ra", "si", "ta", "ver", "zo", "que", "lan", "tion", "ment", "ri", "cou"];
    let mots: Vec<String> = (0..30_000).map(|_| (0..2 + hasard(3)).map(|_| syllabes[hasard(syllabes.len())]).collect()).collect();
    let courants = ["le", "la", "de", "et", "on", "est", "pas", "que", "pour", "dans"];
    let toutes: Vec<&str> = REUNIONS.iter().flat_map(|r| r.2.iter().copied()).collect();
    let jour0 = NaiveDate::from_ymd_opt(2025, 1, 6).unwrap();
    let mut total = 0;
    for r in 0..500u64 {
        let lignes: Vec<String> = (0..450)
            .map(|_| {
                if hasard(12) == 0 {
                    return toutes[hasard(toutes.len())].to_string();
                }
                let qui = ["Moi", "Paul Ferrand", "Odalie", "Tsiory"][hasard(4)];
                let phrase: Vec<&str> = (0..12 + hasard(18))
                    .map(|_| if hasard(2) == 0 { courants[hasard(courants.len())] } else { let k = hasard(30_000); mots[k * k / 30_000].as_str() })
                    .collect();
                total += phrase.len();
                format!("{qui}: {}.", phrase.join(" "))
            })
            .collect();
        let l: Vec<&str> = lignes.iter().map(String::as_str).collect();
        let jour = jour0 + chrono::Days::new(r * 7 / 5);
        ecrire(&d.0, &format!("Réunion {r}"), &format!("{jour}T{:02}:00", 8 + r % 10), &l);
    }
    let t = Instant::now();
    let mut i = lire_tout(&d.0);
    eprintln!("{} réunions, {} mots par réunion ; première lecture : {} ms", i.reunions().count(), total / 500, t.elapsed().as_millis());
    let t = Instant::now();
    assert!(!i.balayer(&d.0));
    eprintln!("regard sans changement : {} ms", t.elapsed().as_millis());
    let mut temps = Vec::new();
    for _ in 0..3 {
        for (q, ..) in QUESTIONS.iter().chain(&[("d", "", ""), ("la relance des factures du serveur pour le devis, le budget, le contrat et l'hébergement", "", "")]) {
            let t = Instant::now();
            let r = i.chercher(1, q, &[], aujourdhui());
            let json = crate::ui::principale::pont::donnees("recherche_reunions", &r);
            temps.push((t.elapsed().as_secs_f64() * 1000.0, *q, json.len(), r.passages));
        }
    }
    temps.sort_by(|a, b| a.0.total_cmp(&b.0));
    let max = temps.last().unwrap();
    eprintln!("recherche, message compris : médiane {:.1} ms, la plus lente {:.1} ms ({}, {} passages, {} Ko envoyés)", temps[temps.len() / 2].0, max.0, max.1, max.3, max.2 / 1024);
    assert!(max.0 < 100.0, "{} ms", max.0);
}

/// Une date ou un nom de la question n'est pas toujours un filtre.
#[test]
fn date_et_nom_qui_ne_filtrent_pas() {
    let (d, _) = corpus("faux-filtres");
    ecrire(&d.0, "Livraison Boréale", "2026-12-10T10:00", &[
        "Odalie: Le séminaire du 12 mars approche, il faut confirmer la salle.",
        "Moi: Rien.",
        "Moi: Paul a envoyé le contrat signé hier soir.",
        "Moi: Rien.",
        "Odalie: La livraison du 15 janvier est repoussée au 20 janvier.",
        "Moi: Rien.",
        "Moi: Le bon de commande est à signer avant le 31 décembre.",
        "Moi: Rien.",
        "Moi: Le client change de devise.",
    ]);
    let i = lire_tout(&d.0);
    for (q, attendu) in [
        ("c'est quoi le séminaire du 12 mars ?", "12 mars"),
        ("la livraison du 15 janvier", "15 janvier"),
        ("qu'est-ce qui est repoussé au 20 janvier ?", "20 janvier"),
        ("que doit-on signer avant le 31 décembre ?", "31 décembre"),
        ("est-ce que Paul a envoyé le contrat ?", "Paul a envoyé le contrat"),
    ] {
        let r = chercher(&i, q);
        assert!(r.filtres.is_empty() && passages(&r).iter().take(3).any(|p| p.contains(attendu)), "{q} : {:?} {:?}", r.filtres, passages(&r));
    }
    // Une réunion ce jour-là : c'est bien elle.
    let r = chercher(&i, "le devis au point du 22 décembre");
    assert_eq!((r.filtres, r.trouvees), (vec!["Le 22 décembre 2026".to_string()], 1));
    // Personne ne dit « Odalie » : ses réunions, plutôt que « aucune réunion ».
    for q in ["Odalie", "les réunions avec Odalie"] {
        let r = chercher(&i, q);
        assert_eq!((r.filtres, r.trouvees, r.absents.len()), (vec!["Odalie".to_string()], 5, 0), "{q}");
    }
    let r = i.chercher(1, "Odalie", &["Odalie".into()], aujourdhui());
    assert_eq!((r.trouvees, r.absents), (0, vec!["odalie".to_string()]));
    assert!(passages(&chercher(&i, "devis")).iter().all(|p| !p.contains("devise")));
}

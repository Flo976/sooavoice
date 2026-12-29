//! « Mots à vérifier », après une réunion : la liste facultative des noms dont Sooavoice doute, la
//! correction du compte rendu, et ce qui en est retenu pour la suite (conception :
//! docs/superpowers/specs/2026-12-29-interface-design.md, partie 6).
//!
//! - [`trouver`] : les mots douteux d'un compte rendu (pur ; le dictionnaire est un paramètre) ;
//! - [`regle_permise`], [`Lexique::retenable`] : ce qui peut être appris sans gêner la dictée ;
//! - [`Verification`] : l'étape en cours (liste, son gardé un moment, décisions). L'App ne fait que
//!   lui passer les [`ActionMots`] et jouer le son qu'elle demande.
//!
//! Le journal ne contient que des nombres, jamais un mot.

use super::doc::MeetingDoc;
use super::output::Place;
use crate::types::{CommandSettings, PilotSettings};
use crate::vocab::{Appris, Decision, is_word_char, key};
use serde::{Deserialize, Serialize};
use sooavoice_correcteur::Dictionnaire;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;

/// Lignes au plus : au-delà, plus personne ne vérifie.
const MAX_LIGNES: usize = 12;
/// Une règle permanente part d'une forme d'au moins ce nombre de lettres.
const REGLE_MIN_LETTRES: usize = 4;
/// Contexte montré de chaque côté du mot, au plus.
const CONTEXTE_MAX: usize = 90;
/// Ce qu'on dit sans y penser : inconnu du dictionnaire, mais jamais un nom.
const INTERJECTIONS: &[&str] = &["euh", "heu", "hum", "hmm", "mmh", "bah", "ben", "beh", "ouais", "ouah", "okay", "nan", "hein", "pfff"];

// ======================================================================= contrat avec la page

/// Un mot à vérifier.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mot {
    pub id: u32,
    pub entendu: String,
    pub proposition: Option<String>,
    /// Fois où il a été entendu dans la réunion.
    pub fois: u32,
    /// Phrase autour du mot, espaces compris : `avant` + `entendu` + `apres`.
    pub avant: String,
    pub apres: String,
    /// Mot français courant : seul ce passage est corrigé, et rien n'est retenu.
    pub courant: bool,
    /// Déjà corrigé après une autre réunion.
    pub deja_corrige: bool,
    /// « Toujours remplacer… » peut être proposé.
    pub remplacable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ListeMots {
    pub titre: String,
    pub dossier: PathBuf,
    pub mots: Vec<Mot>,
    /// Le son de la réunion est encore là.
    pub ecoute: bool,
}

/// Ce que fait l'utilisateur dans la liste (`AppEvent::Mots`, traité par `App::on_mots`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ActionMots {
    Corriger { id: u32, bon: String, toujours: bool },
    Juste { id: u32 },
    Ignorer { id: u32 },
    ToutIgnorer,
    PlusTard,
    Ecouter { id: u32 },
    AjouterNom { nom: String },
    /// Case « Retenir ces noms pour les prochaines fois ».
    Retenir(bool),
}

// ======================================================================= mots d'un texte

/// Un mot du texte : sans élision (« l'Ikopa » → « Ikopa ») ni ponctuation de bord.
#[derive(Debug, Clone, PartialEq)]
struct Jeton<'a> {
    texte: &'a str,
    place: Range<usize>,
    /// Premier mot d'une phrase : sa majuscule ne dit rien.
    debut_phrase: bool,
    /// Séparé du mot précédent par des espaces seulement.
    lie: bool,
}

const ELISIONS: &[&str] = &["l", "d", "j", "m", "n", "s", "t", "c", "qu", "jusqu", "lorsqu", "puisqu", "quoiqu"];
/// Abréviations dont le point ne finit pas la phrase (« M. Roze »).
const TITRES: &[&str] = &["m", "mr", "mm", "mme", "mlle", "dr", "me", "pr", "st", "ste"];

fn est_fin_de_phrase(entre: &str, precedent: &str) -> bool {
    if entre.contains(['!', '?', '…', ':', '\n']) {
        return true;
    }
    let abreviation = entre.starts_with('.') && TITRES.contains(&precedent.to_lowercase().as_str());
    entre.contains('.') && !abreviation
}

fn jetons(texte: &str) -> Vec<Jeton<'_>> {
    let mut out: Vec<Jeton<'_>> = Vec::new();
    let mut fin_precedente = 0;
    let mut it = texte.char_indices().peekable();
    while let Some((debut, c)) = it.next() {
        if !is_word_char(c) {
            continue;
        }
        let mut fin = debut + c.len_utf8();
        while let Some(&(i, c)) = it.peek() {
            if !is_word_char(c) {
                break;
            }
            fin = i + c.len_utf8();
            it.next();
        }
        // Tirets et apostrophes de bord, puis élisions.
        let brut = &texte[debut..fin];
        let sans = brut.trim_start_matches(|c: char| !c.is_alphanumeric());
        let mut d = fin - sans.len();
        let f = d + sans.trim_end_matches(|c: char| !c.is_alphanumeric()).len();
        if d >= f {
            continue;
        }
        let mut elide = false;
        while let Some(i) = texte[d..f].find(['\'', '’']) {
            if !ELISIONS.contains(&texte[d..d + i].to_lowercase().as_str()) {
                break;
            }
            d += i + texte[d + i..].chars().next().map_or(1, char::len_utf8);
            elide = true;
        }
        if d >= f {
            continue;
        }
        let entre = &texte[fin_precedente..debut];
        let precedent = out.last();
        out.push(Jeton {
            texte: &texte[d..f],
            place: d..f,
            debut_phrase: !elide && precedent.is_none_or(|p| est_fin_de_phrase(entre, p.texte)),
            lie: precedent.is_some() && !elide && !entre.is_empty() && entre.chars().all(|c| c.is_whitespace() && c != '\n'),
        });
        // Fin du mot brut, tirets et apostrophes de bord compris : « Kervadec' Nord » n'est pas lié.
        fin_precedente = f;
    }
    out
}

/// Endroits où `entendu` (un ou plusieurs mots) apparaît en mots entiers, sans chevauchement.
/// `exact` : même casse aussi.
pub(super) fn occurrences(texte: &str, entendu: &str, exact: bool) -> Vec<Range<usize>> {
    let cherches: Vec<&str> = entendu.split_whitespace().collect();
    if cherches.is_empty() {
        return Vec::new();
    }
    let pareil = |a: &str, b: &str| a == b || (!exact && a.to_lowercase() == b.to_lowercase());
    let js = jetons(texte);
    let mut out = Vec::new();
    let mut i = 0;
    while i + cherches.len() <= js.len() {
        let w = &js[i..i + cherches.len()];
        if w.iter().zip(&cherches).enumerate().all(|(k, (j, c))| pareil(j.texte, c) && (k == 0 || j.lie)) {
            out.push(w[0].place.start..w[w.len() - 1].place.end);
            i += cherches.len();
        } else {
            i += 1;
        }
    }
    out
}

fn majuscule(s: &str) -> bool {
    s.chars().next().is_some_and(char::is_uppercase)
}

fn tout_en_capitales(s: &str) -> bool {
    s.chars().filter(|c| c.is_alphabetic()).count() > 1 && s.chars().all(|c| !c.is_lowercase())
}

/// La bonne forme, dans la casse de ce qui était écrit à cet endroit.
fn selon_casse(vu: &str, entendu: &str, bon: &str) -> String {
    if vu != entendu && tout_en_capitales(vu) && !tout_en_capitales(entendu) {
        bon.to_uppercase()
    } else if vu != entendu && majuscule(vu) && !majuscule(bon) {
        crate::vocab::upper_first(bon)
    } else {
        bon.to_string()
    }
}

/// Remplace `entendu` partout, en mots entiers, en suivant la casse. Renvoie le nombre de passages.
/// (`vocab::apply_replacements` ignore la casse : il ne convient pas à un compte rendu.)
pub(super) fn remplacer_partout(texte: &str, entendu: &str, bon: &str) -> (String, usize) {
    let places = occurrences(texte, entendu, false);
    let mut out = String::with_capacity(texte.len());
    let mut i = 0;
    for p in &places {
        out.push_str(&texte[i..p.start]);
        out.push_str(&selon_casse(&texte[p.clone()], entendu, bon));
        i = p.end;
    }
    out.push_str(&texte[i..]);
    (out, places.len())
}

/// Fins de phrase (après leur ponctuation), hors abréviations.
fn fins_de_phrase(texte: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for (i, c) in texte.char_indices() {
        let apres = i + c.len_utf8();
        if !matches!(c, '.' | '!' | '?' | '…') || !texte[apres..].chars().next().is_none_or(char::is_whitespace) {
            continue;
        }
        let mot = texte[..i].rsplit(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
        if c != '.' || !TITRES.contains(&mot.to_lowercase().as_str()) {
            out.push(apres);
        }
    }
    out
}

/// La phrase autour d'un mot, coupée sur un espace si elle est longue.
fn phrase_autour(texte: &str, place: &Range<usize>) -> (String, String) {
    let fins = fins_de_phrase(texte);
    let debut = fins.iter().rfind(|f| **f <= place.start).copied().unwrap_or(0);
    let fin = fins.iter().find(|f| **f >= place.end).copied().unwrap_or(texte.len());
    let mut avant = texte[debut..place.start].trim_start().to_string();
    let mut apres = texte[place.end..fin].trim_end().to_string();
    if let Some((i, _)) = avant.char_indices().rev().nth(CONTEXTE_MAX) {
        let i = avant[i..].find(' ').map_or(i, |k| i + k);
        avant = format!("…{}", &avant[i..]);
    }
    if let Some((i, _)) = apres.char_indices().nth(CONTEXTE_MAX) {
        let i = apres[..i].rfind(' ').unwrap_or(i);
        apres = format!("{} …", &apres[..i]);
    }
    (avant, apres)
}

// ======================================================================= ce qui peut être appris

/// Pourquoi une règle permanente ou un nom est refusé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refus {
    TropCourt,
    MotsCourants,
    NomConnu,
    Commande,
}

impl Refus {
    pub fn texte(self) -> &'static str {
        match self {
            Refus::TropCourt => "il est trop court",
            Refus::MotsCourants => "c'est aussi du français courant",
            Refus::NomConnu => "c'est un nom que Sooavoice connaît",
            Refus::Commande => "il ressemble à une commande vocale",
        }
    }
}

/// Ce que Sooavoice sait des mots : dictionnaire du français, noms connus, commandes vocales.
pub struct Lexique<'a> {
    dico: &'a dyn Dictionnaire,
    /// Termes connus et chacun de leurs mots, en minuscules.
    connus: HashSet<String>,
    commandes: &'a CommandSettings,
    pilote: &'a PilotSettings,
}

impl<'a> Lexique<'a> {
    pub fn new(dico: &'a dyn Dictionnaire, noms: impl IntoIterator<Item = impl AsRef<str>>, commandes: &'a CommandSettings, pilote: &'a PilotSettings) -> Self {
        let mut connus = HashSet::new();
        for n in noms {
            connus.insert(key(n.as_ref()));
            connus.extend(jetons(n.as_ref()).iter().map(|j| j.texte.to_lowercase()));
        }
        Self { dico, connus, commandes, pilote }
    }

    /// Le mot, tel qu'écrit, est-il français ? Un mot composé l'est si chacune de ses parties l'est.
    fn francais(&self, mot: &str) -> Option<bool> {
        match self.dico.est_francais(mot) {
            Some(false) if mot.contains(['-', '\'', '’']) => {
                mot.split(['-', '\'', '’']).filter(|m| !m.is_empty()).map(|m| self.dico.est_francais(m)).try_fold(true, |t, r| r.map(|r| t && r))
            }
            r => r,
        }
    }

    /// Inconnu du dictionnaire sous toutes ses formes. Sans réponse : non.
    fn inconnu(&self, mot: &str) -> bool {
        self.francais(mot) == Some(false) && self.francais(&mot.to_lowercase()) == Some(false)
    }

    /// Fait seulement de mots français courants (en minuscules : « Rose », mais pas « Julie »).
    /// Sans réponse du dictionnaire : oui, on ne touche alors qu'au passage montré.
    pub fn courant(&self, forme: &str) -> bool {
        jetons(forme).iter().all(|j| self.francais(&j.texte.to_lowercase()) != Some(false))
    }

    /// « Toujours remplacer » est-il sans danger pour la dictée ? Les règles passent avant la
    /// reconnaissance des commandes, et s'appliquent à toutes les phrases dictées.
    pub fn regle_permise(&self, entendu: &str) -> Result<(), Refus> {
        if crate::voicecmd::gene_une_commande(entendu, self.commandes, self.pilote) {
            return Err(Refus::Commande);
        }
        if entendu.chars().filter(|c| c.is_alphabetic()).count() < REGLE_MIN_LETTRES {
            return Err(Refus::TropCourt);
        }
        if self.connus.contains(&key(entendu)) {
            return Err(Refus::NomConnu);
        }
        if jetons(entendu).iter().all(|j| !self.inconnu(j.texte)) {
            return Err(Refus::MotsCourants);
        }
        Ok(())
    }

    /// Le nom peut-il entrer de lui-même au vocabulaire ? « Rose » y pousserait Whisper à l'écrire
    /// ainsi en dictée ; un mot de commande y serait recopié sur un simple bruit.
    pub fn retenable(&self, nom: &str) -> Result<(), Refus> {
        if crate::voicecmd::est_une_commande(nom, self.commandes, self.pilote) {
            Err(Refus::Commande)
        } else if self.courant(nom) {
            Err(Refus::MotsCourants)
        } else {
            Ok(())
        }
    }
}

// ======================================================================= ressemblance

/// Lettres et chiffres, sans accents ni espaces.
fn compact(s: &str) -> String {
    crate::voicecmd::compact_form(s)
}

/// À peu près le son d'une forme compacte : ce qui s'entend pareil en français s'écrit pareil.
fn cle_sonore(c: &str) -> String {
    let mut s = c.to_string();
    for (a, b) in [("ph", "f"), ("qu", "k"), ("ck", "k"), ("eau", "o"), ("au", "o"), ("ch", "1")] {
        s = s.replace(a, b);
    }
    let cs: Vec<char> = s.chars().collect();
    let mut out = String::new();
    for (i, &c) in cs.iter().enumerate() {
        let c = match c {
            'h' => continue,
            'c' if cs.get(i + 1).is_some_and(|n| matches!(n, 'e' | 'i' | 'y')) => 's',
            'c' => 'k',
            'y' => 'i',
            'z' => 's',
            'w' => 'v',
            c => c,
        };
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    // Fin muette : un « e », sinon une consonne (« Solenne », « Briand »).
    if out.ends_with(['e', 's', 't', 'd', 'x']) {
        out.pop();
    }
    out
}

/// Deux formes compactes se ressemblent-elles ? Le nombre de lettres d'écart, si oui. Un mot que le
/// dictionnaire connaît (« Marin », « Julie ») doit s'entendre pareil : une lettre d'écart y fait
/// un autre mot.
fn proche(a: &str, b: &str, inconnu: bool) -> Option<usize> {
    let d = crate::voicecmd::levenshtein(a, b);
    let court = a.chars().count().min(b.chars().count());
    let permis = match court {
        0..=3 => 0,
        4..=7 => 1,
        _ => 2,
    };
    let meme_son = || {
        let s = cle_sonore(a);
        court >= 4 && s.len() >= 3 && s == cle_sonore(b)
    };
    (d == 0 || (inconnu && d <= permis) || meme_son()).then_some(d)
}

/// Un nom connu dont une forme entendue peut être la déformation.
struct Reference {
    texte: String,
    mots: Vec<String>,
}

impl Reference {
    /// `mots` : les mots entendus, et s'ils sont inconnus du dictionnaire. Renvoie l'écart.
    fn proche_de(&self, mots: &[(&str, bool)]) -> Option<usize> {
        if mots.len() == self.mots.len() {
            let mut ecart = 0;
            for ((m, inconnu), r) in mots.iter().zip(&self.mots) {
                if m.to_lowercase() != r.to_lowercase() {
                    ecart += 1 + proche(&compact(m), &compact(r), *inconnu)?;
                }
            }
            return (ecart > 0).then_some(ecart);
        }
        // Nom coupé en deux, ou deux mots collés : mêmes lettres, ou même son.
        if mots.len() > 2 || self.mots.len() > 2 {
            return None;
        }
        let entendu = compact(&mots.iter().map(|(m, _)| *m).collect::<String>());
        let r = compact(&self.texte);
        (entendu.chars().count() >= 6).then(|| proche(&entendu, &r, false)).flatten()
    }
}

fn references(doc: &MeetingDoc, vocabulaire: &[String], lexique: &Lexique<'_>) -> Vec<Reference> {
    let mut out: Vec<Reference> = Vec::new();
    let mut vus = HashSet::new();
    let mut ajouter = |texte: &str| {
        let mots: Vec<String> = jetons(texte).iter().map(|j| j.texte.to_string()).collect();
        let lettres = texte.chars().filter(|c| c.is_alphabetic()).count();
        if (1..=3).contains(&mots.len()) && lettres >= 3 && !texte.chars().any(|c| c.is_ascii_digit()) && vus.insert(key(texte)) {
            out.push(Reference { texte: texte.to_string(), mots });
        }
    };
    // Un mot d'un nom composé, ou du titre, n'est un nom que s'il en a l'allure.
    let nom_isole = |m: &str| majuscule(m) && !lexique.courant(m);
    let personnes = doc.speakers.iter().map(|s| s.name.as_str());
    for t in personnes.chain(vocabulaire.iter().map(String::as_str)) {
        ajouter(t);
    }
    for t in doc.speakers.iter().map(|s| s.name.as_str()).chain([doc.meeting.title.as_str()]).chain(vocabulaire.iter().map(String::as_str)) {
        let js = jetons(t);
        if js.len() > 1 || t == doc.meeting.title {
            js.iter().filter(|j| nom_isole(j.texte)).for_each(|j| ajouter(j.texte));
        }
    }
    out
}

// ======================================================================= détection

/// Un endroit où une forme a été entendue.
struct Vu {
    segment: usize,
    place: Range<usize>,
    forme: String,
    /// Majuscule ailleurs qu'en début de phrase.
    majuscule: bool,
}

/// Une forme entendue, casse mise à part.
#[derive(Default)]
struct Groupe {
    vus: Vec<Vu>,
    proposition: Option<String>,
    deja_corrige: bool,
    inconnu: bool,
    majuscule: bool,
}

impl Groupe {
    /// L'écriture la plus fréquente (à égalité, la première).
    fn forme(&self) -> &str {
        let compte = |f: &str| self.vus.iter().filter(|v| v.forme == f).count();
        let mut meilleure = self.vus[0].forme.as_str();
        for v in &self.vus {
            if compte(&v.forme) > compte(meilleure) {
                meilleure = &v.forme;
            }
        }
        meilleure
    }
}

/// Noms que Sooavoice connaît pendant cette réunion : vocabulaire, intervenants, titre.
pub fn noms_connus<'a>(doc: &'a MeetingDoc, vocabulaire: &'a [String]) -> impl Iterator<Item = &'a str> {
    vocabulaire.iter().map(String::as_str).chain(doc.speakers.iter().map(|s| s.name.as_str())).chain([doc.meeting.title.as_str()])
}

/// Les mots à vérifier d'un compte rendu, les plus utiles d'abord, avec leur place.
/// `vocabulaire` : du plus personnel au plus général.
pub fn trouver(doc: &MeetingDoc, vocabulaire: &[String], appris: &[Appris], lexique: &Lexique<'_>) -> Vec<(Mot, Place)> {
    let refs = references(doc, vocabulaire, lexique);
    let mut inconnus: HashMap<String, bool> = HashMap::new();
    let mut inconnu = |mot: &str| *inconnus.entry(mot.to_string()).or_insert_with(|| lexique.inconnu(mot));
    let decision = |cle: &str| appris.iter().find(|a| key(&a.entendu) == cle);
    let mut groupes: Vec<Groupe> = Vec::new();
    let mut par_cle: HashMap<String, usize> = HashMap::new();
    let mut noter = |cle: String, vu: Vu, nouveau: &mut dyn FnMut() -> Groupe| {
        let i = *par_cle.entry(cle).or_insert_with(|| {
            groupes.push(nouveau());
            groupes.len() - 1
        });
        groupes[i].majuscule |= vu.majuscule;
        groupes[i].vus.push(vu);
    };

    for (segment, s) in doc.segments.iter().enumerate() {
        let js = jetons(&s.text);
        let nom_propre = |j: &Jeton<'_>| majuscule(j.texte) && !j.debut_phrase;
        let mut pris = vec![false; js.len()];
        // Noms de plusieurs mots d'abord : leurs mots ne sont plus comptés seuls.
        for n in [3, 2] {
            for i in 0..(js.len() + 1).saturating_sub(n) {
                let w = &js[i..i + n];
                if pris[i..i + n].contains(&true) || !w[1..].iter().all(|j| j.lie) || !w.iter().any(|j| nom_propre(j) || inconnu(j.texte)) {
                    continue;
                }
                let forme = w.iter().map(|j| j.texte).collect::<Vec<_>>().join(" ");
                let cle = key(&forme);
                let passe = decision(&cle);
                if lexique.connus.contains(&cle) || passe.is_some_and(|a| a.decision == Decision::Juste) {
                    pris[i..i + n].fill(true);
                    continue;
                }
                let proposition = match passe {
                    Some(a) => Some(a.bon.clone()),
                    None => {
                        let mots: Vec<(&str, bool)> = w.iter().map(|j| (j.texte, inconnu(j.texte))).collect();
                        refs.iter().filter_map(|r| r.proche_de(&mots).map(|d| (d, r))).min_by_key(|(d, _)| *d).map(|(_, r)| r.texte.clone())
                    }
                };
                let Some(proposition) = proposition else { continue };
                pris[i..i + n].fill(true);
                let vu = Vu { segment, place: w[0].place.start..w[n - 1].place.end, forme, majuscule: true };
                noter(cle, vu, &mut || Groupe { proposition: Some(proposition.clone()), deja_corrige: passe.is_some(), ..Groupe::default() });
            }
        }
        for (j, _) in js.iter().zip(&pris).filter(|(_, p)| !**p) {
            let cle = j.texte.to_lowercase();
            let lettres = j.texte.chars().filter(|c| c.is_alphabetic()).count();
            if lettres < 3 || j.texte.chars().any(|c| c.is_ascii_digit()) || lexique.connus.contains(&cle) || INTERJECTIONS.contains(&cle.as_str()) {
                continue;
            }
            let sans_dico = inconnu(j.texte);
            if !sans_dico && !nom_propre(j) {
                continue;
            }
            // Pluriel d'un nom connu.
            if cle.strip_suffix('s').is_some_and(|c| lexique.connus.contains(c)) {
                continue;
            }
            let passe = decision(&cle);
            if passe.is_some_and(|a| a.decision == Decision::Juste) || crate::voicecmd::est_une_commande(j.texte, lexique.commandes, lexique.pilote) {
                continue;
            }
            let vu = Vu { segment, place: j.place.clone(), forme: j.texte.to_string(), majuscule: nom_propre(j) };
            noter(cle, vu, &mut || Groupe {
                proposition: match passe {
                    Some(a) => Some(a.bon.clone()),
                    None => refs.iter().filter_map(|r| r.proche_de(&[(j.texte, sans_dico)]).map(|d| (d, r))).min_by_key(|(d, _)| *d).map(|(_, r)| r.texte.clone()),
                },
                deja_corrige: passe.is_some(),
                inconnu: sans_dico,
                ..Groupe::default()
            });
        }
    }

    // Plusieurs écritures proches dans la réunion : la plus fréquente est proposée pour les autres.
    let ecritures: Vec<Option<String>> = groupes
        .iter()
        .enumerate()
        .map(|(i, g)| {
            if g.proposition.is_some() || !g.inconnu {
                return None;
            }
            let forme = g.forme();
            groupes
                .iter()
                .enumerate()
                .filter(|(k, a)| a.vus.len() > g.vus.len() || (a.vus.len() == g.vus.len() && *k < i))
                .filter(|(_, a)| a.inconnu || !lexique.courant(a.forme()))
                .filter_map(|(_, a)| proche(&compact(forme), &compact(a.forme()), true).map(|d| (d, a)))
                .min_by_key(|(d, _)| *d)
                .map(|(_, a)| a.proposition.clone().unwrap_or_else(|| a.forme().to_string()))
        })
        .collect();

    let mut lignes: Vec<(u8, Groupe)> = groupes
        .into_iter()
        .zip(ecritures)
        .filter_map(|(mut g, autre)| {
            let rang = match (&g.proposition, &autre) {
                _ if g.deja_corrige => 0,
                (Some(_), _) => 1,
                (None, Some(_)) => 2,
                (None, None) if !g.inconnu || g.vus.len() < 2 => return None,
                (None, None) if g.majuscule => 3,
                (None, None) => 4,
            };
            g.proposition = g.proposition.or(autre);
            Some((rang, g))
        })
        .collect();
    // Tri stable : à égalité, dans l'ordre de la réunion.
    lignes.sort_by_key(|(rang, g)| (*rang, std::cmp::Reverse(g.vus.len())));
    lignes.truncate(MAX_LIGNES);
    lignes
        .into_iter()
        .zip(1..)
        .map(|((_, g), id)| {
            let entendu = g.forme().to_string();
            let vu = g.vus.iter().find(|v| v.forme == entendu).unwrap_or(&g.vus[0]);
            let texte = &doc.segments[vu.segment].text;
            let rang = occurrences(texte, &entendu, true).iter().position(|p| p.start == vu.place.start).unwrap_or(0);
            let (avant, apres) = phrase_autour(texte, &vu.place);
            let mot = Mot {
                id,
                fois: g.vus.len() as u32,
                avant,
                apres,
                courant: lexique.courant(&entendu),
                deja_corrige: g.deja_corrige,
                remplacable: lexique.regle_permise(&entendu).is_ok(),
                proposition: g.proposition,
                entendu,
            };
            (mot, Place { segment: vu.segment, rang })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::doc::*;
    use sooavoice_correcteur::DictionnaireListe;

    /// Dictionnaire en panne : ne sait rien.
    struct Muet;
    impl Dictionnaire for Muet {
        fn est_francais(&self, _: &str) -> Option<bool> {
            None
        }
    }

    const FRANCAIS: &str = "on voit ça avec pour le devis de la salle merci rappelle demain page est prête arrive \
        demandez à madame relire une rose roses suffit et puis encore part oui non les dossiers paris marin julie \
        réunion point nous avons parlé hier du projet monsieur valide pierre blanc maison lune bonjour ce nom revient";

    fn dico() -> DictionnaireListe {
        DictionnaireListe::new(FRANCAIS.split_whitespace())
    }

    fn doc(textes: &[&str]) -> MeetingDoc {
        let start = chrono::DateTime::parse_from_rfc3339("2026-11-02T14:00:00+01:00").unwrap();
        MeetingDoc {
            schema_version: SCHEMA_VERSION,
            meeting: MeetingInfo { title: "Point avec Novalys".into(), start, end: start, duration: 60.0, recorded_duration: 60.0, language: "fr".into() },
            speakers: vec![
                Speaker { id: SELF_ID.into(), name: "Moi".into(), is_self: true, voiceprint_matched: false, score: None },
                Speaker { id: "s1".into(), name: "Tsiory Vinanto".into(), is_self: false, voiceprint_matched: false, score: None },
            ],
            segments: textes
                .iter()
                .enumerate()
                .map(|(i, t)| Segment { start: i as f64 * 10.0, end: i as f64 * 10.0 + 8.0, speaker_id: "s1".into(), text: t.to_string() })
                .collect(),
            pauses: vec![],
            generator: Generator { app: "a".into(), version: "v".into(), asr_model: "m".into(), diarization: "d".into(), final_pass_seconds: 0.0 },
        }
    }

    fn noms(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn chercher(textes: &[&str], vocab: &[&str], appris: &[Appris], dico: &dyn Dictionnaire) -> Vec<(Mot, Place)> {
        let (c, p) = (CommandSettings::default(), PilotSettings::default());
        let (d, v) = (doc(textes), noms(vocab));
        let l = Lexique::new(dico, noms_connus(&d, &v), &c, &p);
        trouver(&d, &v, appris, &l)
    }

    fn resume(v: &[(Mot, Place)]) -> Vec<(&str, Option<&str>, u32)> {
        v.iter().map(|(m, _)| (m.entendu.as_str(), m.proposition.as_deref(), m.fois)).collect()
    }

    const REUNION: &[&str] = &[
        "On voit ça avec Kervadeck pour le devis de la salle. Merci Kervadeck.",
        "Kervadeck rappelle demain. La page de Solenne Brian est prête.",
        "Solenne Brian arrive.",
        "Demandez à madame Rose de relire la page. Une rose suffit.",
        "Tikéo et Tikéo, puis Tikéo, encore Tikéo.",
        "On part à Ambohimangue demain.",
    ];
    const VOCAB: &[&str] = &["Kervadec", "Solenn Briand", "Roze", "Ambohimanga"];

    #[test]
    fn mots_d_une_phrase() {
        let j = jetons("L'Ikopa de M. Roze ! « Rendez-vous aujourd'hui' », dit-il à l’Ikopa.");
        let v: Vec<(&str, bool)> = j.iter().map(|j| (j.texte, j.debut_phrase)).collect();
        assert_eq!(
            v,
            [("Ikopa", false), ("de", false), ("M", false), ("Roze", false), ("Rendez-vous", true), ("aujourd'hui", false), ("dit-il", false), ("à", false), ("Ikopa", false)]
        );
    }

    #[test]
    fn liste_de_la_maquette() {
        let v = chercher(REUNION, VOCAB, &[], &dico());
        assert_eq!(
            resume(&v),
            [
                ("Kervadeck", Some("Kervadec"), 3),
                ("Solenne Brian", Some("Solenn Briand"), 2),
                ("Rose", Some("Roze"), 1),
                ("Ambohimangue", Some("Ambohimanga"), 1),
                ("Tikéo", None, 4),
            ]
        );
        let m = &v[0].0;
        assert_eq!((m.avant.as_str(), m.apres.as_str()), ("On voit ça avec ", " pour le devis de la salle."));
        assert_eq!(v.iter().map(|(m, _)| m.id).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
        // « Rose » : mot courant, ni règle ni oubli de la vraie rose.
        assert_eq!(v.iter().map(|(m, _)| (m.courant, m.remplacable)).collect::<Vec<_>>(), [(false, true), (false, true), (true, false), (false, true), (false, true)]);
        assert_eq!(v[2].1, Place { segment: 3, rang: 0 });
        assert!(v.iter().all(|(m, _)| !m.deja_corrige));
    }

    #[test]
    fn rien_a_verifier() {
        // Nombres, mots courts, noms connus (vocabulaire, intervenant, titre), noms propres du dictionnaire.
        let t = ["Bonjour Tsiory, merci. On part à Paris le 14 et le 14.", "Le projet de Novalys et de Vinanto est prêt, prêt.", "Ok Zo, ok Zo. Euh, euh. Julie voit Marin. Kervadec valide."];
        let d = DictionnaireListe::new(FRANCAIS.split_whitespace().chain(["prêt"]));
        assert_eq!(resume(&chercher(&t, &["Kervadec"], &[], &d)), []);
        // Inconnu une seule fois, sans rien qui lui ressemble : pas montré.
        assert_eq!(resume(&chercher(&["On voit Tikéo demain."], &[], &[], &dico())), []);
        // Commandes vocales : jamais à apprendre.
        assert_eq!(resume(&chercher(&["Fafao. Fafao. Et puis Fafao."], &[], &[], &dico())), []);
    }

    #[test]
    fn doute_par_intervenant_titre_et_ecritures_proches() {
        let v = chercher(&["On voit Tsiori avec Novalis.", "Maisonlune, Maisonlune et Maisonlunne."], &[], &[], &dico());
        assert_eq!(
            resume(&v),
            [("Tsiori", Some("Tsiory"), 1), ("Novalis", Some("Novalys"), 1), ("Maisonlunne", Some("Maisonlune"), 1), ("Maisonlune", None, 2)]
        );
        // Nom coupé en deux par Whisper.
        let v = chercher(&["Merci à Maison Lune pour le devis."], &["Maisonlune"], &[], &dico());
        assert_eq!(resume(&v), [("Maison Lune", Some("Maisonlune"), 1)]);
        assert!(v[0].0.courant && !v[0].0.remplacable);
        // Un nom propre du dictionnaire n'est pas confondu avec un nom à une lettre près.
        assert_eq!(resume(&chercher(&["On voit Marin et Julie."], &["Martin", "Julien"], &[], &dico())), []);
    }

    #[test]
    fn decisions_passees() {
        let a = |e: &str, b: &str, decision| Appris { entendu: e.into(), bon: b.into(), reunions: 1, date: "2026-12-01".into(), decision };
        let appris = [a("tikéo", "tikéo", Decision::Juste), a("Zorvane", "Sorvane", Decision::Corrige)];
        let v = chercher(&["Tikéo et Tikéo.", "On voit Zorvane."], &[], &appris, &dico());
        assert_eq!(resume(&v), [("Zorvane", Some("Sorvane"), 1)]);
        assert!(v[0].0.deja_corrige);
    }

    #[test]
    fn douze_lignes_au_plus_et_dictionnaire_muet() {
        let t: Vec<String> = ('a'..='t').map(|c| format!("On voit Zobi{c}raku{c}x et Zobi{c}raku{c}x.")).collect();
        let t: Vec<&str> = t.iter().map(String::as_str).collect();
        assert_eq!(chercher(&t, &[], &[], &dico()).len(), MAX_LIGNES);
        // Sans réponse du dictionnaire, aucun mot n'est dit inconnu, et rien n'est permis.
        let v = chercher(REUNION, VOCAB, &[], &Muet);
        assert!(v.iter().all(|(m, _)| m.proposition.is_some() && m.courant && !m.remplacable), "{v:?}");
    }

    #[test]
    fn regle_permise_ou_refusee() {
        let c = CommandSettings { fafao_variants: vec!["fafa haut".into()], ..Default::default() };
        let p = PilotSettings::default();
        let d = dico();
        let l = Lexique::new(&d, ["Kervadec", "Solenn Briand", "Tsiory"], &c, &p);
        for t in ["Kervadeck", "Solenne Brian", "Ambohimangue"] {
            assert_eq!(l.regle_permise(t), Ok(()), "{t}");
        }
        for (t, r) in [
            ("rose", Refus::MotsCourants),
            ("Rose", Refus::MotsCourants),
            ("Pierre Blanc", Refus::MotsCourants),
            ("Zoé", Refus::TropCourt),
            ("tsiory", Refus::NomConnu),
            ("Briand", Refus::NomConnu),
            ("Fafao", Refus::Commande),
            ("daholo", Refus::Commande),
            ("Eny", Refus::Commande),
            ("Tsia", Refus::Commande),
            ("Ajanony", Refus::Commande),
            ("fafa haut", Refus::Commande),
        ] {
            assert_eq!(l.regle_permise(t), Err(r), "{t}");
        }
        let muet = Lexique::new(&Muet, ["Kervadec"], &c, &p);
        assert_eq!(muet.regle_permise("Kervadeck"), Err(Refus::MotsCourants), "sans réponse : refus");
        // Vocabulaire : ni mot courant, ni commande (« Eny » recopié par Whisper approuverait).
        assert_eq!(l.retenable("Roze"), Ok(()));
        assert_eq!(l.retenable("Rose"), Err(Refus::MotsCourants));
        assert_eq!(l.retenable("Eny"), Err(Refus::Commande));
    }
}

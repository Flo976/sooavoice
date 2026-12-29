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

use super::doc::{MeetingDoc, SELF_ID, Timeline};
use super::output::{self, Place, Portee};
use super::recorder::{self, Recorded};
use crate::types::{CommandSettings, PilotSettings, Replacement, SAMPLE_RATE, ToastKind};
use crate::vocab::{Appris, Decision, VocabStore, is_word_char, key, sanitize_word};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sooavoice_correcteur::Dictionnaire;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Liste en attente, dans le dossier de la réunion ; supprimée une fois la liste traitée.
pub const FICHIER: &str = "mots-a-verifier.json";
/// Le son est gardé au plus ce temps après la validation des noms.
pub const GARDE_SON: Duration = Duration::from_secs(30 * 60);
/// Période de [`Verification::tic`] : le son est effacé au dernier tic AVANT la limite.
const TIC: Duration = Duration::from_secs(60);
/// Extrait écouté : ce nombre de secondes de chaque côté du mot.
const EXTRAIT_S: f64 = 4.0;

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

/// Ce que fait l'utilisateur dans la liste (demandé par la page, traité par `App::agir_mots`).
#[derive(Debug, Clone, PartialEq)]
pub enum ActionMots {
    Corriger { id: u32, bon: String, toujours: bool },
    Juste { id: u32 },
    Ignorer { id: u32 },
    ToutIgnorer,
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

/// Remplace `entendu` partout, en mots entiers, en suivant la casse. Renvoie aussi chaque passage : sa
/// place dans `texte`, et la longueur de ce qui y est écrit.
/// (`vocab::apply_replacements` ignore la casse : il ne convient pas à un compte rendu.)
pub(super) fn remplacer_partout(texte: &str, entendu: &str, bon: &str) -> (String, Vec<(Range<usize>, usize)>) {
    let places = occurrences(texte, entendu, false);
    let mut faits = Vec::with_capacity(places.len());
    let mut out = String::with_capacity(texte.len());
    let mut i = 0;
    for p in places {
        let ecrit = selon_casse(&texte[p.clone()], entendu, bon);
        out.push_str(&texte[i..p.start]);
        out.push_str(&ecrit);
        i = p.end;
        faits.push((p, ecrit.len()));
    }
    out.push_str(&texte[i..]);
    (out, faits)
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
    pub fn regle_permise(&self, entendu: &str) -> std::result::Result<(), Refus> {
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
    pub fn retenable(&self, nom: &str) -> std::result::Result<(), Refus> {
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

/// Tout ce que le vocabulaire écrit bien, du plus personnel au plus général : mots, liste livrée,
/// bonnes formes des remplacements.
pub fn noms_du_vocabulaire(v: &VocabStore) -> Vec<String> {
    let mut noms = v.snapshot(false, 0, false).words.clone();
    noms.extend(v.replacements().iter().map(|r| r.to.clone()));
    noms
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

// ======================================================================= étape

/// Contenu de [`FICHIER`].
#[derive(Serialize, Deserialize)]
struct Attente {
    version: u32,
    retenir: bool,
    liste: ListeMots,
    places: BTreeMap<u32, Place>,
}

const VERSION_ATTENTE: u32 = 1;

/// Une réunion où il reste des mots à vérifier.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reste {
    pub titre: String,
    pub dossier: PathBuf,
    pub mots: usize,
}

/// Résultat de la recherche, faite hors du fil principal.
pub struct Trouves {
    pub titre: String,
    pub dossier: PathBuf,
    pub mots: Vec<(Mot, Place)>,
    /// Numéro rendu par [`Verification::garder_son`].
    pub tour: u64,
}

/// Le son d'une réunion, gardé le temps de la vérification.
struct Son {
    enregistrement: Recorded,
    jusqua: Instant,
    tour: u64,
}

struct Etape {
    liste: ListeMots,
    places: BTreeMap<u32, Place>,
    retenir: bool,
    /// Le son de cette réunion est celui de ce tour (0 : liste reprise plus tard, sans son).
    tour: u64,
    /// Règle qui en remplacerait une autre : déjà signalée, une seconde validation l'accepte.
    a_confirmer: Option<(u32, String)>,
}

/// Ce qu'est devenu un mot de la liste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Corrige,
    Juste,
    Ignore,
}

/// Mot qui vient de quitter la liste.
#[derive(Debug, Clone, PartialEq)]
pub struct Traite {
    pub id: u32,
    pub sort: Sort,
    /// Ce qui est écrit maintenant dans le compte rendu.
    pub bon: String,
    /// Entré au vocabulaire.
    pub retenu: bool,
}

/// Ce que l'App doit faire après une action.
#[derive(Debug, Default, PartialEq)]
pub struct Suite {
    /// Mot traité ; None après un refus, ou une action qui ne vise pas un mot.
    pub traite: Option<Traite>,
    pub message: Option<(String, ToastKind)>,
    /// Vocabulaire ou remplacements modifiés : à transmettre au moteur.
    pub vocabulaire: bool,
    /// Extrait à jouer : fichier, début et fin en secondes.
    pub ecouter: Option<(PathBuf, f64, f64)>,
}

impl Suite {
    fn dire(texte: impl Into<String>, genre: ToastKind) -> Self {
        Self { message: Some((texte.into(), genre)), ..Self::default() }
    }
}

/// Ce dont une action a besoin.
pub struct Outils<'a> {
    pub vocab: &'a mut VocabStore,
    pub dico: &'a dyn Dictionnaire,
    pub commandes: &'a CommandSettings,
    pub pilote: &'a PilotSettings,
    pub date: String,
}

/// L'étape « Mots à vérifier » : au plus une liste ouverte et un son gardé. Elle ne bloque rien :
/// une nouvelle réunion peut commencer à tout moment (le son gardé est alors effacé).
#[derive(Default)]
pub struct Verification {
    etape: Option<Etape>,
    son: Option<Son>,
    tour: u64,
    /// Son que Windows a refusé d'effacer : nouvel essai à chaque tic.
    a_effacer: Vec<PathBuf>,
}

impl Verification {
    pub fn liste(&self) -> Option<&ListeMots> {
        self.etape.as_ref().map(|e| &e.liste)
    }

    /// Case « Retenir ces noms » de la liste ouverte.
    pub fn retenir(&self) -> bool {
        self.etape.as_ref().is_none_or(|e| e.retenir)
    }

    /// Garde le son d'une réunion qui vient d'être nommée, le temps de la vérification. Le numéro
    /// rendu relie ce son à la liste que la recherche donnera.
    pub fn garder_son(&mut self, enregistrement: Recorded, maintenant: Instant) -> u64 {
        self.effacer_son();
        self.tour += 1;
        self.son = Some(Son { enregistrement, jusqua: maintenant + GARDE_SON, tour: self.tour });
        self.tour
    }

    pub fn effacer_son(&mut self) {
        if let Some(e) = &mut self.etape {
            e.liste.ecoute = false;
        }
        if let Some(s) = self.son.take() {
            self.a_effacer.push(s.enregistrement.dir);
        }
        self.a_effacer.retain(|d| {
            recorder::delete_recording(d);
            d.exists()
        });
    }

    /// Ouvre la liste trouvée. Faux s'il n'y a rien à vérifier : l'étape est sautée. La liste est
    /// écrite tout de suite : un arrêt brutal ne la perd pas.
    pub fn ouvrir(&mut self, t: Trouves) -> bool {
        let son_present = self.son.as_ref().is_some_and(|s| s.tour == t.tour);
        if t.mots.is_empty() {
            if son_present {
                self.effacer_son();
            }
            return false;
        }
        let places = t.mots.iter().map(|(m, p)| (m.id, *p)).collect();
        let mots = t.mots.into_iter().map(|(m, _)| m).collect();
        let liste = ListeMots { titre: t.titre, dossier: t.dossier, mots, ecoute: son_present };
        let etape = Etape { liste, places, retenir: true, tour: t.tour, a_confirmer: None };
        if let Err(e) = etape.enregistrer() {
            tracing::warn!("mots à vérifier non enregistrés : {}", e.root_cause());
        }
        self.etape = Some(etape);
        true
    }

    /// Rouvre une liste remise à plus tard, sans écoute. Celle qui était ouverte est remise à plus tard.
    pub fn reprendre(&mut self, dossier: &Path) -> Result<()> {
        let a = lire_attente(dossier)?;
        self.fermer();
        self.etape = Some(Etape { liste: a.liste, places: a.places, retenir: a.retenir, tour: 0, a_confirmer: None });
        Ok(())
    }

    /// Plus aucun son de réunion sur le disque.
    pub fn son_efface(&self) -> bool {
        self.son.is_none() && self.a_effacer.is_empty()
    }

    /// Une réunion commence : le son de la précédente est effacé, sa liste reste.
    pub fn nouvelle_reunion(&mut self) {
        self.effacer_son();
    }

    /// Arrêt de l'application : le reste attend dans le dossier de la réunion.
    pub fn quitter(&mut self) {
        self.etape = None;
        self.effacer_son();
    }

    /// À appeler toutes les minutes : efface le son avant qu'il ait 30 minutes. La liste reste.
    pub fn tic(&mut self, maintenant: Instant) {
        if !self.a_effacer.is_empty() || self.son.as_ref().is_some_and(|s| maintenant + TIC >= s.jusqua) {
            self.effacer_son();
        }
    }

    /// Remet la liste ouverte à plus tard ; sans effet s'il n'y en a pas.
    pub fn plus_tard(&mut self) {
        if let Some(e) = &self.etape {
            tracing::info!(restants = e.liste.mots.len(), "mots à vérifier remis à plus tard");
        }
        self.fermer();
    }

    /// Ferme la liste (déjà enregistrée) et efface son son ; pas celui d'une réunion plus récente.
    fn fermer(&mut self) {
        if let Some(e) = self.etape.take()
            && self.son.as_ref().is_some_and(|s| s.tour == e.tour)
        {
            self.effacer_son();
        }
    }

    pub fn agir(&mut self, a: ActionMots, o: &mut Outils<'_>) -> Suite {
        if let ActionMots::AjouterNom { nom } = &a {
            return ajouter_nom(nom, o);
        }
        let Some(etape) = &mut self.etape else { return Suite::default() };
        let (id, mut suite) = match a {
            ActionMots::Corriger { id, bon, toujours } => {
                let suite = etape.corriger(id, &bon, toujours, o);
                if suite.traite.is_none() {
                    return suite;
                }
                (id, suite)
            }
            ActionMots::Juste { id } => (id, etape.juste(id, o)),
            ActionMots::Ignorer { id } => (id, etape.traiter(id, Sort::Ignore, None, Suite::default())),
            ActionMots::Ecouter { id } => return self.ecouter(id),
            ActionMots::Retenir(oui) => {
                etape.retenir = oui;
                return etape.enregistrer_ou_dire(Suite::default());
            }
            ActionMots::ToutIgnorer => {
                etape.liste.mots.clear();
                (0, Suite::default())
            }
            ActionMots::AjouterNom { .. } => return Suite::default(),
        };
        etape.liste.mots.retain(|m| m.id != id);
        etape.places.remove(&id);
        suite = etape.enregistrer_ou_dire(suite);
        if etape.liste.mots.is_empty() {
            tracing::info!("mots à vérifier : liste terminée");
            self.fermer();
        }
        suite
    }

    fn ecouter(&self, id: u32) -> Suite {
        let (Some(e), Some(son)) = (&self.etape, &self.son) else {
            return Suite::dire("Le son de la réunion est effacé.", ToastKind::Info);
        };
        let Some(mot) = e.liste.mots.iter().find(|m| m.id == id) else { return Suite::default() };
        if son.tour != e.tour {
            return Suite::dire("Le son de la réunion est effacé.", ToastKind::Info);
        }
        let passage = output::lire(&e.liste.dossier).ok().zip(e.places.get(&id)).and_then(|(doc, p)| extrait(&doc, *p, &mot.entendu, &son.enregistrement));
        match passage {
            Some(p) => Suite { ecouter: Some(p), ..Suite::default() },
            None => Suite::dire("Ce passage n'est plus dans le compte rendu.", ToastKind::Warning),
        }
    }
}

impl Etape {
    /// Écrit ce qui reste à vérifier, ou retire le fichier s'il ne reste rien.
    fn enregistrer(&self) -> Result<()> {
        let chemin = self.liste.dossier.join(FICHIER);
        if self.liste.mots.is_empty() {
            return match std::fs::remove_file(&chemin) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).context("suppression de la liste"),
                _ => Ok(()),
            };
        }
        let a = Attente {
            version: VERSION_ATTENTE,
            retenir: self.retenir,
            liste: ListeMots { ecoute: false, ..self.liste.clone() },
            places: self.places.clone(),
        };
        output::atomic_write(&chemin, serde_json::to_string_pretty(&a)?.as_bytes())
    }

    fn enregistrer_ou_dire(&self, mut suite: Suite) -> Suite {
        if let Err(e) = self.enregistrer() {
            tracing::warn!("mots à vérifier non enregistrés : {}", e.root_cause());
            suite.message.get_or_insert(("La liste des mots à vérifier n'a pas pu être enregistrée.".into(), ToastKind::Warning));
        }
        suite
    }

    /// Note qu'un mot est traité. `bon` : la forme corrigée, sinon celle entendue.
    fn traiter(&self, id: u32, sort: Sort, bon: Option<&str>, suite: Suite) -> Suite {
        let Some(mot) = self.liste.mots.iter().find(|m| m.id == id) else { return suite };
        let traite = Traite { id, sort, bon: bon.unwrap_or(&mot.entendu).to_string(), retenu: suite.vocabulaire };
        Suite { traite: Some(traite), ..suite }
    }

    /// Corrige le compte rendu, puis retient ce qui peut l'être. Sans mot traité : rien n'est fait,
    /// il reste dans la liste.
    fn corriger(&mut self, id: u32, bon: &str, toujours: bool, o: &mut Outils<'_>) -> Suite {
        let Some(mot) = self.liste.mots.iter().find(|m| m.id == id).cloned() else { return Suite::default() };
        let bon = match sanitize_word(bon) {
            Ok(b) => b,
            Err(_) => return Suite::dire("Écrivez le bon nom, en quelques mots.", ToastKind::Warning),
        };
        if bon == mot.entendu {
            return self.juste(id, o);
        }
        let entendu = mot.entendu.as_str();
        let doc = match output::lire(&self.liste.dossier) {
            Ok(d) => d,
            Err(e) => return echec(&e),
        };
        // Permissions lues avant d'apprendre quoi que ce soit : `bon` va devenir un nom connu.
        let (regle, retenable) = {
            let vocabulaire = noms_du_vocabulaire(o.vocab);
            let lexique = Lexique::new(o.dico, noms_connus(&doc, &vocabulaire), o.commandes, o.pilote);
            let regle = toujours.then(|| lexique.regle_permise(entendu).and_then(|()| match lexique.retenable(&bon) {
                Err(Refus::Commande) => Err(Refus::Commande),
                _ => Ok(()),
            }));
            let retenable = if mot.courant { Err(Refus::MotsCourants) } else { lexique.retenable(&bon) };
            (regle, retenable)
        };
        let pose_regle = matches!(regle, Some(Ok(())));
        if pose_regle
            && let Some(r) = o.vocab.replacements().iter().find(|r| key(&r.from) == key(entendu) && r.to != bon)
            && self.a_confirmer != Some((id, bon.clone()))
        {
            let texte = format!("« {entendu} » est déjà remplacé par « {} ». Validez encore pour changer.", r.to);
            self.a_confirmer = Some((id, bon));
            return Suite::dire(texte, ToastKind::Warning);
        }
        let portee = match (mot.courant, self.places.get(&id)) {
            (true, Some(p)) => Portee::Passage(*p),
            (true, None) => return Suite::dire("Ce passage n'est plus dans le compte rendu.", ToastKind::Warning),
            (false, _) => Portee::Partout,
        };
        let c = match output::corriger(&self.liste.dossier, entendu, &bon, portee) {
            Ok(c) => c,
            Err(e) => return echec(&e),
        };
        tracing::info!(passages = c.passages.len(), "compte rendu corrigé");
        if c.passages.is_empty() {
            return self.traiter(id, Sort::Ignore, None, Suite::dire("Ce mot n'est plus dans le compte rendu.", ToastKind::Info));
        }
        self.places.remove(&id);
        self.suivre_les_places(&doc, &c);
        self.relire_phrases(&c.doc);

        let mut suite = Suite::default();
        if c.md_inchange {
            suite = Suite::dire("Compte rendu retouché à la main : le passage n'y a pas été retrouvé, corrigez-le vous-même.", ToastKind::Warning);
        }
        let retenu = self.retenir && retenable.is_ok();
        let appris = (|| -> Result<()> {
            if retenu {
                o.vocab.retenir_nom(&bon)?;
                suite.vocabulaire = true;
            }
            if pose_regle {
                o.vocab.add_replacement(Replacement { from: entendu.to_string(), to: bon.clone() })?;
                suite.vocabulaire = true;
            }
            if retenu || pose_regle {
                o.vocab.noter_decision(entendu, &bon, Decision::Corrige, &o.date)?;
            }
            Ok(())
        })();
        if let Err(e) = appris {
            tracing::warn!("nom non retenu : {}", e.root_cause());
            suite.message.get_or_insert(("Compte rendu corrigé, mais le nom n'a pas pu être retenu.".into(), ToastKind::Warning));
        } else if let Some(Err(r)) = regle {
            suite.message.get_or_insert((format!("Compte rendu corrigé. « {entendu} » ne sera pas toujours remplacé : {}.", r.texte()), ToastKind::Info));
        } else if let (true, false, Err(r)) = (self.retenir, mot.courant, retenable) {
            suite.message.get_or_insert((format!("Compte rendu corrigé. « {bon} » n'est pas retenu : {}.", r.texte()), ToastKind::Info));
        }
        let mut suite = self.traiter(id, Sort::Corrige, Some(&bon), suite);
        if let Some(t) = &mut suite.traite {
            // Une règle seule n'est pas un nom retenu.
            t.retenu &= retenu;
        }
        suite
    }

    /// « C'est juste » : plus demandé, et retenu si la case est cochée (jamais un mot courant).
    fn juste(&mut self, id: u32, o: &mut Outils<'_>) -> Suite {
        let Some(mot) = self.liste.mots.iter().find(|m| m.id == id) else { return Suite::default() };
        let retenable = !mot.courant && Lexique::new(o.dico, [""; 0], o.commandes, o.pilote).retenable(&mot.entendu).is_ok();
        let mut suite = Suite::default();
        let r = (|| -> Result<()> {
            if self.retenir && retenable {
                o.vocab.retenir_nom(&mot.entendu)?;
                suite.vocabulaire = true;
            }
            o.vocab.noter_decision(&mot.entendu, &mot.entendu, Decision::Juste, &o.date)
        })();
        if let Err(e) = r {
            tracing::warn!("nom non retenu : {}", e.root_cause());
            suite.message = Some(("Le nom n'a pas pu être retenu.".into(), ToastKind::Warning));
        }
        self.traiter(id, Sort::Juste, None, suite)
    }

    /// Une correction a pu ajouter, retirer ou déplacer des écritures d'un autre mot : le rang de
    /// chaque mot restant est recalculé dans le nouveau texte. Un mot dont le passage a lui-même été
    /// réécrit n'a plus de place.
    fn suivre_les_places(&mut self, ancien: &MeetingDoc, c: &output::Correction) {
        for m in &self.liste.mots {
            let Some(p) = self.places.get_mut(&m.id) else { continue };
            if !c.passages.iter().any(|x| x.segment == p.segment) {
                continue;
            }
            let texte = |d: &MeetingDoc| d.segments.get(p.segment).map(|s| occurrences(&s.text, &m.entendu, true)).unwrap_or_default();
            let rang = texte(ancien).get(p.rang).and_then(|vu| {
                let mut debut = vu.start;
                for x in c.passages.iter().filter(|x| x.segment == p.segment && x.place.start < vu.end) {
                    if x.place.end > vu.start {
                        return None;
                    }
                    debut = debut + x.longueur - x.place.len();
                }
                texte(&c.doc).iter().position(|n| n.start == debut)
            });
            match rang {
                Some(r) => p.rang = r,
                None => {
                    self.places.remove(&m.id);
                }
            }
        }
    }

    /// Après une correction, les phrases montrées pour les autres mots suivent le compte rendu.
    fn relire_phrases(&mut self, doc: &MeetingDoc) {
        for m in &mut self.liste.mots {
            let Some((s, p)) = self.places.get(&m.id).and_then(|p| Some((doc.segments.get(p.segment)?, p))) else { continue };
            if let Some(place) = occurrences(&s.text, &m.entendu, true).get(p.rang) {
                (m.avant, m.apres) = phrase_autour(&s.text, place);
            }
        }
    }
}

fn echec(e: &anyhow::Error) -> Suite {
    tracing::warn!("correction du compte rendu : {}", e.root_cause());
    Suite::dire("Compte rendu non corrigé : le fichier est introuvable, illisible ou ouvert dans un autre programme.", ToastKind::Error)
}

/// « Un autre nom à retenir ». Un mot courant est refusé ici ; il reste possible dans Vocabulaire.
fn ajouter_nom(nom: &str, o: &mut Outils<'_>) -> Suite {
    let Ok(nom) = sanitize_word(nom) else {
        return Suite::dire("Écrivez un nom, en quelques mots.", ToastKind::Warning);
    };
    if let Err(r) = Lexique::new(o.dico, [""; 0], o.commandes, o.pilote).retenable(&nom) {
        let texte = format!("« {nom} » n'est pas retenu : {}. Vous pouvez l'ajouter vous-même dans Vocabulaire.", r.texte());
        return Suite::dire(texte, ToastKind::Warning);
    }
    match o.vocab.retenir_nom(&nom) {
        Ok(_) => Suite { vocabulaire: true, ..Suite::default() },
        Err(e) => {
            tracing::warn!("nom non retenu : {}", e.root_cause());
            Suite::dire("Le nom n'a pas pu être retenu.", ToastKind::Error)
        }
    }
}

/// Relit une liste remise à plus tard. Le dossier est celui où elle est : il a pu être déplacé.
fn lire_attente(dossier: &Path) -> Result<Attente> {
    let json = std::fs::read(dossier.join(FICHIER)).context("lecture de la liste")?;
    let Ok(mut a) = serde_json::from_slice::<Attente>(&json) else { bail!("liste illisible") };
    if a.version != VERSION_ATTENTE {
        bail!("liste d'une autre version de Sooavoice");
    }
    a.liste.dossier = dossier.to_path_buf();
    a.liste.ecoute = false;
    Ok(a)
}

/// Mots encore douteux d'une réunion ; vide s'il n'en reste pas.
pub fn douteux(dossier: &Path) -> Vec<Mot> {
    lire_attente(dossier).map(|a| a.liste.mots).unwrap_or_default()
}

/// Coupe un texte du compte rendu autour des mots douteux : (morceau, numéro du mot ; 0 : aucun).
/// D'un mot courant, seul le passage montré dans la liste est marqué.
pub fn souligner(texte: &str, mots: &[Mot]) -> Vec<(String, u32)> {
    let mut places: Vec<(Range<usize>, u32)> = Vec::new();
    for m in mots {
        if m.courant {
            let (avant, apres) = (m.avant.trim_start_matches('…'), m.apres.trim_end_matches(" …"));
            if let Some(i) = texte.find(&format!("{avant}{}{apres}", m.entendu)) {
                places.push((i + avant.len()..i + avant.len() + m.entendu.len(), m.id));
            }
        } else {
            places.extend(occurrences(texte, &m.entendu, false).into_iter().map(|p| (p, m.id)));
        }
    }
    places.sort_by_key(|(p, _)| p.start);
    let mut out = Vec::new();
    let mut i = 0;
    for (p, id) in places {
        if p.start < i {
            continue;
        }
        if p.start > i {
            out.push((texte[i..p.start].to_string(), 0));
        }
        i = p.end;
        out.push((texte[p].to_string(), id));
    }
    if i < texte.len() {
        out.push((texte[i..].to_string(), 0));
    }
    out
}

/// Réunions où il reste des mots à vérifier, la plus récente d'abord.
pub fn restes(racine: &Path) -> Vec<Reste> {
    let Ok(rd) = std::fs::read_dir(racine) else { return Vec::new() };
    let mut out: Vec<Reste> = rd
        .flatten()
        .filter(|e| e.path().join(FICHIER).is_file())
        .filter_map(|e| lire_attente(&e.path()).ok())
        .map(|a| Reste { titre: a.liste.titre, dossier: a.liste.dossier, mots: a.liste.mots.len() })
        .collect();
    // Les noms de dossier commencent par la date.
    out.sort_by(|a, b| b.dossier.cmp(&a.dossier));
    out
}

/// Instant de la piste audio (sans les pauses) d'un instant de la réunion.
fn vers_piste(t: f64, pauses: &Timeline) -> f64 {
    let mut decalage = 0.0;
    for p in &pauses.pauses {
        let debut = p.at + decalage;
        if t < debut {
            break;
        }
        if t < debut + p.duration {
            return p.at;
        }
        decalage += p.duration;
    }
    t - decalage
}

/// Passage à écouter pour un mot : piste, début et fin (secondes de piste). La place du mot dans le
/// segment est estimée d'après le texte : Whisper ne donne pas l'heure de chaque mot.
fn extrait(doc: &MeetingDoc, place: Place, entendu: &str, son: &Recorded) -> Option<(PathBuf, f64, f64)> {
    let s = doc.segments.get(place.segment)?;
    let mot = occurrences(&s.text, entendu, true).into_iter().nth(place.rang)?;
    let part = (mot.start + mot.end) as f64 / 2.0 / s.text.len().max(1) as f64;
    let (debut, fin) = (vers_piste(s.start, &son.timeline), vers_piste(s.end, &son.timeline));
    let milieu = debut + part * (fin - debut);
    let piste = if s.speaker_id == SELF_ID { &son.mic } else { &son.sys };
    Some((piste.clone(), (milieu - EXTRAIT_S).max(debut), (milieu + EXTRAIT_S).min(fin)))
}

/// Lit un court passage d'une piste (16 kHz mono 16 bits, voir `recorder`), sans charger le reste.
pub fn lire_extrait(piste: &Path, debut: f64, fin: f64) -> Result<Vec<f32>> {
    let mut r = hound::WavReader::open(piste).context("ouverture du son")?;
    let index = |t: f64| ((t.max(0.0) * SAMPLE_RATE as f64) as u32).min(r.duration());
    let (a, b) = (index(debut), index(fin));
    r.seek(a)?;
    r.samples::<i16>().take(b.saturating_sub(a) as usize).map(|s| Ok(s? as f32 / 32768.0)).collect()
}

#[cfg(test)]
pub(crate) mod tests {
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

    pub(crate) const REUNION: &[&str] = &[
        "On voit ça avec Kervadeck pour le devis de la salle. Merci Kervadeck.",
        "Kervadeck rappelle demain. La page de Solenne Brian est prête.",
        "Solenne Brian arrive.",
        "Demandez à madame Rose de relire la page. Une rose suffit.",
        "Tikéo et Tikéo, puis Tikéo, encore Tikéo.",
        "On part à Ambohimangue demain.",
    ];
    pub(crate) const VOCAB: &[&str] = &["Kervadec", "Solenn Briand", "Roze", "Ambohimanga"];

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

    // ------------------------------------------------------------------ étape

    /// Sert aussi à l'essai de la page (`ui::principale::essais`).
    pub(crate) struct Banc {
        pub(crate) racine: PathBuf,
        pub(crate) dossier: PathBuf,
        pub(crate) v: Verification,
        pub(crate) vocab: VocabStore,
        c: CommandSettings,
        p: PilotSettings,
        d: DictionnaireListe,
        pub(crate) t0: Instant,
    }

    impl Banc {
        /// Une réunion nommée, son gardé, liste ouverte.
        pub(crate) fn new(nom: &str, textes: &[&str], vocab: &[&str]) -> Self {
            let racine = std::env::temp_dir().join(format!("sooavoice-mots-{nom}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&racine);
            let mut store = VocabStore::load(&racine.join("donnees")).unwrap();
            for m in vocab {
                store.add_word(m).unwrap();
            }
            let dossier = output::write(&doc(textes), &racine.join("reunions"), None).unwrap();
            let mut b = Self {
                dossier,
                v: Verification::default(),
                vocab: store,
                c: CommandSettings::default(),
                p: PilotSettings::default(),
                d: dico(),
                t0: Instant::now(),
                racine,
            };
            let tour = b.v.garder_son(b.enregistrement("1"), b.t0);
            assert!(b.ouvrir(tour));
            b
        }

        /// Deux pistes d'une minute : silence, sauf une marque de 1 s à 12 s (système) et à 32 s (micro).
        pub(crate) fn enregistrement(&self, nom: &str) -> Recorded {
            let dir = self.racine.join("son").join(nom);
            std::fs::create_dir_all(&dir).unwrap();
            let r = Recorded { mic: dir.join(recorder::MIC_FILE), sys: dir.join(recorder::SYS_FILE), dir, timeline: Timeline::default(), seconds: 60.0 };
            for (piste, marque) in [(&r.sys, 12), (&r.mic, 32)] {
                let spec = hound::WavSpec { channels: 1, sample_rate: SAMPLE_RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
                let mut w = hound::WavWriter::create(piste, spec).unwrap();
                for i in 0..60 * SAMPLE_RATE {
                    w.write_sample(if i / SAMPLE_RATE == marque { 16_384i16 } else { 0 }).unwrap();
                }
                w.finalize().unwrap();
            }
            r
        }

        pub(crate) fn trouves(&self, tour: u64) -> Trouves {
            let d = output::lire(&self.dossier).unwrap();
            let vocab = noms_du_vocabulaire(&self.vocab);
            let mots = {
                let l = Lexique::new(&self.d, noms_connus(&d, &vocab), &self.c, &self.p);
                trouver(&d, &vocab, &self.vocab.appris(), &l)
            };
            Trouves { titre: d.meeting.title, dossier: self.dossier.clone(), mots, tour }
        }

        fn ouvrir(&mut self, tour: u64) -> bool {
            let t = self.trouves(tour);
            self.v.ouvrir(t)
        }

        pub(crate) fn outils(&mut self) -> Outils<'_> {
            Outils { vocab: &mut self.vocab, dico: &self.d, commandes: &self.c, pilote: &self.p, date: "2026-12-29".into() }
        }

        fn agir(&mut self, a: ActionMots) -> Suite {
            let mut o = Outils { vocab: &mut self.vocab, dico: &self.d, commandes: &self.c, pilote: &self.p, date: "2026-12-29".into() };
            self.v.agir(a, &mut o)
        }

        fn id(&self, entendu: &str) -> u32 {
            self.v.liste().unwrap().mots.iter().find(|m| m.entendu == entendu).unwrap_or_else(|| panic!("{entendu} absent")).id
        }

        fn corriger(&mut self, entendu: &str, bon: &str, toujours: bool) -> Suite {
            self.agir(ActionMots::Corriger { id: self.id(entendu), bon: bon.into(), toujours })
        }

        pub(crate) fn sons(&self) -> usize {
            std::fs::read_dir(self.racine.join("son")).unwrap().count()
        }

        pub(crate) fn md(&self) -> String {
            std::fs::read_to_string(self.dossier.join(output::MD_FILE)).unwrap()
        }

        pub(crate) fn attente(&self) -> bool {
            self.dossier.join(FICHIER).exists()
        }
    }

    impl Drop for Banc {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.racine);
        }
    }

    #[test]
    fn corriger_puis_retenir() {
        let mut b = Banc::new("corriger", REUNION, VOCAB);
        assert_eq!(b.v.liste().unwrap().mots.len(), 5);
        assert!(b.v.liste().unwrap().ecoute && b.attente());
        // Nom : partout, vocabulaire et décision ; aucune règle si la case n'est pas cochée.
        let regles = b.vocab.replacements().len();
        let s = b.corriger("Kervadeck", "Kervadec", false);
        assert_eq!(s, Suite { vocabulaire: true, traite: Some(Traite { id: 1, sort: Sort::Corrige, bon: "Kervadec".into(), retenu: true }), ..Suite::default() });
        assert!(!b.md().contains("Kervadeck") && b.md().contains("Merci Kervadec."));
        assert_eq!(b.vocab.prompt_words()[0], "Kervadec", "nom revu : en tête");
        assert_eq!(b.vocab.replacements().len(), regles);
        // La phrase montrée pour « Solenne Brian » n'a pas bougé ; la règle demandée est posée.
        let s = b.corriger("Solenne Brian", "Solenn Briand", true);
        assert!(s.message.is_none() && s.traite.unwrap().retenu);
        assert_eq!(b.vocab.replacements().last().unwrap(), &Replacement { from: "Solenne Brian".into(), to: "Solenn Briand".into() });
        // Mot courant : ce passage seul, rien d'appris, même si l'on demande une règle.
        let (mots, regles, appris) = (b.vocab.words().to_vec(), b.vocab.replacements().len(), b.vocab.appris());
        let s = b.corriger("Rose", "Rosalba", true);
        assert!(s.message.is_some() && !s.vocabulaire && !s.traite.unwrap().retenu);
        assert!(b.md().contains("madame Rosalba de relire la page. Une rose suffit."), "{}", b.md());
        assert_eq!((b.vocab.words(), b.vocab.replacements().len(), b.vocab.appris()), (&mots[..], regles, appris));
        // Dernier mot : l'étape est finie, tout est rangé.
        b.agir(ActionMots::Juste { id: b.id("Tikéo") });
        assert!(b.vocab.words().contains(&"Tikéo".to_string()));
        b.agir(ActionMots::Ignorer { id: b.id("Ambohimangue") });
        assert!(b.v.liste().is_none() && !b.attente());
        assert_eq!(b.sons(), 0);
        // Réunion suivante : ni « Tikéo » (juste), ni les noms corrigés ; « Ambohimangue », ignoré, revient.
        std::fs::write(b.dossier.join(output::JSON_FILE), doc(REUNION).to_json()).unwrap();
        assert!(b.ouvrir(0));
        let m = &b.v.liste().unwrap().mots;
        assert!(m.iter().all(|m| m.entendu != "Tikéo"));
        assert!(m.iter().any(|m| m.entendu == "Ambohimangue" && !m.deja_corrige));
        assert!(m.iter().any(|m| m.entendu == "Kervadeck" && m.deja_corrige));
        // Retirer le nom annule la décision : il est de nouveau demandé.
        b.vocab.remove_word("Tikéo").unwrap();
        b.ouvrir(0);
        assert!(b.v.liste().unwrap().mots.iter().any(|m| m.entendu == "Tikéo"));
    }

    /// Le nom complet, corrigé d'abord, contenait une des écritures du mot courant : le passage montré
    /// reste le bon, et c'est lui seul qui est corrigé.
    #[test]
    fn passage_suivi_apres_une_autre_correction() {
        let texte = "Rose Kervadeck présente le devis, puis Rose répond. Une Rose d'or.";
        let mut b = Banc::new("rangs", &[texte], &["Roze Kervadec"]);
        b.corriger("Rose Kervadeck", "Roze Kervadec", false);
        let m = b.v.liste().unwrap().mots.iter().find(|m| m.entendu == "Rose").unwrap();
        assert!(m.courant && m.avant.ends_with("devis, puis ") && m.apres == " répond.", "{m:?}");
        assert!(b.agir(ActionMots::Ecouter { id: b.id("Rose") }).ecouter.is_some());
        assert!(b.corriger("Rose", "Roze", false).traite.is_some_and(|t| t.sort == Sort::Corrige));
        assert!(b.md().contains("Roze Kervadec présente le devis, puis Roze répond. Une Rose d'or."), "{}", b.md());
    }

    /// Une correction qui écrit elle-même le mot courant plus tôt dans la phrase décale aussi son rang.
    #[test]
    fn passage_suivi_quand_une_correction_ajoute_le_mot() {
        let mut b = Banc::new("rangs2", &["Kervadeck présente le devis, puis Rose répond."], &["Roze", "Kervadec"]);
        b.corriger("Kervadeck", "Rose Kervadec", false);
        b.corriger("Rose", "Roze", false);
        assert!(b.md().contains("Rose Kervadec présente le devis, puis Roze répond."), "{}", b.md());
    }

    #[test]
    fn case_retenir_decochee_et_bonne_forme_courante() {
        let mut b = Banc::new("decochee", REUNION, VOCAB);
        b.agir(ActionMots::Retenir(false));
        let avant = b.vocab.prompt_words().to_vec();
        let s = b.corriger("Kervadeck", "Kervadek", false);
        assert!(s.message.is_none() && !s.vocabulaire && s.traite.is_some_and(|t| !t.retenu));
        assert!(b.vocab.prompt_words() == avant && b.vocab.appris().is_empty());
        b.agir(ActionMots::Juste { id: b.id("Tikéo") });
        assert_eq!(b.vocab.prompt_words(), avant);
        b.agir(ActionMots::Retenir(true));
        // « Tikéo » ne peut pas devenir le mot courant « rose » dans le vocabulaire.
        let s = b.corriger("Ambohimangue", "Rose", false);
        assert!(s.message.unwrap().0.contains("n'est pas retenu") && !s.vocabulaire);
        assert_eq!(b.vocab.prompt_words(), avant);
        assert!(b.corriger("Solenne Brian", " « » ", false).message.is_some());
        assert_eq!(b.v.liste().unwrap().mots.len(), 2, "saisie vide : le mot reste");
    }

    #[test]
    fn regle_existante_demandee_deux_fois() {
        let mut b = Banc::new("existante", REUNION, VOCAB);
        b.vocab.add_replacement(Replacement { from: "kervadeck".into(), to: "Kervadoc".into() }).unwrap();
        let avant = b.md();
        let s = b.corriger("Kervadeck", "Kervadec", true);
        assert!(s.traite.is_none() && s.message.unwrap().0.contains("déjà remplacé par « Kervadoc »"));
        assert_eq!(b.md(), avant, "rien avant la seconde validation");
        assert!(b.corriger("Kervadeck", "Kervadec", true).message.is_none());
        assert_eq!(b.vocab.replacements().last().unwrap().to, "Kervadec");
    }

    #[test]
    fn un_mot_du_vocabulaire_garde_sa_casse() {
        let mut b = Banc::new("casse", &["On voit Solenne Brian et Kervadeck."], &["KERVADEC", "Solenn Briand"]);
        b.corriger("Kervadeck", "Kervadec", false);
        assert_eq!(b.vocab.prompt_words(), ["KERVADEC", "Solenn Briand"]);
        assert!(b.md().contains("et Kervadec."));
    }

    #[test]
    fn autre_nom_a_retenir() {
        let mut b = Banc::new("autre", REUNION, VOCAB);
        assert!(b.agir(ActionMots::AjouterNom { nom: " Odalie Renn ".into() }).vocabulaire);
        assert_eq!(b.vocab.prompt_words()[0], "Odalie Renn");
        for n in ["rose", "Eny", "Fafao", ""] {
            let s = b.agir(ActionMots::AjouterNom { nom: n.into() });
            assert!(!s.vocabulaire && s.message.is_some(), "{n}");
        }
    }

    /// Fin de la liste, « Finir plus tard » (et fermeture de la page), nouvelle réunion, arrêt de
    /// l'application, délai : le son est effacé à chaque fois. Rien à vérifier l'efface aussi.
    #[test]
    fn son_efface_dans_les_cinq_sorties() {
        let mut b = Banc::new("son1", REUNION, VOCAB);
        assert_eq!(b.sons(), 1);
        b.agir(ActionMots::ToutIgnorer);
        assert!(b.v.liste().is_none());
        assert!(b.sons() == 0 && !b.attente() && b.vocab.appris().is_empty());

        let mut b = Banc::new("son2", REUNION, VOCAB);
        b.v.plus_tard();
        assert!(b.sons() == 0 && b.attente() && b.v.liste().is_none());

        let mut b = Banc::new("son3", REUNION, VOCAB);
        b.v.nouvelle_reunion();
        assert_eq!(b.sons(), 0);
        assert!(!b.v.liste().unwrap().ecoute, "la liste reste, sans écoute");
        assert!(b.agir(ActionMots::Ecouter { id: 1 }).ecouter.is_none());

        let mut b = Banc::new("son4", REUNION, VOCAB);
        b.v.quitter();
        assert!(b.sons() == 0 && b.attente());

        let mut b = Banc::new("son5", REUNION, VOCAB);
        b.v.tic(b.t0 + Duration::from_secs(28 * 60));
        assert_eq!(b.sons(), 1);
        // Un tic par minute : effacé au dernier avant 30 minutes, jamais après.
        b.v.tic(b.t0 + Duration::from_secs(29 * 60));
        assert_eq!(b.sons(), 0);
        assert!(!b.v.liste().unwrap().ecoute);
        b.corriger("Kervadeck", "Kervadec", false);
        assert!(b.md().contains("Merci Kervadec."), "la liste sert encore");

        let mut b = Banc::new("son6", REUNION, VOCAB);
        let tour = b.v.garder_son(b.enregistrement("2"), b.t0);
        assert_eq!(b.sons(), 1, "un seul son gardé à la fois");
        assert!(!b.v.ouvrir(Trouves { titre: String::new(), dossier: b.dossier.clone(), mots: vec![], tour }));
        assert_eq!(b.sons(), 0);
    }

    #[test]
    fn le_son_d_une_autre_reunion_n_est_pas_touche() {
        let mut b = Banc::new("autre-son", REUNION, VOCAB);
        // Réunion suivante nommée pendant que la première liste est ouverte.
        b.v.garder_son(b.enregistrement("2"), b.t0);
        assert!(!b.v.liste().unwrap().ecoute);
        assert!(b.agir(ActionMots::Ecouter { id: 1 }).ecouter.is_none(), "ce n'est pas le son de cette liste");
        b.v.plus_tard();
        assert_eq!(b.sons(), 1);
    }

    #[test]
    fn finir_plus_tard_puis_reprendre() {
        let mut b = Banc::new("reprise", REUNION, VOCAB);
        b.agir(ActionMots::Retenir(false));
        b.corriger("Kervadeck", "Kervadec", false);
        b.v.plus_tard();
        let racine = b.racine.join("reunions");
        let r = restes(&racine);
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].titre.as_str(), r[0].mots), ("Point avec Novalys", 4));
        // Dossier renommé entre-temps : la liste suit.
        let ailleurs = racine.join("2026-11-02 Renommé");
        std::fs::rename(&b.dossier, &ailleurs).unwrap();
        b.dossier = ailleurs.clone();
        b.v.reprendre(&ailleurs).unwrap();
        let l = b.v.liste().unwrap();
        assert!(l.dossier == ailleurs && !l.ecoute && l.mots.len() == 4 && !b.v.retenir());
        b.corriger("Rose", "Roze", false);
        assert!(b.md().contains("madame Roze") && b.md().contains("Une rose suffit"));
        b.agir(ActionMots::ToutIgnorer);
        assert!(b.v.liste().is_none());
        assert!(restes(&racine).is_empty() && !b.attente());
        assert!(b.v.reprendre(&ailleurs).is_err());
        // Liste abîmée : ignorée.
        std::fs::write(ailleurs.join(FICHIER), "{").unwrap();
        assert!(restes(&racine).is_empty());
    }

    #[test]
    fn phrases_montrees_suivent_les_corrections() {
        let mut b = Banc::new("phrases", &["On voit Kervadeck avec madame Rose et Rose."], &["Kervadec", "Roze"]);
        b.corriger("Kervadeck", "Yann Kervadec", false);
        let m = &b.v.liste().unwrap().mots[0];
        assert_eq!((m.avant.as_str(), m.entendu.as_str(), m.apres.as_str()), ("On voit Yann Kervadec avec madame ", "Rose", " et Rose."));
        b.corriger("Rose", "Roze", false);
        assert!(b.md().contains("On voit Yann Kervadec avec madame Roze et Rose."), "{}", b.md());
    }

    #[test]
    fn mots_douteux_soulignes() {
        let b = Banc::new("souligner", REUNION, VOCAB);
        let m = douteux(&b.dossier);
        assert_eq!(m.len(), 5);
        let id = |e: &str| m.iter().find(|m| m.entendu == e).unwrap().id;
        let s = |t: &str| souligner(t, &m);
        assert_eq!(s("Avec Kervadeck, et KERVADECK."), [("Avec ".into(), 0), ("Kervadeck".into(), id("Kervadeck")), (", et ".into(), 0), ("KERVADECK".into(), id("Kervadeck")), (".".into(), 0)]);
        // Mot courant : le passage de la liste seulement.
        assert_eq!(s(REUNION[3]).iter().map(|(t, i)| (t.as_str(), *i)).collect::<Vec<_>>(), [("Demandez à madame ", 0), ("Rose", id("Rose")), (" de relire la page. Une rose suffit.", 0)]);
        assert_eq!(s("La rose et Kervadeckien."), [("La rose et Kervadeckien.".into(), 0)]);
        assert_eq!(s(""), []);
        for t in REUNION {
            assert_eq!(s(t).iter().map(|(t, _)| t.as_str()).collect::<String>(), *t, "rien n'est perdu");
        }
        assert!(douteux(&b.racine).is_empty());
    }

    #[test]
    fn compte_rendu_disparu_le_mot_reste() {
        let mut b = Banc::new("disparu", REUNION, VOCAB);
        std::fs::remove_file(b.dossier.join(output::JSON_FILE)).unwrap();
        let avant = b.vocab.prompt_words().to_vec();
        assert_eq!(b.corriger("Kervadeck", "Kervadec", true).message.unwrap().1, ToastKind::Error);
        assert_eq!(b.v.liste().unwrap().mots.len(), 5);
        assert_eq!(b.vocab.prompt_words(), avant, "rien d'appris sans correction");
    }

    #[test]
    fn extrait_du_bon_passage() {
        // Le segment 1 dure de 10 à 18 s : le mot est au quart, vers 12 s.
        let mut b = Banc::new("extrait", &["Oui.", "Et Kervadeck, bonjour, merci pour le dossier."], &["Kervadec"]);
        let (piste, debut, fin) = b.agir(ActionMots::Ecouter { id: 1 }).ecouter.unwrap();
        assert!(piste.ends_with(recorder::SYS_FILE));
        assert!(debut >= 10.0 && fin <= 18.0 && fin - debut <= 2.0 * EXTRAIT_S, "{debut} {fin}");
        let son = lire_extrait(&piste, debut, fin).unwrap();
        assert_eq!(son.len(), ((fin * 16_000.0) as usize) - ((debut * 16_000.0) as usize));
        assert!(son.iter().any(|x| *x > 0.4), "la marque à 12 s est dans l'extrait");
        assert!(lire_extrait(&piste, 59.0, 80.0).unwrap().len() == 16_000);
        // Sa propre voix : piste micro. Les pauses ne sont pas dans les pistes.
        let mut d = doc(&["Oui.", "Kervadeck."]);
        d.segments[1] = Segment { start: 132.0, end: 133.0, speaker_id: SELF_ID.into(), text: "Kervadeck.".into() };
        let mut r = b.enregistrement("2");
        r.timeline.pauses.push(TrackPause { at: 20.0, duration: 100.0 });
        let (piste, debut, fin) = extrait(&d, Place { segment: 1, rang: 0 }, "Kervadeck", &r).unwrap();
        assert!(piste.ends_with(recorder::MIC_FILE));
        assert_eq!((debut, fin), (32.0, 33.0));
        assert_eq!(vers_piste(50.0, &r.timeline), 20.0, "pendant la pause");
    }

    /// Ce qui est appris après une réunion ne change aucune dictée courante, ni les commandes.
    #[test]
    fn dictees_courantes_identiques_avant_et_apres() {
        const CORPUS: &str = include_str!("../../crates/sooavoice-correcteur/testdata/phrases-ordinaires.txt");
        let phrases: Vec<&str> = CORPUS.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')).collect();
        assert!(phrases.len() > 300);
        let mut b = Banc::new("corpus", REUNION, VOCAB);
        // Le corpus est du français : le dictionnaire le connaît.
        b.d = DictionnaireListe::new(FRANCAIS.split_whitespace().map(str::to_lowercase).chain(phrases.iter().flat_map(|p| jetons(p)).map(|j| j.texte.to_lowercase())));
        let passer = |b: &Banc| -> Vec<Option<String>> {
            let snap = b.vocab.snapshot(true, 900, true);
            let corr = crate::correct::vocab_depuis(&snap).avec_dictionnaire(std::sync::Arc::new(b.d.clone()));
            let commandes = ["Fafao.", "Fafao daholo.", "Apetaho.", "Alefa.", "Amboary.", "Eny.", "Tsia.", "Ajanony."];
            phrases
                .iter()
                .chain(&commandes)
                .flat_map(|p| {
                    let dicte = crate::engine::postprocess(p, 0.0, &snap.prompt, &snap, false, false).0;
                    let corrige = dicte.as_deref().map(|t| sooavoice_correcteur::passe(t, &corr));
                    [dicte, corrige]
                })
                .collect()
        };
        let avant = passer(&b);
        // Tout demander, règle comprise, avec aussi des formes dangereuses.
        for (entendu, bon) in [("Kervadeck", "Kervadec"), ("Solenne Brian", "Solenn Briand"), ("Rose", "Roze"), ("Ambohimangue", "Ambohimanga")] {
            b.corriger(entendu, bon, true);
        }
        b.agir(ActionMots::Juste { id: b.id("Tikéo") });
        for n in ["Maison", "Pont", "Eny", "Chien", "Odalie Renn"] {
            b.agir(ActionMots::AjouterNom { nom: n.into() });
        }
        assert_eq!(b.vocab.replacements().len(), crate::vocab::base_replacements().len() + 3, "trois règles, jamais « Rose »");
        assert_eq!(passer(&b), avant);
        let snap = b.vocab.snapshot(true, 900, true);
        assert_eq!(crate::vocab::apply_replacements("Voyez avec Kervadeck.", &snap.replacements), "Voyez avec Kervadec.");
        // Témoin : sans garde-fou, le corpus verrait la différence.
        b.vocab.add_replacement(Replacement { from: "pont".into(), to: "Ponte".into() }).unwrap();
        assert_ne!(passer(&b), avant);
    }

    /// Même liste et même corpus contre le dictionnaire de Windows, et durée de la recherche sur
    /// une longue réunion. Ignoré par défaut : dépend des langues installées.
    #[test]
    #[ignore = "dépend du dictionnaire fr-FR du poste"]
    fn dictionnaire_du_poste() {
        let d = crate::win::orthographe::Patient::new(crate::win::orthographe::francais().expect("fr-FR"));
        let v = chercher(REUNION, VOCAB, &[], &d);
        println!("{:?}", resume(&v));
        assert_eq!(resume(&v).iter().map(|l| l.0).collect::<Vec<_>>(), ["Kervadeck", "Solenne Brian", "Rose", "Ambohimangue", "Tikéo"]);
        assert!(v[2].0.courant && !v[2].0.remplacable && v[0].0.remplacable);
        const CORPUS: &str = include_str!("../../crates/sooavoice-correcteur/testdata/phrases-ordinaires.txt");
        let phrases: Vec<&str> = CORPUS.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')).collect();
        let vocab: Vec<String> = {
            let dir = std::env::temp_dir().join(format!("sooavoice-mots-poste-{}", std::process::id()));
            let s = VocabStore::load(&dir).unwrap().snapshot(true, 900, true);
            let _ = std::fs::remove_dir_all(&dir);
            s.words.clone()
        };
        let vocab: Vec<&str> = vocab.iter().map(String::as_str).collect();
        let t = Instant::now();
        let v = chercher(&phrases, &vocab, &[], &d);
        println!("{} phrases en {:?} : {:?}", phrases.len(), t.elapsed(), resume(&v));
        for dialogue in [include_str!("../../testdata/reunion/dialogue-1.txt"), include_str!("../../testdata/reunion/dialogue-2.txt")] {
            let t: Vec<&str> = dialogue.lines().filter_map(|l| l.split_once('|')).map(|(_, t)| t).collect();
            let v = chercher(&t, &vocab, &[], &d);
            println!("dialogue de {} tours : {:?}", t.len(), resume(&v));
        }
    }
}

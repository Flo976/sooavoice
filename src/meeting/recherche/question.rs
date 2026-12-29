//! Lecture d'une question : les mots à chercher, la personne et la période qu'elle nomme.

use super::langue;
use chrono::{Datelike, Days, Months, NaiveDate};
use std::ops::Range;

/// Au-delà, les mots suivants sont ignorés.
pub const TERMES_MAX: usize = 10;

/// Intervenant connu.
#[derive(Debug, Clone, PartialEq)]
pub struct Personne {
    pub nom: String,
    /// Son nom, découpé et plié.
    pub cles: Vec<String>,
    /// L'utilisateur du PC.
    pub soi: bool,
}

impl Personne {
    pub fn nouvelle(nom: &str, soi: bool) -> Self {
        Self { nom: nom.trim().to_string(), cles: langue::formes(nom), soi }
    }
}

/// Ne garder que ce que dit cette personne.
#[derive(Debug, Clone, PartialEq)]
pub struct FiltrePersonne {
    pub texte: String,
    /// Mots que son nom doit contenir ; vide : l'utilisateur du PC.
    pub cles: Vec<String>,
}

impl FiltrePersonne {
    pub fn accepte(&self, p: &Personne) -> bool {
        if self.cles.is_empty() { p.soi } else { self.cles.iter().all(|c| p.cles.contains(c)) }
    }
}

/// Ne garder que les réunions de ces jours, bornes comprises.
#[derive(Debug, Clone, PartialEq)]
pub struct FiltrePeriode {
    pub texte: String,
    pub du: NaiveDate,
    pub au: NaiveDate,
    /// « Le séminaire du 12 mars » : la date peut être celle d'autre chose que la réunion.
    pub incertaine: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Terme {
    pub mot: String,
    pub poids: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Question {
    pub termes: Vec<Terme>,
    pub personnes: Vec<FiltrePersonne>,
    pub periode: Option<FiltrePeriode>,
    /// Le dernier mot est peut-être encore en cours de frappe.
    pub en_cours: bool,
}

/// Prénoms qui sont aussi des mots : un filtre seulement si la phrase le montre.
const AMBIGUS: &[&str] = &[
    "rose", "pierre", "claire", "olive", "violette", "marguerite", "iris", "victoire", "fleur", "blanche", "france", "marine", "clement", "prudence", "constance",
    "perle", "jade", "ange", "noel", "reine", "desire", "modeste", "parfait", "aime", "martin", "laurier", "ambre", "melodie", "max", "marche", "page", "petit", "grand",
];
/// « Le devis de Paul », « sur Paul » : on parle de lui, il ne parle pas.
const AU_SUJET: &[&str] = &["sur", "de", "du", "d", "pour", "avec", "chez", "a", "concernant", "vers", "contre", "et"];
/// Devant ou derrière un nom, il parle.
const AVANT_NOM: &[&str] = &["que", "qu", "selon", "par", "apres", "dit", "propose", "demande", "si"];
const PAROLES: &[&str] = &[
    "a", "avait", "dit", "disait", "parle", "parlait", "pense", "pensait", "propose", "proposait", "demande", "demandait", "voulait", "veut", "explique", "promet", "doit", "devait",
];
/// « Ce que j'ai dit », « je disais ».
const JE_AI: &[&str] = &["dit", "parle", "promis", "propose", "demande", "evoque", "explique", "annonce", "repondu", "mentionne", "raconte"];
const JE: &[&str] = &["dis", "disais", "parle", "parlais", "propose", "proposais", "demande", "demandais"];

/// « Paul a promis », « Paul a-t-il insisté » : il parle, comme après `JE_AI`.
const DIT_AUSSI: &[&str] = &["pense", "voulu", "insiste", "conseille", "confirme", "signale", "precise", "rappele", "accepte", "refuse", "prevenu", "repondu", "decide"];

/// « Est-ce que Paul a envoyé le contrat ? », « quand Paul est-il absent ? » : on cherche ce qu'il fait,
/// que n'importe qui a pu dire ; ce n'est pas « ce que Paul a envoyé ». `avant` finit avant le nom, `apres`
/// commence après.
fn il_agit(avant: &[&str], apres: &[&str]) -> bool {
    let contenu = match avant {
        [.., x, "est", "ce", "que" | "qu"] => *x == "qu",
        ["est", "ce", "que" | "qu"] => false,
        [.., "ce", "que" | "qu"] | ["que" | "qu"] => true,
        _ => false,
    };
    let ["a" | "avait" | "est" | "etait" | "va" | "sera", suite @ ..] = apres else { return false };
    let verbe = suite.iter().find(|m| !["t", "il", "elle", "deja", "bien", "pas", "aussi"].contains(m));
    !contenu && verbe.is_some_and(|v| !JE_AI.contains(v) && !DIT_AUSSI.contains(v))
}

/// Nom affiché d'un filtre : celui du seul intervenant qui convient, ou les mots de la question.
pub fn nommer(cles: Vec<String>, connus: &[Personne]) -> FiltrePersonne {
    let filtre = FiltrePersonne { texte: String::new(), cles };
    let mut noms: Vec<&str> = connus.iter().filter(|p| filtre.accepte(p)).map(|p| p.nom.as_str()).collect();
    noms.dedup();
    let texte = if let [seul] = noms[..] { seul.to_string() } else { capitales(&filtre.cles.iter().map(String::as_str).collect::<Vec<_>>()) };
    FiltrePersonne { texte, ..filtre }
}

/// Lit `texte`. `sans` : filtres retirés par l'utilisateur (leur texte affiché).
pub fn lire(texte: &str, connus: &[Personne], aujourdhui: NaiveDate, sans: &[String]) -> Question {
    let mut mots: Vec<(Range<usize>, String)> = Vec::new();
    langue::mots(texte, |p, f| mots.push((p, f.to_string())));
    let f: Vec<&str> = mots.iter().map(|(_, f)| f.as_str()).collect();
    let mut pris = vec![false; f.len()];
    let mut q = Question { en_cours: texte.ends_with(char::is_alphanumeric), ..Default::default() };
    let retire = |t: &str| sans.iter().any(|s| s == t);

    if let Some((place, p)) = periode(texte, &mots, &f, aujourdhui) {
        let garder = retire(&p.texte);
        for i in place {
            // Filtre retiré : « décembre » redevient un mot à chercher, pas « semaine dernière ».
            pris[i] = !garder || !(MOIS.contains(&f[i]) || JOURS.contains(&f[i]) || f[i].starts_with(|c: char| c.is_ascii_digit()));
        }
        if !garder {
            q.periode = Some(p);
        }
    }

    let reste = |pris: &[bool], sauf: &Range<usize>| f.iter().enumerate().any(|(i, m)| !pris[i] && !sauf.contains(&i) && !langue::vide(m) && !langue::tournure(m));
    let mut i = 0;
    while i < f.len() {
        if let Some(n) = moi(&f[i..]).filter(|_| !pris[i]) {
            let texte = connus.iter().find(|p| p.soi).map_or("Moi", |p| &p.nom).to_string();
            pris[i..i + n].fill(true);
            if !retire(&texte) {
                q.personnes.push(FiltrePersonne { texte, cles: Vec::new() });
            }
            i += n;
            continue;
        }
        let n = nom_connu(&f[i..], connus);
        let place = i..i + n;
        i += n.max(1);
        if n == 0 || place.clone().any(|k| pris[k]) {
            continue;
        }
        let mut a = place.start;
        while a > 0 && ["m", "mme", "monsieur", "madame"].contains(&f[a - 1]) {
            a -= 1;
        }
        let avant = a.checked_sub(1).map(|k| f[k]);
        let apres = f.get(place.end).copied();
        let suite = avant == Some("et") && q.personnes.last().is_some();
        let montre = avant.is_some_and(|m| AVANT_NOM.contains(&m)) || apres.is_some_and(|m| PAROLES.contains(&m));
        // « Les réunions avec Paul » : celles où il parle, même si personne ne dit son nom.
        let presence = a >= 2 && ["avec", "de", "d"].contains(&f[a - 1]) && ["reunion", "reunions"].contains(&f[a - 2]);
        let sujet = avant.is_some_and(|m| AU_SUJET.contains(&m)) && !suite && !presence || il_agit(&f[..a], &f[place.end..]);
        let majuscule = texte[mots[place.start].0.clone()].starts_with(char::is_uppercase) && place.start > 0;
        let sur = n > 1 || !AMBIGUS.contains(&f[place.start]) || majuscule;
        if sujet || !(montre || suite || presence || (sur && reste(&pris, &place)) || (sur && q.periode.is_some())) {
            continue;
        }
        pris[a..place.end].fill(true);
        // « que propose Paul » : le verbe non plus n'est pas à chercher.
        if avant.is_some_and(|m| AVANT_NOM.contains(&m)) {
            pris[a - 1] = true;
        }
        if apres.is_some_and(|m| PAROLES.contains(&m)) {
            pris[place.end] = true;
        }
        let cles: Vec<String> = f[place.clone()].iter().map(|m| m.to_string()).collect();
        let filtre = nommer(cles, connus);
        if !retire(&filtre.texte) && !q.personnes.iter().any(|p| p.texte == filtre.texte) {
            q.personnes.push(filtre);
        }
    }

    let libres = || f.iter().enumerate().filter(|(i, m)| !pris[*i] && !langue::vide(m)).map(|(_, m)| *m);
    let precis = libres().any(|m| !langue::tournure(m));
    for m in libres() {
        // Une personne ou une période suffit : « qu'est-ce que Paul a dit hier ? ».
        let garde = if precis { !langue::tournure(m) } else { q.personnes.is_empty() && q.periode.is_none() };
        if garde && q.termes.len() < TERMES_MAX && !q.termes.iter().any(|t| t.mot == m) {
            q.termes.push(Terme { mot: m.to_string(), poids: if langue::decision(m) { 0.3 } else { 1.0 } });
        }
    }
    let dernier = f.len().checked_sub(1);
    q.en_cours &= dernier.is_some_and(|d| !pris[d] && q.termes.last().is_some_and(|t| t.mot == f[d]));
    q
}

fn capitales(m: &[&str]) -> String {
    m.iter()
        .map(|m| {
            let mut c = m.chars();
            c.next().map(|p| p.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Longueur de « j'ai dit », « je disais », « moi j'ai promis » au début de `f`.
fn moi(f: &[&str]) -> Option<usize> {
    match f {
        ["moi", reste @ ..] => moi(reste).map(|n| n + 1),
        ["j", "ai", v, ..] if JE_AI.contains(v) => Some(3),
        ["je", v, ..] if JE.contains(v) => Some(2),
        _ => None,
    }
}

/// Mots de `f`, depuis le début, qui nomment un même intervenant.
fn nom_connu(f: &[&str], connus: &[Personne]) -> usize {
    connus
        .iter()
        .map(|p| f.iter().take_while(|m| m.len() > 1 && !langue::vide(m) && p.cles.iter().any(|c| c == *m)).count())
        .max()
        .unwrap_or(0)
}

// ---------------------------------------------------------------- périodes

const MOIS: [&str; 12] = ["janvier", "fevrier", "mars", "avril", "mai", "juin", "juillet", "aout", "septembre", "octobre", "novembre", "decembre"];
const MOIS_LUS: [&str; 12] = ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];
const JOURS: [&str; 7] = ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"];
const PASSE: [&str; 6] = ["dernier", "derniere", "passe", "passee", "precedent", "precedente"];

fn nombre(m: &str) -> Option<u32> {
    let mots = ["un", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf", "dix", "onze", "douze", "treize", "quatorze", "quinze"];
    if let Some(i) = mots.iter().position(|x| *x == m) {
        return Some(i as u32 + 1);
    }
    if m == "une" { Some(1) } else { m.parse().ok().filter(|n| (1..=99).contains(n)) }
}

fn annee(m: Option<&&str>) -> Option<i32> {
    m?.parse().ok().filter(|a| (2000..=2100).contains(a))
}

fn jour_du_mois(m: &str) -> Option<u32> {
    m.strip_suffix("er").unwrap_or(m).parse().ok().filter(|j| (1..=31).contains(j))
}

fn lire_jour(d: NaiveDate) -> String {
    let n = if d.day() == 1 { "1er".to_string() } else { d.day().to_string() };
    format!("{n} {} {}", MOIS_LUS[d.month0() as usize], d.year())
}

fn unite(m: &str) -> Option<&'static str> {
    match m {
        "jour" | "jours" => Some("jours"),
        "semaine" | "semaines" => Some("semaines"),
        "mois" => Some("mois"),
        _ => None,
    }
}

/// `n` unités avant `d`. None hors du calendrier.
fn reculer(d: NaiveDate, n: u32, u: &str) -> Option<NaiveDate> {
    match u {
        "jours" => d.checked_sub_days(Days::new(n.into())),
        "semaines" => d.checked_sub_days(Days::new(u64::from(n) * 7)),
        _ => d.checked_sub_months(Months::new(n)),
    }
}

fn mois_entier(a: i32, m: u32) -> Option<(NaiveDate, NaiveDate)> {
    let du = NaiveDate::from_ymd_opt(a, m, 1)?;
    Some((du, du.checked_add_months(Months::new(1))?.pred_opt()?))
}

/// Période nommée au début de `f` : (mots lus, premier jour, dernier jour, texte).
type Lue = (usize, NaiveDate, NaiveDate, String);

fn ici(f: &[&str], avant: Option<&str>, barre: bool, j: NaiveDate) -> Option<Lue> {
    let lundi = j - Days::new(j.weekday().num_days_from_monday().into());
    let un_jour = |n: usize, d: NaiveDate, t: &str| Some((n, d, d, if t.is_empty() { format!("Le {}", lire_jour(d)) } else { t.to_string() }));
    let passe = |m: Option<&&str>| m.is_some_and(|m| PASSE.contains(m));
    match f {
        ["aujourd", "hui", ..] => return un_jour(2, j, "Aujourd'hui"),
        ["ce", "matin", ..] | ["cet", "apres", "midi", ..] => return un_jour(if f[0] == "ce" { 2 } else { 3 }, j, "Aujourd'hui"),
        ["avant", "hier", ..] => return un_jour(2, j.checked_sub_days(Days::new(2))?, "Avant-hier"),
        ["hier", ..] => return un_jour(1, j.pred_opt()?, "Hier"),
        ["cette", "semaine", ..] => return Some((2, lundi, j, "Cette semaine".into())),
        ["semaine", s, ..] if PASSE.contains(s) => return Some((2, lundi - Days::new(7), lundi - Days::new(1), "La semaine dernière".into())),
        ["ce", "mois", ..] => return Some((if f.get(2) == Some(&"ci") { 3 } else { 2 }, j.with_day(1)?, j, "Ce mois-ci".into())),
        ["mois", s, ..] if PASSE.contains(s) => {
            let d = j.with_day(1)?.pred_opt()?;
            return Some((2, d.with_day(1)?, d, "Le mois dernier".into()));
        }
        ["cette", "annee", ..] => return Some((2, NaiveDate::from_ymd_opt(j.year(), 1, 1)?, j, "Cette année".into())),
        ["annee" | "an", s, ..] if PASSE.contains(s) => {
            let a = j.year() - 1;
            return Some((2, NaiveDate::from_ymd_opt(a, 1, 1)?, NaiveDate::from_ymd_opt(a, 12, 31)?, format!("L'année dernière ({a})")));
        }
        ["il", "y", "a", n, u, ..] => {
            let (n, u) = (nombre(n)?, unite(u)?);
            let d = reculer(j, n, u)?;
            // « Il y a deux semaines » : cette semaine-là, pas ce jour-là.
            let (du, au) = match u {
                "jours" => (d, d),
                "semaines" => {
                    let l = d - Days::new(d.weekday().num_days_from_monday().into());
                    (l, l + Days::new(6))
                }
                _ => mois_entier(d.year(), d.month())?,
            };
            let mot = if n == 1 { u.trim_end_matches('s') } else { u };
            return Some((5, du, au, format!("Il y a {n} {}", if u == "mois" { u } else { mot })));
        }
        ["derniers" | "dernieres", u, ..] if unite(u).is_some() => {
            // Le nombre est devant : « les trois derniers jours ».
            let (n, u) = (avant.and_then(nombre).unwrap_or(if *u == "jours" { 7 } else { 3 }), unite(u)?);
            return Some((2, reculer(j, n, u)?, j, format!("Les {n} {} {u}", if u == "semaines" { "dernières" } else { "derniers" })));
        }
        _ => {}
    }
    // « lundi dernier », « la réunion de lundi », « on a dit lundi ».
    if let Some(n) = JOURS.iter().position(|x| Some(x) == f.first()) {
        if !(passe(f.get(1)) || avant.is_some_and(|a| ["reunion", "reunions", "depuis", "dit", "parle"].contains(&a))) {
            // « lundi 21 décembre » : la date dit tout.
            let (n, du, au, t) = ici(f.get(1..)?, Some("le"), barre, j).filter(|_| f.get(1).is_some_and(|m| jour_du_mois(m).is_some()))?;
            return Some((n + 1, du, au, t));
        }
        let recul = (j.weekday().num_days_from_monday() + 7 - n as u32) % 7;
        let d = reculer(j, if recul == 0 { 7 } else { recul }, "jours")?;
        return un_jour(if passe(f.get(1)) { 2 } else { 1 }, d, &format!("{} {}", capitales(&[JOURS[n]]), lire_jour(d)));
    }
    // « le 12 novembre 2026 », « le 12/11 ».
    let date = |n: usize, jour: u32, mois: u32, a: Option<i32>| {
        let dans = |a| NaiveDate::from_ymd_opt(a, mois, jour);
        let d = match a {
            Some(a) => dans(a)?,
            None => dans(j.year()).filter(|d| *d <= j).or_else(|| dans(j.year() - 1))?,
        };
        un_jour(n + usize::from(a.is_some()), d, "")
    };
    if let [jr, m, ..] = f
        && let Some(jr) = jour_du_mois(jr)
    {
        if let Some(m) = MOIS.iter().position(|x| x == m) {
            return date(2, jr, m as u32 + 1, annee(f.get(2)));
        }
        if barre {
            return date(2, jr, m.parse().ok().filter(|m| (1..=12).contains(m))?, annee(f.get(2)));
        }
    }
    // « en novembre », « au mois de mai », « novembre 2025 » ; mais pas « le salon de novembre ».
    if let Some(m) = MOIS.iter().position(|x| Some(x) == f.first()) {
        let a = annee(f.get(1));
        if a.is_none() && !avant.is_some_and(|x| ["en", "mois", "reunion", "reunions", "depuis", "dit", "parle"].contains(&x)) {
            return None;
        }
        let m = m as u32 + 1;
        let dans = a.unwrap_or(if m <= j.month() { j.year() } else { j.year() - 1 });
        let (du, au) = mois_entier(dans, m)?;
        return Some((1 + usize::from(a.is_some()), du, au, format!("{} {dans}", capitales(&[MOIS_LUS[m as usize - 1]]))));
    }
    if avant == Some("en")
        && let Some(a) = annee(f.first())
    {
        return Some((1, NaiveDate::from_ymd_opt(a, 1, 1)?, NaiveDate::from_ymd_opt(a, 12, 31)?, format!("En {a}")));
    }
    None
}

/// « Pour le 15 janvier », « repoussé au 20 », « du 1er au 15 » : une échéance, pas le jour de la réunion.
const ECHEANCE: [&str; 14] = ["pour", "avant", "apres", "au", "jusqu", "entre", "et", "ici", "des", "prevu", "prevue", "prevus", "prevues", "vers"];

/// Première période de la question, et les mots qui la disent.
fn periode(texte: &str, mots: &[(Range<usize>, String)], f: &[&str], j: NaiveDate) -> Option<(Range<usize>, FiltrePeriode)> {
    let mut apres = 0;
    for i in 0..f.len() {
        if i < apres {
            continue;
        }
        // Mot d'avant, en passant « la réunion DE lundi », « au mois D'août ».
        let mut a = i;
        while a > 0 && ["de", "d", "du", "le", "la", "l"].contains(&f[a - 1]) {
            a -= 1;
        }
        let avant = a.checked_sub(1).map(|k| f[k]);
        let barre = mots.get(i + 1).is_some_and(|m| &texte[mots[i].0.end..m.0.start] == "/");
        let Some((n, du, mut au, mut t)) = ici(&f[i..], avant, barre, j) else { continue };
        // Aucune réunion n'a encore eu lieu à une date à venir : c'est un mot à chercher.
        let date = MOIS.contains(&f[i]) || JOURS.contains(&f[i]) || f[i].starts_with(|c: char| c.is_ascii_digit());
        if du > j || date && avant.is_some_and(|m| ECHEANCE.contains(&m)) {
            apres = i + n;
            continue;
        }
        let de = i.checked_sub(1).is_some_and(|k| ["de", "du", "d"].contains(&f[k]));
        let incertaine = date && de && !avant.is_some_and(|m| ["reunion", "reunions", "mois", "depuis"].contains(&m));
        let mut debut = i;
        if f[i].starts_with("dernier") && avant.and_then(nombre).is_some() || avant.is_some_and(|m| ["mois", "depuis"].contains(&m)) {
            debut = a - 1;
        }
        if avant == Some("depuis") {
            // Une horloge en avance ne cache pas la réunion du jour.
            au = NaiveDate::MAX;
            let (tete, reste) = t.split_at(t.chars().next().map_or(0, char::len_utf8));
            t = format!("Depuis {}{reste}", tete.to_lowercase());
        }
        return Some((debut..i + n, FiltrePeriode { texte: t, du, au, incertaine }));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn le(a: i32, m: u32, j: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(a, m, j).unwrap()
    }
    fn connus() -> Vec<Personne> {
        vec![Personne::nouvelle("Moi", true), Personne::nouvelle("Paul Ferrand", false), Personne::nouvelle("Odalie", false), Personne::nouvelle("Rose", false), Personne::nouvelle("Odalie Renn", false)]
    }
    /// Mardi 29 décembre 2026.
    fn q(t: &str) -> Question {
        lire(t, &connus(), le(2026, 12, 29), &[])
    }
    fn termes(q: &Question) -> Vec<&str> {
        q.termes.iter().map(|t| t.mot.as_str()).collect()
    }
    fn qui(q: &Question) -> Vec<&str> {
        q.personnes.iter().map(|t| t.texte.as_str()).collect()
    }

    #[test]
    fn tournures_ignorees() {
        assert_eq!(termes(&q("Qu'est-ce qu'on a dit sur le devis ?")), ["devis"]);
        assert_eq!(termes(&q("De quoi a-t-on parlé à propos de l'hébergement du site ?")), ["hebergement", "site"]);
        assert_eq!(termes(&q("Quand est-ce que la livraison est prévue ?")), ["livraison", "prevue"]);
        assert_eq!(termes(&q("devis devis DEVIS")), ["devis"]);
        // Rien d'autre : la tournure est cherchée. Que des mots vides : rien.
        assert_eq!(termes(&q("questions")), ["questions"]);
        assert_eq!(q("est-ce que ?"), Question::default());
        assert_eq!(q(""), Question::default());
        assert!(q("dev").en_cours && !q("dev ").en_cours && !q("le devis ?").en_cours);
        assert_eq!(termes(&q(&"mot1 mot2 mot3 mot4 mot5 mot6 mot7 mot8 mot9 mot10 mot11 mot12 ".repeat(2))).len(), TERMES_MAX);
    }

    #[test]
    fn personne_qui_parle() {
        let a = q("Ce que Paul a dit sur le devis");
        assert_eq!((qui(&a), termes(&a)), (vec!["Paul Ferrand"], vec!["devis"]));
        for t in ["devis paul", "paul devis", "d'après Paul, le devis ?", "que propose Paul pour le devis", "qu'a dit M. Ferrand du devis", "Paul Ferrand devis"] {
            let a = q(t);
            assert_eq!((qui(&a), termes(&a)), (vec!["Paul Ferrand"], vec!["devis"]), "{t}");
        }
        // On parle de lui : c'est un mot à chercher.
        for t in ["Qu'a-t-on dit sur Paul ?", "le devis de Paul", "Paul"] {
            assert!(q(t).personnes.is_empty() && termes(&q(t)).contains(&"paul"), "{t}");
        }
        // Prénom qui est aussi un mot.
        // On demande ce qu'il a fait : une autre personne a pu le dire.
        for t in ["Est-ce que Paul a envoyé le contrat ?", "quand Paul est-il en congé", "Paul a-t-il signé le contrat ?"] {
            assert!(q(t).personnes.is_empty() && termes(&q(t)).contains(&"paul"), "{t}");
        }
        for t in ["Paul a-t-il parlé du devis ?", "est-ce que Paul a dit quelque chose du devis", "qu'est-ce que Paul a envoyé comme devis", "ce que Paul a décidé pour le devis"] {
            assert_eq!(qui(&q(t)), ["Paul Ferrand"], "{t}");
        }
        for t in ["les réunions avec Paul", "la réunion de Paul"] {
            assert_eq!((qui(&q(t)), q(t).termes), (vec!["Paul Ferrand"], vec![]), "{t}");
        }
        assert!(q("le logo rose").personnes.is_empty());
        assert_eq!(qui(&q("ce que Rose a dit du logo")), ["Rose"]);
        // Deux personnes du même prénom : les deux.
        let a = q("ce qu'Odalie a dit du logo");
        assert_eq!(qui(&a), ["Odalie"]);
        assert!(connus().iter().filter(|p| a.personnes[0].accepte(p)).count() == 2);
        assert_eq!(qui(&q("ce que Paul et Rose ont dit du logo")), ["Paul Ferrand", "Rose"]);
        let a = q("Qu'est-ce que j'ai promis sur les délais ?");
        assert_eq!((qui(&a), termes(&a)), (vec!["Moi"], vec!["delais"]));
        assert!(a.personnes[0].accepte(&connus()[0]) && !a.personnes[0].accepte(&connus()[1]));
        assert_eq!((qui(&q("Qu'est-ce que Paul a dit ?")), q("Qu'est-ce que Paul a dit ?").termes), (vec!["Paul Ferrand"], vec![]));
    }

    #[test]
    fn periodes() {
        let lu = |t: &str| q(t).periode.map(|p| (p.du, p.au, p.texte));
        for (t, du, au) in [
            ("aujourd'hui", le(2026, 12, 29), le(2026, 12, 29)),
            ("hier", le(2026, 12, 28), le(2026, 12, 28)),
            ("avant-hier", le(2026, 12, 27), le(2026, 12, 27)),
            ("cette semaine", le(2026, 12, 28), le(2026, 12, 29)),
            ("la semaine dernière", le(2026, 12, 21), le(2026, 12, 27)),
            ("la semaine passée", le(2026, 12, 21), le(2026, 12, 27)),
            ("le mois dernier", le(2026, 11, 1), le(2026, 11, 30)),
            ("ce mois-ci", le(2026, 12, 1), le(2026, 12, 29)),
            ("en novembre", le(2026, 11, 1), le(2026, 11, 30)),
            ("en décembre", le(2026, 12, 1), le(2026, 12, 31)),
            ("au mois d'août", le(2026, 8, 1), le(2026, 8, 31)),
            ("en février 2024", le(2024, 2, 1), le(2024, 2, 29)),
            ("en 2025", le(2025, 1, 1), le(2025, 12, 31)),
            ("l'année dernière", le(2025, 1, 1), le(2025, 12, 31)),
            ("lundi dernier", le(2026, 12, 28), le(2026, 12, 28)),
            ("mardi dernier", le(2026, 12, 22), le(2026, 12, 22)),
            ("à la réunion de vendredi", le(2026, 12, 25), le(2026, 12, 25)),
            ("le 12 novembre", le(2026, 11, 12), le(2026, 11, 12)),
            ("jeudi 12 novembre", le(2026, 11, 12), le(2026, 11, 12)),
            ("le 1er mars 2025", le(2025, 3, 1), le(2025, 3, 1)),
            ("le 12/11", le(2026, 11, 12), le(2026, 11, 12)),
            ("le 30/12", le(2025, 12, 30), le(2025, 12, 30)),
            ("il y a deux semaines", le(2026, 12, 14), le(2026, 12, 20)),
            ("il y a 3 jours", le(2026, 12, 26), le(2026, 12, 26)),
            ("les trois derniers jours", le(2026, 12, 26), le(2026, 12, 29)),
            ("depuis novembre", le(2026, 11, 1), NaiveDate::MAX),
            ("depuis lundi", le(2026, 12, 28), NaiveDate::MAX),
        ] {
            let phrase = format!("qu'a-t-on dit du devis {t} ?");
            let (a, b, texte) = lu(&phrase).unwrap_or_else(|| panic!("{t}"));
            assert_eq!((a, b), (du, au), "{t} : {texte}");
            assert_eq!(termes(&q(&phrase)), ["devis"], "{t}");
        }
        assert_eq!(lu("en novembre").unwrap().2, "Novembre 2026");
        assert_eq!(lu("depuis la semaine dernière").unwrap().2, "Depuis la semaine dernière");
        // Pas une période : des mots à chercher.
        for t in ["le salon de novembre", "on livre lundi", "avant novembre", "31/02", "le 31 février", "99 novembres", "il y a un problème", "à signer avant le 31 décembre 2025", "pour le 12 mars", "repoussé au 20 janvier", "du 1er au 20 novembre", "en janvier 2027", "le 15/01/2027"] {
            assert_eq!(lu(t), None, "{t}");
        }
        // Janvier : les bords de l'année.
        let p = lire("semaine dernière", &[], le(2027, 1, 1), &[]).periode.unwrap();
        assert_eq!((p.du, p.au), (le(2026, 12, 21), le(2026, 12, 27)));
        assert_eq!(lire("en décembre", &[], le(2027, 1, 1), &[]).periode.unwrap().du, le(2026, 12, 1));
        assert_eq!(lire("il y a un mois", &[], le(2026, 3, 31), &[]).periode.unwrap().du, le(2026, 2, 1));
    }

    #[test]
    fn filtres_retires() {
        let sans = |t: &str, s: &str| lire(t, &connus(), le(2026, 12, 29), &[s.to_string()]);
        let a = sans("livraison en décembre", "Décembre 2026");
        assert_eq!((a.periode.is_none(), termes(&a)), (true, vec!["livraison", "decembre"]));
        assert_eq!(termes(&sans("le devis la semaine dernière", "La semaine dernière")), ["devis"]);
        let a = sans("ce que Paul a dit du devis", "Paul Ferrand");
        assert_eq!((a.personnes.len(), termes(&a)), (0, vec!["devis"]));
    }

    /// Rien ne panique, quelle que soit la suite de mots.
    #[test]
    fn suites_quelconques() {
        let m = ["le", "12", "novembre", "2026", "lundi", "dernier", "derniers", "jours", "il", "y", "a", "99", "mois", "depuis", "semaine", "/", "Paul", "Renn", "j'ai", "dit", "é", "31", "en", "0", "avant", "hier"];
        let mut n = 7usize;
        for _ in 0..20_000 {
            let t: Vec<&str> = (0..6)
                .map(|_| {
                    n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    m[(n >> 33) % m.len()]
                })
                .collect();
            let _ = q(&t.join(" "));
            let _ = q(&t.concat());
        }
    }
}

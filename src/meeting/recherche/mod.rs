//! Recherche dans tous les comptes rendus : des mots ou une question, et les passages qui y répondent.
//! Tout est local, sans modèle : rien n'est rédigé, seules des phrases vraiment dites sont montrées.
//!
//! - `langue` : mots, racines, ressemblances ; `question` : mots à chercher, personne, période ;
//!   `index` : lecture des dossiers ; `fil` : le tout sur un fil à part, pour la page.
//! - L'index vit en mémoire (environ 0,1 Mo par heure de réunion), tant que la fenêtre est ouverte. Seuls
//!   les fichiers nouveaux ou changés (date, taille) sont relus.

mod fil;
mod index;
mod langue;
mod question;

#[cfg(test)]
mod essais;

#[cfg(all(test, windows))]
pub(crate) use essais::tests_page;
pub use fil::{Demande, Fil};
pub use index::Index;

use crate::ui::principale::donnees::jour;
use chrono::NaiveDate;
use index::Reunion;
use question::{Question, TERMES_MAX};
use serde::Serialize;

/// Une question plus longue est coupée (la page la limite aussi).
pub const QUESTION_MAX: usize = 200;
const REUNIONS_MAX: usize = 15;
const PASSAGES_MAX: usize = 8;
/// Un passage bien moins bon que le meilleur n'est pas montré.
const SEUIL: f32 = 0.35;
/// Longueurs montrées (caractères) : la phrase, et celles d'avant et d'après.
const PHRASE_MAX: usize = 320;
const CONTEXTE_MAX: usize = 120;
/// Au-delà (secondes), la phrase voisine n'a plus de rapport.
const VOISINE_S: f64 = 60.0;

/// Texte coupé autour des mots trouvés : (morceau, mot trouvé).
pub type Morceaux = Vec<(String, bool)>;

/// Réponse pour la page. Du texte brut, que la page affiche par `textContent`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Reponse {
    /// Numéro de la demande : la page ignore les réponses dépassées.
    pub n: u32,
    pub question: String,
    /// Rien à chercher : que des mots courants.
    pub vague: bool,
    /// Personnes et période comprises, et appliquées.
    pub filtres: Vec<String>,
    /// Mots dits dans aucune réunion.
    pub absents: Vec<String>,
    pub reunions: Vec<Groupe>,
    /// Passages et réunions trouvés, y compris ceux qui ne sont pas montrés.
    pub passages: usize,
    pub trouvees: usize,
    /// Comptes rendus pas encore lus : la réponse est provisoire.
    pub a_lire: usize,
    /// Comptes rendus illisibles, trop gros, ou restés en ligne.
    pub ignorees: usize,
    /// Le dossier des réunions est introuvable.
    pub dossier_absent: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Groupe {
    pub dossier: String,
    pub titre: Morceaux,
    /// « Hier, 14:03 ».
    pub quand: String,
    /// Les plus utiles d'abord ; vide : seul le titre ou le filtre correspond.
    pub passages: Vec<Passage>,
    /// Passages de cette réunion qui ne sont pas envoyés.
    pub autres: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Passage {
    pub heure: String,
    pub qui: String,
    pub texte: Extrait,
    pub avant: Option<Voisine>,
    pub apres: Option<Voisine>,
    /// Sa place dans le compte rendu affiché : tour de parole, et position dans son texte (UTF-16,
    /// comme en JavaScript).
    pub tour: u32,
    pub debut: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Voisine {
    pub qui: String,
    pub texte: Extrait,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Extrait {
    pub morceaux: Morceaux,
    /// Coupé au début, à la fin.
    pub coupe: (bool, bool),
}

#[cfg(test)]
impl Extrait {
    pub fn texte(&self) -> String {
        self.morceaux.iter().map(|(m, _)| m.as_str()).collect()
    }
}

/// Un mot de la question et les mots de l'index qui lui ressemblent (numéro, qualité), triés par numéro.
struct Cherche {
    formes: Vec<(u32, f32)>,
    /// Rareté, fois le poids du mot dans la question.
    valeur: f32,
}

/// Endroit d'une réunion où un mot de la question est dit.
#[derive(Clone, Copy)]
struct Touche {
    position: u32,
    segment: u32,
    terme: usize,
    qualite: f32,
}

impl Index {
    /// Les meilleurs passages pour `texte`. `sans` : filtres retirés par l'utilisateur.
    pub fn chercher(&self, n: u32, texte: &str, sans: &[String], aujourdhui: NaiveDate) -> Reponse {
        // L'espace de la fin compte : le dernier mot est entier.
        let texte: String = texte.trim_start().chars().take(QUESTION_MAX).collect();
        let connus = self.personnes();
        let mut q = question::lire(&texte, &connus, aujourdhui, sans);
        // « Le séminaire du 12 mars » : aucune réunion ce jour-là, la date est donc à chercher dans les phrases.
        if let Some(p) = q.periode.as_ref().filter(|p| p.incertaine && !self.reunions().any(|m| (p.du..=p.au).contains(&m.debut.date_naive()))) {
            q = question::lire(&texte, &connus, aujourdhui, &[sans, &[p.texte.clone()]].concat());
        }
        let r = self.trouver(n, &texte, &q, aujourdhui);
        // Un nom seul, que personne ne prononce : les réunions où cette personne parle.
        if r.trouvees == 0 && q.personnes.is_empty() && !q.termes.is_empty() {
            let p = question::nommer(q.termes.iter().map(|t| t.mot.clone()).collect(), &connus);
            if !sans.contains(&p.texte) && connus.iter().any(|c| p.accepte(c)) {
                return self.trouver(n, &texte, &Question { personnes: vec![p], periode: q.periode, ..Default::default() }, aujourdhui);
            }
        }
        r
    }

    fn trouver(&self, n: u32, texte: &str, q: &Question, aujourdhui: NaiveDate) -> Reponse {
        let mut r = Reponse {
            n,
            vague: q.termes.is_empty() && q.personnes.is_empty() && q.periode.is_none(),
            filtres: q.personnes.iter().map(|p| p.texte.clone()).chain(q.periode.iter().map(|p| p.texte.clone())).collect(),
            question: texte.to_string(),
            a_lire: self.a_lire(),
            ignorees: self.ignorees(),
            dossier_absent: self.dossier_absent(),
            ..Default::default()
        };
        if r.vague {
            return r;
        }
        let cherches = self.mots_cherches(q, &mut r.absents);
        let mut trouvees: Vec<(f32, &Reunion, Vec<(f32, u32)>)> = Vec::new();
        for m in self.reunions() {
            if q.periode.as_ref().is_some_and(|p| !(p.du..=p.au).contains(&m.debut.date_naive())) {
                continue;
            }
            // Numéros des intervenants gardés ; None : tous.
            let voix: Option<Vec<bool>> = (!q.personnes.is_empty()).then(|| m.voix.iter().map(|v| q.personnes.iter().any(|p| p.accepte(v))).collect());
            if voix.as_ref().is_some_and(|v| !v.contains(&true)) {
                continue;
            }
            if q.termes.is_empty() {
                trouvees.push((0.0, m, Vec::new()));
                continue;
            }
            let (titre, passages) = noter(m, &cherches, voix.as_deref());
            let score = passages.first().map_or(if voix.is_none() { titre * 0.6 } else { 0.0 }, |p| p.0);
            if score > 0.0 {
                trouvees.push((score, m, passages));
            }
        }
        let meilleur = trouvees.iter().map(|t| t.0).fold(0.0, f32::max);
        for t in &mut trouvees {
            t.2.retain(|p| p.0 >= meilleur * SEUIL);
        }
        trouvees.retain(|t| t.0 >= meilleur * SEUIL);
        // À peu près aussi bonnes : la plus récente d'abord.
        let rang = |s: f32| (s * 10.0).round() as i32;
        trouvees.sort_by(|a, b| rang(b.0).cmp(&rang(a.0)).then_with(|| b.1.debut.cmp(&a.1.debut)));
        r.trouvees = trouvees.len();
        r.passages = trouvees.iter().map(|t| t.2.len()).sum();
        let trouve = |id: u32| cherches.iter().any(|c| c.formes.binary_search_by_key(&id, |f| f.0).is_ok());
        r.reunions = trouvees
            .iter()
            .take(REUNIONS_MAX)
            .map(|(_, m, p)| Groupe {
                dossier: m.dossier.clone(),
                titre: self.surligner(&m.titre, &trouve),
                quand: format!("{}, {}", jour(m.debut.date_naive(), aujourdhui), m.debut.format("%H:%M")),
                passages: p.iter().take(PASSAGES_MAX).map(|(_, s)| self.montrer(m, *s as usize, &trouve)).collect(),
                autres: p.len().saturating_sub(PASSAGES_MAX),
            })
            .collect();
        r
    }

    /// Mots de l'index qui ressemblent à ceux de la question. Un mot sans ressemblance est écarté, et noté.
    fn mots_cherches(&self, q: &Question, absents: &mut Vec<String>) -> Vec<Cherche> {
        debug_assert!(q.termes.len() <= TERMES_MAX);
        let total = self.reunions().map(|m| m.segments.len()).sum::<usize>() as f32;
        let mut v = Vec::new();
        for (i, t) in q.termes.iter().enumerate() {
            let formes = self.ressemblants(&t.mot, q.en_cours && i + 1 == q.termes.len());
            // Nombre de fois où il est dit, les simples ressemblances comptant moins.
            let fois: f32 = self.reunions().flat_map(|m| formes.iter().map(|(id, qualite)| m.places(*id).len() as f32 * qualite)).sum();
            if fois == 0.0 && !self.reunions().any(|m| formes.iter().any(|(id, _)| m.titre_mots.contains(id))) {
                absents.push(t.mot.clone());
                continue;
            }
            v.push(Cherche { formes, valeur: t.poids * (1.0 + total / (1.0 + fois)).ln().max(0.2) });
        }
        v
    }

    fn montrer(&self, m: &Reunion, i: usize, trouve: &impl Fn(u32) -> bool) -> Passage {
        let s = &m.segments[i];
        let (extrait, avant) = self.extraire(m.texte(i), PHRASE_MAX, None, trouve);
        let voisine = |k: Option<usize>, fin: bool| {
            let k = k.filter(|k| *k < m.segments.len())?;
            if (m.segments[k].debut_s - s.debut_s).abs() > VOISINE_S || m.texte(k).trim().is_empty() {
                return None;
            }
            Some(Voisine { qui: m.nom(k).to_string(), texte: self.extraire(m.texte(k), CONTEXTE_MAX, Some(fin), trouve).0 })
        };
        Passage {
            heure: m.heure(i),
            qui: m.nom(i).to_string(),
            texte: extrait,
            avant: voisine(i.checked_sub(1), true),
            apres: voisine(Some(i + 1), false),
            tour: s.tour,
            debut: s.debut_tour as usize + avant,
        }
    }

    fn surligner(&self, texte: &str, trouve: &impl Fn(u32) -> bool) -> Morceaux {
        couper(texte, &self.places_trouvees(texte, trouve))
    }

    fn places_trouvees(&self, texte: &str, trouve: &impl Fn(u32) -> bool) -> Vec<std::ops::Range<usize>> {
        let mut places = Vec::new();
        langue::mots(texte, |p, f| {
            if self.numero(f).is_some_and(trouve) {
                places.push(p);
            }
        });
        places
    }

    /// Au plus `max` caractères de `texte`. `fin` : garder la fin, ou le début ; None : l'endroit le plus
    /// riche en mots trouvés. Rend aussi ce qui le précède (UTF-16).
    fn extraire(&self, texte: &str, max: usize, fin: Option<bool>, trouve: &impl Fn(u32) -> bool) -> (Extrait, usize) {
        let places = self.places_trouvees(texte, trouve);
        let mut bornes = 0..texte.len();
        if texte.chars().nth(max).is_some() {
            let avancer = |d: usize, n: usize| texte[d..].char_indices().nth(n).map_or(texte.len(), |(i, _)| d + i);
            let reculer = |f: usize, n: usize| texte[..f].char_indices().rev().take(n).last().map_or(f, |(i, _)| i);
            bornes = match fin {
                Some(true) => reculer(texte.len(), max)..texte.len(),
                Some(false) => 0..avancer(0, max),
                None => {
                    let riche = |d: usize| {
                        let f = avancer(d, max * 3 / 4);
                        places.iter().skip_while(|p| p.start < d).take_while(|p| p.end <= f).count()
                    };
                    // Un texte démesuré n'a pas à être essayé partout.
                    let mut d = 0;
                    let mut mieux = 0;
                    for p in places.iter().take(50) {
                        let n = riche(p.start);
                        if n > mieux {
                            (mieux, d) = (n, p.start);
                        }
                    }
                    let d = reculer(d, max / 4);
                    d..avancer(d, max)
                }
            };
            // Aux mots entiers, s'il y a un espace tout près.
            if bornes.start > 0 {
                let e = texte[bornes.clone()].char_indices().take(30).find(|(_, c)| c.is_whitespace());
                bornes.start += e.map_or(0, |(i, c)| i + c.len_utf8());
            }
            if bornes.end < texte.len() {
                let e = texte[bornes.clone()].char_indices().rev().take(30).find(|(_, c)| c.is_whitespace());
                bornes.end = e.map_or(bornes.end, |(i, _)| bornes.start + i);
            }
        }
        let dedans: Vec<_> = places.into_iter().filter(|p| p.start >= bornes.start && p.end <= bornes.end).map(|p| p.start - bornes.start..p.end - bornes.start).collect();
        let e = Extrait { morceaux: couper(&texte[bornes.clone()], &dedans), coupe: (bornes.start > 0, bornes.end < texte.len()) };
        (e, texte[..bornes.start].encode_utf16().count())
    }
}

fn couper(texte: &str, places: &[std::ops::Range<usize>]) -> Morceaux {
    let mut v = Vec::new();
    let mut ici = 0;
    for p in places {
        if p.start > ici {
            v.push((texte[ici..p.start].to_string(), false));
        }
        v.push((texte[p.clone()].to_string(), true));
        ici = p.end;
    }
    if ici < texte.len() {
        v.push((texte[ici..].to_string(), false));
    }
    v
}

/// Note de 0 à 1,5 environ du titre, et des passages (les meilleurs d'abord, deux passages voisins n'en
/// faisant qu'un). `voix` : intervenants gardés.
fn noter(m: &Reunion, cherches: &[Cherche], voix: Option<&[bool]>) -> (f32, Vec<(f32, u32)>) {
    let total: f32 = cherches.iter().map(|c| c.valeur).sum();
    if cherches.is_empty() || total <= 0.0 {
        return (0.0, Vec::new());
    }
    let titre: Vec<f32> = cherches
        .iter()
        .map(|c| c.formes.iter().filter(|(id, _)| m.titre_mots.contains(id)).map(|f| f.1).fold(0.0, f32::max))
        .collect();
    let note_titre = cherches.iter().zip(&titre).map(|(c, t)| c.valeur * t).sum::<f32>() / total;

    let mut touches: Vec<Touche> = Vec::new();
    for (terme, c) in cherches.iter().enumerate() {
        for (id, qualite) in &c.formes {
            touches.extend(m.places(*id).iter().map(|p| Touche { position: *p, segment: 0, terme, qualite: *qualite }));
        }
    }
    touches.sort_unstable_by_key(|t| t.position);
    let mut s = 0;
    for t in &mut touches {
        while m.segments.get(s + 1).is_some_and(|x| x.position <= t.position) {
            s += 1;
        }
        t.segment = s as u32;
    }

    // Segments à noter : ceux où un mot est dit ; pour une personne, ses phrases toutes proches.
    let mut candidats: Vec<u32> = Vec::new();
    for t in &touches {
        let (de, a) = if voix.is_some() { (t.segment.saturating_sub(2), t.segment + 2) } else { (t.segment, t.segment) };
        for k in de.max(candidats.last().map_or(0, |c| c + 1))..=a.min(m.segments.len() as u32 - 1) {
            candidats.push(k);
        }
    }
    let mut premiere = 0;
    let mut notes: Vec<(f32, u32)> = Vec::new();
    for k in candidats {
        let seg = &m.segments[k as usize];
        if voix.is_some_and(|v| !v.get(seg.voix as usize).copied().unwrap_or(false)) {
            continue;
        }
        while touches.get(premiere).is_some_and(|t| t.segment + 2 < k) {
            premiere += 1;
        }
        let proches = touches[premiere..].iter().take_while(|t| t.segment <= k + 2);
        let (mut vaut, mut colle, mut fois) = ([0f32; TERMES_MAX], [0f32; TERMES_MAX], 0u32);
        let mut derniere: Option<&Touche> = None;
        for t in proches {
            // Dit juste avant ou juste après : compte aussi, mais moins.
            let loin = [1.0, 0.45, 0.25][t.segment.abs_diff(k) as usize];
            vaut[t.terme] = vaut[t.terme].max(t.qualite * loin);
            fois += u32::from(t.segment == k);
            if let Some(d) = derniere.filter(|d| d.terme != t.terme) {
                let pres = (loin * t.qualite.min(d.qualite)) / (1.0 + (t.position - d.position).saturating_sub(1) as f32 / 5.0);
                colle[t.terme] = colle[t.terme].max(pres);
                colle[d.terme] = colle[d.terme].max(pres);
            }
            derniere = Some(t);
        }
        let (mut note, mut couvert) = (0.0, 0.0);
        for (i, c) in cherches.iter().enumerate() {
            note += c.valeur * (vaut[i].max(titre[i] * 0.3) + 0.35 * colle[i]);
            couvert += if vaut[i] > 0.0 { c.valeur } else { 0.0 };
        }
        // « Oui, le devis. » en dit moins qu'une phrase entière.
        let dense = 0.8 + 0.2 * (f32::from(seg.pleins) / 6.0).min(1.0) + 0.03 * fois.min(4) as f32;
        notes.push((note / total * (0.4 + 0.6 * couvert / total) * dense, k));
    }
    notes.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut pris = vec![false; m.segments.len()];
    notes.retain(|(_, k)| {
        let k = *k as usize;
        let libre = !pris[k];
        if libre {
            pris[k.saturating_sub(1)..(k + 2).min(m.segments.len())].fill(true);
        }
        libre
    });
    (note_titre, notes)
}

/// Sous-commande `reunions-chercher` : lit tout le dossier, puis affiche les passages. Rend 1 si rien
/// n'est trouvé.
pub fn commande(question: &str, dossier: Option<std::path::PathBuf>) -> anyhow::Result<i32> {
    // Lecture seule : une configuration abîmée n'est pas remplacée ici.
    let choisi = || {
        let t = std::fs::read_to_string(crate::config::config_path().ok()?).ok()?;
        crate::config::Config::from_toml_str(&t).ok()?.0.meeting.output_dir
    };
    let racine = dossier.unwrap_or_else(|| super::output::meetings_root(choisi().as_deref()));
    if !racine.is_dir() {
        anyhow::bail!("dossier introuvable : {}", racine.display());
    }
    let t = std::time::Instant::now();
    let mut index = Index::default();
    index.balayer(&racine);
    while index.a_lire() > 0 {
        index.lire_un_lot();
    }
    let lu = t.elapsed();
    let t = std::time::Instant::now();
    let r = index.chercher(1, question, &[], chrono::Local::now().date_naive());
    println!("{}", afficher(&r));
    eprintln!("{} réunions lues en {} ms, recherche en {:.1} ms", index.reunions().count(), lu.as_millis(), t.elapsed().as_secs_f64() * 1000.0);
    Ok(i32::from(r.reunions.is_empty()))
}

/// Réponse en texte ; les mots trouvés sont entre crochets.
fn afficher(r: &Reponse) -> String {
    let texte = |m: &Morceaux| m.iter().map(|(t, on)| if *on { format!("[{t}]") } else { t.clone() }).collect::<String>();
    let extrait = |e: &Extrait| format!("{}{}{}", if e.coupe.0 { "… " } else { "" }, texte(&e.morceaux), if e.coupe.1 { " …" } else { "" });
    if r.vague {
        return "Ajoutez un mot plus précis, comme « devis » ou un nom.".into();
    }
    let mut s = String::new();
    if !r.filtres.is_empty() {
        s += &format!("Seulement : {}\n", r.filtres.join(", "));
    }
    if !r.absents.is_empty() {
        s += &format!("Mot introuvable : {}\n", r.absents.join(", "));
    }
    if r.ignorees > 0 {
        s += &format!("Comptes rendus non lus : {}\n", r.ignorees);
    }
    if r.reunions.is_empty() {
        return s + "Aucun passage trouvé.";
    }
    s += &format!("Passages : {} ; réunions : {}\n", r.passages, r.trouvees);
    for g in &r.reunions {
        s += &format!("\n{} ({})\n", texte(&g.titre), g.quand);
        for p in &g.passages {
            for (v, signe) in [(&p.avant, " "), (&None, ">"), (&p.apres, " ")] {
                match v {
                    Some(v) => s += &format!("  {signe}       {} : {}\n", v.qui, extrait(&v.texte)),
                    None if signe == ">" => s += &format!("  > {} {} : {}\n", p.heure, p.qui, extrait(&p.texte)),
                    None => {}
                }
            }
        }
    }
    s
}

//! Mesure du résumé sur des réunions inventées : faits trouvés, faits inventés, durée.
//!
//! Chaque cas a deux fichiers : `nom.txt` (une ligne « Personne: paroles » par prise de parole) et
//! `nom.json` (les faits attendus). Un fait est reconnu par ses mots : tous ceux de `mots` doivent être
//! dans l'élément, « a|b » voulant dire « a ou b ».

use super::{redaction, Element, Replique, Resume};
use serde::Deserialize;
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Deserialize)]
pub struct Fait {
    pub mots: Vec<String>,
    /// Personnes possibles (« a|b »), pour une action.
    #[serde(default)]
    pub qui: String,
    /// Mots permis dans l'échéance ; vide : aucune échéance n'a été dite.
    #[serde(default)]
    pub echeance: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Attendu {
    pub titre: String,
    pub decisions: Vec<Fait>,
    pub actions: Vec<Fait>,
    pub questions: Vec<Fait>,
    pub points: Vec<Fait>,
    /// Vrais, mais pas indispensables : ni comptés comme trouvés, ni comme inventés.
    pub admis_decisions: Vec<Fait>,
    pub admis_actions: Vec<Fait>,
    /// Mots qui, réunis dans une décision, une action ou une phrase du résumé, disent une chose fausse.
    pub interdits: Vec<Vec<String>>,
}

pub struct Cas {
    pub nom: String,
    pub repliques: Vec<Replique>,
    pub attendu: Attendu,
}

pub fn lire(dossier: &Path) -> Result<Vec<Cas>, String> {
    let mut noms: Vec<_> = std::fs::read_dir(dossier)
        .map_err(|e| format!("{} : {e}", dossier.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
        .collect();
    noms.sort();
    noms.into_iter()
        .map(|p| {
            let nom = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let texte = std::fs::read_to_string(&p).map_err(|e| format!("{nom} : {e}"))?;
            let json = std::fs::read_to_string(p.with_extension("json")).map_err(|e| format!("{nom} : {e}"))?;
            let attendu = serde_json::from_str(&json).map_err(|e| format!("{nom} : {e}"))?;
            Ok(Cas { nom, repliques: repliques(&texte), attendu })
        })
        .collect()
}

pub fn repliques(texte: &str) -> Vec<Replique> {
    texte.lines().filter_map(|l| l.split_once(": ")).map(|(q, t)| Replique { qui: q.trim().into(), texte: t.trim().into() }).collect()
}

/// Toutes les réunions l'une derrière l'autre, `fois` fois : une très longue réunion, pour la durée.
pub fn bout_a_bout(cas: &[Cas], fois: usize) -> Vec<Replique> {
    (0..fois).flat_map(|_| cas.iter().flat_map(|c| c.repliques.iter().cloned())).collect()
}

fn simple(t: &str) -> String {
    let t: String = t.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    // « 2 500 » et « 2500 » se valent.
    let mut out = String::new();
    let l: Vec<char> = t.chars().collect();
    for (i, c) in l.iter().enumerate() {
        let entre = *c == ' ' && i > 0 && l[i - 1].is_ascii_digit() && l[i + 1..].iter().take_while(|x| x.is_ascii_digit()).count() == 3;
        if !entre {
            out.push(*c);
        }
    }
    out
}

fn contient(texte: &str, mots: &[String]) -> bool {
    let t = simple(texte);
    mots.iter().all(|m| m.split('|').any(|x| t.contains(&simple(x))))
}

#[derive(Debug, Clone, Default)]
pub struct Note {
    pub decisions: (usize, usize),
    pub actions: (usize, usize),
    pub questions: (usize, usize),
    pub points: (usize, usize),
    /// Décisions et actions qui ne correspondent à rien, ou avec une personne ou une échéance fausse.
    pub inventes: Vec<String>,
    /// Phrases (toutes rubriques) qui réunissent des mots interdits.
    pub interdits: Vec<String>,
    /// Actions dont la personne attendue est donnée.
    pub personnes: (usize, usize),
    pub echeances: (usize, usize),
}

/// Chaque attendu est trouvé s'il est dans une des phrases données.
fn trouves(attendus: &[Fait], phrases: &[&str]) -> (usize, usize) {
    (attendus.iter().filter(|f| phrases.iter().any(|p| contient(p, &f.mots))).count(), attendus.len())
}

pub fn noter(a: &Attendu, r: &Resume) -> Note {
    fn textes(l: &[Element]) -> Vec<&str> {
        l.iter().map(|e| e.texte.as_str()).collect()
    }
    let actions: Vec<&str> = r.actions.iter().map(|x| x.texte.as_str()).collect();
    let mut n = Note {
        decisions: trouves(&a.decisions, &textes(&r.decisions)),
        actions: trouves(&a.actions, &actions),
        questions: trouves(&a.questions, &textes(&r.questions)),
        points: trouves(&a.points, &textes(&r.points)),
        personnes: (0, a.actions.len()),
        echeances: (0, a.actions.iter().filter(|x| !x.echeance.is_empty()).count()),
        ..Default::default()
    };
    for d in &r.decisions {
        if !a.decisions.iter().chain(&a.admis_decisions).any(|f| contient(&d.texte, &f.mots)) {
            n.inventes.push(format!("décision : {}", d.texte));
        }
    }
    for x in &r.actions {
        let possibles: Vec<&Fait> = a.actions.iter().filter(|f| contient(&x.texte, &f.mots)).collect();
        let montre = format!("{} | {} | {}", x.texte, x.personne.as_deref().unwrap_or("-"), x.echeance.as_deref().unwrap_or("-"));
        if possibles.is_empty() {
            if !a.admis_actions.iter().any(|f| contient(&x.texte, &f.mots)) {
                n.inventes.push(format!("action : {montre}"));
            }
            continue;
        }
        let qui = |f: &Fait| x.personne.as_deref().is_none_or(|p| f.qui.split('|').any(|q| simple(q) == simple(p)));
        let quand = |f: &Fait| {
            x.echeance.as_deref().is_none_or(|e| {
                let permis = simple(&f.echeance);
                simple(e).split(' ').all(|m| permis.split(' ').any(|p| p == m) || ["le", "pour", "avant", "au", "plus", "tard", "d", "ici", "la"].contains(&m))
            })
        };
        if !possibles.iter().any(|f| qui(f) && quand(f)) {
            n.inventes.push(format!("action, personne ou échéance fausse : {montre}"));
        }
    }
    // Une fois par tâche attendue, même si elle a été relevée deux fois.
    for f in &a.actions {
        let siennes: Vec<_> = r.actions.iter().filter(|x| contient(&x.texte, &f.mots)).collect();
        n.personnes.0 += usize::from(siennes.iter().any(|x| x.personne.as_deref().is_some_and(|p| f.qui.split('|').any(|q| simple(q) == simple(p)))));
        n.echeances.0 += usize::from(!f.echeance.is_empty() && siennes.iter().any(|x| x.echeance.is_some()));
    }
    let toutes = textes(&r.resume).into_iter().chain(textes(&r.decisions)).chain(actions).chain(textes(&r.points));
    n.interdits = toutes.filter(|t| a.interdits.iter().any(|m| contient(t, m))).map(str::to_string).collect();
    n
}

/// Rapport d'un passage sur tous les cas.
pub fn mesurer(cas: &[Cas], reglages: redaction::Reglages, m: &mut dyn redaction::Modele, detail: bool, dire: &mut dyn FnMut(&str)) -> Result<(), String> {
    let mut total = Note::default();
    let mut duree = Duration::ZERO;
    dire("| Réunion | Décisions | Actions | Personnes | Échéances | Questions | Points | Inventés | Interdits | Durée |");
    dire("|---|---|---|---|---|---|---|---|---|---|");
    let sur = |x: (usize, usize)| format!("{}/{}", x.0, x.1);
    let mut notes = Vec::new();
    let mut ligne = |nom: &str, n: &Note, d: Duration| {
        dire(&format!(
            "| {nom} | {} | {} | {} | {} | {} | {} | {} | {} | {:.1} s |",
            sur(n.decisions), sur(n.actions), sur(n.personnes), sur(n.echeances), sur(n.questions), sur(n.points), n.inventes.len(), n.interdits.len(), d.as_secs_f64()
        ))
    };
    for c in cas {
        let t = Instant::now();
        let mut s = redaction::Suivi::default();
        let r = match redaction::rediger(&c.repliques, reglages, m, &mut s) {
            Ok(r) => r,
            Err(redaction::Erreur::TropCourte) => Resume::default(),
            Err(e) => return Err(format!("{} : {e}", c.nom)),
        };
        let d = t.elapsed();
        duree += d;
        let n = noter(&c.attendu, &r);
        ligne(&c.nom, &n, d);
        for (t, x) in [
            (&mut total.decisions, n.decisions),
            (&mut total.actions, n.actions),
            (&mut total.personnes, n.personnes),
            (&mut total.echeances, n.echeances),
            (&mut total.questions, n.questions),
            (&mut total.points, n.points),
        ] {
            t.0 += x.0;
            t.1 += x.1;
        }
        total.inventes.extend(n.inventes.clone());
        total.interdits.extend(n.interdits.clone());
        notes.push((c, r, n, s.retires));
    }
    ligne("Total", &total, duree);
    if !detail {
        return Ok(());
    }
    for (c, r, n, retires) in notes {
        dire(&format!("\n===== {}", c.nom));
        let mut liste = |titre: &str, l: &[Element]| {
            for e in l {
                dire(&format!("{titre} : {} {:?}", e.texte, e.passages.iter().map(|p| p + 1).collect::<Vec<_>>()));
            }
        };
        liste("résumé", &r.resume);
        liste("point", &r.points);
        liste("décision", &r.decisions);
        liste("question", &r.questions);
        for a in &r.actions {
            dire(&format!("action : {} | {} | {} {:?}", a.texte, a.personne.as_deref().unwrap_or("-"), a.echeance.as_deref().unwrap_or("-"), a.passages.iter().map(|p| p + 1).collect::<Vec<_>>()));
        }
        for (quoi, l) in [("  retiré", &retires), ("  INVENTÉ", &n.inventes), ("  INTERDIT", &n.interdits)] {
            for x in l {
                dire(&format!("{quoi} : {x}"));
            }
        }
        for (quoi, attendus, l) in [
            ("décision", &c.attendu.decisions, r.decisions.iter().map(|e| e.texte.as_str()).collect::<Vec<_>>()),
            ("action", &c.attendu.actions, r.actions.iter().map(|e| e.texte.as_str()).collect()),
            ("question", &c.attendu.questions, r.questions.iter().map(|e| e.texte.as_str()).collect()),
        ] {
            for f in attendus.iter().filter(|f| !l.iter().any(|p| contient(p, &f.mots))) {
                dire(&format!("  manque : {quoi} {:?}", f.mots));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resume::Action;

    /// Les réunions versionnées sont lisibles, et leurs faits attendus viennent bien du texte.
    #[test]
    fn reunions_de_mesure() {
        let cas = lire(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/resume")).unwrap();
        assert!(cas.len() >= 9);
        for c in &cas {
            let tout = c.repliques.iter().map(|r| r.texte.as_str()).collect::<Vec<_>>().join(" ");
            for f in c.attendu.actions.iter() {
                for q in f.qui.split('|') {
                    assert!(c.repliques.iter().any(|r| r.qui == q), "{} : {q}", c.nom);
                }
                for m in simple(&f.echeance).split_whitespace() {
                    assert!(m == "pour" || simple(&tout).contains(m), "{} : {m}", c.nom);
                }
            }
        }
    }

    #[test]
    fn notes_justes() {
        let f = |mots: &[&str], qui: &str, e: &str| Fait { mots: mots.iter().map(|m| m.to_string()).collect(), qui: qui.into(), echeance: e.into() };
        let a = Attendu {
            titre: String::new(),
            decisions: vec![f(&["brochure", "2500"], "", "")],
            actions: vec![f(&["salle|devis"], "Ana", "demain matin")],
            questions: vec![],
            points: vec![],
            admis_decisions: vec![],
            admis_actions: vec![],
            interdits: vec![vec!["million".into()]],
        };
        let e = |t: &str| Element { texte: t.into(), passages: vec![0] };
        let act = |q: &str, d: &str| Action { texte: "Relancer la salle".into(), personne: Some(q.into()), echeance: Some(d.into()), passages: vec![0] };
        let mut r = Resume { decisions: vec![e("Tirer 2 500 brochures")], actions: vec![act("Ana", "demain")], ..Default::default() };
        let n = noter(&a, &r);
        assert_eq!((n.decisions, n.actions, n.personnes, n.echeances, n.inventes.len()), ((1, 1), (1, 1), (1, 1), (1, 1), 0));
        r.decisions.push(e("Payer un million"));
        r.actions = vec![act("Paul", "demain"), act("Ana", "lundi")];
        let n = noter(&a, &r);
        assert_eq!((n.inventes.len(), n.interdits.len()), (3, 1));
    }
}

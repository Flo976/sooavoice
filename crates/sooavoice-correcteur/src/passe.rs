//! La passe sans modèle (contrat §3, étape 1) : remplacements, rapprochement prudent vers le
//! vocabulaire, hésitations et doublons. Elle se fait phrase par phrase et chaque étape n'est
//! gardée que si le gardien l'accepte : sa sortie passe toujours le gardien.

use crate::garde::{verifier, Vocab};
use crate::jetons::{self, joindre, Genre, Jeton};
use crate::lexique::*;
use crate::phrases;

/// Corrige un texte sans modèle, phrase par phrase.
pub fn passe(texte: &str, vocab: &Vocab) -> String {
    phrases::decouper(texte)
        .into_iter()
        .map(|p| format!("{}{}", corriger_phrase(&p.texte, vocab), p.separateur))
        .collect()
}

/// Corrige une phrase : chaque étape n'est gardée que si le gardien accepte le résultat.
pub fn corriger_phrase(source: &str, vocab: &Vocab) -> String {
    if source.trim().is_empty() {
        return source.to_string();
    }
    let etapes: [&dyn Fn(&str) -> String; 4] =
        [&|t| remplacer(t, vocab), &|t| rapprocher(t, vocab), &retirer_hesitations, &retirer_doublons];
    let mut courant = source.to_string();
    for etape in etapes {
        let suivant = etape(&courant);
        if suivant != courant && verifier(source, &suivant, vocab).est_accepte() {
            courant = suivant;
        }
    }
    courant
}

/// Applique les paires « mal transcrit → bonne forme » : mot entier, casse ignorée, la plus
/// longue règle d'abord, une seule passe (un remplacement n'est jamais remplacé à nouveau).
pub fn remplacer(texte: &str, vocab: &Vocab) -> String {
    let mut regles: Vec<(Vec<char>, &str)> = vocab
        .paires()
        .iter()
        .map(|p| (p.mal.chars().map(minuscule).collect::<Vec<char>>(), p.bon.as_str()))
        .filter(|(r, _)| !r.is_empty())
        .collect();
    regles.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    let cs: Vec<char> = texte.chars().collect();
    let bas: Vec<char> = cs.iter().copied().map(minuscule).collect();
    let mut out = String::with_capacity(texte.len());
    let mut i = 0;
    while i < cs.len() {
        let debut_mot = i == 0 || !cs[i - 1].is_alphanumeric() || !cs[i].is_alphanumeric();
        let regle = if debut_mot {
            regles.iter().find(|(r, _)| {
                let k = r.len();
                i + k <= cs.len()
                    && bas[i..i + k] == r[..]
                    && (i + k == cs.len() || !cs[i + k].is_alphanumeric() || !r[k - 1].is_alphanumeric())
            })
        } else {
            None
        };
        match regle {
            Some((r, bon)) => {
                out.push_str(bon);
                i += r.len();
            }
            None => {
                out.push(cs[i]);
                i += 1;
            }
        }
    }
    out
}

fn minuscule(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Rapproche une transcription proche d'une forme du vocabulaire (« cloud code » →
/// « Claude Code »). Prudent : jamais depuis un mot courant ni depuis un mot du vocabulaire,
/// première lettre identique, au plus une lettre sur cinq de différence, pas d'ex æquo.
pub fn rapprocher(texte: &str, vocab: &Vocab) -> String {
    let js = jetons::decouper(texte);
    let colle = |j: Option<&Jeton>| j.is_some_and(|j| matches!(j.genre, Genre::Apos | Genre::Trait));
    let mut out = String::with_capacity(texte.len());
    let mut curseur = 0;
    let mut k = 0;
    while k < js.len() {
        let mut fait = false;
        if js[k].est_mot() && !colle(k.checked_sub(1).and_then(|p| js.get(p))) {
            for w in (1..=3).rev() {
                if k + w > js.len() {
                    continue;
                }
                let fen = &js[k..k + w];
                let espaces = (0..w - 1).all(|x| {
                    fen[x].fin < fen[x + 1].debut && texte[fen[x].fin..fen[x + 1].debut].chars().all(char::is_whitespace)
                });
                if !fen.iter().all(Jeton::est_mot) || !espaces || colle(js.get(k + w)) {
                    continue;
                }
                if let Some(forme) = meilleure_forme(fen, vocab) {
                    out.push_str(&texte[curseur..fen[0].debut]);
                    out.push_str(forme);
                    curseur = fen[w - 1].fin;
                    k += w;
                    fait = true;
                    break;
                }
            }
        }
        if !fait {
            k += 1;
        }
    }
    out.push_str(&texte[curseur..]);
    out
}

fn meilleure_forme<'v>(fen: &[Jeton], vocab: &'v Vocab) -> Option<&'v str> {
    let aff = joindre(fen);
    let cle = aff.to_lowercase();
    if let Some(f) = vocab.formes().iter().find(|f| f.cle == cle) {
        // Déjà du vocabulaire : on ne fait que remettre la casse.
        return (f.affichage != aff && capitaliser(&f.affichage) != aff).then_some(f.texte.as_str());
    }
    if fen.len() == 1 && vocab.est_mot(&fen[0].texte) {
        return None;
    }
    if fen.iter().all(|j| dans(COMMUNS, &j.bas())) {
        return None;
    }
    let ns = norme(&aff);
    let ls = ns.chars().count();
    let mut meilleur: Option<(usize, &Forme)> = None;
    let mut ex_aequo = false;
    for f in vocab.formes() {
        let lf = f.norme.chars().count();
        if lf < 4 || ls.abs_diff(lf) > 2 || ns.chars().next() != f.norme.chars().next() {
            continue;
        }
        let seuil = if lf <= 5 { 1 } else { (lf / 5).max(1) };
        let d = distance_str(&ns, &f.norme);
        if d > seuil {
            continue;
        }
        match meilleur {
            Some((dm, fm)) if d == dm && fm.cle != f.cle => ex_aequo = true,
            Some((dm, _)) if d >= dm => {}
            _ => {
                meilleur = Some((d, f));
                ex_aequo = false;
            }
        }
    }
    if ex_aequo {
        return None;
    }
    meilleur.map(|(_, f)| f.texte.as_str())
}

use crate::garde::Forme;

/// Retire euh, heu, hum (avec la virgule qui les accompagne) ; jamais « ben » ni « bah ».
pub fn retirer_hesitations(texte: &str) -> String {
    let js = jetons::decouper(texte);
    let mut plages = Vec::new();
    let mut majuscules = Vec::new();
    for k in 0..js.len() {
        let j = &js[k];
        if !j.est_mot() || !dans(HESITATIONS, &j.bas()) {
            continue;
        }
        let prec = k.checked_sub(1).map(|p| &js[p]);
        let suiv = js.get(k + 1);
        if [prec, suiv].iter().flatten().any(|x| matches!(x.genre, Genre::Apos | Genre::Trait)) {
            continue;
        }
        let virgule = |x: Option<&Jeton>| x.is_some_and(|x| x.texte == ",");
        let avant = |p: Option<&Jeton>| match p {
            Some(p) if p.texte == "," => (p.debut, j.fin),
            Some(p) => (p.fin, j.fin),
            None => (j.debut, suiv.map_or(j.fin, |s| s.debut)),
        };
        // Hésitation entre deux virgules (« que ce soit, hum, nécessaire ») : la virgule qui la
        // suit part aussi (« que ce soit nécessaire »), sauf après un marqueur de discours
        // (« Bon, euh, on y va » → « Bon, on y va ») ou contre un nom propre possible.
        let encadree = virgule(prec) && virgule(suiv);
        let gauche = js[..k].iter().rev().find(|x| x.texte != "," && !(x.est_mot() && dans(HESITATIONS, &x.bas())));
        let droite = js[k + 1..].iter().find(|x| x.texte != "," && !(x.est_mot() && dans(HESITATIONS, &x.bas())));
        let propre = |x: &Jeton| x.est_mot() && majuscule_initiale(&x.texte) && !x.debut_phrase;
        let fusion = encadree
            && gauche.is_some_and(|g| g.est_mot() && !dans(MARQUEURS_DISCOURS, &g.bas()) && !propre(g))
            && droite.is_some_and(|d| d.est_mot() && !propre(d));
        let plage = match suiv {
            Some(s) if fusion => (prec.map_or(j.debut, |p| p.debut), s.fin),
            Some(_) if virgule(suiv) => (j.debut, js.get(k + 2).map_or(texte.len(), |m| m.debut)),
            Some(s) if s.genre == Genre::Ponct => avant(prec),
            Some(s) => (j.debut, s.debut),
            None => avant(prec),
        };
        if j.debut_phrase && majuscule_initiale(&j.texte) {
            if let Some(m) = js[k + 1..].iter().find(|m| m.est_mot() && m.debut >= plage.1 && !dans(HESITATIONS, &m.bas())) {
                majuscules.push(m.debut);
            }
        }
        plages.push(plage);
    }
    retirer(texte, &plages, &majuscules)
}

/// Retire un mot répété juste à côté (« je je »), sauf « nous nous », « vous vous » et les nombres.
pub fn retirer_doublons(texte: &str) -> String {
    let js = jetons::decouper(texte);
    let colle = |j: Option<&Jeton>| j.is_some_and(|j| matches!(j.genre, Genre::Apos | Genre::Trait));
    let mut plages = Vec::new();
    for k in 0..js.len().saturating_sub(1) {
        let (a, b) = (&js[k], &js[k + 1]);
        let blanc = &texte[a.fin..b.debut];
        let ba = a.bas();
        if a.est_mot()
            && b.est_mot()
            && !blanc.is_empty()
            && blanc.chars().all(char::is_whitespace)
            && !blanc.contains('\n')
            && ba == b.bas()
            && !dans(DOUBLONS_PERMIS, &ba)
            && !ba.chars().any(|c| c.is_ascii_digit())
            && valeur_nombre(&ba).is_none()
            && !colle(k.checked_sub(1).and_then(|p| js.get(p)))
            && !colle(js.get(k + 2))
        {
            plages.push((a.fin, b.fin));
        }
    }
    retirer(texte, &plages, &[])
}

/// Retire les plages d'octets et met en majuscule les caractères aux positions données.
fn retirer(texte: &str, plages: &[(usize, usize)], majuscules: &[usize]) -> String {
    let mut out = String::with_capacity(texte.len());
    for (b, c) in texte.char_indices() {
        if plages.iter().any(|&(d, f)| b >= d && b < f) {
            continue;
        }
        if majuscules.contains(&b) {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocab() -> Vocab {
        Vocab::new(["Claude Code", "Sooavoice", "Claude", "Claudia", "Codex"], [("amboarny", "Amboary")])
    }

    #[test]
    fn remplacements() {
        let v = Vocab::new(Vec::<String>::new(), [("cloud", "Cloud"), ("cloud code", "Claude Code"), ("a b", "b c"), ("b c", "X")]);
        assert_eq!(remplacer("j'utilise CLOUD CODE et cloud", &v), "j'utilise Claude Code et Cloud");
        assert_eq!(remplacer("cloudy cloud", &v), "cloudy Cloud");
        // Une seule passe : « b c » produit par une règle n'est pas remplacé à nouveau.
        assert_eq!(remplacer("a b", &v), "b c");
        assert_eq!(remplacer("l'amboarny", &vocab()), "l'Amboary");
    }

    #[test]
    fn rapprochement() {
        let v = vocab();
        assert_eq!(rapprocher("j'utilise cloud code tous les jours", &v), "j'utilise Claude Code tous les jours");
        assert_eq!(rapprocher("Soavoice marche bien", &v), "Sooavoice marche bien");
        assert_eq!(rapprocher("j'utilise claude code", &v), "j'utilise Claude Code");
        // Jamais depuis un mot courant ni depuis un mot du vocabulaire.
        assert_eq!(rapprocher("le code marche", &v), "le code marche");
        assert_eq!(rapprocher("Claude est là", &v), "Claude est là");
        assert_eq!(rapprocher("Claudia est là", &v), "Claudia est là");
        // Trop loin.
        assert_eq!(rapprocher("le croissant est bon", &v), "le croissant est bon");
    }

    #[test]
    fn hesitations_et_doublons() {
        assert_eq!(retirer_hesitations("euh je viens"), "je viens");
        assert_eq!(retirer_hesitations("Euh, je viens."), "Je viens.");
        assert_eq!(retirer_hesitations("Euh, euh, je reprends."), "Je reprends.");
        assert_eq!(retirer_hesitations("je viens, euh, demain"), "je viens demain");
        assert_eq!(retirer_hesitations("que ce soit, hum, nécessaire"), "que ce soit nécessaire");
        assert_eq!(retirer_hesitations("on pourrait, euh, euh, ajouter"), "on pourrait ajouter");
        assert_eq!(retirer_hesitations("Bon, euh, on fait le point."), "Bon, on fait le point.");
        assert_eq!(retirer_hesitations("Alors, euh, euh, la réunion"), "Alors, la réunion");
        assert_eq!(retirer_hesitations("j'ai vu Paul, euh, Marie"), "j'ai vu Paul, Marie");
        // « ben », « bah » portent une nuance de ton : ils restent.
        assert_eq!(retirer_hesitations("Bah oui, c'est prévu."), "Bah oui, c'est prévu.");
        assert_eq!(retirer_hesitations("et ben je viens"), "et ben je viens");
        assert_eq!(retirer_hesitations("je viens, euh."), "je viens.");
        assert_eq!(retirer_hesitations("je viens euh"), "je viens");
        assert_eq!(retirer_hesitations("bon alors je viens"), "bon alors je viens");
        assert_eq!(retirer_doublons("je je viens"), "je viens");
        assert_eq!(retirer_doublons("le le le chat"), "le chat");
        assert_eq!(retirer_doublons("nous nous voyons"), "nous nous voyons");
        assert_eq!(retirer_doublons("deux deux"), "deux deux");
    }

    #[test]
    fn passe_complete() {
        let v = vocab();
        assert_eq!(passe("euh je je viens demain", &v), "je viens demain");
        assert_eq!(passe("j'utilise cloud code tous les jours. Soavoice marche bien.", &v),
            "j'utilise Claude Code tous les jours. Sooavoice marche bien.");
        assert_eq!(passe("Il a dit amboarny.", &v), "Il a dit Amboary.");
        assert_eq!(passe("Nous nous sommes vus.", &v), "Nous nous sommes vus.");
        assert_eq!(passe("  Euh, bonjour.\n\nje je pars ", &v), "  Bonjour.\n\nje pars ");
    }

    #[test]
    fn la_sortie_passe_le_gardien() {
        let v = vocab();
        let entrees = [
            "euh je je viens demain",
            "Euh, je viens demain.",
            "j'utilise cloud code tous les jours",
            "Soavoice marche bien, euh, vraiment.",
            "il a dit amboarny hier soir",
            "je je je pense que que c'est bon",
            "bah on on va voir ce soir",
            "Nous nous sommes vus euh hier.",
            "Le code de Codex et le code de Claude.",
            "deux deux trois",
            "heu, heu, je sais pas.",
            "Tu viens ? Euh oui oui.",
            "Je pense pas que ce soit, hum, nécessaire.",
            "Bien, euh, passons au point suivant.",
            "Il est, euh, euh, trois heures.",
        ];
        for e in entrees {
            for p in phrases::decouper(e) {
                let sortie = corriger_phrase(&p.texte, &v);
                let verdict = verifier(&p.texte, &sortie, &v);
                assert!(verdict.est_accepte(), "{:?} → {sortie:?} : {verdict:?}", p.texte);
            }
        }
    }
}

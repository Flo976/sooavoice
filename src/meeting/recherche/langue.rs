//! Français simple pour la recherche : découpe en mots, racines, ressemblance. Aucun dictionnaire.

use std::collections::HashSet;
use std::sync::OnceLock;

/// Un mot plus long n'en est pas un.
const MOT_MAX: usize = 40;

/// Donne à `f` chaque mot de `texte` : sa place (octets) et sa forme sans accent ni majuscule. Les
/// apostrophes et les tirets séparent ; « 15 000 » est un seul nombre.
pub fn mots(texte: &str, mut f: impl FnMut(std::ops::Range<usize>, &str)) {
    let mut forme = String::new();
    let mut debut = 0;
    let mut fin = 0;
    let mut it = texte.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let accent_seul = ('\u{300}'..='\u{36f}').contains(&c);
        if c.is_alphanumeric() && c != 'ʼ' {
            if forme.is_empty() {
                debut = i;
            }
            plier(c, &mut forme);
            fin = i + c.len_utf8();
        } else if accent_seul && !forme.is_empty() {
            fin = i + c.len_utf8();
        } else if !forme.is_empty() {
            if matches!(c, ' ' | '\u{a0}' | '\u{202f}') && forme.bytes().all(|b| b.is_ascii_digit()) && suite_de_milliers(&texte[debut..i], &texte[i + c.len_utf8()..]) {
                continue;
            }
            rendre(&mut forme, debut..fin, &mut f);
        }
    }
    if !forme.is_empty() {
        rendre(&mut forme, debut..fin, &mut f);
    }
}

fn rendre(forme: &mut String, place: std::ops::Range<usize>, f: &mut impl FnMut(std::ops::Range<usize>, &str)) {
    if let Some((i, _)) = forme.char_indices().nth(MOT_MAX) {
        forme.truncate(i);
    }
    f(place, forme);
    forme.clear();
}

/// `avant` (un nombre d'un à trois chiffres, ou déjà groupé) est suivi d'exactement trois chiffres.
fn suite_de_milliers(avant: &str, apres: &str) -> bool {
    let tete = avant.bytes().take_while(u8::is_ascii_digit).count();
    let n = apres.bytes().take_while(u8::is_ascii_digit).count();
    (1..=3).contains(&tete) && n == 3 && !apres[3..].starts_with(char::is_alphanumeric)
}

fn plier(c: char, sortie: &mut String) {
    if c.is_ascii() {
        sortie.push(c.to_ascii_lowercase());
    } else {
        sortie.push_str(&crate::voicecmd::normalize(c.encode_utf8(&mut [0; 4])));
    }
}

/// Mots de `texte`, sans leur place.
pub fn formes(texte: &str) -> Vec<String> {
    let mut v = Vec::new();
    mots(texte, |_, f| v.push(f.to_string()));
    v
}

/// Mots sans intérêt pour chercher : jamais dans l'index.
const VIDES: &str = "a ai aie ait alors apres as assez au aucun aucune aujourd aura aurait aurais aux auxquels avaient avais avait \
    avant avec avez aviez avions avoir avons ayant beaucoup ben bien bon bonjour c ca car ce ceci cela celle celles celui cependant ces cet \
    cette ceux chaque chez ci comme comment d dans de deja depuis des desquels desormais donc dont du duquel elle elles en \
    encore enfin entre es est et etaient etais etait etant etc ete etes etre eu euh eux faire fais faisait fait faites faut font furent fut hein hop hui \
    ici il ils j jamais je jusqu jusque l la laquelle le lequel les lesquels leur leurs lors lorsque lui m ma mais me meme memes mes \
    moi moins mon n ne ni non nos notre nous oh ok on ont or ou ouais oui par parce pas pendant peu peut peuvent peux plus plutot pour \
    pourquoi pourrait pourra pouvait pouvez pouvoir pouvons presque puis puisque qu quand quant que quel quelle quelles quelque quelques quels \
    qui quoi quoique s sa sans se sera serait seront ses si sinon soi soient sois soit sommes son sont souvent sous suis sur t ta \
    tandis tant te tel telle telles tels tes toi ton toujours tous tout toute toutes tres trop tu un une va vais vas vers \
    veut veux voici voila vont vos votre vous vraiment vu y";

/// Tournures d'une question : cherchées seulement s'il n'y a rien d'autre.
const TOURNURES: &str = "dit dire dis disait disaient disent dites parle parler parles parlait parlent parlons parlez evoque evoquer \
    evoquait mentionne mentionner discute discuter discussion aborde aborder raconte raconter cherche chercher retrouve retrouver trouve \
    trouver montre montrer passage passages moment moments sujet sujets propos question questions reunion reunions compte rendu rendus \
    comptes concernant concerne combien chose choses truc trucs fois personne personnes quelqu rien savoir sais sait pense penser pensait \
    explique expliquer expliquait";

/// Mots d'une décision : utiles, mais rarement prononcés tels quels.
const DECISIONS: &str = "decide decider decidee decides decidees decision decisions conclu conclure conclusion conclusions convenu convenus prevu prevue prevus prevues";

fn liste(cellule: &'static OnceLock<HashSet<&'static str>>, mots: &'static str) -> &'static HashSet<&'static str> {
    cellule.get_or_init(|| mots.split_whitespace().collect())
}

/// Mot vide, ou lettre seule (« l'acompte »).
pub fn vide(m: &str) -> bool {
    static L: OnceLock<HashSet<&str>> = OnceLock::new();
    (m.len() == 1 && !m.as_bytes()[0].is_ascii_digit()) || liste(&L, VIDES).contains(m)
}

pub fn tournure(m: &str) -> bool {
    static L: OnceLock<HashSet<&str>> = OnceLock::new();
    liste(&L, TOURNURES).contains(m)
}

pub fn decision(m: &str) -> bool {
    static L: OnceLock<HashSet<&str>> = OnceLock::new();
    liste(&L, DECISIONS).contains(m)
}

/// Fins de mot retirées, et longueur gardée au moins. La plus longue d'abord.
const FINS: [(&str, usize); 26] = [
    ("issement", 4), ("eraient", 4), ("atrice", 4), ("ation", 4), ("ature", 4), ("aison", 4), ("ement", 3), ("ateur", 4), ("eront", 3), ("erait", 4),
    ("aient", 4), ("erai", 4), ("eron", 4), ("erez", 3), ("era", 4), ("ent", 4), ("ait", 4), ("ee", 3), ("er", 3), ("ez", 3), ("ir", 4), ("ai", 4),
    ("if", 4), ("ive", 4), ("e", 3), ("i", 5),
];

/// Racine approchée d'un mot plié : « factures », « facturer » et « facturation » ont la même.
pub fn racine(m: &str) -> String {
    if m.len() < 4 || !m.bytes().all(|b| b.is_ascii_lowercase()) {
        return m.to_string();
    }
    let mut r = if let Some(b) = m.strip_suffix("eaux") {
        format!("{b}eau")
    } else if let Some(b) = m.strip_suffix("aux").or_else(|| m.strip_suffix("ail")).filter(|b| b.len() >= 3) {
        format!("{b}al")
    } else if let Some(b) = m.strip_suffix("euse").or_else(|| m.strip_suffix("euses")).filter(|b| b.len() >= 3) {
        format!("{b}eu")
    } else if m.ends_with("eux") || m.ends_with("oux") {
        m[..m.len() - 1].to_string()
    } else if m.len() >= 5 && m.ends_with('s') && !m.ends_with("ss") {
        m[..m.len() - 1].to_string()
    } else {
        m.to_string()
    };
    if let Some(b) = r.strip_suffix("ail").filter(|b| b.len() >= 3) {
        r = format!("{b}al");
    }
    // Deux passes : « choisie » perd son « e », puis son « i ».
    for _ in 0..2 {
        match FINS.iter().find(|(f, garde)| r.ends_with(f) && r.len() >= f.len() + garde) {
            Some((f, _)) => r.truncate(r.len() - f.len()),
            None => break,
        }
        if !r.ends_with('i') {
            break;
        }
    }
    if r.ends_with('y') {
        r.pop();
        r.push('i');
    }
    sans_doubles(&r)
}

fn sans_doubles(s: &str) -> String {
    let mut r = String::with_capacity(s.len());
    for c in s.chars() {
        if !r.ends_with(c) || c.is_ascii_digit() {
            r.push(c);
        }
    }
    r
}

/// Son approché : « Kervadec » et « Kervadeck », « acompte » et « acconte » s'écrivent autrement mais
/// s'entendent pareil. Vide pour les mots courts et les nombres.
pub fn son(m: &str) -> String {
    if m.len() < 5 || !m.bytes().all(|b| b.is_ascii_lowercase()) {
        return String::new();
    }
    let mut s = m.to_string();
    for (a, b) in [("eau", "o"), ("au", "o"), ("ph", "f"), ("ch", "S"), ("th", "t"), ("h", ""), ("qu", "k"), ("q", "k"), ("mpt", "nt"), ("ce", "se"), ("ci", "si"), ("cy", "si"), ("ge", "je"), ("gi", "ji"), ("c", "k"), ("y", "i"), ("ai", "e"), ("ei", "e"), ("em", "an"), ("en", "an"), ("am", "an"), ("om", "on"), ("im", "in"), ("w", "v"), ("z", "s")] {
        s = s.replace(a, b);
    }
    let mut s = sans_doubles(&s);
    // Un « e » final fait entendre la consonne d'avant : « devise » n'est pas « devis ».
    let muet = ["e", "es"].iter().find(|f| s.len() >= 4 + f.len() && s.ends_with(*f)).map(|f| f.len());
    if let Some(n) = muet {
        s.truncate(s.len() - n);
        return s;
    }
    while s.len() > 4 && s.ends_with(['s', 't', 'd', 'x', 'p']) {
        s.pop();
    }
    s
}

/// Lettres à changer pour passer de `a` à `b` ; None au-delà de `max`. Mots pliés seulement.
pub fn ecart(a: &str, b: &str, max: usize) -> Option<usize> {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len().abs_diff(b.len()) > max || a.len() > MOT_MAX || b.len() > MOT_MAX {
        return None;
    }
    let mut ligne = [0u8; MOT_MAX + 1];
    for (j, x) in ligne.iter_mut().enumerate().take(b.len() + 1) {
        *x = j as u8;
    }
    for (i, ca) in a.iter().enumerate() {
        let mut diagonale = ligne[0];
        ligne[0] = i as u8 + 1;
        let mut mini = ligne[0];
        for (j, cb) in b.iter().enumerate() {
            let haut = ligne[j + 1];
            ligne[j + 1] = (diagonale + u8::from(ca != cb)).min(haut + 1).min(ligne[j] + 1);
            diagonale = haut;
            mini = mini.min(ligne[j + 1]);
        }
        if usize::from(mini) > max {
            return None;
        }
    }
    let d = usize::from(ligne[b.len()]);
    (d <= max).then_some(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoupe() {
        assert_eq!(formes("L'acompte : Été, ŒUVRE et compte-rendu !"), ["l", "acompte", "ete", "oeuvre", "et", "compte", "rendu"]);
        assert_eq!(formes("e\u{301}te\u{301}"), ["ete"], "accents écrits à part");
        assert_eq!(formes("15 000 euros, 1\u{202f}250\u{a0}000, 12 3000, en 2026 120 pages"), ["15000", "euros", "1250000", "12", "3000", "en", "2026", "120", "pages"]);
        let mut places = Vec::new();
        mots("à l'été", |p, _| places.push(p));
        assert_eq!(places, [0..2, 3..4, 5..10]);
        assert_eq!(formes(&"é".repeat(500))[0].len(), MOT_MAX);
        assert!(formes(" ,;!'’ ").is_empty());
    }

    #[test]
    fn mots_vides() {
        for m in ["est", "qu", "l", "sur", "avec", "etait"] {
            assert!(vide(m), "{m}");
        }
        for m in ["devis", "3", "15", "tva", "logo", "prix"] {
            assert!(!vide(m), "{m}");
        }
    }

    #[test]
    fn meme_racine() {
        for famille in [
            &["facture", "factures", "facturer", "facturation", "facturée"][..],
            &["relance", "relances", "relancer", "relancé", "relancera", "relancerons", "relancent"],
            &["paiement", "paiements", "payer", "payé", "paie"],
            &["travail", "travaux"],
            &["envoyer", "envoyé", "envoi", "envoie", "envois"],
            &["signature", "signatures", "signer", "signé"],
            &["hébergement", "héberger", "hébergé"],
            &["réseau", "réseaux"],
            &["choisir", "choisi", "choisie", "choisis"],
            &["devis"],
            &["livraison", "livrer", "livré"],
            &["appeler", "appelle", "appelé"],
        ] {
            let r: Vec<String> = famille.iter().map(|m| racine(&formes(m)[0])).collect();
            assert!(r.iter().all(|x| *x == r[0]), "{famille:?} : {r:?}");
        }
        for (a, b) in [("prix", "prise"), ("devis", "devise"), ("page", "pas"), ("budget", "but"), ("partage", "part")] {
            assert_ne!(racine(a), racine(b), "{a} {b}");
        }
        // Mots très courts et lettres hors de l'alphabet : tels quels, sans panique.
        for m in ["", "a", "été", "日本語", "3d", "aux", "ail", "eux"] {
            let _ = (racine(m), son(m));
        }
    }

    #[test]
    fn ressemblances() {
        assert_eq!(son("kervadec"), son("kervadeck"));
        assert_eq!(son("tsiory"), son("tsiori"));
        assert_eq!(son("acompte"), son("acconte"));
        assert_ne!(son("facture"), son("facteur"));
        assert_ne!(son("devis"), son("devise"));
        assert_eq!(son("cessions"), son("session"));
        assert_eq!(son("prix"), "");
        assert_eq!(ecart("hebergement", "ebergement", 2), Some(1));
        assert_eq!(ecart("budget", "budjet", 1), Some(1));
        assert_eq!(ecart("budget", "projet", 1), None);
        assert_eq!(ecart("", "abc", 3), Some(3));
        assert_eq!(ecart(&"a".repeat(80), &"a".repeat(80), 2), None);
    }
}

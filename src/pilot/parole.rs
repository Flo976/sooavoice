//! Ce qui est dit à voix haute d'une réponse de Claude : sa première ligne utile, puis sa dernière
//! phrase si c'est une question. Fonctions pures ; la bulle, elle, montre la réponse complète.

/// Longueur dite au plus, en caractères (une vingtaine de secondes).
const DIT_MAX: usize = 300;
/// Ce qui peut suivre un mot sans en faire partie.
const FERMANTS: &[char] = &[')', '»', '"', '”', '>', ']', '.', ',', ';', ':', '!', '?', '…'];

struct Ligne {
    texte: String,
    titre: bool,
    liste: bool,
}

/// Texte à dire, ou None s'il n'y a rien à dire (« Ignoré. », code seul, réponse vide).
pub fn a_dire(reponse: &str) -> Option<String> {
    let lignes = lignes_utiles(reponse);
    // Un titre (« ## Résultat ») n'apprend rien, sauf s'il est seul.
    let premiere = lignes.iter().find(|l| !l.titre).or(lignes.first())?;
    if crate::voicecmd::normalize(&premiere.texte) == "ignore" {
        return None;
    }
    let mut debut = phrases(&premiere.texte);
    let question = question_finale(&lignes).or_else(|| debut.last().filter(|p| est_question(p)).cloned()).filter(|q| debut.last() == Some(q) || !debut.contains(q));
    if question.is_some() && debut.last() == question.as_ref() {
        debut.pop();
    }
    // La question garde sa place : c'est elle qui attend une réponse.
    let question = question.map(|q| raccourcir(&q, DIT_MAX));
    let place = DIT_MAX.saturating_sub(question.as_ref().map_or(0, |q| q.chars().count() + 1));
    let mut dit = String::new();
    for p in &debut {
        if dit.chars().count() + 1 + p.chars().count() > place {
            break;
        }
        if !dit.is_empty() {
            dit.push(' ');
        }
        dit.push_str(p);
    }
    if dit.is_empty()
        && place > 40
        && let Some(p) = debut.first()
    {
        dit = raccourcir(p, place);
    }
    // « Voici les choix : » : la liste qui suit n'est pas dite.
    if let Some(d) = dit.strip_suffix(':') {
        dit = format!("{}.", d.trim_end());
    }
    if let Some(q) = question {
        if !dit.is_empty() {
            dit.push(' ');
        }
        dit.push_str(&q);
    }
    Some(dit).filter(|d| d.chars().any(char::is_alphanumeric))
}

fn est_question(phrase: &str) -> bool {
    phrase.trim_end_matches(['»', '"', ')', ' ']).ends_with('?')
}

/// Dernière phrase de la réponse, si c'est une question ; une liste de choix peut la suivre.
fn question_finale(lignes: &[Ligne]) -> Option<String> {
    let question = |l: &Ligne| phrases(&l.texte).pop().filter(|p| est_question(p));
    let derniere = lignes.last()?;
    question(derniere).or_else(|| if derniere.liste { lignes.iter().rev().find(|l| !l.liste).and_then(question) } else { None })
}

/// Lignes prononçables, sans mise en forme : ni blocs de code, ni tableaux, ni traits.
fn lignes_utiles(reponse: &str) -> Vec<Ligne> {
    let mut code = false;
    let mut out = Vec::new();
    for brute in reponse.lines() {
        let l = brute.trim().trim_start_matches(['>', ' ']);
        if l.starts_with("```") || l.starts_with("~~~") {
            code = !code;
            continue;
        }
        if code || l.starts_with('|') {
            continue;
        }
        let titre = l.starts_with('#');
        let l = l.trim_start_matches(['#', ' ']);
        let item = sans_puce(l);
        let texte = nettoyer(item.unwrap_or(l));
        if texte.chars().any(char::is_alphanumeric) {
            out.push(Ligne { texte, titre, liste: item.is_some() });
        }
    }
    out
}

/// Élément de liste sans sa puce ou son numéro.
fn sans_puce(l: &str) -> Option<&str> {
    let reste = l.strip_prefix(['-', '*', '+', '•']).or_else(|| {
        let n = l.chars().take_while(char::is_ascii_digit).count();
        if (1..=2).contains(&n) { l[n..].strip_prefix(['.', ')']) } else { None }
    })?;
    reste.starts_with(char::is_whitespace).then(|| reste.trim_start())
}

/// Une ligne sans Markdown, adresse web, chemin ni code.
fn nettoyer(ligne: &str) -> String {
    // Morceaux de rang impair : entre accents graves.
    let sans_code: String =
        sans_liens(ligne).split('`').enumerate().map(|(i, m)| if i % 2 == 1 { code_prononcable(m) } else { m.to_string() }).collect();
    let texte = ["**", "__", "~~"].iter().fold(sans_code, |t, m| t.replace(m, ""));
    let mots: Vec<&str> = texte.split_whitespace().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < mots.len() {
        let mot = mots[i].trim_matches(['*', '_']);
        i += 1;
        let nu = mot.trim_start_matches(['(', '«', '"', '“', '<', '[']);
        let avant = &mot[..mot.len() - nu.len()];
        let coeur = nu.trim_end_matches(FERMANTS);
        let apres = &nu[coeur.len()..];
        if est_adresse(coeur) {
            adresse(&mut out, avant, apres);
        } else if est_chemin(coeur) {
            let (mut fin, mut apres) = (coeur, apres);
            // Chemin avec des espaces : il va jusqu'au dernier mot proche qui contient « \ ».
            if coeur.contains(":\\") {
                while apres.is_empty()
                    && let Some(n) = mots[i..].iter().take(4).take_while(|m| !m.contains(":\\")).position(|m| m.contains('\\'))
                {
                    let m = mots[i + n];
                    i += n + 1;
                    fin = m.trim_end_matches(FERMANTS);
                    apres = &m[fin.len()..];
                }
            }
            out.push(format!("{avant}{}{apres}", dernier_nom(fin)));
        } else if !mot.is_empty() {
            out.push(mot.to_string());
        }
    }
    out.join(" ").replace("« »", "").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Adresse web entourée de `avant` et `apres` : retirée où la phrase s'en passe (entre parenthèses,
/// après deux-points), sinon « ce lien ».
fn adresse(out: &mut Vec<String>, avant: &str, apres: &str) {
    let entre_parentheses = avant.contains('(') && apres.contains(')');
    let apres_deux_points = out.last().is_some_and(|p| p.ends_with(':'));
    let ponctuation = apres.trim_start_matches(['>', ')']);
    if apres_deux_points && let Some(p) = out.pop() {
        let p = p.trim_end_matches(':');
        if !p.is_empty() {
            out.push(p.to_string());
        }
    } else if !entre_parentheses {
        out.push(format!("ce lien{ponctuation}"));
        return;
    }
    if let Some(p) = out.last_mut() {
        p.push_str(if apres_deux_points && ponctuation.is_empty() { "." } else { ponctuation });
    }
}

/// `[texte](adresse)` devient « texte » ; une image disparaît.
fn sans_liens(s: &str) -> String {
    let mut out = String::new();
    let mut reste = s;
    while let Some(milieu) = reste.find("](") {
        let Some(fin) = reste[milieu..].find(')') else { break };
        match reste[..milieu].rfind('[') {
            Some(debut) => {
                let avant = &reste[..debut];
                match avant.strip_suffix('!') {
                    Some(avant) => out.push_str(avant),
                    None => {
                        out.push_str(avant);
                        out.push_str(&reste[debut + 1..milieu]);
                    }
                }
            }
            None => out.push_str(&reste[..milieu]),
        }
        reste = &reste[milieu + fin + 1..];
    }
    out.push_str(reste);
    out
}

/// Entre accents graves : un nom, une adresse ou un fichier se dit, du code non.
fn code_prononcable(m: &str) -> String {
    if est_chemin(m) {
        return dernier_nom(m).to_string();
    }
    let simple = |c: char| c.is_alphanumeric() || " '’-_.,@&?!".contains(c);
    if est_adresse(m) || (m.chars().all(simple) && !m.contains("--")) { m.to_string() } else { String::new() }
}

/// Adresse web : avec son protocole, « www. », ou un domaine suivi d'une page. Un nom de site seul
/// (« laposte.fr ») se prononce et peut être un choix : gardé.
fn est_adresse(m: &str) -> bool {
    let domaine = |d: &str| {
        d.rsplit_once('.')
            .is_some_and(|(a, fin)| !a.is_empty() && (2..=6).contains(&fin.len()) && fin.chars().all(|c| c.is_ascii_alphabetic()))
    };
    m.contains("://") || m.starts_with("www.") || m.starts_with("mailto:") || m.split_once('/').is_some_and(|(d, _)| domaine(d))
}

/// Chemin Windows ou Unix (ni « et/ou », ni « 14/12/2026 »).
fn est_chemin(m: &str) -> bool {
    let extension = m.rsplit_once('.').is_some_and(|(_, e)| e.len() <= 5 && e.starts_with(|c: char| c.is_ascii_alphabetic()) && !e.contains('/'));
    m.chars().any(char::is_alphabetic)
        && !m.contains("://")
        && (m.contains('\\')
            || m.contains(":/")
            || ["/", "~/", "./", "../"].iter().any(|d| m.starts_with(d))
            || (m.contains('/') && extension && !m.contains(' ')))
}

/// Nom du fichier ou du dossier au bout d'un chemin : seul morceau qui se dit.
fn dernier_nom(chemin: &str) -> &str {
    let c = chemin.trim_end_matches(['\\', '/']);
    c.rsplit(['\\', '/']).next().unwrap_or(c)
}

/// Phrases d'une ligne. Une phrase finit par « . ! ? … » devant autre chose qu'une minuscule.
fn phrases(s: &str) -> Vec<String> {
    const ABREGES: &[&str] = &["M.", "MM.", "Mr.", "Dr.", "Me.", "St.", "Ste."];
    let mots: Vec<&str> = s.split_whitespace().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    for (i, mot) in mots.iter().enumerate() {
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(mot);
        let nu = mot.trim_end_matches(['»', '"', '”', ')']);
        let suite = mots.get(i + 1).is_none_or(|m| !m.starts_with(|c: char| c.is_lowercase() || "»)?!:;,".contains(c)));
        if nu.ends_with(['.', '!', '?', '…']) && suite && !ABREGES.contains(&nu) {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Phrase plus longue que la place : coupée à un mot.
fn raccourcir(p: &str, max: usize) -> String {
    if p.chars().count() <= max {
        return p.to_string();
    }
    let debut: String = p.chars().take(max - 1).collect();
    let debut = debut.rsplit_once(' ').map_or(debut.as_str(), |(a, _)| a);
    format!("{}…", debut.trim_end_matches([',', ';', ':', '.', ' ']))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Question de confirmation de Freefall : le geste et la façon de répondre.
    #[test]
    fn confirmation_de_freefall() {
        let q = "Confirmer : click 812 640 « Envoyer »  (sends a message) ? Dites « Eny » (oui) ou « Tsia » (non).";
        let d = a_dire(q).unwrap();
        assert!(d.contains("Envoyer") && d.contains("sends a message") && d.ends_with("Dites « Eny » (oui) ou « Tsia » (non)."), "{d}");
    }

    fn dit(t: &str) -> String {
        a_dire(t).unwrap_or_default()
    }

    #[test]
    fn resultat_simple() {
        assert_eq!(dit("La relance est envoyée à Paul.\n\nObjet : colis 12.\nEnvoyée à 14h30."), "La relance est envoyée à Paul.");
        assert_eq!(dit("\n\n## Résultat\n\nC'est réservé. Il reste 3 places."), "C'est réservé. Il reste 3 places.");
        assert_eq!(dit("# Terminé"), "Terminé");
    }

    #[test]
    fn question_en_fin() {
        assert_eq!(
            dit("J'ai trouvé deux Paul.\n\nL'un est chez Dexyu, l'autre à La Poste. Auquel j'écris ?"),
            "J'ai trouvé deux Paul. Auquel j'écris ?"
        );
        // Déjà dans la première ligne : dite une fois.
        assert_eq!(dit("Deux Paul trouvés. Celui de Dexyu ou de La Poste ?"), "Deux Paul trouvés. Celui de Dexyu ou de La Poste ?");
        assert_eq!(dit("J'écris à Paul ou à Jean ? Dis-moi.\n\nDétails.\n\nJ'écris à Paul ou à Jean ?"), "J'écris à Paul ou à Jean ? Dis-moi.");
        assert_eq!(dit("Brouillon prêt.\n\nJe l'envoie à M. Martin ?"), "Brouillon prêt. Je l'envoie à M. Martin ?");
        // Une question au milieu des détails n'attend pas de réponse.
        assert_eq!(dit("C'est fait.\n\nPourquoi ? Le colis était bloqué."), "C'est fait.");
    }

    #[test]
    fn liste_de_choix() {
        assert_eq!(
            dit("J'ai deux transporteurs :\n\nLequel je prends ?\n1. Soatrans, demain\n2. **DHL**, lundi"),
            "J'ai deux transporteurs. Lequel je prends ?"
        );
        assert_eq!(dit("Soatrans demain ou DHL lundi, lequel ?\n- Soatrans\n- DHL"), "Soatrans demain ou DHL lundi, lequel ?");
        assert_eq!(dit("1) Mail envoyé\n2) Facture classée"), "Mail envoyé");
    }

    #[test]
    fn markdown_et_code() {
        assert_eq!(dit("> **Relance envoyée** à `Cart'In`, *sans* pièce jointe."), "Relance envoyée à Cart'In, sans pièce jointe.");
        assert_eq!(dit("```rust\nfn main() {}\n```\nLe test passe avec `if (x) { y }` corrigé."), "Le test passe avec corrigé.");
        assert_eq!(dit("| a | b |\n|---|---|\n---\nTableau prêt."), "Tableau prêt.");
        assert_eq!(a_dire("```\ncode seul\n```"), None);
    }

    #[test]
    fn liens_et_chemins() {
        assert_eq!(dit("Le [suivi du colis](https://exemple.fr/s?id=1) est à jour."), "Le suivi du colis est à jour.");
        assert_eq!(dit("Voici la page : https://exemple.fr/a"), "Voici la page.");
        assert_eq!(dit("J'ai ouvert https://exemple.fr/a, tu peux payer."), "J'ai ouvert ce lien, tu peux payer.");
        assert_eq!(dit("Page trouvée (www.exemple.fr/a)."), "Page trouvée.");
        assert_eq!(dit("Je prends laposte.fr ou dhl.com ?"), "Je prends laposte.fr ou dhl.com ?");
        assert_eq!(dit(r"Facture rangée dans `C:\Mes documents\Factures 2026\mai.pdf`."), "Facture rangée dans mai.pdf.");
        assert_eq!(dit(r"Rangée dans C:\Mes documents à moi\Factures\mai.pdf, puis envoyée."), "Rangée dans mai.pdf, puis envoyée.");
        assert_eq!(dit(r"J'ai D:\a.txt et D:\b.txt ici."), "J'ai a.txt et b.txt ici.");
        assert_eq!(dit("Corrigé dans src/pilot/mod.rs le 14/12/2026 et/ou avant."), "Corrigé dans mod.rs le 14/12/2026 et/ou avant.");
    }

    #[test]
    fn tres_long() {
        let phrase = "Voici une phrase de taille moyenne qui raconte ce qui a été fait. ";
        let d = dit(&format!("{}\n\nJe continue ?", phrase.repeat(20)));
        assert!(d.chars().count() <= DIT_MAX && d.ends_with("a été fait. Je continue ?"), "{d}");
        let d = dit(&"mot ".repeat(400));
        assert!(d.chars().count() <= DIT_MAX && d.ends_with("mot…"), "{d}");
        // Question au bout d'une première ligne trop longue, détails ensuite.
        let d = dit(&format!("{}Auquel j'écris ?\n\nDétails : deux Paul.", phrase.repeat(5)));
        assert!(d.chars().count() <= DIT_MAX && d.ends_with("a été fait. Auquel j'écris ?"), "{d}");
        let d = dit(&format!("J'ai trouvé {}. Auquel j'écris ?\nDétails.", "deux Paul ".repeat(28).trim_end()));
        assert!(d.chars().count() <= DIT_MAX && d.ends_with("… Auquel j'écris ?"), "{d}");
        let d = dit(&format!("Fait.\n\n{}?", "mot ".repeat(400)));
        assert!(d.chars().count() <= DIT_MAX, "{d}");
    }

    #[test]
    fn rien_a_dire() {
        for t in ["Ignoré.", " **Ignoré** ", "", "\n\n", "---", "✅"] {
            assert_eq!(a_dire(t), None, "{t}");
        }
    }
}

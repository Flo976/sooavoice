//! Ce qui est dit à voix haute d'une réponse de Claude : sa première ligne utile, puis sa dernière
//! phrase si c'est une question. Fonctions pures ; la bulle, elle, montre la réponse complète.
//!
//! Lecture longue : un bloc délimité par une ligne `[lire]` et une ligne `[/lire]` (seules sur leur
//! ligne, casse indifférente) est dit EN ENTIER après la première ligne ([`a_lire`], [`dits`]),
//! jusqu'à [`LECTURE_MAX`] caractères. [`lecture`] prépare de même un texte venu d'ailleurs (la
//! réponse de ChatGPT).

/// Longueur dite au plus, en caractères (une vingtaine de secondes).
const DIT_MAX: usize = 300;
/// Ce qui peut suivre un mot sans en faire partie.
const FERMANTS: &[char] = &[')', '»', '"', '”', '>', ']', '.', ',', ';', ':', '!', '?', '…'];

struct Ligne {
    texte: String,
    titre: bool,
    liste: bool,
}

/// Longueur lue au plus d'un bloc `[lire]` ou d'une réponse de ChatGPT (quatre à cinq minutes).
pub const LECTURE_MAX: usize = 4000;
/// Dit à la place de ce qui dépasse [`LECTURE_MAX`].
const SUITE_A_L_ECRAN: &str = "La suite est à l'écran.";
/// Dit à la fin d'une lecture dont des lignes (code, tableau) ou des adresses web ont été
/// retirées : celui qui écoute sans regarder sait qu'il n'a pas tout entendu.
const PARTIE_A_L_ECRAN: &str = "Une partie du texte ne se lit pas à voix haute : elle est à l'écran.";

/// Tout ce qui se dit d'une réponse, dans l'ordre : sa première ligne, le bloc `[lire]` en entier,
/// puis la question posée après le bloc. Sans bloc : la première ligne seule (et la question
/// finale), ou rien s'il n'y a rien à dire (« Ignoré. », code seul, réponse vide).
pub fn dits(reponse: &str) -> Vec<String> {
    let p = parties(reponse);
    let Some(bloc) = &p.bloc else { return premiere_ligne(reponse).into_iter().collect() };
    let debut = premiere_ligne(&p.avant);
    // Rien avant le bloc : ce qui le suit est dit après lui ; sinon seulement la question finale.
    let fin = match debut {
        Some(_) => question_finale(&lignes_utiles(&p.apres)).map(|q| raccourcir(&q, DIT_MAX)),
        None => premiere_ligne(&p.apres),
    };
    debut.into_iter().chain(lecture(bloc)).chain(fin).collect()
}

/// Texte entier nettoyé pour la voix (mêmes nettoyages que la première ligne : ni Markdown, ni
/// adresse web, ni chemin, ni code ; titres et éléments de liste dits comme des phrases), une
/// ligne par ligne utile. Au-delà de [`LECTURE_MAX`] caractères : coupé en fin de phrase, puis
/// « La suite est à l'écran. ». Des lignes de code ou de tableau, ou une adresse web, retirées
/// d'un texte dit jusqu'au bout : la dernière phrase le dit ([`PARTIE_A_L_ECRAN`]). Une barrière
/// de code jamais refermée ne fait pas taire la suite : elle seule est ignorée. None s'il n'y a
/// rien à dire.
pub fn lecture(texte: &str) -> Option<String> {
    let (lignes, retire) = lignes_et_retraits(texte, true);
    let fin = if retire { PARTIE_A_L_ECRAN } else { SUITE_A_L_ECRAN };
    let place = LECTURE_MAX - fin.chars().count().max(SUITE_A_L_ECRAN.chars().count()) - 1;
    let mut out = String::new();
    let mut pris = 0;
    let mut coupe = false;
    'lignes: for l in lignes {
        let mut ligne = String::new();
        let mut ps = phrases(&l.texte);
        // Titre ou élément de liste sans ponctuation : une phrase.
        if let Some(d) = ps.last_mut()
            && d.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '»' | '"' | '”' | ')' | '%' | '€'))
        {
            d.push('.');
        }
        for p in ps {
            let n = p.chars().count() + 1;
            if pris + n > place {
                coupe = true;
                // Phrase démesurée : son début, dans la place qui reste (si elle en vaut la peine).
                let reste = place - pris;
                if p.chars().count() > DIT_MAX && reste > DIT_MAX {
                    if !ligne.is_empty() {
                        ligne.push(' ');
                    }
                    ligne.push_str(&raccourcir(&p, reste - 1));
                }
                if !ligne.is_empty() {
                    ajouter_ligne(&mut out, &ligne);
                }
                break 'lignes;
            }
            pris += n;
            if !ligne.is_empty() {
                ligne.push(' ');
            }
            ligne.push_str(&p);
        }
        ajouter_ligne(&mut out, &ligne);
    }
    // Rien de prononçable : None, l'appelant dit lui-même que tout est à l'écran.
    if !out.chars().any(char::is_alphanumeric) {
        return None;
    }
    if coupe {
        ajouter_ligne(&mut out, SUITE_A_L_ECRAN);
    } else if retire {
        ajouter_ligne(&mut out, PARTIE_A_L_ECRAN);
    }
    Some(out)
}

fn ajouter_ligne(out: &mut String, ligne: &str) {
    if ligne.is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(ligne);
}

/// Vrai pour une ligne `[lire]` ou `[/lire]` : jamais affichée ni dite.
pub fn balise(ligne: &str) -> bool {
    balise_de(ligne).is_some()
}

/// `[lire]` : Some(vrai) ; `[/lire]` : Some(faux). Seule sur sa ligne (mise en gras ou entre accents
/// graves tolérée), casse indifférente.
fn balise_de(ligne: &str) -> Option<bool> {
    match ligne.trim_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '_')).to_lowercase().as_str() {
        "[lire]" => Some(true),
        "[/lire]" => Some(false),
        _ => None,
    }
}

/// Réponse séparée de son bloc `[lire]` (plusieurs blocs : réunis). Un bloc jamais fermé va
/// jusqu'à la fin.
struct Parties {
    avant: String,
    bloc: Option<String>,
    apres: String,
}

fn parties(reponse: &str) -> Parties {
    let mut p = Parties { avant: String::new(), bloc: None, apres: String::new() };
    let mut dedans = false;
    for l in reponse.lines() {
        match balise_de(l) {
            Some(ouvre) => {
                dedans = ouvre;
                if ouvre {
                    p.bloc.get_or_insert_with(String::new);
                }
            }
            None => {
                let vers = match (&mut p.bloc, dedans) {
                    (Some(b), true) => b,
                    (Some(_), false) => &mut p.apres,
                    (None, _) => &mut p.avant,
                };
                vers.push_str(l);
                vers.push('\n');
            }
        }
    }
    p
}

/// Première ligne utile, puis dernière phrase si c'est une question.
fn premiere_ligne(reponse: &str) -> Option<String> {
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
    lignes_et_retraits(reponse, false).0
}

/// Les lignes prononçables, et vrai si quelque chose a été retiré sans pouvoir être dit : ligne
/// de code ou de tableau non vide, adresse web (avec ou sans protocole), code entre accents
/// graves qui ne se prononce pas. `barriere_orpheline` : une barrière de code
/// jamais refermée est ignorée seule, le texte qui la suit est gardé (sinon il est écarté
/// jusqu'à la fin, comme du code).
fn lignes_et_retraits(reponse: &str, barriere_orpheline: bool) -> (Vec<Ligne>, bool) {
    let nette = |brute: &str| brute.trim().trim_start_matches(['>', ' ']).to_string();
    let barriere = |l: &str| l.starts_with("```") || l.starts_with("~~~");
    let barrieres: Vec<usize> = reponse.lines().enumerate().filter(|(_, b)| barriere(&nette(b))).map(|(i, _)| i).collect();
    let orpheline = if barriere_orpheline && barrieres.len() % 2 == 1 { barrieres.last().copied() } else { None };
    let mut code = false;
    let mut retire = false;
    let mut out = Vec::new();
    for (i, brute) in reponse.lines().enumerate() {
        let l = nette(brute);
        let l = l.as_str();
        if barriere(l) {
            if orpheline != Some(i) {
                code = !code;
            }
            continue;
        }
        if code || l.starts_with('|') {
            retire |= l.chars().any(char::is_alphanumeric);
            continue;
        }
        // Adresse d'un lien Markdown ou image : retirée par `sans_liens`.
        retire |= l.contains("://") || l.contains("www.");
        let titre = l.starts_with('#');
        let l = l.trim_start_matches(['#', ' ']);
        let item = sans_puce(l);
        let (texte, muet) = nettoyer_et_retrait(item.unwrap_or(l));
        retire |= muet;
        if texte.chars().any(char::is_alphanumeric) {
            out.push(Ligne { texte, titre, liste: item.is_some() });
        }
    }
    (out, retire)
}

/// Élément de liste sans sa puce ou son numéro.
fn sans_puce(l: &str) -> Option<&str> {
    let reste = l.strip_prefix(['-', '*', '+', '•']).or_else(|| {
        let n = l.chars().take_while(char::is_ascii_digit).count();
        if (1..=2).contains(&n) { l[n..].strip_prefix(['.', ')']) } else { None }
    })?;
    reste.starts_with(char::is_whitespace).then(|| reste.trim_start())
}

/// Une ligne sans Markdown, adresse web, chemin ni code, et vrai si une adresse web ou un
/// morceau de code entre accents graves a été retiré sans être dit (« ce lien » ne dit pas
/// l'adresse).
fn nettoyer_et_retrait(ligne: &str) -> (String, bool) {
    let mut muet = false;
    // Morceaux de rang impair : entre accents graves.
    let sans_code: String = sans_liens(ligne)
        .split('`')
        .enumerate()
        .map(|(i, m)| {
            if i % 2 == 0 {
                return m.to_string();
            }
            let dit = code_prononcable(m);
            muet |= dit.is_empty() && !m.trim().is_empty();
            dit
        })
        .collect();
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
            muet = true;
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
    (out.join(" ").replace("« »", "").split_whitespace().collect::<Vec<_>>().join(" "), muet)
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

    /// Ce qui se dit hors du bloc `[lire]` (première ligne et question), en une chaîne.
    fn a_dire(reponse: &str) -> Option<String> {
        let p = parties(reponse);
        match p.bloc {
            None => premiere_ligne(reponse),
            Some(_) => premiere_ligne(&format!("{}\n{}", p.avant, p.apres)),
        }
    }

    /// Texte du bloc `[lire]` … `[/lire]` prêt pour la voix, ou None sans bloc (ou sans rien à dire).
    fn a_lire(reponse: &str) -> Option<String> {
        parties(reponse).bloc.and_then(|b| lecture(&b))
    }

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
    fn bloc_a_lire() {
        let r = "Voici le brouillon.\n\n[lire]\nBonjour,\n\nLe **devis** est prêt : voir https://exemple.fr/d.\n- premier point\n- second point !\n```\ncode\n```\n[/LIRE]\n\nJe l'envoie ?";
        // Le bloc n'est pas dit deux fois : la première ligne et la question restent seules.
        assert_eq!(dit(r), "Voici le brouillon. Je l'envoie ?");
        assert_eq!(a_lire(r).unwrap(), "Bonjour,\nLe devis est prêt : voir ce lien.\npremier point.\nsecond point !\nUne partie du texte ne se lit pas à voix haute : elle est à l'écran.");
        assert_eq!(dits(r), ["Voici le brouillon.", "Bonjour,\nLe devis est prêt : voir ce lien.\npremier point.\nsecond point !\nUne partie du texte ne se lit pas à voix haute : elle est à l'écran.", "Je l'envoie ?"]);
        // Sans bloc : comme avant.
        let simple = "C'est fait.\n\nDétails. Je continue ?";
        assert_eq!(a_lire(simple), None);
        assert_eq!(dits(simple), [dit(simple)]);
        assert!(dits("Ignoré.").is_empty());
        // Balise au milieu d'une ligne : du texte ordinaire.
        assert_eq!(a_lire("Écris [lire] puis [/lire] autour du texte."), None);
        // Bloc seul, puis une phrase : lue après lui. Bloc jamais fermé : jusqu'à la fin.
        assert_eq!(dits("[lire]\nUn. Deux.\n[/lire]\nRien n'est envoyé."), ["Un. Deux.", "Rien n'est envoyé."]);
        assert_eq!(dits("Écoute.\n  **[Lire]**  \nUn.\nDeux"), ["Écoute.", "Un.\nDeux."]);
        // Deux blocs : réunis ; bloc vide ou de code seul : rien à lire.
        assert_eq!(a_lire("[lire]\nUn.\n[/lire]\nEntre.\n[lire]\nDeux.\n[/lire]").unwrap(), "Un.\nDeux.");
        assert_eq!(a_lire("Fait.\n[lire]\n```\nx\n```\n[/lire]"), None);
        assert_eq!(dits("Fait.\n[lire]\n[/lire]"), ["Fait."]);
        assert!(balise(" [LIRE] ") && balise("`[/lire]`") && !balise("[lire] la suite") && !balise("lire"));
    }

    #[test]
    fn lecture_longue() {
        // Tout est dit sous le plafond, titres et listes compris.
        assert_eq!(lecture("## Résumé\n1. Le livre parle d'un voyage\n2. Il finit bien.\n\n| a | b |").unwrap(), "Résumé.\nLe livre parle d'un voyage.\nIl finit bien.\nUne partie du texte ne se lit pas à voix haute : elle est à l'écran.");
        let phrase = "Voici une phrase de taille moyenne qui raconte ce qui a été fait. ";
        let court = lecture(&phrase.repeat(40)).unwrap();
        assert_eq!(court.matches("Voici").count(), 40);
        assert!(!court.contains("La suite"));
        // Au-delà : coupé en fin de phrase, et dit.
        let long = lecture(&format!("{}\n{}", phrase.repeat(50), phrase.repeat(50))).unwrap();
        assert!(long.chars().count() <= LECTURE_MAX, "{}", long.chars().count());
        assert!(long.chars().count() > LECTURE_MAX - 200 && long.ends_with("a été fait.\nLa suite est à l'écran."), "{}", &long[long.len() - 80..]);
        let d = lecture(&"mot ".repeat(3000)).unwrap();
        assert!(d.chars().count() <= LECTURE_MAX && d.ends_with("mot…\nLa suite est à l'écran."), "{}", &d[d.len() - 60..]);
        // Phrase démesurée après un début court : son début est dit, pas seulement « La suite… ».
        let d = lecture(&format!("Voici le texte. {}", "mot ".repeat(3000))).unwrap();
        assert!(d.starts_with("Voici le texte. mot mot") && d.chars().count() <= LECTURE_MAX && d.chars().count() > LECTURE_MAX - 100, "{}", d.chars().count());
        assert!(d.ends_with("mot…\nLa suite est à l'écran."));
        assert_eq!(lecture("```\ncode\n```\n---"), None);
        assert_eq!(lecture(""), None);
        // La voix reçoit tout : ses phrases couvrent les 4000 caractères.
        let dites = crate::voix::phrases(&long);
        assert_eq!(dites.iter().filter(|p| p.starts_with("Voici")).count(), long.matches("Voici").count());
        assert_eq!(dites.last().map(String::as_str), Some("La suite est à l'écran."));
    }

    #[test]
    fn lecture_avec_retraits() {
        const PARTIE: &str = "Une partie du texte ne se lit pas à voix haute : elle est à l'écran.";
        // Rien de retiré : rien d'ajouté.
        assert_eq!(lecture("Bonjour,\n\nLe devis est prêt.\n---").unwrap(), "Bonjour,\nLe devis est prêt.");
        // Tableau dans un brouillon : ses lignes ne sont pas dites, et la voix le dit.
        let d = lecture("Voici les montants.\n| poste | montant |\n|---|---|\n| étude | 1200 |\nCordialement.").unwrap();
        assert_eq!(d, format!("Voici les montants.\nCordialement.\n{PARTIE}"));
        // Bloc de code refermé : retiré, et dit.
        assert_eq!(lecture("Avant.\n```\nx = 1\n```\nAprès.").unwrap(), format!("Avant.\nAprès.\n{PARTIE}"));
        // Barrière jamais refermée : elle seule est ignorée, la suite est dite en entier.
        assert_eq!(lecture("Bonjour,\n```\nLa suite du message.\nCordialement.").unwrap(), "Bonjour,\nLa suite du message.\nCordialement.");
        // Trois barrières : le bloc refermé est retiré, la dernière est ignorée seule.
        assert_eq!(lecture("Un.\n```\ncode\n```\nDeux.\n~~~\nTrois.").unwrap(), format!("Un.\nDeux.\nTrois.\n{PARTIE}"));
        // Adresse web retirée après deux-points, ou dite « ce lien » : signalée.
        assert_eq!(lecture("Le document est ici : https://exemple.fr/d").unwrap(), format!("Le document est ici.\n{PARTIE}"));
        // Adresse sans protocole (domaine suivi d'une page), dite « ce lien » ou retirée : signalée.
        assert_eq!(lecture("Le document est sur exemple.fr/devis/12, relis-le.").unwrap(), format!("Le document est sur ce lien, relis-le.\n{PARTIE}"));
        assert_eq!(lecture("Le document est ici : exemple.fr/d").unwrap(), format!("Le document est ici.\n{PARTIE}"));
        // Un nom de site seul se prononce : rien de retiré.
        assert_eq!(lecture("Le document est sur exemple.fr.").unwrap(), "Le document est sur exemple.fr.");
        // Code entre accents graves qui ne se prononce pas (montant avec symbole, formule) : signalé ;
        // un nom entre accents graves est dit : rien de retiré.
        assert_eq!(lecture("Le total est de `1 200 €` hors taxes.").unwrap(), format!("Le total est de hors taxes.\n{PARTIE}"));
        assert_eq!(lecture("La formule `=A1*B2` est fausse.").unwrap(), format!("La formule est fausse.\n{PARTIE}"));
        assert_eq!(lecture("Le fichier `devis final` est prêt.").unwrap(), "Le fichier devis final est prêt.");
        // Texte coupé par le plafond : « La suite est à l'écran. » suffit, sous le plafond.
        let long = lecture(&format!("| a | b |\n{}", "Voici une phrase de taille moyenne qui raconte ce qui a été fait. ".repeat(100))).unwrap();
        assert!(long.chars().count() <= LECTURE_MAX && long.ends_with("La suite est à l'écran.") && !long.contains(PARTIE));
        // Juste sous le plafond, avec un retrait : la phrase ajoutée tient dans le plafond.
        let plein = lecture(&format!("| a | b |\n{}", "Voici une phrase de taille moyenne qui raconte ce qui a été fait. ".repeat(59))).unwrap();
        assert!(plein.chars().count() <= LECTURE_MAX, "{}", plein.chars().count());
        // Hors lecture longue (première ligne dite), une barrière ouverte tait toujours la suite.
        assert_eq!(a_dire("```\nfn main() {}"), None);
    }

    #[test]
    fn rien_a_dire() {
        for t in ["Ignoré.", " **Ignoré** ", "", "\n\n", "---", "✅"] {
            assert_eq!(a_dire(t), None, "{t}");
        }
    }
}

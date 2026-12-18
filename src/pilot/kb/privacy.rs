//! Vie privée de la base : seuls des DOMAINES visités souvent entrent dans la base, jamais une
//! adresse complète (chemin, paramètres), jamais un site d'une liste noire (banques, santé,
//! sites pour adultes par défaut). Le titre gardé est celui de la page d'accueil du domaine
//! (un titre de page intérieure peut contenir un objet de courriel, un nom, un montant…).

use std::collections::HashMap;

/// Motifs par défaut de la liste noire (`[pilot] sites_liste_noire`) : un hôte qui CONTIENT l'un
/// d'eux n'est jamais gardé.
pub const DEFAULT_SITES_LISTE_NOIRE: &[&str] = &[
    // Banques, paiement, impôts.
    "banque",
    "bank",
    "credit",
    "caisse-epargne",
    "boursorama",
    "societegenerale",
    "bnpparibas",
    "lcl.fr",
    "creditmutuel",
    "cic.fr",
    "fortuneo",
    "monabanq",
    "revolut",
    "paypal",
    "qonto",
    "n26.com",
    "wise.com",
    "bred.fr",
    "axa",
    "impots.gouv",
    // Santé.
    "ameli",
    "doctolib",
    "sante",
    "health",
    "mutuelle",
    "hopital",
    "clinique",
    "medecin",
    "pharma",
    "mgen",
    // Sites pour adultes.
    "porn",
    "xxx",
    "xvideos",
    "xhamster",
    "redtube",
    "youporn",
    "onlyfans",
    "chaturbate",
    "hentai",
    "nsfw",
    "sex",
];

/// Navigateur d'une visite : Chrome (profil connu, ouvrable avec `--profile-directory`) ou Edge
/// (ouvert dans le navigateur par défaut).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Browser {
    Chrome(String),
    Edge,
}

/// Adresse visitée, lue dans une COPIE de l'historique et jetée aussitôt après l'agrégation.
#[derive(Debug, Clone)]
pub struct RawVisit {
    pub url: String,
    pub title: String,
    /// Visites de cette adresse dans la période.
    pub count: u32,
    pub browser: Browser,
}

/// Domaine gardé dans la base.
#[derive(Debug, Clone, PartialEq)]
pub struct SiteAgg {
    /// Hôte (« app.exemple.fr »), sans chemin ni paramètres.
    pub host: String,
    /// Titre le plus fréquent de la page d'accueil, nettoyé (None si jamais vue).
    pub title: Option<String>,
    pub visits: u32,
    /// Profil Chrome où le site est le plus visité ; None si Edge l'emporte (navigateur par défaut).
    pub profile: Option<String>,
    /// Visites par profil Chrome.
    pub per_profile: Vec<(String, u32)>,
}

/// Hôte d'une adresse http(s) ; None pour tout autre schéma, une adresse IP, `localhost` ou un
/// hôte mal formé.
pub fn host_of(url: &str) -> Option<String> {
    let lower = url.trim().to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"))?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = authority.split(':').next().unwrap_or("").trim_end_matches('.');
    if host.is_empty()
        || !host.contains('.')
        || host.starts_with('.')
        || host.contains("..")
        || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        || host.chars().all(|c| c.is_ascii_digit() || c == '.')
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
    {
        return None;
    }
    Some(host.to_string())
}

/// Vrai si l'adresse est la page d'accueil (chemin « / » ou vide, sans paramètres).
fn is_root(url: &str) -> bool {
    let lower = url.trim();
    let Some(rest) = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")) else {
        return false;
    };
    match rest.find(['/', '?', '#']) {
        None => true,
        Some(i) => &rest[i..] == "/",
    }
}

/// Hôte sans « www. » (clé de regroupement : « www.malt.fr » et « malt.fr » sont un seul site).
pub fn site_key(host: &str) -> &str {
    host.strip_prefix("www.").unwrap_or(host)
}

/// Vrai si l'hôte contient un motif de la liste noire (sans casse).
pub fn blacklisted(host: &str, patterns: &[String]) -> bool {
    let h = host.to_ascii_lowercase();
    patterns.iter().map(|p| p.trim().to_ascii_lowercase()).any(|p| !p.is_empty() && h.contains(&p))
}

/// Titre d'une page d'accueil gardé : première partie (avant « - », « | »…), 60 caractères au
/// plus, sans adresse de courriel ni compteur (« (3) »).
pub fn clean_title(title: &str) -> Option<String> {
    let mut t = title.trim();
    for sep in [" - ", " | ", " – ", " — ", " · ", " : "] {
        if let Some((head, _)) = t.split_once(sep)
            && !head.trim().is_empty()
        {
            t = head.trim();
        }
    }
    let t = t.trim_start_matches(|c: char| c == '(' || c.is_ascii_digit() || c == ')' || c == ' ');
    if t.is_empty() || t.contains('@') {
        return None;
    }
    Some(t.chars().take(60).collect::<String>().trim().to_string())
}

/// Regroupe les visites par domaine : au moins `min_visits` visites, hors liste noire ; profil
/// Chrome le plus visité (Edge l'emporte s'il a plus de visites que le meilleur profil). Aucune
/// adresse complète ne sort d'ici.
pub fn aggregate(visits: &[RawVisit], min_visits: u32, blacklist: &[String]) -> Vec<SiteAgg> {
    struct Acc {
        host: String,
        host_visits: u32,
        total: u32,
        edge: u32,
        per_profile: HashMap<String, u32>,
        titles: HashMap<String, u32>,
    }
    let mut by_key: HashMap<String, Acc> = HashMap::new();
    for v in visits {
        let Some(host) = host_of(&v.url) else { continue };
        if blacklisted(&host, blacklist) {
            continue;
        }
        let key = site_key(&host).to_string();
        let acc = by_key.entry(key).or_insert_with(|| Acc {
            host: host.clone(),
            host_visits: 0,
            total: 0,
            edge: 0,
            per_profile: HashMap::new(),
            titles: HashMap::new(),
        });
        acc.total += v.count;
        // L'hôte affiché est la forme la plus visitée (« www.malt.fr » ou « malt.fr »).
        if host == acc.host {
            acc.host_visits += v.count;
        } else if v.count > acc.host_visits {
            acc.host = host.clone();
            acc.host_visits = v.count;
        }
        match &v.browser {
            Browser::Chrome(p) => *acc.per_profile.entry(p.clone()).or_default() += v.count,
            Browser::Edge => acc.edge += v.count,
        }
        if is_root(&v.url)
            && let Some(t) = clean_title(&v.title)
        {
            *acc.titles.entry(t).or_default() += v.count;
        }
    }
    let mut out: Vec<SiteAgg> = by_key
        .into_values()
        .filter(|a| a.total >= min_visits)
        .map(|a| {
            let mut per_profile: Vec<(String, u32)> = a.per_profile.into_iter().collect();
            per_profile.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
            let profile = per_profile.first().filter(|(_, n)| *n >= a.edge).map(|(p, _)| p.clone());
            let mut titles: Vec<(String, u32)> = a.titles.into_iter().collect();
            titles.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
            SiteAgg { host: a.host, title: titles.into_iter().next().map(|t| t.0), visits: a.total, profile, per_profile }
        })
        .collect();
    out.sort_by(|x, y| y.visits.cmp(&x.visits).then(x.host.cmp(&y.host)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(url: &str, title: &str, count: u32, b: Browser) -> RawVisit {
        RawVisit { url: url.into(), title: title.into(), count, browser: b }
    }

    fn chrome(p: &str) -> Browser {
        Browser::Chrome(p.into())
    }

    fn defaults() -> Vec<String> {
        DEFAULT_SITES_LISTE_NOIRE.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn hotes() {
        assert_eq!(host_of("https://app.exemple.fr/clients/42?x=1#a").as_deref(), Some("app.exemple.fr"));
        assert_eq!(host_of("HTTP://User:pw@WWW.Exemple.COM:8080/").as_deref(), Some("www.exemple.com"));
        assert_eq!(host_of("https://exemple.org").as_deref(), Some("exemple.org"));
        for bad in ["file:///C:/x", "chrome://settings", "https://192.168.1.1/", "http://localhost:3000/", "https://", "ftp://a.b", "https://pc.local/", "https://a..b/"] {
            assert_eq!(host_of(bad), None, "{bad}");
        }
        assert_eq!(site_key("www.malt.fr"), "malt.fr");
    }

    #[test]
    fn liste_noire() {
        let l = defaults();
        for h in ["www.mabanque.fr", "particuliers.societegenerale.fr", "www.ameli.fr", "www.doctolib.fr", "www.paypal.com", "exemple-porn.com"] {
            assert!(blacklisted(h, &l), "{h}");
        }
        for h in ["www.malt.fr", "github.com", "mail.google.com", "www.vinted.fr"] {
            assert!(!blacklisted(h, &l), "{h}");
        }
        assert!(blacklisted("perso.exemple.fr", &["EXEMPLE".to_string()]));
        assert!(!blacklisted("perso.exemple.fr", &["  ".to_string()]));
    }

    #[test]
    fn titres() {
        assert_eq!(clean_title("Malt - Freelances").as_deref(), Some("Malt"));
        assert_eq!(clean_title("(3) Boîte de réception | Exemple").as_deref(), Some("Boîte de réception"));
        assert_eq!(clean_title("paul@exemple.fr - Courrier"), None);
        assert_eq!(clean_title("   "), None);
        assert_eq!(clean_title(&"é".repeat(100)).map(|t| t.chars().count()), Some(60));
    }

    /// Seuil de visites, liste noire, domaine seul, profil le plus visité, Edge.
    #[test]
    fn agregation_domaines_seulement() {
        let visits = vec![
            v("https://www.exemple.fr/", "Exemple - Accueil", 3, chrome("Default")),
            v("https://www.exemple.fr/compte/factures?id=99", "Facture 99 de Paul", 4, chrome("Profile 5")),
            v("https://exemple.fr/", "Exemple", 1, chrome("Profile 5")),
            v("https://rare.fr/page", "Rare", 4, chrome("Default")),
            v("https://www.mabanque.fr/", "Ma banque", 50, chrome("Default")),
            v("https://outil.dev/", "Outil", 3, Browser::Edge),
            v("https://outil.dev/x", "Outil x", 3, Browser::Edge),
            v("https://outil.dev/y", "Outil y", 2, chrome("Profile 2")),
            v("file:///C:/Users/x/secret.pdf", "secret", 99, chrome("Default")),
        ];
        let out = aggregate(&visits, 5, &defaults());
        let hosts: Vec<&str> = out.iter().map(|s| s.host.as_str()).collect();
        assert_eq!(hosts, vec!["www.exemple.fr", "outil.dev"]);
        let ex = &out[0];
        assert_eq!(ex.visits, 8);
        assert_eq!(ex.profile.as_deref(), Some("Profile 5"));
        // Titre de la page d'accueil seulement (jamais « Facture 99 de Paul »).
        assert_eq!(ex.title.as_deref(), Some("Exemple"));
        // Plus visité dans Edge : navigateur par défaut.
        assert_eq!(out[1].profile, None);
        assert_eq!(out[1].per_profile, vec![("Profile 2".to_string(), 2)]);
        // Rien de l'adresse complète nulle part.
        let dump = format!("{out:?}");
        for secret in ["factures", "id=99", "Paul", "secret", "mabanque", "rare.fr"] {
            assert!(!dump.contains(secret), "{secret} dans {dump}");
        }
    }
}

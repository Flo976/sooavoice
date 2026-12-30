//! Lecture de la réponse de GitHub. Elle n'est pas crue sur parole : on n'en garde que le numéro de
//! version (contrôlé), la taille et les nouveautés en texte brut. Les adresses sont refaites ici.

use super::version::Version;
use super::{DEPOT, Echec};
use serde::Deserialize;

/// Fin du nom de l'installateur, pour la carte graphique que sert ce programme.
const SUFFIXE: &str = if cfg!(feature = "vulkan") { "-vulkan" } else { "" };
/// Un installateur plus gros n'est pas le nôtre.
const TAILLE_MAX: u64 = 4 << 30;
const NOUVEAUTES_MAX: usize = 3;
const LIGNE_MAX: usize = 110;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publication {
    pub version: Version,
    /// Le numéro est précédé d'un « v » dans l'étiquette.
    v: bool,
    /// Phrases en texte brut, sans mise en forme.
    pub nouveautes: Vec<String>,
    /// Taille de l'installateur (Windows), ou du fichier de ce système ; None : cette version n'en a pas pour ce PC.
    pub taille: Option<u64>,
}

#[derive(Deserialize)]
struct Brut {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Fichier>,
}
#[derive(Deserialize)]
struct Fichier {
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    state: Option<String>,
}

impl Brut {
    /// Taille de ce fichier, s'il est publié en entier.
    fn taille(&self, nom: &str) -> Option<u64> {
        self.assets.iter().find(|f| f.name == nom && f.state.as_deref().is_none_or(|s| s == "uploaded")).map(|f| f.size)
    }
}

fn plausible(taille: &u64) -> bool {
    (1..=TAILLE_MAX).contains(taille)
}

/// Fichiers d'une version pour ce système (noms de `std::env::consts`) ; un seul suffit. Vide : aucun n'est
/// fait. Les scripts de `scripts/linux` et `scripts/mac` donnent ces noms-là aux paquets.
#[cfg(any(not(windows), test))]
fn fichiers(v: &Version, os: &str, arch: &str) -> Vec<String> {
    let base = format!("Sooavoice-{v}");
    match (os, arch) {
        ("linux", "x86_64") => vec![format!("{base}-linux-x86_64.deb"), format!("{base}-linux-x86_64.tar.gz")],
        ("macos", "aarch64") => vec![format!("{base}-macos-arm64.dmg")],
        _ => Vec::new(),
    }
}

impl Publication {
    /// None : brouillon, préversion, ou étiquette qui n'est pas une version.
    pub fn lire(json: &[u8]) -> Result<Option<Self>, Echec> {
        let b: Brut = serde_json::from_slice(json).map_err(|_| Echec::Illisible)?;
        let Some(mut p) = Self::depuis(&b) else { return Ok(None) };
        let nom = p.nom();
        p.taille = b.taille(&format!("{nom}.sha256")).and(b.taille(&nom)).filter(plausible);
        Ok(Some(p))
    }

    /// Linux et Mac : la plus récente des versions de cette liste qui a un fichier pour ce système. Une version
    /// sortie seulement pour Windows ne s'annonce pas, et ne cache pas la précédente.
    #[cfg(any(not(windows), test))]
    pub fn lire_liste(json: &[u8], os: &str, arch: &str) -> Result<Option<Self>, Echec> {
        let l: Vec<Brut> = serde_json::from_slice(json).map_err(|_| Echec::Illisible)?;
        let pour_ce_systeme = |b: &Brut| {
            let p = Self::depuis(b)?;
            let taille = fichiers(&p.version, os, arch).iter().find_map(|n| b.taille(n).filter(plausible))?;
            Some(Self { taille: Some(taille), ..p })
        };
        Ok(l.iter().filter_map(pour_ce_systeme).max_by(|a, b| a.version.cmp(&b.version)))
    }

    fn depuis(b: &Brut) -> Option<Self> {
        if b.draft || b.prerelease {
            return None;
        }
        let (v, numero) = b.tag_name.strip_prefix('v').map_or((false, b.tag_name.as_str()), |n| (true, n));
        let version = Version::lire(numero).filter(|x| x.est_finale() && x.to_string() == numero)?;
        Some(Self { version, v, nouveautes: nouveautes(b.body.as_deref().unwrap_or_default()), taille: None })
    }

    /// Nom de l'installateur.
    pub fn nom(&self) -> String {
        format!("Sooavoice-Setup-{}{SUFFIXE}.exe", self.version)
    }
    fn etiquette(&self) -> String {
        format!("{}{}", if self.v { "v" } else { "" }, self.version)
    }
    pub fn adresse_installateur(&self) -> String {
        format!("https://github.com/{DEPOT}/releases/download/{}/{}", self.etiquette(), self.nom())
    }
    pub fn adresse_empreinte(&self) -> String {
        self.adresse_installateur() + ".sha256"
    }
    /// Page de cette version, pour le navigateur.
    pub fn page(&self) -> String {
        format!("https://github.com/{DEPOT}/releases/tag/{}", self.etiquette())
    }

    #[cfg(test)]
    pub(crate) fn essai(version: &str, taille: Option<u64>) -> Self {
        Self { version: Version::lire(version).unwrap(), v: true, nouveautes: vec!["Les réunions se cherchent".into()], taille }
    }
}

/// SHA-256 lu dans le fichier `.sha256` : « <64 chiffres hexadécimaux>  <nom> ».
pub fn empreinte(texte: &str, nom: &str) -> Option<[u8; 32]> {
    let mut mots = texte.split_ascii_whitespace();
    let h = mots.next()?;
    if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    // Le nom est facultatif ; s'il est là, c'est le bon (sha256sum met parfois un « * » devant).
    if mots.next().is_some_and(|n| n.trim_start_matches('*') != nom) || mots.next().is_some() {
        return None;
    }
    let mut r = [0; 32];
    for (i, o) in r.iter_mut().enumerate() {
        *o = u8::from_str_radix(&h[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(r)
}

/// Les premières nouveautés, une phrase chacune, sans la mise en forme Markdown : ni titres, ni code, ni images, ni ce
/// qui concerne l'installation.
fn nouveautes(corps: &str) -> Vec<String> {
    let mut lignes = Vec::new();
    let (mut code, mut saute) = (false, false);
    for l in corps.lines().map(str::trim) {
        if l.starts_with("```") {
            code = !code;
            continue;
        }
        if code || l.is_empty() {
            continue;
        }
        if l.starts_with('#') {
            let t = l.to_lowercase();
            saute = ["install", "sha-256", "sha256", "télécharg", "mettre à jour", "vérifier"].iter().any(|m| t.contains(m));
            continue;
        }
        if saute || l.starts_with(['|', '<', '>']) || l.starts_with("![") || l.bytes().all(|b| b"-_*= ".contains(&b)) {
            continue;
        }
        let l = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")).or_else(|| l.strip_prefix("+ ")).unwrap_or(l);
        let t = brut(l);
        // La première phrase suffit : le détail est sur la page de la version.
        let t = t.split_once(". ").map_or(t.as_str(), |x| x.0);
        if t.chars().any(char::is_alphabetic) {
            lignes.push(crate::ui::icons::truncate_chars(t, LIGNE_MAX));
        }
        if lignes.len() == NOUVEAUTES_MAX {
            break;
        }
    }
    lignes
}

/// Une ligne sans gras, code ni liens (« [texte](adresse) » → « texte »), ni caractère invisible.
fn brut(l: &str) -> String {
    let mut r = String::new();
    let mut reste = l;
    while let Some(i) = reste.find('[') {
        r.push_str(&reste[..i]);
        let apres = &reste[i + 1..];
        let lien = apres.find("](").and_then(|m| apres[m..].find(')').map(|f| (m, m + f + 1)));
        match lien {
            Some((m, fin)) => {
                r.push_str(&apres[..m]);
                reste = &apres[fin..];
            }
            None => {
                r.push('[');
                reste = apres;
            }
        }
    }
    r.push_str(reste);
    let r: String = r
        .replace("**", "")
        .replace("__", "")
        .chars()
        .filter(|c| *c != '`' && !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    r.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn reponse(tag: &str, version: &str) -> serde_json::Value {
        let nom = format!("Sooavoice-Setup-{version}{SUFFIXE}.exe");
        json!({
            "tag_name": tag, "draft": false, "prerelease": false, "body": "- **Recherche** dans les réunions",
            "assets": [
                { "name": nom, "size": 1000, "state": "uploaded", "browser_download_url": "https://exemple.invalid/piege.exe" },
                { "name": format!("{nom}.sha256"), "size": 90, "state": "uploaded" },
            ],
        })
    }
    fn lire(v: &serde_json::Value) -> Option<Publication> {
        Publication::lire(v.to_string().as_bytes()).unwrap()
    }

    #[test]
    fn publication_lue_et_adresses_refaites() {
        let p = lire(&reponse("v9.2.0", "9.2.0")).unwrap();
        assert_eq!((p.version.to_string().as_str(), p.taille), ("9.2.0", Some(1000)));
        assert_eq!(p.adresse_installateur(), format!("https://github.com/Flo976/sooavoice/releases/download/v9.2.0/Sooavoice-Setup-9.2.0{SUFFIXE}.exe"));
        assert_eq!(p.adresse_empreinte(), p.adresse_installateur() + ".sha256");
        assert_eq!(p.page(), "https://github.com/Flo976/sooavoice/releases/tag/v9.2.0");
        assert!(lire(&reponse("9.2.0", "9.2.0")).unwrap().page().ends_with("/tag/9.2.0"));
    }

    /// L'autre variante n'est jamais prise à la place de la bonne.
    #[test]
    fn variante_de_ce_programme() {
        let mut r = reponse("v9.2.0", "9.2.0");
        let autre = if SUFFIXE.is_empty() { "-vulkan" } else { "" };
        r["assets"][0]["name"] = json!(format!("Sooavoice-Setup-9.2.0{autre}.exe"));
        r["assets"][1]["name"] = json!(format!("Sooavoice-Setup-9.2.0{autre}.exe.sha256"));
        assert_eq!(lire(&r).unwrap().taille, None);
    }

    #[test]
    fn brouillons_preversions_et_etiquettes_etranges_ignores() {
        for champ in ["draft", "prerelease"] {
            let mut r = reponse("v9.2.0", "9.2.0");
            r[champ] = json!(true);
            assert_eq!(lire(&r), None, "{champ}");
        }
        for tag in ["v9.2.0-rc1", "derniere", "v9.2", "../v9.2.0", "v09.2.0", ""] {
            assert_eq!(lire(&reponse(tag, "9.2.0")), None, "{tag}");
        }
        assert_eq!(Publication::lire(b"<html>portail</html>"), Err(Echec::Illisible));
        assert_eq!(Publication::lire(b"{}"), Err(Echec::Illisible));
    }

    #[test]
    fn sans_installateur_complet_pas_de_telechargement() {
        let mut r = reponse("v9.2.0", "9.2.0");
        r["assets"].as_array_mut().unwrap().pop();
        assert_eq!(lire(&r).unwrap().taille, None, "sans .sha256");
        let mut r = reponse("v9.2.0", "9.2.0");
        r["assets"][0]["state"] = json!("starter");
        assert_eq!(lire(&r).unwrap().taille, None, "envoi non terminé");
        for t in [0u64, TAILLE_MAX + 1] {
            let mut r = reponse("v9.2.0", "9.2.0");
            r["assets"][0]["size"] = json!(t);
            assert_eq!(lire(&r).unwrap().taille, None);
        }
    }

    /// Linux et Mac : seule compte une version qui a un fichier pour ce système.
    #[test]
    fn version_pour_ce_systeme() {
        let version = |tag: &str, noms: &[&str]| {
            let f: Vec<_> = noms.iter().map(|n| json!({ "name": n, "size": 5000, "state": "uploaded" })).collect();
            json!({ "tag_name": tag, "draft": false, "prerelease": false, "body": "- Pour tous", "assets": f })
        };
        let trouver = |l: &[serde_json::Value], os, arch| {
            Publication::lire_liste(serde_json::Value::from(l.to_vec()).to_string().as_bytes(), os, arch).unwrap().map(|p| p.version.to_string())
        };
        let l = [
            version("v9.4.0", &["Sooavoice-Setup-9.4.0.exe", "Sooavoice-Setup-9.4.0.exe.sha256"]),
            version("v9.3.1", &["Sooavoice-9.3.1-linux-x86_64.tar.gz"]),
            version("v9.3.0", &["Sooavoice-9.3.0-linux-x86_64.deb", "Sooavoice-9.3.0-macos-arm64.dmg"]),
            version("v9.10.0-essai", &["Sooavoice-9.10.0-essai-linux-x86_64.deb"]),
        ];
        assert_eq!(trouver(&l, "linux", "x86_64").as_deref(), Some("9.3.1"));
        assert_eq!(trouver(&l, "macos", "aarch64").as_deref(), Some("9.3.0"));
        for (os, arch) in [("linux", "aarch64"), ("macos", "x86_64"), ("freebsd", "x86_64")] {
            assert_eq!(trouver(&l, os, arch), None, "{os} {arch}");
        }
        assert_eq!(trouver(&l[..1], "linux", "x86_64"), None, "Windows seulement");
        // Fichier d'une autre version, vide, ou envoi non terminé ; brouillon et préversion.
        assert_eq!(trouver(&[version("v9.5.0", &["Sooavoice-9.4.0-linux-x86_64.deb"])], "linux", "x86_64"), None);
        for (champ, valeur) in [("size", json!(0)), ("state", json!("starter"))] {
            let mut v = version("v9.5.0", &["Sooavoice-9.5.0-linux-x86_64.deb"]);
            v["assets"][0][champ] = valeur;
            assert_eq!(trouver(&[v], "linux", "x86_64"), None, "{champ}");
        }
        for champ in ["draft", "prerelease"] {
            let mut v = version("v9.5.0", &["Sooavoice-9.5.0-linux-x86_64.deb"]);
            v[champ] = json!(true);
            assert_eq!(trouver(&[v], "linux", "x86_64"), None, "{champ}");
        }
        // L'ordre de la liste ne compte pas ; la page est celle de la version choisie.
        let p = Publication::lire_liste(json!([l[2], l[1]]).to_string().as_bytes(), "linux", "x86_64").unwrap().unwrap();
        assert_eq!((p.page().as_str(), p.taille), ("https://github.com/Flo976/sooavoice/releases/tag/v9.3.1", Some(5000)));
        assert_eq!(Publication::lire_liste(b"[]", "linux", "x86_64"), Ok(None));
        assert_eq!(Publication::lire_liste(b"{}", "linux", "x86_64"), Err(Echec::Illisible));
    }

    #[test]
    fn empreinte_lue() {
        let h = "ab".repeat(32);
        assert_eq!(empreinte(&format!("{h}  a.exe\n"), "a.exe"), Some([0xab; 32]));
        assert_eq!(empreinte(&h.to_uppercase(), "a.exe"), Some([0xab; 32]));
        assert_eq!(empreinte(&format!("{h} *a.exe"), "a.exe"), Some([0xab; 32]));
        for t in [format!("{h}  b.exe"), h[1..].to_string(), format!("{h}0"), format!("g{}", &h[1..]), String::new(), format!("{h} a.exe autre"), "é".repeat(32)] {
            assert_eq!(empreinte(&t, "a.exe"), None, "{t}");
        }
    }

    #[test]
    fn nouveautes_en_texte_brut() {
        let corps = "## Sooavoice 9.2\r\n\r\n![image](https://x/y.png)\n- **Recherche** dans les [réunions](https://exemple.invalid) et `l'historique`. Avec tous les détails.\n\
                     * <script>alert(1)</script>\n\n```\ncode\n```\n---\n| a | b |\n## Installation\n- Lancez l'installateur\n## Aussi\nTexte [sans lien\u{202e}\u{7}\n";
        assert_eq!(nouveautes(corps), ["Recherche dans les réunions et l'historique", "<script>alert(1)</script>", "Texte [sans lien"]);
        let long = format!("- {}\n", "é".repeat(900)).repeat(20);
        let n = nouveautes(&long);
        assert!(n.len() == NOUVEAUTES_MAX && n.iter().all(|l| l.chars().count() <= LIGNE_MAX + 1));
    }
}

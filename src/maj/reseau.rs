//! Lectures HTTPS par WinHTTP (celui de Windows : ses certificats, son proxy). Seulement des GET,
//! sans cookie ni identification, vers des adresses connues ; chaque redirection est contrôlée.

use super::publication::Publication;
use super::{Annule, DEPOT, Echec};
use std::ffi::c_void;
use std::time::{Duration, Instant};
use windows::Win32::Networking::WinHttp::*;
use windows::core::{HSTRING, PCWSTR, w};

/// Rien d'identifiant : ni version, ni machine.
const AGENT: PCWSTR = w!("sooavoice");
/// La réponse de l'API et le fichier `.sha256` sont petits.
const REPONSE_MAX: u64 = 2 << 20;
const EMPREINTE_MAX: u64 = 4096;
/// Durée totale d'une petite lecture. Un téléchargement n'a de limite qu'entre deux morceaux.
const PETITE_LECTURE: Duration = Duration::from_secs(60);
const REDIRECTIONS_MAX: usize = 4;
/// Où GitHub range les fichiers des versions publiées.
const DEPOTS_DE_FICHIERS: [&str; 2] = ["release-assets.githubusercontent.com", "objects.githubusercontent.com"];

/// Ce qu'on est en train de lire, donc où on a le droit d'aller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lecture {
    Api,
    Fichier,
}

/// Adresse HTTPS découpée. Tout ce qui sort de l'ordinaire est refusé (port, compte, espace…).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Adresse {
    hote: String,
    /// Avec la partie « ? ».
    chemin: String,
}

impl Adresse {
    fn lire(s: &str) -> Option<Self> {
        let r = s.strip_prefix("https://")?;
        if s.len() > 8192 || !s.bytes().all(|b| b.is_ascii_graphic() && !b"\\\"<>^`{|}#".contains(&b)) {
            return None;
        }
        let (hote, chemin) = r.split_at(r.find('/')?);
        let ok = !hote.is_empty() && hote.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
        ok.then(|| Self { hote: hote.to_ascii_lowercase(), chemin: chemin.to_string() })
    }

    /// `redirigee` : l'adresse vient de la réponse d'un serveur, et non de nous.
    fn permise(&self, l: Lecture, redirigee: bool) -> bool {
        let sans_detour = !self.chemin.contains("..") && !self.chemin.contains('%');
        match (l, self.hote.as_str()) {
            (Lecture::Api, "api.github.com") => self.chemin == format!("/repos/{DEPOT}/releases/latest"),
            (Lecture::Fichier, "github.com") => sans_detour && self.chemin.starts_with(&format!("/{DEPOT}/releases/download/")),
            (Lecture::Fichier, h) => redirigee && DEPOTS_DE_FICHIERS.contains(&h),
            _ => false,
        }
    }
}

/// Poignée WinHTTP, fermée une seule fois.
struct Poignee(*mut c_void);

impl Poignee {
    fn nouvelle(p: *mut c_void) -> Result<Self, Echec> {
        if p.is_null() { Err(traduire(&windows::core::Error::from_thread())) } else { Ok(Self(p)) }
    }
}

impl Drop for Poignee {
    fn drop(&mut self) {
        // SAFETY : poignée valide, fermée ici seulement.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn traduire(e: &windows::core::Error) -> Echec {
    match (e.code().0 as u32) & 0xFFFF {
        // Certificat refusé : ERROR_WINHTTP_SECURE_FAILURE et voisins.
        12037 | 12038 | 12044 | 12045 | 12157 | 12169 | 12170 | 12175 | 12179 => Echec::Certificat,
        12152 => Echec::Illisible,
        _ => {
            tracing::debug!("WinHTTP : {e}");
            Echec::HorsLigne
        }
    }
}

pub struct Reseau {
    session: Poignee,
    /// Essais : port d'un serveur local qui répond à la place de tous les autres. Les adresses, elles,
    /// restent les vraies et suivent les mêmes règles.
    #[cfg(test)]
    essai: Option<u16>,
}

impl Reseau {
    pub fn nouveau() -> Result<Self, Echec> {
        Self::session(WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY)
    }

    #[cfg(test)]
    pub(crate) fn vers_ce_pc(port: u16) -> Self {
        Self { essai: Some(port), ..Self::session(WINHTTP_ACCESS_TYPE_NO_PROXY).unwrap() }
    }

    fn session(acces: WINHTTP_ACCESS_TYPE) -> Result<Self, Echec> {
        // SAFETY : chaînes statiques ; poignée contrôlée puis fermée au Drop.
        let session = Poignee::nouvelle(unsafe { WinHttpOpen(AGENT, acces, PCWSTR::null(), PCWSTR::null(), 0) })?;
        // SAFETY : session valide. Résolution, connexion, envoi, réponse (millisecondes).
        unsafe { WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000) }.map_err(|e| traduire(&e))?;
        Ok(Self {
            session,
            #[cfg(test)]
            essai: None,
        })
    }

    #[cfg(not(test))]
    fn destination(&self, a: &Adresse) -> (String, u16, bool) {
        (a.hote.clone(), 443, true)
    }
    #[cfg(test)]
    fn destination(&self, a: &Adresse) -> (String, u16, bool) {
        self.essai.map_or((a.hote.clone(), 443, true), |port| ("127.0.0.1".into(), port, false))
    }

    /// Dernière version publiée. None : aucune qui convienne.
    pub fn derniere_publication(&self) -> Result<Option<Publication>, Echec> {
        let url = format!("https://api.github.com/repos/{DEPOT}/releases/latest");
        match self.petite(&url, Lecture::Api, REPONSE_MAX, &Annule::default()) {
            Ok(json) => Publication::lire(&json),
            // Aucune version publiée.
            Err(Echec::Serveur(404)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn empreinte(&self, p: &Publication, annule: &Annule) -> Result<[u8; 32], Echec> {
        let t = self.petite(&p.adresse_empreinte(), Lecture::Fichier, EMPREINTE_MAX, annule)?;
        std::str::from_utf8(&t).ok().and_then(|t| super::publication::empreinte(t, &p.nom())).ok_or(Echec::Illisible)
    }

    fn petite(&self, url: &str, l: Lecture, max: u64, annule: &Annule) -> Result<Vec<u8>, Echec> {
        let mut r = Vec::new();
        let debut = Instant::now();
        self.lire(url, l, annule, &mut |m| {
            if debut.elapsed() > PETITE_LECTURE {
                return Err(Echec::HorsLigne);
            }
            r.extend_from_slice(m);
            if r.len() as u64 > max { Err(Echec::Illisible) } else { Ok(()) }
        })?;
        Ok(r)
    }

    /// Lit l'installateur, morceau par morceau.
    pub fn installateur(&self, p: &Publication, annule: &Annule, morceau: &mut dyn FnMut(&[u8]) -> Result<(), Echec>) -> Result<(), Echec> {
        self.lire(&p.adresse_installateur(), Lecture::Fichier, annule, morceau)
    }

    fn lire(&self, url: &str, l: Lecture, annule: &Annule, morceau: &mut dyn FnMut(&[u8]) -> Result<(), Echec>) -> Result<(), Echec> {
        let mut a = Adresse::lire(url).filter(|a| a.permise(l, false)).ok_or(Echec::Adresse)?;
        for _ in 0..=REDIRECTIONS_MAX {
            annule.verifier()?;
            match self.demander(&a, l, annule, morceau)? {
                None => return Ok(()),
                Some(suite) => {
                    a = Adresse::lire(&suite).filter(|a| a.permise(l, true)).ok_or_else(|| {
                        // Sans l'adresse complète : elle porte des jetons.
                        tracing::warn!(hote = Adresse::lire(&suite).map(|a| a.hote), "redirection refusée");
                        Echec::Adresse
                    })?
                }
            }
        }
        Err(Echec::Adresse)
    }

    /// Une requête. Rend l'adresse où elle est redirigée, s'il y en a une.
    fn demander(&self, a: &Adresse, l: Lecture, annule: &Annule, morceau: &mut dyn FnMut(&[u8]) -> Result<(), Echec>) -> Result<Option<String>, Echec> {
        let (hote, port, sur) = self.destination(a);
        let t = |e: windows::core::Error| traduire(&e);
        // SAFETY : chaînes et tampons valides pendant chaque appel ; poignées fermées dans l'ordre
        // inverse de leur ouverture par leur Drop.
        unsafe {
            let connexion = Poignee::nouvelle(WinHttpConnect(self.session.0, &HSTRING::from(hote), port, 0))?;
            let drapeaux = if sur { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let requete = Poignee::nouvelle(WinHttpOpenRequest(
                connexion.0,
                w!("GET"),
                &HSTRING::from(a.chemin.as_str()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                drapeaux,
            ))?;
            let sans = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_AUTHENTICATION;
            WinHttpSetOption(Some(requete.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&sans.to_ne_bytes())).map_err(t)?;
            let mut entetes = String::from(if l == Lecture::Api { "Accept: application/vnd.github+json" } else { "Accept: application/octet-stream" });
            if !sur {
                entetes += &format!("\r\nX-Hote: {}", a.hote);
            }
            let entetes: Vec<u16> = entetes.encode_utf16().collect();
            WinHttpSendRequest(requete.0, Some(&entetes), None, 0, 0, 0).map_err(t)?;
            WinHttpReceiveResponse(requete.0, std::ptr::null_mut()).map_err(t)?;
            match self::nombre(&requete, WINHTTP_QUERY_STATUS_CODE).ok_or(Echec::Illisible)? {
                200 => {}
                301 | 302 | 303 | 307 | 308 => return self::texte(&requete, WINHTTP_QUERY_LOCATION).map(Some).ok_or(Echec::Adresse),
                403 | 429 if l == Lecture::Api => return Err(Echec::Limite),
                code => return Err(Echec::Serveur(code)),
            }
            let attendu = self::texte(&requete, WINHTTP_QUERY_CONTENT_LENGTH).and_then(|t| t.trim().parse::<u64>().ok());
            let (mut tampon, mut recu) = (vec![0u8; 128 * 1024], 0u64);
            loop {
                annule.verifier()?;
                let mut n = 0u32;
                WinHttpReadData(requete.0, tampon.as_mut_ptr().cast(), tampon.len() as u32, &mut n).map_err(|_| Echec::Coupe)?;
                let Some(m) = tampon.get(..n as usize).filter(|m| !m.is_empty()) else { break };
                recu += m.len() as u64;
                morceau(m)?;
            }
            if attendu.is_some_and(|x| x != recu) { Err(Echec::Coupe) } else { Ok(None) }
        }
    }
}

fn nombre(r: &Poignee, quoi: u32) -> Option<u32> {
    let (mut v, mut n) = (0u32, 4u32);
    // SAFETY : un u32 local de 4 octets.
    unsafe { WinHttpQueryHeaders(r.0, quoi | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some((&raw mut v).cast()), &mut n, std::ptr::null_mut()) }.ok()?;
    Some(v)
}

fn texte(r: &Poignee, quoi: u32) -> Option<String> {
    let mut t = vec![0u16; 8192];
    let mut n = (t.len() * 2) as u32;
    // SAFETY : tampon de `n` octets ; trop petit, l'appel échoue sans écrire au-delà.
    unsafe { WinHttpQueryHeaders(r.0, quoi, PCWSTR::null(), Some(t.as_mut_ptr().cast()), &mut n, std::ptr::null_mut()) }.ok()?;
    String::from_utf16(t.get(..n as usize / 2)?).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// Petit serveur HTTP local. `repondre(hôte voulu, chemin)` rend la réponse entière, en octets.
    pub(crate) struct Serveur {
        pub port: u16,
        pub demandes: Arc<Mutex<Vec<String>>>,
    }

    pub(crate) fn serveur(repondre: impl Fn(&str, &str) -> Vec<u8> + Send + 'static) -> Serveur {
        let ecoute = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = ecoute.local_addr().unwrap().port();
        let demandes = Arc::new(Mutex::new(Vec::new()));
        let d = demandes.clone();
        std::thread::spawn(move || {
            for c in ecoute.incoming() {
                let Ok(mut c) = c else { return };
                let mut tete = String::new();
                let mut l = BufReader::new(c.try_clone().unwrap());
                while l.read_line(&mut tete).is_ok_and(|n| n > 2) {}
                let chemin = tete.split(' ').nth(1).unwrap_or_default().to_string();
                let hote = tete.lines().find_map(|l| l.strip_prefix("X-Hote: ")).unwrap_or_default().to_string();
                d.lock().unwrap().push(tete);
                let _ = c.write_all(&repondre(&hote, &chemin));
            }
        });
        Serveur { port, demandes }
    }

    pub(crate) fn ok(corps: &[u8]) -> Vec<u8> {
        [format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", corps.len()).as_bytes(), corps].concat()
    }
    pub(crate) fn vide(code: u32, entetes: &str) -> Vec<u8> {
        format!("HTTP/1.1 {code} X\r\n{entetes}Content-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
    }

    #[test]
    fn adresses_permises() {
        let p = |s: &str, l, r| Adresse::lire(s).is_some_and(|a| a.permise(l, r));
        let bonne = "https://github.com/Flo976/sooavoice/releases/download/v9.2.0/Sooavoice-Setup-9.2.0.exe";
        assert!(p(bonne, Lecture::Fichier, false) && p(bonne, Lecture::Fichier, true));
        assert!(p("https://api.github.com/repos/Flo976/sooavoice/releases/latest", Lecture::Api, false));
        let rangee = "https://release-assets.githubusercontent.com/github-production-release-asset/1?sp=r&sig=a%2Fb";
        assert!(p(rangee, Lecture::Fichier, true));
        assert!(!p(rangee, Lecture::Fichier, false), "seulement après une redirection");
        for s in [
            "http://github.com/Flo976/sooavoice/releases/download/v9.2.0/a.exe",
            "https://github.com/autre/sooavoice/releases/download/v9.2.0/a.exe",
            "https://github.com/Flo976/sooavoice/releases/download/../../../autre/a.exe",
            "https://github.com/Flo976/sooavoice/releases/download/%2e%2e/a.exe",
            "https://github.com.exemple.invalid/Flo976/sooavoice/releases/download/v9.2.0/a.exe",
            "https://github.com@exemple.invalid/Flo976/sooavoice/releases/download/a.exe",
            "https://github.com:444/Flo976/sooavoice/releases/download/v9.2.0/a.exe",
            "https://exemple.githubusercontent.com/a.exe",
            "https://api.github.com/repos/Flo976/sooavoice/releases/latest",
            "file:///C:/Windows/System32/calc.exe",
            "//exemple.invalid/a.exe",
            "",
        ] {
            assert!(!p(s, Lecture::Fichier, true), "{s}");
        }
        assert!(!p("https://api.github.com/repos/autre/sooavoice/releases/latest", Lecture::Api, true));
    }

    #[test]
    fn recherche_par_le_reseau() {
        let r = super::super::publication::tests::reponse("v9.2.0", "9.2.0").to_string();
        let s = serveur(move |hote, chemin| {
            assert_eq!((hote, chemin), ("api.github.com", "/repos/Flo976/sooavoice/releases/latest"));
            ok(r.as_bytes())
        });
        let p = Reseau::vers_ce_pc(s.port).derniere_publication().unwrap().unwrap();
        assert_eq!(p.version.to_string(), "9.2.0");
        // Rien d'autre n'est envoyé que ces en-têtes.
        let d = s.demandes.lock().unwrap();
        let mut noms: Vec<&str> = d[0].lines().skip(1).filter_map(|l| l.split_once(':').map(|x| x.0)).collect();
        noms.sort_unstable();
        assert_eq!(noms, ["Accept", "Connection", "Host", "User-Agent", "X-Hote"]);
        assert!(d[0].contains("User-Agent: sooavoice\r\n"), "{}", d[0]);
    }

    #[test]
    fn reponses_du_serveur() {
        let cas: [(Vec<u8>, Result<Option<Publication>, Echec>); 7] = [
            (vide(404, ""), Ok(None)),
            (vide(403, ""), Err(Echec::Limite)),
            (vide(429, ""), Err(Echec::Limite)),
            (vide(500, ""), Err(Echec::Serveur(500))),
            (ok(b"<html>Bienvenue sur le wifi</html>"), Err(Echec::Illisible)),
            (vide(302, "Location: https://exemple.invalid/repos/Flo976/sooavoice/releases/latest\r\n"), Err(Echec::Adresse)),
            (b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\nConnection: close\r\n\r\n{".to_vec(), Err(Echec::Coupe)),
        ];
        for (reponse, attendu) in cas {
            let r = reponse.clone();
            let s = serveur(move |_, _| r.clone());
            assert_eq!(Reseau::vers_ce_pc(s.port).derniere_publication(), attendu, "{}", String::from_utf8_lossy(&reponse));
        }
        // Sans fin : arrêtée à la taille permise.
        let s = serveur(|_, _| ok(&vec![b' '; REPONSE_MAX as usize + 1]));
        assert_eq!(Reseau::vers_ce_pc(s.port).derniere_publication(), Err(Echec::Illisible));
    }

    #[test]
    fn hors_ligne() {
        // Port libéré aussitôt : plus personne n'y répond.
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(Reseau::vers_ce_pc(port).derniere_publication(), Err(Echec::HorsLigne));
    }

    /// Les redirections sont suivies seulement vers les fichiers de GitHub, et pas sans fin.
    #[test]
    fn redirections_controlees() {
        let p = Publication::essai("9.2.0", Some(4));
        let lire = |vers: &'static str| {
            let s = serveur(move |hote, _| if hote == "github.com" { vide(302, &format!("Location: {vers}\r\n")) } else { ok(b"MZ..") });
            let mut recu = Vec::new();
            let r = Reseau::vers_ce_pc(s.port).installateur(&p, &Annule::default(), &mut |m| {
                recu.extend_from_slice(m);
                Ok(())
            });
            let n = s.demandes.lock().unwrap().len();
            (r, recu, n)
        };
        assert_eq!(lire("https://release-assets.githubusercontent.com/x?sig=1"), (Ok(()), b"MZ..".to_vec(), 2));
        for vers in ["https://exemple.invalid/a.exe", "http://release-assets.githubusercontent.com/x", "/ailleurs", "https://github.com/autre/a"] {
            assert_eq!(lire(vers), (Err(Echec::Adresse), Vec::new(), 1), "{vers}");
        }
        let (r, _, n) = lire("https://github.com/Flo976/sooavoice/releases/download/v9.2.0/encore.exe");
        assert_eq!((r, n), (Err(Echec::Adresse), REDIRECTIONS_MAX + 1), "boucle");
    }

    /// Une vraie lecture de l'API publique, à la demande : `--ignored vraie_lecture`.
    #[test]
    #[ignore = "utilise Internet"]
    fn vraie_lecture() {
        println!("{:#?}", Reseau::nouveau().unwrap().derniere_publication());
    }
}

//! Linux et Mac : une version plus récente est cherchée et annoncée, puis sa page s'ouvre dans le navigateur.
//! Le remplacement en un clic n'est pas prévu pour la première version : rien n'est téléchargé.

pub mod reseau {
    use super::super::{DEPOT, Echec, publication::Publication};
    use std::io::Read;
    use std::time::Duration;

    /// La réponse décrit `VERSIONS` versions, avec leurs nouveautés et leurs fichiers.
    const REPONSE_MAX: u64 = 4 << 20;
    const VERSIONS: u32 = 20;

    /// Une seule adresse, en HTTPS, sans cookie ni identification ; aucune redirection n'est suivie.
    pub struct Reseau {
        agent: ureq::Agent,
        serveur: String,
    }

    impl Reseau {
        pub fn nouveau() -> Result<Self, Echec> {
            Ok(Self::vers("https://api.github.com", true))
        }

        /// `https` : faux pour le serveur des essais.
        fn vers(serveur: &str, https: bool) -> Self {
            let agent = ureq::AgentBuilder::new()
                .https_only(https)
                .try_proxy_from_env(https)
                // Rien d'identifiant : ni version, ni machine.
                .user_agent("sooavoice")
                .timeout_connect(Duration::from_secs(10))
                .timeout(Duration::from_secs(60))
                .redirects(0)
                .build();
            Self { agent, serveur: serveur.into() }
        }

        /// Dernière version publiée pour ce système. None : aucune.
        pub fn derniere_publication(&self) -> Result<Option<Publication>, Echec> {
            let url = format!("{}/repos/{DEPOT}/releases?per_page={VERSIONS}", self.serveur);
            let r = match self.agent.get(&url).set("Accept", "application/vnd.github+json").call() {
                Ok(r) => r,
                // Dépôt sans version, comme sous Windows.
                Err(ureq::Error::Status(404, _)) => return Ok(None),
                Err(ureq::Error::Status(403 | 429, _)) => return Err(Echec::Limite),
                Err(ureq::Error::Status(code, _)) => return Err(Echec::Serveur(code.into())),
                Err(ureq::Error::Transport(t)) => return Err(traduire(&t)),
            };
            match r.status() {
                200 => {}
                300..400 => return Err(Echec::Adresse),
                code => return Err(Echec::Serveur(code.into())),
            }
            let mut json = Vec::new();
            r.into_reader().take(REPONSE_MAX + 1).read_to_end(&mut json).map_err(|_| Echec::Coupe)?;
            if json.len() as u64 > REPONSE_MAX {
                return Err(Echec::Illisible);
            }
            Publication::lire_liste(&json, std::env::consts::OS, std::env::consts::ARCH)
        }
    }

    fn traduire(t: &ureq::Transport) -> Echec {
        tracing::debug!("GitHub : {t}");
        // rustls : « invalid peer certificate: … », sans type accessible d'ici.
        if t.to_string().contains("certificate") { Echec::Certificat } else { Echec::HorsLigne }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::modeles::tests::{reponse, serveur};
        use serde_json::json;

        fn lire(r: Vec<u8>) -> Result<Option<Publication>, Echec> {
            let (a, _) = serveur(move |_, _| r.clone());
            Reseau::vers(&a, false).derniere_publication()
        }
        fn ok(corps: &[u8]) -> Vec<u8> {
            reponse(200, "", corps.len(), corps)
        }

        #[test]
        fn recherche_par_le_reseau() {
            let paquet = if cfg!(target_os = "macos") { "macos-arm64.dmg" } else { "linux-x86_64.deb" };
            let version = |v: &str, f: String| json!({ "tag_name": format!("v{v}"), "body": "- Nouveau", "assets": [{ "name": f, "size": 9 }] });
            let l = json!([version("9.3.0", "Sooavoice-Setup-9.3.0.exe".into()), version("9.2.0", format!("Sooavoice-9.2.0-{paquet}"))]).to_string();
            let (a, demandes) = serveur(move |_, _| ok(l.as_bytes()));
            let p = Reseau::vers(&a, false).derniere_publication().unwrap();
            // Un essai lancé sur une machine pour laquelle rien n'est fait ne trouve rien.
            let faite = cfg!(any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64")));
            assert_eq!(p.map(|p| p.version.to_string()), faite.then(|| "9.2.0".to_string()));
            // Rien d'autre n'est envoyé que ces en-têtes.
            let d = demandes.lock().unwrap();
            assert!(d.len() == 1 && d[0].starts_with("GET /repos/Flo976/sooavoice/releases?per_page=20 "), "{d:?}");
            let mut noms: Vec<String> = d[0].lines().skip(1).filter_map(|l| l.split_once(':').map(|x| x.0.to_lowercase())).collect();
            noms.sort_unstable();
            assert_eq!(noms, ["accept", "accept-encoding", "host", "user-agent"]);
            assert!(d[0].contains("User-Agent: sooavoice\r\n"));
        }

        #[test]
        fn reponses_du_serveur() {
            assert_eq!(lire(ok(b"[]")), Ok(None));
            assert_eq!(lire(reponse(404, "", 0, b"")), Ok(None));
            for code in [403, 429] {
                assert_eq!(lire(reponse(code, "", 0, b"")), Err(Echec::Limite));
            }
            assert_eq!(lire(reponse(500, "", 0, b"")), Err(Echec::Serveur(500)));
            assert_eq!(lire(ok(b"<html>Bienvenue sur le wifi</html>")), Err(Echec::Illisible));
            assert_eq!(lire(reponse(200, "", 500, b"[")), Err(Echec::Coupe));
            assert_eq!(lire(reponse(302, "Location: https://exemple.invalid/\r\n", 0, b"")), Err(Echec::Adresse));
            assert_eq!(lire(ok(&vec![b' '; REPONSE_MAX as usize + 1])), Err(Echec::Illisible));
        }

        /// Une vraie connexion TLS, avec un certificat que personne ne garantit : `--ignored certificat`.
        #[test]
        #[ignore = "lance openssl"]
        fn certificat_inconnu_refuse() {
            use std::process::{Command, Stdio};
            let d = std::env::temp_dir().join(format!("sooavoice-essai-tls-{}", std::process::id()));
            std::fs::create_dir_all(&d).unwrap();
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            let openssl = |t: &str| {
                let mut c = Command::new("openssl");
                c.current_dir(&d).args(t.split(' ')).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                c
            };
            assert!(openssl("req -x509 -newkey rsa:2048 -nodes -subj /CN=localhost -addext subjectAltName=DNS:localhost -keyout k -out c").status().unwrap().success());
            let mut s = openssl(&format!("s_server -accept {port} -key k -cert c -www")).spawn().unwrap();
            let r = (0..50).find_map(|_| {
                std::thread::sleep(Duration::from_millis(100));
                Reseau::vers(&format!("https://localhost:{port}"), true).derniere_publication().err().filter(|e| *e != Echec::HorsLigne)
            });
            let _ = (s.kill(), s.wait(), std::fs::remove_dir_all(&d));
            assert_eq!(r, Some(Echec::Certificat));
        }

        #[test]
        fn hors_ligne_ou_sans_https() {
            // Port libéré aussitôt : plus personne n'y répond.
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            assert_eq!(Reseau::vers(&format!("http://127.0.0.1:{port}"), false).derniere_publication(), Err(Echec::HorsLigne));
            // Hors des essais, rien ne part en clair.
            let (a, demandes) = serveur(|_, _| ok(b"[]"));
            assert!(Reseau::vers(&a, true).derniere_publication().is_err() && demandes.lock().unwrap().is_empty());
        }
    }
}

pub mod paquet {
    use super::super::{Annule, Echec, publication::Publication};
    use super::reseau::Reseau;

    /// Sans valeur : aucun installateur n'est téléchargé.
    #[derive(Debug)]
    pub enum Paquet {}

    /// Jamais demandé : `Suivi` ne propose ici que la page de la version.
    pub fn telecharger(_r: &Reseau, _p: &Publication, _annule: &Annule, _progression: &dyn Fn(u64)) -> Result<Paquet, Echec> {
        Err(Echec::Relais("cette version s'installe depuis sa page".into()))
    }

    /// Aucune mise à jour précédente n'a rien laissé.
    pub fn nettoyer(_avant: std::time::SystemTime) {}
}

pub mod relais {
    use super::super::{Annule, Echec, Envoi};
    use super::paquet::Paquet;
    use std::path::Path;
    use std::sync::{Arc, OnceLock};

    pub const COMMANDE: &str = "maj-relais";
    pub const OPTION: &str = "--apres-maj=";
    pub static RETOUR: OnceLock<u32> = OnceLock::new();

    /// Sans valeur : aucun relais n'est lancé.
    #[derive(Debug)]
    pub enum Attente {}

    impl Attente {
        pub fn installer(&self) -> bool {
            match *self {}
        }
        pub fn vu(&self) {
            match *self {}
        }
    }

    pub fn preparer(_op: u64, paquet: Paquet, _exe: &Path, _annule: &Annule, _envoi: Envoi) -> Result<Arc<Attente>, Echec> {
        match paquet {}
    }

    /// Code de sortie d'une commande refusée.
    pub fn executer(_args: &[String]) -> i32 {
        2
    }
}

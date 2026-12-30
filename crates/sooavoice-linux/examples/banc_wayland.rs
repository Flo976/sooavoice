//! Banc des essais Wayland, lancé par `essais/wayland.sh` dans le bac à sable, sous un vrai bureau sans écran
//! (Mutter, KWin ou Sway) et un faux portail. Sous Mutter, les touches arrivent pour de vrai dans la fenêtre.

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() {
    linux::main()
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{BufRead, BufReader, Write};
    use std::path::PathBuf;
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
    use std::time::{Duration, Instant};

    use sooavoice_linux::*;

    fn pause(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    fn b() -> &'static dyn Bureau {
        bureau().expect("session Wayland")
    }

    fn inconnue() -> u64 {
        let f = b().fenetre().unwrap();
        assert_eq!((f.classe.as_str(), f.pid, f.titre.as_str()), (portail::FENETRE_INCONNUE, 0, ""), "fenêtre Wayland : inconnue");
        f.id
    }

    /// Programme commandé par son entrée, une réponse par ligne.
    struct Aide {
        enfant: Child,
        entree: ChildStdin,
        sortie: BufReader<ChildStdout>,
    }

    impl Aide {
        fn lancer(script: &str, args: &[&str]) -> Self {
            let essais = std::env::var("SOOAVOICE_ESSAIS").expect("à lancer par essais/wayland.sh");
            let mut enfant = Command::new("python3")
                .arg(format!("{essais}/{script}"))
                .args(args)
                .env("GDK_BACKEND", "wayland")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let (entree, sortie) = (enfant.stdin.take().unwrap(), BufReader::new(enfant.stdout.take().unwrap()));
            Self { enfant, entree, sortie }
        }

        fn ligne(&mut self) -> String {
            let mut r = String::new();
            self.sortie.read_line(&mut r).unwrap();
            r.trim_end().to_owned()
        }

        fn dire(&mut self, l: &str) -> String {
            writeln!(self.entree, "{l}").unwrap();
            self.ligne()
        }

        /// Commande à `zone.py`.
        fn zone(&mut self, commande: &str, arg: &str) -> String {
            self.dire(&format!("[\"{commande}\", \"{arg}\"]"))
        }

        /// La zone finit par contenir ce texte (en JSON), et rien n'arrive ensuite.
        #[track_caller]
        fn attend(&mut self, voulu: &str) {
            let voulu: String = voulu.encode_utf16().map(|u| match u {
                10 => "\\n".to_string(),
                32..=126 => char::from(u as u8).to_string(),
                _ => format!("\\u{u:04x}"),
            }).collect();
            let (voulu, fin) = (format!("\"{voulu}\""), Instant::now() + Duration::from_secs(4));
            loop {
                let t = self.zone("texte", "");
                if t == voulu {
                    pause(80);
                    assert_eq!(self.zone("texte", ""), voulu);
                    return;
                }
                assert!(Instant::now() < fin, "voulu {voulu}\nlu    {t}");
                pause(20);
            }
        }

        fn vider(&mut self) {
            self.zone("mettre", "");
            self.zone("focus", "texte");
        }
    }

    impl Drop for Aide {
        fn drop(&mut self) {
            let _ = self.enfant.kill();
            let _ = self.enfant.wait();
        }
    }

    fn dossier() -> PathBuf {
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap()).join("jeton")
    }

    fn jeton() -> Option<String> {
        std::fs::read_to_string(dossier().join("portail.token")).ok()
    }

    /// Question laissée sans réponse, refusée, puis accordée ; ensuite, plus aucune question.
    fn accord(p: &mut Aide) {
        p.dire("attendre");
        portail::preparer(Ok(dossier()), |l| println!("    journal : {l}"));
        let t = Instant::now();
        let e = b().frapper(inconnue(), "a").unwrap_err();
        assert_eq!(e, (0, portail::ACCORD_ATTENDU.to_string()));
        assert!(t.elapsed() < Duration::from_secs(5), "ne bloque pas la dictée");
        p.dire("repondre 0");
        while jeton().is_none() {
            assert!(t.elapsed() < Duration::from_secs(10), "jeton jamais gardé");
            pause(20);
        }
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dossier().join("portail.token")).unwrap().permissions().mode() & 0o777, 0o600);
        let e = p.dire("etat");
        println!("    {e}");
        assert!(e.contains("\"questions\": 1") && e.contains("\"touches\": []"), "{e}");
    }

    fn session_fermee(p: &mut Aide) {
        let avant = jeton();
        p.dire("fermer");
        b().frapper(inconnue(), "ab").unwrap();
        let e = p.dire("etat");
        assert!(e.contains("\"questions\": 1") && e.contains("\"sessions\": 2"), "rouverte sans question : {e}");
        assert!(e.contains("\"touches\": [[97, 1], [97, 0], [98, 1], [98, 0]]"), "{e}");
        assert_ne!(jeton(), avant, "un jeton ne sert qu'une fois");
        // Fermée au milieu : a, b tapés, c pressé ; rien n'est retapé.
        p.dire("couper 5");
        let (n, raison) = b().frapper(inconnue(), "abcd").unwrap_err();
        println!("    coupée : {n} caractères, « {raison} »");
        assert_eq!(n, 3);
        assert!(p.dire("etat").contains("[[97, 1], [97, 0], [98, 1], [98, 0], [99, 1]]"));
    }

    fn refus(p: &mut Aide) {
        p.dire("refuser");
        std::fs::remove_file(dossier().join("portail.token")).unwrap();
        p.dire("fermer");
        let sans = |p: &mut Aide| {
            let (n, raison) = b().frapper(inconnue(), "a").unwrap_err();
            assert_eq!((n, raison.as_str()), (0, "autorisation refusée dans la fenêtre du bureau"));
            let e = p.dire("etat");
            assert!(e.contains("\"touches\": []"), "{e}");
            e
        };
        let (a, b) = (sans(p), sans(p));
        println!("    {b}");
        assert_eq!(a, b, "pas de deuxième question tout de suite");
    }

    fn jamais() {
        let c = inconnue();
        for mots in [false, true] {
            assert_eq!(b().effacer(c, mots, 1, saisies::total()).unwrap_err().0, 0);
        }
        assert_eq!(b().modificateurs(), None);
        assert!(!saisies::demarrer());
        assert_eq!((champ::mot_de_passe(), champ::avant_curseur(10), menu_ouvert()), (None, None, None));
        assert!(fenetres::titres().is_empty() && fenetres::est_du_bureau(c).is_none());
        assert!(presse_papiers::selection_primaire().is_err());
        assert_eq!(b().frapper(c + 1, "a").unwrap_err().0, 0, "autre cible");
    }

    fn frappe(z: &mut Aide) {
        z.vider();
        assert!(tapable("Voilà l'été, ça va ? (1+2)"), "clavier fr");
        assert!(!tapable("€"), "AltGr : à coller");
        assert_eq!(b().frapper(inconnue(), "€").unwrap_err().0, 0);
        b().frapper(inconnue(), "Voilà l'été, ça va ? (1+2)").unwrap();
        z.attend("Voilà l'été, ça va ? (1+2)");
        z.vider();
        b().frapper(inconnue(), "un\ndeux\ttrois\r\n").unwrap();
        z.attend("un deux trois ");
        z.vider();
        b().touche(inconnue(), Touche::Entree, 1).unwrap();
        z.attend("\n");
        let long = "la phrase est longue ".repeat(20);
        z.vider();
        let t = Instant::now();
        b().frapper(inconnue(), &long).unwrap();
        println!("    {} caractères en {:?}", long.len(), t.elapsed());
        z.attend(&long);
    }

    /// Le presse-papiers, vu d'une vraie fenêtre Wayland.
    fn presse(z: &mut Aide) {
        z.zone("copier", "avant");
        pause(300);
        assert_eq!(presse_papiers::lire().unwrap().as_deref(), Some("avant"));
        let s = presse_papiers::sauver().unwrap();
        let o = presse_papiers::offrir("dicté « € »").unwrap();
        pause(300);
        assert_eq!(z.zone("coller", ""), "\"dict\\u00e9 \\u00ab \\u20ac \\u00bb\"");
        assert_eq!(presse_papiers::lire().unwrap().as_deref(), Some("dicté « € »"));
        assert!(!o.attendre_lecture(Instant::now()), "lecture sans collage : pas une preuve");
        assert!(s.rendre(&o).unwrap());
        pause(300);
        assert_eq!(z.zone("coller", ""), "\"avant\"");
        // Une image revient entière.
        z.zone("copier-image", "");
        pause(300);
        let s = presse_papiers::sauver().unwrap();
        let o = presse_papiers::offrir("x").unwrap();
        pause(300);
        assert!(s.rendre(&o).unwrap());
        pause(300);
        assert_eq!(z.zone("image", ""), "[40, 30, \"123456\"]");
        // L'utilisateur a copié entre-temps : son contenu reste.
        let s = presse_papiers::sauver().unwrap();
        let o = presse_papiers::offrir("x").unwrap();
        pause(300);
        z.zone("copier", "le sien");
        pause(300);
        assert!(!s.rendre(&o).unwrap());
        assert_eq!(z.zone("coller", ""), "\"le sien\"");
    }

    fn sortie(programme: &str, args: &[&str]) -> String {
        String::from_utf8(Command::new(programme).args(args).output().unwrap().stdout).unwrap()
    }

    fn presse_sway() {
        assert!(Command::new("wl-copy").arg("avant").status().unwrap().success());
        pause(300);
        assert_eq!(presse_papiers::lire().unwrap().as_deref(), Some("avant"));
        let s = presse_papiers::sauver().unwrap();
        let o = presse_papiers::offrir("dicté « € »").unwrap();
        pause(300);
        assert_eq!(sortie("wl-paste", &["-n"]), "dicté « € »");
        assert!(sortie("wl-paste", &["-l"]).contains("x-kde-passwordManagerHint"));
        assert!(!o.attendre_lecture(Instant::now()), "lecture sans collage : pas une preuve");
        assert!(s.rendre(&o).unwrap());
        pause(300);
        assert_eq!(sortie("wl-paste", &["-n"]), "avant");
    }

    fn collage(z: &mut Aide) {
        z.vider();
        z.zone("copier", "avant");
        pause(300);
        for _ in 0..3 {
            let s = presse_papiers::sauver().unwrap();
            let o = presse_papiers::offrir("10 € ").unwrap();
            let t = Instant::now();
            b().touche(inconnue(), Touche::Coller, 1).unwrap();
            let lu = o.attendre_lecture(Instant::now() + Duration::from_secs(3));
            assert!(lu, "collage prouvé ; zone : {}", z.zone("texte", ""));
            println!("    collé et prouvé en {:?}", t.elapsed());
            pause(200);
            assert!(s.rendre(&o).unwrap());
        }
        z.attend("10 € 10 € 10 € ");
        pause(300);
        assert_eq!(z.zone("coller", ""), "\"avant\"");
        // Rien ne lit : pas de preuve.
        z.zone("focus", "bouton");
        let o = presse_papiers::offrir("perdu").unwrap();
        b().touche(inconnue(), Touche::Coller, 1).unwrap();
        assert!(!o.attendre_lecture(Instant::now() + Duration::from_secs(1)));
        // Un gestionnaire lit un peu après la copie, et la fenêtre ne colle rien : toujours pas de preuve.
        pause(400);
        let o = presse_papiers::offrir("perdu aussi").unwrap();
        z.zone("lire-dans", "200");
        b().touche(inconnue(), Touche::Coller, 1).unwrap();
        assert!(!o.attendre_lecture(Instant::now() + Duration::from_secs(1)), "lecteur tardif pris pour l'application");
        assert_eq!(presse_papiers::lire().unwrap().as_deref(), Some("perdu aussi"));
        z.zone("focus", "texte");
    }

    fn jonction(p: &mut Aide, z: &mut Aide) {
        z.vider();
        pause(600);
        b().frapper(inconnue(), "a").unwrap();
        let avant = saisies::jonction();
        pause(700);
        assert_eq!(saisies::jonction(), avant, "notre propre frappe ne compte pas");
        p.dire("utilisateur 98");
        pause(50);
        let apres = saisies::jonction();
        assert!(apres > avant);
        assert_eq!(saisies::jonction(), apres, "le même geste ne compte qu'une fois");
        z.attend("ab");
    }

    pub fn main() {
        assert_eq!(std::env::var("BAC").as_deref(), Ok("1"), "seulement dans scripts/linux/bac.sh");
        assert_eq!(*session(), Session::Portail);
        let nom = std::env::var("BUREAU").unwrap();
        let (mutter, sway) = (nom == "mutter", nom == "sway");
        let mut p = Aide::lancer("faux_portail.py", &[]);
        assert_eq!(p.ligne(), "prêt");
        let mut rates = 0;
        let mut partie = |nom: &str, f: &mut dyn FnMut()| {
            println!("{nom}");
            let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_ok();
            println!("  {}", if ok { "réussi" } else { "ÉCHEC" });
            rates += usize::from(!ok);
        };
        if mutter {
            // Un appui sur Ctrl : le bureau a dès lors un clavier, comme un vrai poste.
            p.dire("utilisateur 65507");
        }
        if sway {
            // Sway n'a ni clavier ici, ni portail pour taper : le presse-papiers seulement.
            partie("presse-papiers", &mut presse_sway);
            println!("{rates} échec(s)");
            std::process::exit(i32::from(rates > 0));
        }
        partie("accord", &mut || accord(&mut p));
        let mut z = Aide::lancer("zone.py", &["Zone", "Zone Wayland"]);
        z.zone("texte", "");
        pause(1000);
        partie("jamais", &mut jamais);
        partie("presse-papiers", &mut || presse(&mut z));
        if mutter {
            partie("frappe", &mut || frappe(&mut z));
            partie("collage", &mut || collage(&mut z));
            partie("jonction", &mut || jonction(&mut p, &mut z));
        }
        partie("session fermée", &mut || {
            p.dire("etat");
            session_fermee(&mut p)
        });
        partie("refus", &mut || refus(&mut p));
        println!("{rates} échec(s)");
        std::process::exit(i32::from(rates > 0));
    }
}

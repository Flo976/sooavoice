//! Banc des essais X11, lancé par `essais/essai.sh` dans le bac à sable (il tape vraiment).
//!
//! L'utilisateur y est joué par xdotool : ses touches ne sont pas annoncées par la crate, elles comptent
//! donc comme les siennes.

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() {
    linux::main()
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
    use std::time::{Duration, Instant};

    use sooavoice_linux::*;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, CreateWindowAux, InputFocus, WindowClass};

    fn essais() -> String {
        std::env::var("SOOAVOICE_ESSAIS").expect("à lancer par essais/essai.sh")
    }

    fn pause(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    /// Attend que `f` soit vrai, 5 s au plus.
    #[track_caller]
    fn jusqua(quoi: &str, mut f: impl FnMut() -> bool) {
        let fin = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(Instant::now() < fin, "jamais vrai : {quoi}");
            pause(20);
        }
    }

    fn lancer(programme: &str, args: &[&str]) -> String {
        let s = Command::new(programme).args(args).output().unwrap_or_else(|e| panic!("{programme} : {e}"));
        assert!(s.status.success(), "{programme} {args:?} : {}", String::from_utf8_lossy(&s.stderr));
        String::from_utf8_lossy(&s.stdout).into_owned()
    }

    /// L'utilisateur.
    fn xdotool(args: &[&str]) {
        lancer("xdotool", args);
    }

    fn disposition() -> String {
        lancer("xkbcomp", &["-w0", ":99", "-"])
    }

    struct Zone {
        enfant: Child,
        entree: ChildStdin,
        sortie: BufReader<ChildStdout>,
        titre: String,
    }

    impl Zone {
        fn ouvrir(classe: &str, titre: &str) -> Self {
            let mut enfant = Command::new("python3")
                .args([&format!("{}/zone.py", essais()), classe, titre])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let (entree, sortie) = (enfant.stdin.take().unwrap(), BufReader::new(enfant.stdout.take().unwrap()));
            let z = Self { enfant, entree, sortie, titre: titre.into() };
            z.devant();
            z
        }

        fn devant(&self) {
            jusqua(&format!("fenêtre « {} » au premier plan", self.titre), || bureau().unwrap().fenetre().is_some_and(|f| f.titre == self.titre));
        }

        /// Réponse JSON brute.
        fn dire(&mut self, commande: &str, arg: &str) -> String {
            let arg = arg.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
            writeln!(self.entree, "[\"{commande}\", \"{arg}\"]").unwrap();
            let mut r = String::new();
            self.sortie.read_line(&mut r).unwrap();
            r.trim_end().to_owned()
        }

        /// Texte de la zone, « \n » et « \t » en clair ; les autres caractères décodés.
        fn texte(&mut self) -> String {
            decoder(&self.dire("texte", ""))
        }

        #[track_caller]
        fn attend(&mut self, voulu: &str) {
            let fin = Instant::now() + Duration::from_secs(4);
            loop {
                let t = self.texte();
                if t == voulu {
                    // Rien ne doit arriver ensuite.
                    pause(60);
                    assert_eq!(self.texte(), voulu);
                    return;
                }
                assert!(Instant::now() < fin, "voulu {voulu:?}\nlu    {t:?}");
                pause(20);
            }
        }

        fn vider(&mut self) {
            self.dire("mettre", "");
            self.dire("focus", "texte");
        }
    }

    impl Drop for Zone {
        fn drop(&mut self) {
            let _ = self.enfant.kill();
            let _ = self.enfant.wait();
        }
    }

    /// Chaîne JSON vers texte.
    fn decoder(s: &str) -> String {
        let mut unites: Vec<u16> = Vec::new();
        let mut c = s.trim_matches('"').chars();
        while let Some(x) = c.next() {
            let x = match x {
                '\\' => match c.next().unwrap() {
                    'n' => '\n',
                    't' => '\t',
                    'u' => {
                        let h: String = (&mut c).take(4).collect();
                        unites.push(u16::from_str_radix(&h, 16).unwrap());
                        continue;
                    }
                    x => x,
                },
                x => x,
            };
            unites.extend(x.encode_utf16(&mut [0; 2]).iter());
        }
        String::from_utf16_lossy(&unites)
    }

    fn b() -> &'static dyn Bureau {
        bureau().expect("session X11")
    }

    /// Fenêtre au premier plan ; un numéro qui n'est à personne s'il n'y en a pas.
    fn devant() -> u64 {
        b().fenetre().map_or(u64::MAX, |f| f.id)
    }

    fn frapper(t: &str) -> Result<(), (usize, String)> {
        b().frapper(devant(), t)
    }

    fn touche(t: Touche, n: usize) -> Result<(), (usize, String)> {
        b().touche(devant(), t, n)
    }

    /// Décidé à l'instant.
    fn effacer(mots: bool, n: usize) -> Result<(), (usize, String)> {
        assert!(saisies::demarrer());
        b().effacer(devant(), mots, n, saisies::total())
    }

    fn frappe() {
        let avant = disposition();
        let mut z = Zone::ouvrir("Editeur", "Frappe");
        for t in [
            "déjà l’été ✓ €",
            "à côté, être, Noël, œuvre, ÇA, À É 😀 — « oui » … 100 %",
            "AltGr : @ # { [ | ` \\ ^ ] } ~ ¤ et Maj : 1234567890 ° + £ µ § / . ?",
            "une ligne\nune autre\tavec tabulation",
            "Aaaa bbbb CCCC dddd    quatre espaces",
        ] {
            z.vider();
            let debut = Instant::now();
            assert!(tapable(t));
            frapper(t).unwrap();
            println!("    {} caractères en {} ms", t.chars().count(), debut.elapsed().as_millis());
            z.attend(t);
        }
        assert_eq!(disposition(), avant, "disposition du clavier changée");

        // Application occupée : elle lit la disposition longtemps après la frappe.
        z.vider();
        z.dire("dormir", "1.2");
        pause(100);
        frapper("bientôt ✓ fêté").unwrap();
        z.attend("bientôt ✓ fêté");
        assert_eq!(disposition(), avant);

        // Verr. Maj mis : la casse est gardée, et la touche reste mise.
        z.vider();
        xdotool(&["key", "Caps_Lock"]);
        frapper("Été à Nosy Be ✓").unwrap();
        z.attend("Été à Nosy Be ✓");
        assert_eq!(b().modificateurs(), Some(false), "Verr. Maj n'est pas une touche tenue");
        z.vider();
        xdotool(&["key", "a"]);
        z.attend("A");
        xdotool(&["key", "Caps_Lock"]);
        z.vider();

        // Verr. Maj pressé pendant la frappe : la casse est gardée, et le choix de l'utilisateur aussi.
        z.vider();
        let long = "abcdEFGHij ".repeat(12);
        let fil = std::thread::spawn(|| {
            pause(300);
            xdotool(&["key", "Caps_Lock"]);
        });
        frapper(&long).unwrap();
        fil.join().unwrap();
        z.attend(&long);
        z.vider();
        xdotool(&["key", "a"]);
        z.attend("A");
        xdotool(&["key", "Caps_Lock"]);
        z.vider();

        // Effacement.
        frapper("un deux ✓ trois").unwrap();
        effacer(false, 7).unwrap();
        z.attend("un deux ");
        effacer(true, 1).unwrap();
        z.attend("un ");
        touche(Touche::Entree, 2).unwrap();
        z.attend("un \n\n");
    }

    fn dispositions() {
        let mut z = Zone::ouvrir("Editeur", "Dispositions");
        for (d, rang) in [("us", 0), ("de", 0), ("fr(bepo)", 0), ("be", 0), ("us,fr", 1), ("ru,fr", 0), ("fr,ru,us,de", 3)] {
            let (noms, variante) = match d.split_once('(') {
                Some((n, v)) => (n, v.trim_end_matches(')')),
                None => (d, ""),
            };
            lancer("setxkbmap", &["-layout", noms, "-variant", variante]);
            for _ in 0..rang {
                groupe_suivant();
            }
            pause(200);
            let avant = disposition();
            z.vider();
            let t = "Déjà l’été à Nosy Be : 12 % @ {€} ✓ zyqwam;!";
            if tapable(t) {
                frapper(t).unwrap_or_else(|e| panic!("{d} : {e:?}"));
                z.attend(t);
            } else {
                // Trop de lettres latines pour les touches libres : rien n'est tapé, à coller.
                assert!(d == "ru,fr", "{d}");
                assert_eq!(frapper(t).unwrap_err().0, 0);
                frapper("да ✓ é").unwrap();
                z.attend("да ✓ é");
            }
            assert_eq!(disposition(), avant, "{d}");
            // Le collage garde sa touche, même dans une disposition non latine.
            let o = presse_papiers::offrir("collé").unwrap();
            z.vider();
            touche(Touche::Coller, 1).unwrap();
            assert!(o.attendre_lecture(Instant::now() + Duration::from_secs(2)), "{d}");
            z.attend("collé");
            println!("    {d}, groupe {}", rang + 1);
        }
    }

    /// Passe au groupe suivant de la disposition, comme le ferait le bureau.
    fn groupe_suivant() {
        xdotool(&["key", "ISO_Next_Group"]);
    }

    fn arrets() {
        let avant = disposition();
        let long = "une phrase assez longue ✓ pour être interrompue en chemin, sans rien perdre. ".repeat(4);
        let total = long.chars().count();

        // Ctrl tenu avant, puis pendant.
        let mut z = Zone::ouvrir("Editeur", "Arrêts");
        xdotool(&["keydown", "ctrl"]);
        assert_eq!(b().modificateurs(), Some(true));
        let e = frapper("rien").unwrap_err();
        assert_eq!(e.0, 0, "{e:?}");
        assert_eq!(effacer(false, 1).unwrap_err().0, 0);
        xdotool(&["keyup", "ctrl"]);
        assert_eq!(b().modificateurs(), Some(false));
        z.attend("");
        let fil = std::thread::spawn(|| {
            pause(700);
            xdotool(&["keydown", "ctrl"]);
        });
        let (n, pourquoi) = frapper(&long).unwrap_err();
        fil.join().unwrap();
        xdotool(&["keyup", "ctrl"]);
        println!("    Ctrl : arrêt après {n} caractères sur {total} ({pourquoi})");
        assert!(n > 5 && n < total && pourquoi.contains("tenue"));
        z.attend(&long.chars().take(n).collect::<String>());
        assert_eq!(disposition(), avant, "disposition changée après une erreur");

        // Changement de fenêtre.
        z.vider();
        let fil = std::thread::spawn(|| {
            pause(300);
            Zone::ouvrir("Editeur", "Autre")
        });
        let (n, pourquoi) = frapper(&long.repeat(4)).unwrap_err();
        let mut autre = fil.join().unwrap();
        println!("    fenêtre : arrêt après {n} caractères ({pourquoi})");
        assert!(n > 5 && pourquoi.contains("fenêtre"), "{pourquoi}");
        z.attend(&long.repeat(4).chars().take(n).collect::<String>());
        assert_eq!(autre.texte(), "", "l'autre fenêtre n'a rien reçu");
        assert_eq!(disposition(), avant);
        drop(autre);
        z.dire("avant", "");
        z.devant();

        // Deux frappes à la fois : la seconde attend la première, la fenêtre change entre-temps. Elle n'écrit
        // pas dans la nouvelle, pas plus que l'effacement ni Entrée.
        z.vider();
        let cible = devant();
        let vues = saisies::total();
        let ouvrir = std::thread::spawn(|| {
            pause(300);
            Zone::ouvrir("Editeur", "Entre deux")
        });
        let seconde = std::thread::spawn(move || {
            pause(100);
            b().frapper(cible, "pour la cible")
        });
        assert!(b().frapper(cible, &long.repeat(4)).unwrap_err().0 > 5);
        let e = seconde.join().unwrap().unwrap_err();
        assert!(e.0 == 0 && e.1.contains("fenêtre active a changé"), "{e:?}");
        let mut autre = ouvrir.join().unwrap();
        autre.dire("mettre", "à garder");
        for r in [b().touche(cible, Touche::Entree, 1), b().touche(cible, Touche::Coller, 1), b().effacer(cible, false, 3, vues), b().effacer(cible, true, 1, vues)] {
            assert_eq!(r.unwrap_err().0, 0);
        }
        autre.attend("à garder");
        drop(autre);
        z.dire("avant", "");
        z.devant();

        // Une frappe de l'utilisateur entre deux paquets d'un même effacement.
        z.dire("mettre", &"x".repeat(60));
        z.dire("curseur", "60");
        let (cible, vues) = (devant(), saisies::total());
        b().effacer(cible, false, 20, vues).unwrap();
        xdotool(&["key", "a"]);
        jusqua("frappe vue", || saisies::total() != vues);
        let e = b().effacer(cible, false, 20, vues).unwrap_err();
        assert!(e.0 == 0 && e.1.contains("frappe"), "{e:?}");
        z.attend(&format!("{}a", "x".repeat(40)));

        // Effacement interrompu par une frappe de l'utilisateur.
        z.dire("mettre", &"x".repeat(400));
        let fil = std::thread::spawn(|| {
            pause(300);
            xdotool(&["key", "a"]);
        });
        let (n, pourquoi) = effacer(false, 400).unwrap_err();
        fil.join().unwrap();
        println!("    effacement : arrêt après {n} ({pourquoi})");
        assert!(n > 5 && n < 400 && pourquoi.contains("frappe"), "{pourquoi}");

        // Menu ouvert.
        z.vider();
        assert_eq!(menu_ouvert(), Some(false));
        z.dire("menu", "");
        jusqua("menu ouvert", || menu_ouvert() == Some(true));
        assert!(frapper("u").unwrap_err().1.contains("menu"));
        assert!(touche(Touche::Entree, 1).unwrap_err().1.contains("menu"));
        z.dire("fermer-menu", "");
        jusqua("menu fermé", || menu_ouvert() == Some(false));

        // Plus de touche libre.
        let mut args = Vec::new();
        for ligne in lancer("xmodmap", &["-pke"]).lines().filter(|l| l.trim_end().ends_with('=')) {
            args.extend(["-e".to_owned(), format!("{} F20", ligne.trim_end())]);
        }
        println!("    {} touches libres occupées", args.len() / 2);
        lancer("xmodmap", &args.iter().map(String::as_str).collect::<Vec<_>>());
        assert!(tapable("déjà") && !tapable("être"));
        let e = frapper("être").unwrap_err();
        assert!(e.0 == 0 && e.1.contains("touche libre"), "{e:?}");
        frapper("déjà").unwrap();
        z.attend("déjà");
        lancer("setxkbmap", &["fr"]);

        // Aucune fenêtre : rien n'est tapé, rien n'est effacé.
        drop(z);
        jusqua("aucune fenêtre", || b().fenetre().is_none());
        for r in [frapper("perdu"), effacer(false, 3), effacer(true, 1), touche(Touche::Coller, 1)] {
            let e = r.unwrap_err();
            assert!(e.0 == 0 && e.1.contains("aucune fenêtre"), "{e:?}");
        }
    }

    /// Petite fenêtre de ce processus, hors du gestionnaire de fenêtres, dans le coin de l'écran.
    struct NotreFenetre(x11rb::rust_connection::RustConnection, u32);

    impl NotreFenetre {
        fn ouvrir() -> Self {
            let (c, n) = x11rb::connect(None).unwrap();
            let (racine, id) = (c.setup().roots[n].root, c.generate_id().unwrap());
            let aux = CreateWindowAux::new().override_redirect(1);
            c.create_window(0, id, racine, 0, 0, 40, 40, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap().check().unwrap();
            c.map_window(id).unwrap().check().unwrap();
            Self(c, id)
        }

        fn prendre_le_clavier(&self) {
            self.0.set_input_focus(InputFocus::PARENT, self.1, x11rb::CURRENT_TIME).unwrap().check().unwrap();
        }
    }

    fn suivi() {
        assert!(saisies::demarrer(), "XInput2");
        let vues = || (saisies::touches(), saisies::touches_simples(), saisies::clics());
        let mut z = Zone::ouvrir("Editeur", "Saisies");
        let depart = vues();
        frapper("Déjà ✓ € tapé par Sooavoice").unwrap();
        effacer(false, 5).unwrap();
        touche(Touche::Coller, 1).unwrap();
        pause(200);
        assert_eq!(vues(), depart, "nos frappes ne comptent pas");
        let verifier = |quoi: &str, args: &[&str], voulu: (u64, u64, u64)| {
            let a = vues();
            xdotool(args);
            pause(100);
            let n = vues();
            assert_eq!((n.0 - a.0, n.1 - a.1, n.2 - a.2), voulu, "{quoi}");
        };
        verifier("une lettre", &["key", "a"], (1, 1, 0));
        verifier("Maj+lettre", &["key", "shift+a"], (1, 1, 0));
        verifier("raccourci", &["key", "ctrl+alt+space"], (1, 0, 0));
        verifier("modificateur seul", &["key", "ctrl"], (0, 0, 0));
        verifier("flèche", &["key", "Left"], (1, 1, 0));
        // Le pointeur est peut-être hors de la fenêtre.
        let id = b().fenetre().unwrap().id.to_string();
        xdotool(&["mousemove", "--window", &id, "100", "60"]);
        verifier("clic", &["click", "1"], (0, 0, 1));
        verifier("molette", &["click", "4"], (0, 0, 0));
        verifier("souris", &["mousemove_relative", "3", "3"], (0, 0, 0));
        xdotool(&["key", "Num_Lock"]);
        assert_eq!(b().modificateurs(), Some(false), "Verr. Num n'est pas une touche tenue");
        xdotool(&["key", "Num_Lock"]);
        // Une fenêtre de Sooavoice (bouton flottant) : ses clics ne comptent pas.
        let nous = NotreFenetre::ouvrir();
        xdotool(&["mousemove", "10", "10"]);
        verifier("clic chez nous", &["click", "1"], (0, 0, 0));
        // Les touches vont à une autre fenêtre que celle qu'annonce le bureau : cible inconnue.
        nous.prendre_le_clavier();
        assert_eq!(b().fenetre(), None);
        assert_eq!(frapper("perdu").unwrap_err().0, 0);
        assert_eq!(effacer(false, 1).unwrap_err().0, 0);
        assert_eq!((champ::mot_de_passe(), champ::avant_curseur(1)), (None, None));
        drop(nous);
        xdotool(&["windowfocus", "--sync", &id]);
        z.devant();
        // Un menu tient le clavier : la touche est vue quand même.
        z.dire("menu", "");
        jusqua("menu ouvert", || menu_ouvert() == Some(true));
        verifier("touche dans un menu", &["key", "Escape"], (1, 1, 0));
        // La même touche que nous, au milieu de notre frappe.
        jusqua("menu fermé", || menu_ouvert() == Some(false));
        let a = vues();
        let fil = std::thread::spawn(|| {
            pause(200);
            xdotool(&["key", "e"]);
        });
        frapper(&"e".repeat(100)).unwrap();
        fil.join().unwrap();
        pause(100);
        assert_eq!(vues().0 - a.0, 1, "la touche de l'utilisateur au milieu des nôtres");
        assert!(b().inactif_depuis().is_some_and(|d| d < Duration::from_secs(5)));
    }

    fn autre_programme(args: &[&str]) -> String {
        lancer(std::env::current_exe().unwrap().to_str().unwrap(), args)
    }

    fn collage() {
        let mut z = Zone::ouvrir("Editeur", "Collage");
        let dans = |ms| Instant::now() + Duration::from_millis(ms);
        z.dire("copier", "ancien contenu é✓");
        assert_eq!(presse_papiers::lire().unwrap().as_deref(), Some("ancien contenu é✓"));
        let sauve = presse_papiers::sauver().unwrap();
        let o = presse_papiers::offrir("phrase « collée » ✓").unwrap();
        // Un gestionnaire de presse-papiers lit aussitôt : ce n'est pas une preuve.
        assert_eq!(autre_programme(&["lire"]), "phrase « collée » ✓");
        // L'application visée non plus, tant que rien n'est collé.
        assert_eq!(decoder(&z.dire("coller", "")), "phrase « collée » ✓");
        assert!(!o.attendre_lecture(dans(200)));
        let debut = Instant::now();
        touche(Touche::Coller, 1).unwrap();
        assert!(o.attendre_lecture(dans(3000)), "collage lu");
        println!("    lecture prouvée en {} ms", debut.elapsed().as_millis());
        z.attend("phrase « collée » ✓");
        assert!(sauve.rendre(&o).unwrap());
        assert_eq!(autre_programme(&["lire"]), "ancien contenu é✓");
        assert_eq!(presse_papiers::lire().unwrap().as_deref(), Some("ancien contenu é✓"));

        // Collage dans une fenêtre où rien ne lit : pas de preuve, le texte reste.
        z.dire("focus", "bouton");
        let o = presse_papiers::offrir("personne").unwrap();
        touche(Touche::Coller, 1).unwrap();
        autre_programme(&["lire"]);
        assert!(!o.attendre_lecture(dans(400)), "lu par un autre programme seulement");
        assert_eq!(autre_programme(&["lire"]), "personne");

        // L'utilisateur copie entre-temps : son contenu n'est pas écrasé.
        let sauve = presse_papiers::sauver().unwrap();
        let o = presse_papiers::offrir("de passage").unwrap();
        z.dire("copier", "copie récente");
        assert!(!o.attendre_lecture(dans(3000)));
        assert!(!sauve.rendre(&o).unwrap());
        assert_eq!(presse_papiers::lire().unwrap().as_deref(), Some("copie récente"));

        // Une image est rendue.
        z.dire("copier-image", "");
        let image = z.dire("image", "");
        assert_eq!(presse_papiers::lire().unwrap(), None, "une image n'est pas du texte");
        let sauve = presse_papiers::sauver().unwrap();
        let o = presse_papiers::offrir("texte").unwrap();
        assert_eq!(z.dire("image", ""), "null");
        assert!(sauve.rendre(&o).unwrap());
        assert_eq!(z.dire("image", ""), image);
        println!("    image rendue : {image}");

        // Dessin d'un logiciel : sa propre forme est rendue avec l'image, les conversions sont écartées.
        z.dire("copier-dessin", "");
        let sauve = presse_papiers::sauver().unwrap();
        let o = presse_papiers::offrir("texte").unwrap();
        assert_eq!(z.dire("forme", "image/x-inkscape-svg"), "null");
        assert!(sauve.rendre(&o).unwrap());
        for (forme, voulu) in [("image/x-inkscape-svg", "\"<svg/>\""), ("image/png", "\"image/png\""), ("image/bmp", "null")] {
            assert_eq!(z.dire("forme", forme), voulu, "{forme}");
        }

        // Gros texte, par morceaux, dans les deux sens.
        let gros = "Un gros texte, été compris ✓.\n".repeat(40_000);
        z.vider();
        let o = presse_papiers::offrir(&gros).unwrap();
        assert!(autre_programme(&["lire"]) == gros, "gros texte lu par un autre programme");
        touche(Touche::Coller, 1).unwrap();
        assert!(o.attendre_lecture(dans(5000)), "gros texte");
        jusqua("gros texte collé", || z.texte().len() == gros.len());
        z.dire("copier", &gros);
        assert!(presse_papiers::lire().unwrap().as_deref() == Some(gros.as_str()), "gros texte d'une autre application");

        // Presse-papiers vide.
        z.vider();
        drop(z);
        jusqua("presse-papiers sans propriétaire", || presse_papiers::lire() == Ok(None));
        let sauve = presse_papiers::sauver().unwrap();
        let o = presse_papiers::offrir("x").unwrap();
        assert!(sauve.rendre(&o).unwrap());
        assert_eq!(presse_papiers::lire(), Ok(None));
    }

    fn selection() {
        let mut z = Zone::ouvrir("Editeur", "Sélection");
        assert_eq!(presse_papiers::selection_primaire(), Ok(None));
        z.dire("mettre", "Bonjour Sooatek, à bientôt");
        z.dire("surligner", "8 15");
        jusqua("mot surligné", || presse_papiers::selection_primaire() == Ok(Some("Sooatek".into())));
        // Surligné ailleurs qu'au premier plan : pas ce que l'utilisateur regarde.
        let autre = Zone::ouvrir("Editeur", "Devant");
        assert_eq!(presse_papiers::selection_primaire(), Ok(None));
        drop(autre);
    }

    fn champ_actif() {
        let mut z = Zone::ouvrir("Editeur", "Champ");
        z.dire("mettre", "Déjà l’été ✓ fini");
        z.dire("curseur", "12");
        jusqua("champ lisible", || champ::mot_de_passe() == Some(false));
        let debut = Instant::now();
        assert_eq!(champ::avant_curseur(5), Some(("été ✓".into(), false)));
        println!("    lecture en {} ms", debut.elapsed().as_millis());
        assert_eq!(champ::avant_curseur(500), Some(("Déjà l’été ✓".into(), false)));
        z.dire("surligner", "5 10");
        assert_eq!(champ::avant_curseur(500), Some(("Déjà ".into(), true)));
        z.dire("focus", "mdp");
        jusqua("focus sur le mot de passe", || champ::mot_de_passe() == Some(true));
        frapper("secret").unwrap();
        assert_eq!(z.dire("mdp", ""), "\"secret\"");
        assert_eq!(champ::avant_curseur(500), None, "un mot de passe n'est jamais lu");
        z.dire("focus", "bouton");
        // L'accessibilité de GTK suit le focus avec un léger retard.
        jusqua("focus sur le bouton", || champ::mot_de_passe().is_none());
        assert_eq!((champ::mot_de_passe(), champ::avant_curseur(5)), (None, None));
        z.dire("focus", "texte");
        jusqua("focus sur le texte", || champ::mot_de_passe() == Some(false));
        // Le champ suit la fenêtre au premier plan.
        let mut autre = Zone::ouvrir("Editeur", "Autre champ");
        autre.dire("mettre", "ailleurs");
        autre.dire("curseur", "8");
        jusqua("champ de l'autre fenêtre", || champ::avant_curseur(20) == Some(("ailleurs".into(), false)));
        drop(autre);
        drop(z);
        jusqua("aucune fenêtre", || b().fenetre().is_none());
        assert_eq!((champ::mot_de_passe(), champ::avant_curseur(5)), (None, None));
    }

    fn liste_des_fenetres() {
        let _a = Zone::ouvrir("firefox", "Réunion d’équipe – Meet — Mozilla Firefox");
        let mut t = Zone::ouvrir("XTerm", "Faux terminal");
        let f = b().fenetre().unwrap();
        assert_eq!((f.classe.as_str(), f.pid), ("XTerm", t.enfant.id()));
        assert!(est_terminal(&[&f.classe]));
        let l = fenetres::titres();
        let vus: Vec<(&str, &str)> = l.iter().map(|f| (f.classe.as_str(), f.titre.as_str())).collect();
        assert_eq!(vus, [("XTerm", "Faux terminal"), ("firefox", "Réunion d’équipe – Meet — Mozilla Firefox")]);
        // Jamais de fin de ligne ni de tabulation dans un terminal.
        frapper("rm -rf /\nun\r\ndeux\ttrois ✓\r").unwrap();
        t.attend("rm -rf / un deux trois ✓ ");
    }

    fn session_du_bureau() {
        let bus = format!("unix:path={}/faux-systeme", std::env::var("XDG_RUNTIME_DIR").unwrap());
        // Sans logind : une erreur, jamais « écran ouvert ».
        let e = autre_programme_avec(&bus, &["session"]);
        assert!(e.starts_with("erreur : état de l'écran illisible"), "{e}");
        println!("    sans logind : {}", e.trim());

        let mut demon = Command::new("dbus-daemon").args(["--session", "--nofork", "--nopidfile", &format!("--address={bus}")]).spawn().unwrap();
        pause(300);
        for verrouille in [false, true] {
            let (mut logind, mut ordres, mut reponses) = faux_logind(&bus, verrouille);
            let mut suivi = Command::new(std::env::current_exe().unwrap())
                .arg("session")
                .env("DBUS_SYSTEM_BUS_ADDRESS", &bus)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let vu = Annonces::de(suivi.stdout.take().unwrap());
            if verrouille {
                vu.dit("verrou true");
            }
            vu.dit("suivi");
            if !verrouille {
                writeln!(ordres, "verrou 1").unwrap();
                vu.dit("verrou true");
            }
            writeln!(ordres, "verrou 0").unwrap();
            vu.dit("verrou false");
            writeln!(ordres, "active 0").unwrap();
            vu.dit("verrou true");
            writeln!(ordres, "active 1").unwrap();
            vu.dit("verrou false");
            // Bureau qui n'informe pas logind.
            for actif in ["true", "false"] {
                lancer("dbus-send", &["--session", "--type=signal", "/org/freedesktop/ScreenSaver", "org.freedesktop.ScreenSaver.ActiveChanged", &format!("boolean:{actif}")]);
                vu.dit(&format!("verrou {actif}"));
            }
            if !verrouille {
                // logind lent une fois : état inconnu, donc verrouillé, puis tout reprend.
                writeln!(ordres, "muet 4").unwrap();
                assert_eq!(reponses.next().unwrap().unwrap(), "muet");
                writeln!(ordres, "active 1").unwrap();
                vu.dit("verrou true");
                vu.dit("verrou false");
                // logind seul disparu, le bus toujours là : verrouillé, jusqu'à son retour.
                demon_sans(&mut logind);
                vu.dit("verrou true");
                (logind, ordres, reponses) = faux_logind(&bus, false);
                vu.dit("verrou false");
                // La demande de délai est refaite après la lecture de l'état.
                pause(300);
            }
            writeln!(ordres, "arret").unwrap();
            vu.dit("fin");
            assert_eq!(reponses.next().unwrap().unwrap(), "levé", "l'arrêt n'est plus retenu une fois le travail fini");
            if verrouille {
                // Le bus entier perdu.
                demon.kill().unwrap();
                demon.wait().unwrap();
                vu.dit("verrou true");
            }
            demon_sans(&mut logind);
            suivi.kill().unwrap();
            suivi.wait().unwrap();
        }
    }

    /// Lignes écrites par un autre processus, attendues dix secondes au plus.
    struct Annonces(std::sync::mpsc::Receiver<String>);

    impl Annonces {
        fn de(sortie: ChildStdout) -> Self {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || BufReader::new(sortie).lines().map_while(Result::ok).try_for_each(|l| tx.send(l)));
            Self(rx)
        }

        #[track_caller]
        fn dit(&self, voulu: &str) {
            assert_eq!(self.0.recv_timeout(Duration::from_secs(10)).as_deref(), Ok(voulu));
        }
    }

    type Reponses = std::io::Lines<BufReader<ChildStdout>>;

    fn python(script: &str, args: &[&str], bus: &str) -> (Child, ChildStdin, Reponses) {
        let mut p = Command::new("python3")
            .arg(format!("{}/{script}", essais()))
            .args(args)
            .env("DBUS_SYSTEM_BUS_ADDRESS", bus)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (ordres, mut reponses) = (p.stdin.take().unwrap(), BufReader::new(p.stdout.take().unwrap()).lines());
        assert_eq!(reponses.next().unwrap().unwrap(), "prêt");
        (p, ordres, reponses)
    }

    fn faux_logind(bus: &str, verrouille: bool) -> (Child, ChildStdin, Reponses) {
        python("faux_logind.py", if verrouille { &["verrouillé"] } else { &[] }, bus)
    }

    /// Application lancée, ou relancée, pendant qu'un économiseur couvre déjà l'écran.
    fn economiseur_deja_actif() {
        let bus = format!("unix:path={}/faux-systeme-2", std::env::var("XDG_RUNTIME_DIR").unwrap());
        let mut demon = Command::new("dbus-daemon").args(["--session", "--nofork", "--nopidfile", &format!("--address={bus}")]).spawn().unwrap();
        pause(300);
        let (mut logind, _ordres, _reponses) = faux_logind(&bus, false);
        let (mut ecran, mut ordres, _r) = python("faux_economiseur.py", &[], &bus);
        let mut suivi =
            Command::new(std::env::current_exe().unwrap()).arg("session").env("DBUS_SYSTEM_BUS_ADDRESS", &bus).stdout(Stdio::piped()).spawn().unwrap();
        let vu = Annonces::de(suivi.stdout.take().unwrap());
        vu.dit("verrou true");
        vu.dit("suivi");
        for actif in ["false", "true"] {
            writeln!(ordres, "{actif}").unwrap();
            vu.dit(&format!("verrou {actif}"));
        }
        // Arrêté alors qu'il était actif : il ne couvre plus rien.
        demon_sans(&mut ecran);
        vu.dit("verrou false");
        for p in [&mut suivi, &mut logind, &mut demon] {
            demon_sans(p);
        }
    }

    fn demon_sans(p: &mut Child) {
        p.kill().unwrap();
        p.wait().unwrap();
    }

    fn autre_programme_avec(bus: &str, args: &[&str]) -> String {
        let s = Command::new(std::env::current_exe().unwrap()).args(args).env("DBUS_SYSTEM_BUS_ADDRESS", bus).output().unwrap();
        String::from_utf8_lossy(&s.stdout).into_owned()
    }

    fn sans_ecran() {
        // Sous Wayland, seuls la frappe par le portail et le presse-papiers de XWayland restent.
        let (rien, portail) = ("bureau=false saisies=false champ=None offre=false\n", "Portail bureau=true saisies=false champ=None offre=true\n");
        for (nom, v, voulu) in [("DISPLAY", "", rien), ("DISPLAY", ":98", rien), ("WAYLAND_DISPLAY", "wayland-0", portail)] {
            let s = Command::new(std::env::current_exe().unwrap()).arg("etat").env(nom, v).output().unwrap();
            let s = String::from_utf8_lossy(&s.stdout);
            println!("    {nom}={v:?} : {}", s.trim());
            assert!(s.ends_with(voulu), "{s}");
        }
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        assert_eq!(std::env::var("BAC").as_deref(), Ok("1"), "ce banc tape au clavier : seulement dans scripts/linux/bac.sh");
        match args.first().map(String::as_str) {
            Some("lire") => return print!("{}", presse_papiers::lire().unwrap().unwrap_or_default()),
            Some("etat") => {
                return println!(
                    "{:?} bureau={} saisies={} champ={:?} offre={}",
                    session(),
                    bureau().is_some(),
                    saisies::demarrer(),
                    champ::mot_de_passe(),
                    presse_papiers::offrir("x").is_ok()
                );
            }
            Some("session") => {
                match session_bureau::suivre(Box::new(|v| println!("verrou {v}")), Box::new(|| println!("fin"))) {
                    Ok(()) => println!("suivi"),
                    Err(e) => return println!("erreur : {e}"),
                }
                loop {
                    pause(1000);
                }
            }
            _ => {}
        }
        let parties: [(&str, fn()); 9] = [
            ("sans_ecran", sans_ecran),
            ("frappe", frappe),
            ("dispositions", dispositions),
            ("arrets", arrets),
            ("suivi", suivi),
            ("collage", collage),
            ("selection", selection),
            ("champ", champ_actif),
            ("fenetres", liste_des_fenetres),
        ];
        let mut rates = 0;
        let session: (&str, fn()) = ("session", session_du_bureau);
        for (nom, f) in parties.into_iter().chain([session, ("economiseur", economiseur_deja_actif)]).filter(|p| args.is_empty() || args.iter().any(|a| a == p.0 || a.strip_prefix('+') == Some(p.0))) {
            println!("{nom}");
            lancer("setxkbmap", &["-layout", "fr", "-variant", ""]);
            match std::panic::catch_unwind(f) {
                Ok(()) => println!("  réussi"),
                Err(_) => {
                    rates += 1;
                    println!("  ÉCHEC");
                }
            }
        }
        println!("{rates} échec(s)");
        std::process::exit(i32::from(rates > 0));
    }
}

//! Décisions sans appel au système : applications protégées, champs, saisies, session, géométrie.

/// Terminaux connus, par identifiant d'application. Une phrase dictée pourrait y être exécutée.
const TERMINAUX: &[&str] = &[
    "com.apple.Terminal", "com.googlecode.iterm2", "net.kovidgoyal.kitty", "org.alacritty", "io.alacritty",
    "com.github.wez.wezterm", "com.mitchellh.ghostty", "co.zeit.hyper", "org.tabby", "com.raphaelamorim.rio",
    "org.contourterminal.Contour", "com.termius-dmg.mac", "com.termius.mac", "com.vandyke.SecureCRT",
    // Fenêtres X11, dont xterm : impossibles à distinguer entre elles.
    "org.xquartz.X11", "org.macosforge.xquartz.X11",
];
/// Le même éditeur publie plusieurs éditions (stable, préversion…).
const FAMILLES_DE_TERMINAUX: &[&str] = &["dev.warp.Warp", "com.panic.Prompt", "com.panic.prompt"];
/// Programmes sans paquet, lancés depuis une compilation ou Homebrew.
const NOMS_DE_TERMINAUX: &[&str] =
    &["Terminal", "iTerm2", "iTerm", "kitty", "alacritty", "wezterm", "wezterm-gui", "ghostty", "Hyper", "Tabby", "rio", "Warp", "stable", "xterm", "X11", "XQuartz"];

/// Terminal, par l'identifiant de l'application ou son nom. Les deux inconnus : vrai, dans le doute. Le
/// terminal intégré d'un éditeur (VS Code) n'est pas reconnu, comme sous Windows.
pub fn est_terminal(nom: &str, paquet: &str) -> bool {
    if nom.is_empty() && paquet.is_empty() {
        return true;
    }
    TERMINAUX.iter().any(|t| paquet.eq_ignore_ascii_case(t))
        || FAMILLES_DE_TERMINAUX.iter().any(|f| paquet.starts_with(f))
        || (paquet.is_empty() && NOMS_DE_TERMINAUX.iter().any(|n| nom.eq_ignore_ascii_case(n)))
}

pub const FINDER: &str = "com.apple.finder";
/// Suffixe de l'identifiant du Finder quand c'est le bureau, sans fenêtre, qui a le clavier.
pub const BUREAU: &str = "com.apple.finder/bureau";

/// Parties du système où il ne faut jamais taper : bureau, Dock, centre de contrôle, ouverture de session.
const SYSTEME: &[&str] = &[
    BUREAU, "com.apple.dock", "com.apple.controlcenter", "com.apple.notificationcenterui", "com.apple.systemuiserver",
    "com.apple.loginwindow", "com.apple.WindowManager", "com.apple.ScreenSaver.Engine", "com.apple.SecurityAgent",
];

pub fn est_du_systeme(paquet: &str) -> bool {
    SYSTEME.iter().any(|s| paquet.eq_ignore_ascii_case(s))
}

// ------------------------------------------------------------------ champ (API AX)

/// Rôle d'un menu ouvert : les lettres choisiraient ses entrées.
pub fn est_un_menu(role: &str) -> bool {
    matches!(role, "AXMenu" | "AXMenuItem" | "AXMenuBar" | "AXMenuBarItem")
}

/// Mot de passe ? None : on ne sait pas, donc refus. `sous_role` : None si illisible, Some("") s'il n'y
/// en a pas. `protegee` : une application, celle-ci ou une autre, protège la saisie en ce moment.
pub fn mot_de_passe(role: &str, sous_role: Option<&str>, protegee: bool) -> Option<bool> {
    let sous_role = sous_role?;
    if sous_role == "AXSecureTextField" || role == "AXSecureTextField" {
        return Some(true);
    }
    if protegee {
        return None;
    }
    matches!(role, "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField" | "AXWebArea").then_some(false)
}

/// Les `n` derniers caractères d'une chaîne UTF-16, dont le début a pu être coupé au milieu d'un
/// caractère. None : chaîne invalide ailleurs qu'à ce début.
pub fn derniers_caracteres(unites: &[u16], n: usize) -> Option<String> {
    let debut = usize::from(unites.first().is_some_and(|u| (0xDC00..0xE000).contains(u)));
    let texte = String::from_utf16(&unites[debut..]).ok()?;
    let total = texte.chars().count();
    Some(texte.chars().skip(total.saturating_sub(n)).collect())
}

/// Plage à demander (début, longueur) pour lire `n` caractères avant `curseur`, en unités UTF-16. Une de
/// plus : le premier caractère demandé n'est ainsi jamais coupé.
pub fn plage_avant(curseur: usize, n: usize) -> (usize, usize) {
    let longueur = n.saturating_mul(2).saturating_add(1).min(curseur);
    (curseur - longueur, longueur)
}

/// Numéros donnés à des objets du système qui ne savent que se comparer. Un objet revu garde son
/// numéro ; au-delà de `place`, les plus anciennement vus sont oubliés, sans que leur numéro resserve.
pub struct Registre<T> {
    connus: Vec<(T, isize)>,
    prochain: isize,
    place: usize,
}

impl<T: PartialEq> Registre<T> {
    pub const fn new(premier: isize, place: usize) -> Self {
        Self { connus: Vec::new(), prochain: premier, place }
    }

    pub fn numero(&mut self, objet: T) -> isize {
        let entree = match self.connus.iter().position(|(o, _)| *o == objet) {
            Some(i) => self.connus.remove(i),
            None => {
                self.prochain += 1;
                (objet, self.prochain - 1)
            }
        };
        let numero = entree.1;
        self.connus.push(entree);
        if self.connus.len() > self.place {
            self.connus.remove(0);
        }
        numero
    }
}

// ------------------------------------------------------------------ saisies de l'utilisateur

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saisie {
    Touche,
    Clic,
}

/// Ce qu'une saisie change : compteur de jonction, compteur strict, compteur de clics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Effet {
    pub jonction: bool,
    pub strict: bool,
    pub clic: bool,
}

/// `de_sooavoice` : frappe envoyée par Sooavoice, ou clic sur une de ses fenêtres. Les événements d'autres
/// programmes comptent (clavier partagé, raccourcis) : au pire, un effacement est refusé.
/// `raccourci` : Ctrl ou Cmd tenu. Option compte comme une frappe : elle sert à écrire « { » ou « œ ».
pub fn effet(s: Saisie, de_sooavoice: bool, raccourci: bool) -> Effet {
    if de_sooavoice {
        return Effet::default();
    }
    match s {
        Saisie::Clic => Effet { jonction: true, strict: true, clic: true },
        Saisie::Touche => Effet { jonction: !raccourci, strict: true, clic: false },
    }
}

// ------------------------------------------------------------------ session

/// Session à l'écran et déverrouillée. Une valeur absente vaut « pas à l'écran », et « pas verrouillée » :
/// le système n'écrit la seconde que pendant le verrouillage.
pub fn session_ouverte(a_l_ecran: Option<bool>, verrouillee: Option<bool>) -> bool {
    a_l_ecran == Some(true) && verrouillee != Some(true)
}

/// Deux causes indépendantes d'arrêt de l'écoute : écran verrouillé, autre compte à l'écran.
#[derive(Debug, Clone, Copy, Default)]
pub struct EtatSession {
    verrouillee: bool,
    ailleurs: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Verrouillage(bool),
    AutreCompte(bool),
}

impl EtatSession {
    /// Some(fermée) si la session vient de changer d'état.
    pub fn recevoir(&mut self, s: Signal) -> Option<bool> {
        let avant = self.verrouillee || self.ailleurs;
        match s {
            Signal::Verrouillage(v) => self.verrouillee = v,
            Signal::AutreCompte(v) => self.ailleurs = v,
        }
        let apres = self.verrouillee || self.ailleurs;
        (avant != apres).then_some(apres)
    }
}

// ------------------------------------------------------------------ géométrie

/// Rectangle en points, origine en haut à gauche de l'écran principal, y vers le bas (comme sous Windows).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cadre {
    pub x: f64,
    pub y: f64,
    pub l: f64,
    pub h: f64,
}

impl Cadre {
    /// Depuis ou vers le repère d'AppKit, origine en bas à gauche de l'écran principal, haut de
    /// `hauteur_principale`. La même opération dans les deux sens.
    pub fn retourne(self, hauteur_principale: f64) -> Self {
        Self { y: hauteur_principale - self.y - self.h, ..self }
    }

    pub fn contient(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.l && y >= self.y && y < self.y + self.h
    }
}

/// Déplacement, en points, en dessous duquel un appui reste un clic.
pub const SEUIL_GLISSER: f64 = 4.0;

pub fn est_un_clic(depart: (f64, f64), arrivee: (f64, f64)) -> bool {
    (arrivee.0 - depart.0).abs() < SEUIL_GLISSER && (arrivee.1 - depart.1).abs() < SEUIL_GLISSER
}

/// Place enregistrée si son centre est encore sur un écran, sinon en bas à droite de `travail`.
pub fn place_du_bouton(voulue: Option<(f64, f64)>, cote: f64, ecrans: &[Cadre], travail: Cadre, marge: f64) -> (f64, f64) {
    voulue
        .filter(|(x, y)| ecrans.iter().any(|e| e.contient(x + cote / 2.0, y + cote / 2.0)))
        .unwrap_or((travail.x + travail.l - cote - marge, travail.y + travail.h - cote - marge))
}

/// Bulle de taille (l, h) au-dessus de `ancre`, sinon en dessous, sinon en bas à droite ; dans `travail`.
pub fn place_de_la_bulle(travail: Cadre, ancre: Option<Cadre>, l: f64, h: f64, ecart: f64) -> (f64, f64) {
    let (droite, bas) = (travail.x + travail.l, travail.y + travail.h);
    let (x, y) = match ancre {
        Some(a) if a.y - ecart - h >= travail.y => (a.x + a.l - l, a.y - ecart - h),
        Some(a) => (a.x + a.l - l, a.y + a.h + ecart),
        None => (droite - l - ecart, bas - h - ecart),
    };
    (x.min(droite - l).max(travail.x), y.min(bas - h).max(travail.y))
}

/// Durée d'une bulle : le temps de lire, entre 2,5 et 15 s, et au moins 10 s s'il y a un bouton. Les
/// mêmes valeurs que sous Windows (`src/ui/toast.rs`).
pub fn duree_de_la_bulle_ms(texte: &str, bouton: bool) -> u64 {
    let ms = (1_000 + 45 * texte.chars().count().min(1_000) as u64).clamp(2_500, 15_000);
    if bouton { ms.max(10_000) } else { ms }
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn terminaux() {
        for p in ["com.apple.Terminal", "com.googlecode.iterm2", "COM.MITCHELLH.GHOSTTY", "dev.warp.Warp-Stable", "dev.warp.Warp-Preview"] {
            assert!(est_terminal("x", p), "{p}");
        }
        assert!(est_terminal("alacritty", ""), "sans paquet : par le nom");
        assert!(est_terminal("", ""), "inconnu : dans le doute");
        for (n, p) in [("Notes", "com.apple.Notes"), ("Safari", "com.apple.Safari"), ("Mon app", ""), ("Terminal", "com.exemple.gare")] {
            assert!(!est_terminal(n, p), "{n}");
        }
    }

    #[test]
    fn parties_du_systeme() {
        assert!(est_du_systeme(BUREAU));
        assert!(est_du_systeme("com.apple.loginwindow"));
        assert!(!est_du_systeme(FINDER), "une fenêtre du Finder reste permise (renommer un fichier)");
        assert!(!est_du_systeme("com.apple.TextEdit"));
        assert!(!est_du_systeme(""));
    }

    #[test]
    fn nature_du_champ() {
        assert_eq!(mot_de_passe("AXTextField", Some("AXSecureTextField"), true), Some(true));
        assert_eq!(mot_de_passe("AXTextField", Some("AXSecureTextField"), false), Some(true));
        assert_eq!(mot_de_passe("AXTextArea", Some(""), false), Some(false));
        assert_eq!(mot_de_passe("AXTextField", Some("AXSearchField"), false), Some(false));
        // Dans le doute, on ne sait pas.
        assert_eq!(mot_de_passe("AXTextArea", None, false), None, "sous-rôle illisible");
        assert_eq!(mot_de_passe("AXTextArea", Some(""), true), None, "saisie protégée ailleurs");
        assert_eq!(mot_de_passe("AXGroup", Some(""), false), None);
        assert_eq!(mot_de_passe("", Some(""), false), None);
    }

    #[test]
    fn lecture_avant_le_curseur() {
        let u = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        assert_eq!(derniers_caracteres(&u("Déjà l’été"), 3).as_deref(), Some("été"));
        assert_eq!(derniers_caracteres(&u("ab"), 10).as_deref(), Some("ab"));
        assert_eq!(derniers_caracteres(&[], 3).as_deref(), Some(""));
        // Début coupé au milieu d'un emoji : la moitié restante est ignorée.
        assert_eq!(derniers_caracteres(&u("😀ab")[1..], 10).as_deref(), Some("ab"));
        assert_eq!(derniers_caracteres(&[0x61, 0xD83D], 10), None, "invalide ailleurs qu'au début");
        assert_eq!(plage_avant(3, 10), (0, 3));
        assert_eq!(plage_avant(100, 10), (79, 21));
        assert_eq!(plage_avant(0, 10), (0, 0));
        assert_eq!(plage_avant(5, usize::MAX), (0, 5));
        // Le pire cas : que des emojis, et un curseur précédé de `n` caractères entiers.
        let t = u(&"😀".repeat(50));
        let (d, l) = plage_avant(t.len(), 10);
        assert_eq!(derniers_caracteres(&t[d..d + l], 10).as_deref(), Some("😀".repeat(10).as_str()));
    }

    #[test]
    fn registre() {
        let mut r = Registre::new(100, 2);
        assert_eq!((r.numero("a"), r.numero("b"), r.numero("a")), (100, 101, 100));
        assert_eq!(r.numero("c"), 102, "« b », le plus ancien, est oublié");
        assert_eq!(r.numero("a"), 100);
        assert_eq!(r.numero("b"), 103, "un numéro oublié ne ressert pas");
    }

    #[test]
    fn effets_des_saisies() {
        assert_eq!(effet(Saisie::Touche, true, false), Effet::default());
        assert_eq!(effet(Saisie::Clic, true, false), Effet::default());
        assert_eq!(effet(Saisie::Touche, false, false), Effet { jonction: true, strict: true, clic: false });
        assert_eq!(effet(Saisie::Touche, false, true), Effet { jonction: false, strict: true, clic: false });
        assert_eq!(effet(Saisie::Clic, false, true), Effet { jonction: true, strict: true, clic: true });
    }

    #[test]
    fn session() {
        assert!(session_ouverte(Some(true), None));
        assert!(session_ouverte(Some(true), Some(false)));
        for (e, v) in [(Some(true), Some(true)), (Some(false), None), (None, None), (None, Some(false))] {
            assert!(!session_ouverte(e, v), "{e:?} {v:?}");
        }
        let mut s = EtatSession::default();
        assert_eq!(s.recevoir(Signal::Verrouillage(false)), None);
        assert_eq!(s.recevoir(Signal::Verrouillage(true)), Some(true));
        assert_eq!(s.recevoir(Signal::Verrouillage(true)), None);
        assert_eq!(s.recevoir(Signal::AutreCompte(true)), None);
        assert_eq!(s.recevoir(Signal::Verrouillage(false)), None, "un autre compte est encore à l'écran");
        assert_eq!(s.recevoir(Signal::AutreCompte(false)), Some(false));
    }

    #[test]
    fn durees() {
        assert_eq!(duree_de_la_bulle_ms("court", false), 2_500);
        assert_eq!(duree_de_la_bulle_ms(&"é".repeat(100), false), 5_500);
        assert_eq!(duree_de_la_bulle_ms(&"é".repeat(5_000), false), 15_000);
        assert_eq!(duree_de_la_bulle_ms("court", true), 10_000);
    }

    #[test]
    fn repere_et_places() {
        let c = Cadre { x: 10.0, y: 20.0, l: 48.0, h: 30.0 };
        assert_eq!(c.retourne(900.0), Cadre { x: 10.0, y: 850.0, l: 48.0, h: 30.0 });
        assert_eq!(c.retourne(900.0).retourne(900.0), c);

        let principal = Cadre { x: 0.0, y: 0.0, l: 1440.0, h: 900.0 };
        let gauche = Cadre { x: -1920.0, y: -100.0, l: 1920.0, h: 1080.0 };
        let travail = Cadre { x: 0.0, y: 25.0, l: 1440.0, h: 800.0 };
        let place = |p| place_du_bouton(p, 48.0, &[principal, gauche], travail, 24.0);
        assert_eq!(place(None), (1368.0, 753.0));
        assert_eq!(place(Some((-500.0, -50.0))), (-500.0, -50.0), "écran secondaire");
        assert_eq!(place(Some((5000.0, 10.0))), (1368.0, 753.0), "écran débranché");

        let bulle = |a| place_de_la_bulle(travail, a, 300.0, 50.0, 8.0);
        assert_eq!(bulle(None), (1132.0, 767.0));
        assert_eq!(bulle(Some(Cadre { x: 1368.0, y: 753.0, l: 48.0, h: 48.0 })), (1116.0, 695.0));
        assert_eq!(bulle(Some(Cadre { x: 100.0, y: 30.0, l: 48.0, h: 48.0 })), (0.0, 86.0), "en dessous, et rentrée dans l'écran");
        assert_eq!(place_de_la_bulle(Cadre { x: 0.0, y: 0.0, l: 200.0, h: 200.0 }, None, 400.0, 50.0, 8.0).0, 0.0);
        assert!(est_un_clic((0.0, 0.0), (3.9, -3.9)));
        assert!(!est_un_clic((0.0, 0.0), (4.0, 0.0)));
    }
}

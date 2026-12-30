//! Frappe, sans appel au système : découpage du texte, contrôles entre deux paquets, effacement.

use std::time::Duration;

/// Codes des touches (HIToolbox, `Events.h`) : une place sur le clavier, pas un caractère.
pub const RETOUR: u16 = 0x24;
pub const TABULATION: u16 = 0x30;
pub const EFFACEMENT: u16 = 0x33;
pub const COMMANDE: u16 = 0x37;
/// Places de C et V sur un clavier QWERTY ou AZERTY : repli si la disposition est illisible.
pub const C_PAR_DEFAUT: u16 = 0x08;
pub const V_PAR_DEFAUT: u16 = 0x09;

/// Un événement clavier ne porte pas plus d'unités UTF-16 (limite constatée, pas documentée par Apple).
pub const UNITES_PAR_EVENEMENT: usize = 20;

/// Un appui suivi de son relâchement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Geste {
    /// Caractères, sans passer par la disposition du clavier.
    Texte(Vec<u16>),
    Touche(u16),
    /// Avec Option : Option+Effacement efface un mot.
    AvecOption(u16),
    /// Cmd enfoncé, la touche, Cmd relâché.
    AvecCommande(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paquet {
    pub gestes: Vec<Geste>,
    /// Octet du texte où commence le paquet.
    pub debut: usize,
    /// Caractères du texte que couvre le paquet.
    pub caracteres: usize,
}

/// Paquets d'au plus `taille` caractères. Un caractère n'est jamais coupé. « \n » devient Entrée, une
/// tabulation la touche Tab ; les autres caractères de contrôle, qui seraient des raccourcis, sont ignorés.
pub fn paquets(texte: &str, taille: usize) -> Vec<Paquet> {
    let taille = taille.max(1);
    let mut sortie = Vec::new();
    let mut gestes: Vec<Geste> = Vec::new();
    let (mut debut, mut couverts, mut n) = (0, 0, 0);
    for (pos, c) in texte.char_indices() {
        couverts += 1;
        match c {
            '\n' => gestes.push(Geste::Touche(RETOUR)),
            '\t' => gestes.push(Geste::Touche(TABULATION)),
            c if c.is_control() => continue,
            c => {
                let mut tampon = [0; 2];
                let unites = c.encode_utf16(&mut tampon);
                match gestes.last_mut() {
                    Some(Geste::Texte(t)) if t.len() + unites.len() <= UNITES_PAR_EVENEMENT => t.extend_from_slice(unites),
                    _ => gestes.push(Geste::Texte(unites.to_vec())),
                }
            }
        }
        n += 1;
        if n >= taille {
            sortie.push(Paquet { gestes: std::mem::take(&mut gestes), debut, caracteres: couverts });
            debut = pos + c.len_utf8();
            (couverts, n) = (0, 0);
        }
    }
    if !gestes.is_empty() {
        sortie.push(Paquet { gestes, debut, caracteres: couverts });
    }
    sortie
}

/// Unités UTF-16 réellement tapées pour ce texte.
pub fn unites_tapees(texte: &str) -> usize {
    texte.chars().filter(|&c| c == '\n' || c == '\t' || !c.is_control()).map(char::len_utf16).sum()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refus {
    /// Ctrl, Option, Maj ou Cmd enfoncé.
    Modificateurs,
    FenetreChangee,
    EcranVerrouille,
    /// Un champ protégé (mot de passe) a pris le clavier, dans cette application ou une autre.
    SaisieSecurisee,
    /// Autorisation Accessibilité absente : le système jetterait les frappes sans le dire.
    Autorisation,
    Evenement(String),
}

impl Refus {
    /// Explication courte, pour suivre « le système a refusé la frappe ».
    pub fn explication(&self) -> String {
        match self {
            Refus::Modificateurs => "touche Ctrl, Option, Maj ou Cmd enfoncée".into(),
            Refus::FenetreChangee => "la fenêtre active a changé".into(),
            Refus::EcranVerrouille => "écran verrouillé".into(),
            Refus::SaisieSecurisee => "une application protège la saisie, comme pour un mot de passe".into(),
            Refus::Autorisation => {
                "autorisation manquante : Réglages Système, Confidentialité et sécurité, Accessibilité, Sooavoice".into()
            }
            Refus::Evenement(e) => e.clone(),
        }
    }
}

/// Ce que la frappe demande au poste. Un vrai : `clavier::Systeme`.
pub trait Poste {
    /// Raison du système de ne rien envoyer, là, tout de suite.
    fn empeche(&mut self) -> Option<Refus>;
    fn modificateurs(&mut self) -> bool;
    /// Identifiant de la fenêtre qui a le clavier. None : inconnue.
    fn fenetre(&mut self) -> Option<isize>;
    /// Tout, ou rien et une erreur.
    fn envoyer(&mut self, gestes: &[Geste]) -> Result<(), String>;
    fn attendre(&mut self, d: Duration);
}

/// À vérifier avant chaque paquet, le premier compris : les frappes simulées n'ont aucun accusé de
/// réception, un refus du système ne se verrait pas après coup.
fn controle(p: &mut impl Poste, cible: isize) -> Result<(), Refus> {
    if let Some(r) = p.empeche() {
        return Err(r);
    }
    if p.fenetre() != Some(cible) {
        return Err(Refus::FenetreChangee);
    }
    if p.modificateurs() {
        return Err(Refus::Modificateurs);
    }
    Ok(())
}

/// Un seul envoi contrôlé : coller, copier, Entrée.
pub fn envoyer_a(p: &mut impl Poste, cible: isize, gestes: &[Geste]) -> Result<(), Refus> {
    controle(p, cible)?;
    p.envoyer(gestes).map_err(Refus::Evenement)
}

/// Fin de la dernière ligne d'un texte collé, à retrouver avant le curseur pour prouver le collage. None :
/// rien d'assez sûr à chercher.
pub fn preuve_de_collage(texte: &str) -> Option<String> {
    let ligne = texte.rsplit(['\n', '\r']).next()?;
    let n = ligne.chars().count();
    (n >= 4).then(|| ligne.chars().skip(n.saturating_sub(20)).collect())
}

/// Frappe interrompue : ce qui n'est pas parti commence à l'octet `debut`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arret {
    pub debut: usize,
    pub caracteres: usize,
    pub raison: Refus,
}

pub fn frapper(p: &mut impl Poste, texte: &str, cible: isize, taille: usize, delai: Duration) -> Result<(), Arret> {
    let liste = paquets(texte, taille);
    let mut faits = 0;
    for (i, paquet) in liste.iter().enumerate() {
        let r = controle(p, cible).and_then(|()| p.envoyer(&paquet.gestes).map_err(Refus::Evenement));
        r.map_err(|raison| Arret { debut: paquet.debut, caracteres: faits, raison })?;
        faits += paquet.caracteres;
        if i + 1 < liste.len() && !delai.is_zero() {
            p.attendre(delai);
        }
    }
    Ok(())
}

/// `n` effacements, d'un caractère ou d'un mot. Erreur : (effacements envoyés, raison).
pub fn effacer(p: &mut impl Poste, n: usize, mots: bool, cible: isize, taille: usize, delai: Duration) -> Result<(), (usize, Refus)> {
    let taille = taille.max(1);
    let geste = if mots { Geste::AvecOption(EFFACEMENT) } else { Geste::Touche(EFFACEMENT) };
    let mut faits = 0;
    while faits < n {
        let k = taille.min(n - faits);
        controle(p, cible)
            .and_then(|()| p.envoyer(&vec![geste.clone(); k]).map_err(Refus::Evenement))
            .map_err(|r| (faits, r))?;
        faits += k;
        if faits < n && !delai.is_zero() {
            p.attendre(delai);
        }
    }
    Ok(())
}

/// Touche qui donne `lettre` avec Cmd, selon `traduire` (code, caractère). La première trouvée.
pub fn touche_de(lettre: char, traduire: impl Fn(u16) -> Option<char>) -> Option<u16> {
    (0..128).find(|&code| traduire(code).is_some_and(|c| c.to_lowercase().eq(lettre.to_lowercase())))
}

#[cfg(test)]
mod essais {
    use super::*;

    fn texte(s: &str) -> Geste {
        Geste::Texte(s.encode_utf16().collect())
    }

    #[test]
    fn texte_accentue_en_un_seul_evenement() {
        let p = paquets("Déjà l’été ✓ €", 64);
        assert_eq!(p, vec![Paquet { gestes: vec![texte("Déjà l’été ✓ €")], debut: 0, caracteres: 14 }]);
    }

    #[test]
    fn fins_de_ligne_tabulations_et_controles() {
        let p = paquets("a\r\n\tb\u{1b}", 64);
        assert_eq!(p[0].gestes, vec![texte("a"), Geste::Touche(RETOUR), Geste::Touche(TABULATION), texte("b")]);
        assert_eq!(p[0].caracteres, 6);
        assert!(paquets("\u{0}\u{7}\u{1b}", 64).is_empty());
        assert!(paquets("", 64).is_empty());
        assert_eq!(unites_tapees("a\r\n\t😀\u{7}"), 5);
    }

    /// Rien de perdu ni de coupé, quelle que soit la taille des paquets.
    #[test]
    fn decoupage_fidele() {
        let source = "😀é".repeat(37) + "fin ✓ 👨‍👩‍👧";
        for taille in [0, 1, 2, 7, 19, 20, 21, 64, usize::MAX] {
            let liste = paquets(&source, taille);
            let mut unites = Vec::new();
            for p in &liste {
                assert!(p.caracteres <= taille.max(1));
                for g in &p.gestes {
                    let Geste::Texte(t) = g else { panic!("{g:?}") };
                    assert!(t.len() <= UNITES_PAR_EVENEMENT);
                    assert!(String::from_utf16(t).is_ok(), "caractère coupé");
                    unites.extend_from_slice(t);
                }
            }
            assert_eq!(String::from_utf16(&unites).unwrap(), source);
            assert_eq!(liste.iter().map(|p| p.caracteres).sum::<usize>(), source.chars().count());
            let mut attendu = 0;
            for p in &liste {
                assert_eq!(p.debut, attendu);
                attendu += source[p.debut..].chars().take(p.caracteres).map(char::len_utf8).sum::<usize>();
            }
        }
    }

    /// Poste fictif : ce qui arrive avant le paquet numéro `quand` (compté à partir de 0).
    #[derive(Default)]
    struct Faux {
        envois: Vec<Vec<Geste>>,
        attentes: usize,
        quand: usize,
        empeche: Option<Refus>,
        modificateurs: bool,
        autre_fenetre: bool,
        sans_fenetre: bool,
        echec: bool,
    }

    impl Faux {
        fn arrive(&self) -> bool {
            self.envois.len() >= self.quand
        }
    }

    impl Poste for Faux {
        fn empeche(&mut self) -> Option<Refus> {
            self.empeche.clone().filter(|_| self.arrive())
        }
        fn modificateurs(&mut self) -> bool {
            self.modificateurs && self.arrive()
        }
        fn fenetre(&mut self) -> Option<isize> {
            if !self.arrive() {
                return Some(7);
            }
            if self.sans_fenetre { None } else { Some(if self.autre_fenetre { 8 } else { 7 }) }
        }
        fn envoyer(&mut self, gestes: &[Geste]) -> Result<(), String> {
            if self.echec && self.arrive() {
                return Err("événement non créé".into());
            }
            self.envois.push(gestes.to_vec());
            Ok(())
        }
        fn attendre(&mut self, _: Duration) {
            self.attentes += 1;
        }
    }

    const D: Duration = Duration::from_millis(2);

    #[test]
    fn frappe_entiere() {
        let mut p = Faux { quand: 9, ..Default::default() };
        assert_eq!(frapper(&mut p, "abcdefg", 7, 3, D), Ok(()));
        assert_eq!(p.envois, vec![vec![texte("abc")], vec![texte("def")], vec![texte("g")]]);
        assert_eq!(p.attentes, 2, "pas d'attente après le dernier paquet");
        assert_eq!(frapper(&mut Faux { quand: 9, ..Default::default() }, "", 7, 3, D), Ok(()));
    }

    /// Chaque raison arrête la frappe avant le paquet concerné, le premier compris, et dit où reprendre.
    #[test]
    fn frappe_interrompue() {
        for quand in 0..3 {
            let cas = [
                (Faux { empeche: Some(Refus::SaisieSecurisee), ..Default::default() }, Refus::SaisieSecurisee),
                (Faux { empeche: Some(Refus::Autorisation), ..Default::default() }, Refus::Autorisation),
                (Faux { modificateurs: true, ..Default::default() }, Refus::Modificateurs),
                (Faux { autre_fenetre: true, ..Default::default() }, Refus::FenetreChangee),
                (Faux { sans_fenetre: true, ..Default::default() }, Refus::FenetreChangee),
                (Faux { echec: true, ..Default::default() }, Refus::Evenement("événement non créé".into())),
            ];
            for (mut p, raison) in cas {
                p.quand = quand;
                // « é » : deux octets, la reprise se compte en octets.
                let r = frapper(&mut p, "éééééé", 7, 2, D);
                assert_eq!(r, Err(Arret { debut: quand * 4, caracteres: quand * 2, raison }));
                assert_eq!(p.envois.len(), quand, "rien n'est envoyé après le refus");
            }
        }
    }

    #[test]
    fn effacement() {
        let mut p = Faux { quand: 9, ..Default::default() };
        assert_eq!(effacer(&mut p, 5, false, 7, 2, D), Ok(()));
        assert_eq!(p.envois.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2, 1]);
        assert!(p.envois.concat().iter().all(|g| *g == Geste::Touche(EFFACEMENT)));
        let mut p = Faux { quand: 9, ..Default::default() };
        assert_eq!(effacer(&mut p, 2, true, 7, 0, D), Ok(()));
        assert_eq!(p.envois.concat(), vec![Geste::AvecOption(EFFACEMENT); 2]);
        let mut p = Faux { quand: 1, autre_fenetre: true, ..Default::default() };
        assert_eq!(effacer(&mut p, 5, false, 7, 2, D), Err((2, Refus::FenetreChangee)));
        let mut p = Faux { modificateurs: true, ..Default::default() };
        assert_eq!(effacer(&mut p, 5, true, 7, 2, D), Err((0, Refus::Modificateurs)));
        assert!(p.envois.is_empty());
    }

    #[test]
    fn envoi_controle() {
        let g = [Geste::AvecCommande(V_PAR_DEFAUT)];
        let mut p = Faux { quand: 9, ..Default::default() };
        assert_eq!(envoyer_a(&mut p, 7, &g), Ok(()));
        assert_eq!(p.envois, vec![g.to_vec()]);
        let mut p = Faux { autre_fenetre: true, ..Default::default() };
        assert_eq!(envoyer_a(&mut p, 7, &g), Err(Refus::FenetreChangee));
        assert!(p.envois.is_empty());
    }

    #[test]
    fn preuve_du_collage() {
        assert_eq!(preuve_de_collage("Une phrase assez longue pour en garder la fin.").as_deref(), Some("ur en garder la fin."));
        assert_eq!(preuve_de_collage("un\r\ndeux été").as_deref(), Some("deux été"));
        for t in ["", "ok", "phrase\n", "phrase\r\nfin"] {
            assert_eq!(preuve_de_collage(t), None, "{t:?}");
        }
    }

    #[test]
    fn touche_selon_la_disposition() {
        let qwerty = |c: u16| [(0x00, 'a'), (0x08, 'c'), (0x09, 'v')].iter().find(|(k, _)| *k == c).map(|(_, l)| *l);
        let dvorak = |c: u16| [(0x09, 'k'), (0x22, 'c'), (0x2F, 'V')].iter().find(|(k, _)| *k == c).map(|(_, l)| *l);
        assert_eq!(touche_de('v', qwerty), Some(V_PAR_DEFAUT));
        assert_eq!(touche_de('v', dvorak), Some(0x2F));
        assert_eq!(touche_de('c', dvorak), Some(0x22));
        assert_eq!(touche_de('v', |_| None), None);
    }
}

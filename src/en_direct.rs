//! Frappe en direct : la phrase en cours s'écrit au curseur pendant qu'elle est dite, puis la
//! transcription finale corrige ce qui diffère (logique pure ; le vrai clavier est dans `app`).
//!
//! Même règle que « Fafao » et « Amboary » : rien n'est effacé que Sooavoice n'ait tapé lui-même,
//! dans le même champ, sans frappe ni clic de l'utilisateur depuis. Au moindre doute, la frappe en
//! direct se fige : le texte déjà tapé reste, et seule la suite de la phrase finale est ajoutée.

use crate::erase::{TypedBuffer, TypingContext, composed_risk};
use crate::reecriture::{Champ, Clavier, Ecart, Relecture, ecart, frappe_certaine, relecture};
use crate::types::{LastInjection, NotTypedReason};
use std::time::{Duration, Instant};

/// Mots sûrs avant de commencer à taper : les commandes vocales, plus courtes, ne s'écrivent pas.
const MOTS_MIN: usize = 3;
/// Au-delà, une correction attend la phrase finale (éviter de longs effacements à répétition).
const EFFACE_MAX: usize = 60;
/// Temps laissé à l'application pour afficher les dernières frappes avant de la relire.
const RELECTURE_MAX: Duration = Duration::from_millis(250);

/// Phrase en cours de frappe.
#[derive(Debug, Clone)]
pub struct EnDirect {
    pub phrase: u64,
    /// Champ où elle s'écrit.
    pub ctx: TypingContext,
    /// Ce qui la précédait (espace et casse de jonction), et quand elle a commencé.
    pub prev: Option<LastInjection>,
    pub debut: Instant,
    /// Prise de l'audio du premier texte : dit à quelle transcription finale elle correspond.
    pub prise: Instant,
    /// Texte tapé, espace de jonction comprise.
    pub tape: String,
    /// Plus rien à effacer ni à corriger : saisie de l'utilisateur, ou champ inattendu.
    pub fige: bool,
    /// `userinput::clics` au premier mot.
    pub clics: u64,
    /// La dernière frappe s'est arrêtée au milieu d'un mot.
    coupe: bool,
}

/// Ce qui reste à taper pour la phrase finale.
#[derive(Debug, PartialEq, Eq)]
pub enum Suite {
    /// Même champ, fin divergente effacée : taper ceci, le champ montrera la phrase finale.
    Corrige(String),
    /// Même champ, texte déjà tapé laissé tel quel : taper les mots suivants.
    Reste(String),
    /// Autre fenêtre ou autre champ : la phrase entière y va, comme sans frappe en direct.
    Entier,
    /// Effacement interrompu : champ incertain, ne rien taper.
    Perdu(NotTypedReason),
}

/// Partie sûre d'un texte provisoire : sans son dernier mot, presque toujours le seul qui change.
/// None : trop court, ou caractères dont l'effacement est incertain.
pub fn mots_surs(texte: &str, commence: bool) -> Option<&str> {
    let t = texte.trim();
    let sur = t[..t.rfind(char::is_whitespace)?].trim_end();
    let assez = commence || sur.split_whitespace().count() >= MOTS_MIN;
    (assez && !sur.contains(char::is_control) && !composed_risk(sur)).then_some(sur)
}

/// Suite de `finale` après autant de mots que `tape` en compte, espace devant. `coupe` : le dernier
/// mot tapé est incomplet, sa fin d'abord.
fn reste(tape: &str, finale: &str, coupe: bool) -> String {
    let n = tape.split_whitespace().count();
    let dernier = tape.split_whitespace().last().unwrap_or("");
    let fin = finale.split_whitespace().nth(n.saturating_sub(1)).and_then(|m| m.strip_prefix(dernier)).filter(|_| coupe);
    let suite = finale.split_whitespace().skip(n).map(|m| format!(" {m}"));
    fin.map(str::to_string).into_iter().chain(suite).collect()
}

impl EnDirect {
    pub fn nouveau(phrase: u64, ctx: TypingContext, prev: Option<LastInjection>, prise: Instant) -> Self {
        Self { phrase, ctx, prev, debut: Instant::now(), prise, tape: String::new(), fige: false, clics: 0, coupe: false }
    }

    /// C'est la phrase dite de `debut` à `fin`.
    pub fn est(&self, debut: Instant, fin: Instant) -> bool {
        debut <= self.prise && self.prise <= fin
    }

    /// Le curseur est encore juste après le texte tapé.
    fn en_place(&self, cl: &impl Clavier, buf: &TypedBuffer) -> bool {
        !self.fige
            && cl.contexte() == self.ctx
            && (self.tape.is_empty() || buf.text_in(&self.ctx).is_some_and(|t| t.ends_with(&self.tape)))
    }

    /// Le champ, s'il est lisible, finit bien par le texte tapé (pas de complétion en ligne ni de
    /// mise en forme automatique) : le nombre de Retour arrière est juste.
    fn champ_conforme(&self, cl: &mut impl Clavier) -> bool {
        let fin = Instant::now() + RELECTURE_MAX;
        loop {
            match relecture(cl.lire_champ(self.tape.chars().count() + 2).as_ref(), &self.tape) {
                Relecture::Conforme | Relecture::Illisible => return true,
                Relecture::Incertaine => return false,
                Relecture::Different if Instant::now() >= fin => return false,
                Relecture::Different => std::thread::sleep(Duration::from_millis(40)),
            }
        }
    }

    /// Efface la fin qui change. Ok(false) : rien effacé, correction impossible.
    fn effacer(&mut self, cl: &mut impl Clavier, buf: &mut TypedBuffer, e: &Ecart<'_>) -> Result<bool, NotTypedReason> {
        if e.efface == 0 {
            return Ok(true);
        }
        if !self.champ_conforme(cl) {
            // L'application a changé le texte : le tampon ne décrit plus le champ, « Fafao » non plus
            // ne doit rien y effacer.
            self.fige = true;
            buf.clear();
            return Ok(false);
        }
        if composed_risk(e.a_effacer) || !cl.modificateurs_relaches() || cl.contexte() != self.ctx {
            self.fige = true;
            return Ok(false);
        }
        match cl.effacer(e.efface) {
            Ok(()) if cl.contexte() == self.ctx => Ok(true),
            Err((0, _)) => {
                self.fige = true;
                Ok(false)
            }
            r => {
                self.fige = true;
                buf.clear();
                Err(r.err().map_or_else(|| NotTypedReason::SendInputRefused("saisie de l'utilisateur pendant la correction".into()), |x| x.1))
            }
        }
    }

    /// Nouveau texte provisoire `cible` (mots sûrs, jonction comprise) : tape la suite, corrige la
    /// fin si elle a changé.
    pub fn avancer(&mut self, cl: &mut impl Clavier, buf: &mut TypedBuffer, cible: &str) {
        // Un texte plus court (mot perdu par une passe) ne fait rien effacer : il revient souvent.
        if self.tape.starts_with(cible) {
            return;
        }
        if !self.en_place(cl, buf) {
            self.fige = true;
            return;
        }
        let avant = self.tape.clone();
        let e = ecart(&avant, cible);
        if e.efface > EFFACE_MAX || !matches!(self.effacer(cl, buf, &e), Ok(true)) {
            return;
        }
        let mut nouveau = avant[..e.garde].to_string();
        match cl.taper(e.a_taper) {
            Ok(()) => {
                self.coupe = false;
                nouveau.push_str(e.a_taper);
            }
            Err((n, r)) => {
                nouveau.extend(e.a_taper.chars().take(n));
                self.coupe = n > 0;
                self.fige = !frappe_certaine(&r);
            }
        }
        self.tape = nouveau;
        if self.fige || cl.contexte() != self.ctx {
            self.fige = true;
            buf.clear();
        } else {
            self.noter(buf, &avant, &self.tape);
        }
    }

    /// Le tampon de « Fafao » suit : la phrase y compte pour un seul segment.
    fn noter(&self, buf: &mut TypedBuffer, avant: &str, apres: &str) {
        match buf.text_in(&self.ctx).map(str::len) {
            Some(n) if !avant.is_empty() => buf.reecrire(n - avant.len(), apres, self.ctx),
            _ => buf.record_langue(self.ctx, apres, self.prev.as_ref(), false),
        }
    }

    /// Phrase finale (jonction comprise, avec le même `prev`) : efface ce qui diffère et dit ce
    /// qu'il reste à taper. `clic` : l'utilisateur a cliqué depuis le premier mot.
    pub fn conclure(&mut self, cl: &mut impl Clavier, buf: &mut TypedBuffer, finale: &str, clic: bool) -> Suite {
        if self.en_place(cl, buf) {
            let avant = self.tape.clone();
            let e = ecart(&avant, finale);
            match self.effacer(cl, buf, &e) {
                Ok(true) => return Suite::Corrige(e.a_taper.to_string()),
                Ok(false) => {}
                Err(r) => return Suite::Perdu(r),
            }
        }
        let c = cl.contexte();
        if (c.hwnd, c.focus) != (self.ctx.hwnd, self.ctx.focus) || (clic && self.ailleurs(cl)) {
            return Suite::Entier;
        }
        Suite::Reste(reste(&self.tape, finale, self.coupe))
    }

    /// Le champ, lisible, ne montre pas le texte tapé : un clic a mené à un autre champ (navigateurs
    /// et Electron n'ont qu'une fenêtre pour tous les leurs) ou ailleurs dans le même.
    fn ailleurs(&self, cl: &mut impl Clavier) -> bool {
        cl.lire_champ(self.tape.chars().count() + 200).is_some_and(|c| {
            let (Champ::AvantCurseur { texte, .. } | Champ::Valeur(texte)) = c;
            !texte.contains(self.tape.trim())
        })
    }

    /// Phrase finale entièrement tapée après [`Suite::Corrige`].
    pub fn finie(&self, buf: &mut TypedBuffer, finale: &str) {
        self.noter(buf, &self.tape, finale);
    }

    /// Retire tout le texte tapé (phrase rejetée, ou commande vocale). Faux : il est resté.
    pub fn retirer(&mut self, cl: &mut impl Clavier, buf: &mut TypedBuffer) -> bool {
        if self.tape.is_empty() {
            return true;
        }
        if !self.en_place(cl, buf) {
            return false;
        }
        let avant = self.tape.clone();
        let fait = matches!(self.effacer(cl, buf, &ecart(&avant, "")), Ok(true));
        if fait && let Some(n) = buf.text_in(&self.ctx).map(str::len) {
            buf.truncate(n - avant.len(), self.ctx, Instant::now(), 0);
        }
        fait
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    /// Champ simulé : l'utilisateur « tape » en changeant `seq`, change de fenêtre avec `hwnd`.
    #[derive(Default)]
    pub struct Faux {
        pub champ: String,
        pub hwnd: isize,
        pub seq: u64,
        pub selection: bool,
        pub ctrl: bool,
        pub casse: Option<usize>,
        pub effaces: usize,
    }

    impl Clavier for Faux {
        fn contexte(&self) -> TypingContext {
            TypingContext { hwnd: self.hwnd, focus: 1, input_seq: self.seq, epoch: 1 }
        }
        fn modificateurs_relaches(&mut self) -> bool {
            !self.ctrl
        }
        fn effacer(&mut self, n: usize) -> Result<(), (usize, NotTypedReason)> {
            let k = self.casse.take().unwrap_or(n);
            (0..k).for_each(|_| _ = self.champ.pop());
            self.effaces += k;
            if k < n { Err((k, NotTypedReason::ModifiersHeld)) } else { Ok(()) }
        }
        fn taper(&mut self, texte: &str) -> Result<(), (usize, NotTypedReason)> {
            self.champ.push_str(texte);
            Ok(())
        }
        fn lire_champ(&mut self, _: usize) -> Option<Champ> {
            Some(Champ::AvantCurseur { texte: self.champ.clone(), selection: self.selection })
        }
    }

    /// Champ « Moi. » écrit par l'utilisateur, « Avant. » par Sooavoice, puis des textes provisoires.
    fn monter(textes: &[&str]) -> (Faux, TypedBuffer, EnDirect) {
        let mut cl = Faux { champ: "Moi. Avant.".into(), ..Faux::default() };
        let mut buf = TypedBuffer::default();
        buf.record(cl.contexte(), "Avant.", None);
        let mut e = EnDirect::nouveau(1, cl.contexte(), None, Instant::now());
        textes.iter().for_each(|t| e.avancer(&mut cl, &mut buf, t));
        (cl, buf, e)
    }

    /// Comme `app::deliver` : conclut et tape la suite.
    fn finir(cl: &mut Faux, buf: &mut TypedBuffer, e: &mut EnDirect, finale: &str) -> Suite {
        let s = e.conclure(cl, buf, finale, false);
        if let Suite::Corrige(t) | Suite::Reste(t) = &s {
            cl.champ.push_str(t);
        }
        if let Suite::Corrige(_) = &s {
            e.finie(buf, finale);
        }
        s
    }

    #[test]
    fn dernier_mot_retenu_et_phrases_courtes_en_attente() {
        assert_eq!(mots_surs("Fafao daholo.", false), None);
        assert_eq!(mots_surs("Soit colle ça", false), None);
        assert_eq!(mots_surs("Je pense que tu", false), Some("Je pense que"));
        assert_eq!(mots_surs("Je pense", true), Some("Je"));
        assert_eq!(mots_surs("un\ndeux trois quatre", false), None);
        assert_eq!(mots_surs("", true), None);
    }

    #[test]
    fn s_ecrit_au_fur_et_a_mesure_puis_se_corrige() {
        let (mut cl, mut buf, mut e) = monter(&[" Je suis aller", " Je suis aller au marché", " Je suis allé au marché ce"]);
        assert_eq!(cl.champ, "Moi. Avant. Je suis allé au marché ce");
        // Un texte plus court n'efface rien.
        let n = cl.effaces;
        e.avancer(&mut cl, &mut buf, " Je suis");
        assert_eq!(cl.effaces, n);
        finir(&mut cl, &mut buf, &mut e, " Je suis allé au marché, ce matin.");
        assert_eq!(cl.champ, "Moi. Avant. Je suis allé au marché, ce matin.");
        assert_eq!(buf.text_in(&cl.contexte()), Some("Avant. Je suis allé au marché, ce matin."), "« Fafao » suit");
        assert_eq!(buf.segments_depuis(0), 2, "une phrase, un segment");
    }

    #[test]
    fn frappe_de_l_utilisateur_rien_n_est_efface() {
        let (mut cl, mut buf, mut e) = monter(&[" Je suis aller"]);
        cl.champ.push('!');
        cl.seq += 1;
        e.avancer(&mut cl, &mut buf, " Je suis allé au");
        assert_eq!(cl.champ, "Moi. Avant. Je suis aller!");
        assert_eq!(finir(&mut cl, &mut buf, &mut e, " Je suis allé au marché."), Suite::Reste(" au marché.".into()));
        assert_eq!((cl.champ.as_str(), cl.effaces), ("Moi. Avant. Je suis aller! au marché.", 0));
    }

    #[test]
    fn autre_fenetre_la_phrase_entiere_y_va() {
        let (mut cl, mut buf, mut e) = monter(&[" Je suis allé"]);
        cl.hwnd = 7;
        assert_eq!(e.conclure(&mut cl, &mut buf, " Je suis allé au marché.", false), Suite::Entier);
        assert_eq!(cl.effaces, 0);
        // Même fenêtre, autre champ après un clic (navigateur).
        let (mut cl, mut buf, mut e) = monter(&[" Je suis allé"]);
        (cl.seq, cl.champ) = (1, "Autre champ".into());
        assert_eq!(e.conclure(&mut cl, &mut buf, " Je suis allé au marché.", true), Suite::Entier);
        // Sans clic (Entrée a envoyé le message) : pas de doublon.
        assert_eq!(e.conclure(&mut cl, &mut buf, " Je suis allé au marché.", false), Suite::Reste(" au marché.".into()));
    }

    #[test]
    fn completion_selectionnee_ou_ctrl_tenu_rien_n_est_efface() {
        for ctrl in [false, true] {
            let (mut cl, mut buf, mut e) = monter(&[" Je suis aller"]);
            (cl.ctrl, cl.selection) = (ctrl, !ctrl);
            assert_eq!(e.conclure(&mut cl, &mut buf, " Je suis allé loin.", false), Suite::Reste(" loin.".into()));
            assert_eq!(cl.effaces, 0);
            assert_eq!(buf.text_in(&cl.contexte()).is_some(), ctrl, "champ inattendu : « Fafao » n'y touche plus");
        }
    }

    #[test]
    fn mot_interrompu_complete() {
        assert_eq!(reste("Je suis al", "Je suis allé loin.", true), "lé loin.");
        assert_eq!(reste("Je suis aller", "Je suis allé loin.", true), " loin.");
        assert_eq!(reste("Je suis al", "Je suis allé loin.", false), " loin.");
    }

    #[test]
    fn effacement_interrompu_plus_rien_n_est_tape() {
        let (mut cl, mut buf, mut e) = monter(&[" Je suis aller"]);
        cl.casse = Some(1);
        assert!(matches!(e.conclure(&mut cl, &mut buf, " Je suis allé loin.", false), Suite::Perdu(_)));
        assert_eq!(buf.text_in(&cl.contexte()), None);
    }

    #[test]
    fn phrase_rejetee_ou_commande_tout_est_retire() {
        let (mut cl, mut buf, mut e) = monter(&[" Je suis allé"]);
        assert!(e.retirer(&mut cl, &mut buf));
        assert_eq!(cl.champ, "Moi. Avant.");
        assert_eq!(buf.text_in(&cl.contexte()), Some("Avant."));
        let (mut cl, mut buf, mut e) = monter(&[" Je suis allé"]);
        cl.seq += 1;
        assert!(!e.retirer(&mut cl, &mut buf));
        assert_eq!(cl.champ, "Moi. Avant. Je suis allé");
    }
}

//! « Amboary » : réécriture sûre d'une correction dans le champ, et son annulation (logique pure,
//! testable sans Windows : le clavier est un trait, le vrai est dans `app`).
//!
//! Même règle que « Fafao » (`erase`) : Sooavoice ne touche qu'au texte qu'il a tapé lui-même, dans
//! le même champ, sans frappe ni clic de l'utilisateur depuis. Au moment d'écrire, le contexte et le
//! texte du tampon doivent être exactement ceux de la demande ; sinon rien n'est écrit. Seule la fin
//! qui change est effacée (Retour arrière, un par caractère : les caractères composés, dont le
//! nombre de Retour arrière est incertain, font refuser la réécriture) puis retapée.
//!
//! Relecture du champ (UI Automation, quand l'application la permet) : avant d'effacer, le texte
//! qui précède le curseur doit finir par le tampon, sans sélection (une complétion en ligne
//! sélectionnée, une mise en forme automatique qui a changé le texte tapé font refuser : le nombre
//! de Retour arrière serait faux). Après la frappe, le champ est relu : s'il ne montre pas le texte
//! attendu, l'appelant prévient (jamais « Corrigé »). Champ illisible : refusé en mode auto
//! ([`Demande::relecture_exigee`]), sans rien marquer ; pour « Amboary », écrit, mais la bulle dit
//! « non relu ». Valeur (ValuePattern seul) qui contient le texte sans finir par lui (complétion en
//! ligne, dictée au milieu d'un texte) : refusé dans les deux cas.
//! Les écarts d'un caractère pour un que font les applications (apostrophe typographique,
//! majuscule de début de phrase) ne comptent pas. Le contexte est revu juste avant d'effacer (la
//! lecture prend du temps), et après la frappe le champ n'est relu que si personne n'a tapé.
//!
//! Échec à mi-chemin : si l'effacement a réussi mais pas la frappe, ce qui a été tapé est effacé et
//! l'original retapé (seulement si l'on sait combien de caractères sont arrivés, touches de
//! modification relâchées) ; sinon, ou si même cela échoue, le champ est dans un état incertain :
//! l'appelant met l'original au presse-papiers et prévient.

use crate::erase::{TypedBuffer, TypingContext, clusters, composed_risk, is_extender};
use crate::types::{ActiveScreen, NotTypedReason};

/// Ce qu'il faut effacer et retaper pour passer de `avant` à `apres` (la fin seulement).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ecart<'a> {
    /// Octets communs gardés (début commun, sur une frontière de caractère et de groupe).
    pub garde: usize,
    /// Fin d'origine à effacer.
    pub a_effacer: &'a str,
    /// Retour arrière à envoyer (groupes de `a_effacer`).
    pub efface: usize,
    /// Fin nouvelle à taper.
    pub a_taper: &'a str,
}

/// Plus long début commun, reculé tant qu'il couperait un groupe (marque combinante, ZWJ…).
pub fn ecart<'a>(avant: &'a str, apres: &'a str) -> Ecart<'a> {
    let mut garde = avant.char_indices().zip(apres.chars()).find(|((_, a), b)| a != b).map_or_else(
        || avant.len().min(apres.len()),
        |((i, _), _)| i,
    );
    // Égalité caractère par caractère jusque-là : `garde` est une frontière dans les deux textes.
    let coupe = |t: &str, i: usize| t[i..].chars().next().is_some_and(is_extender) || t[..i].ends_with('\u{200D}');
    while garde > 0 && (coupe(avant, garde) || coupe(apres, garde)) {
        garde = avant[..garde].char_indices().last().map_or(0, |(i, _)| i);
    }
    let a_effacer = &avant[garde..];
    Ecart { garde, a_effacer, efface: clusters(a_effacer), a_taper: &apres[garde..] }
}

/// Le clavier vu par la réécriture.
pub trait Clavier {
    /// Contexte de frappe actuel (fenêtre et contrôle au premier plan, saisies de l'utilisateur).
    fn contexte(&self) -> TypingContext;
    /// Attend (un temps borné) que Ctrl, Alt, Maj et Win soient relâchés ; faux s'ils restent
    /// enfoncés. Appelé avant chaque effacement : Ctrl+Retour arrière effacerait des mots entiers,
    /// Alt+Retour arrière vaut « Annuler » dans bien des applications. Ces touches seules ne
    /// changent pas le contexte (`userinput::strict_seq`).
    fn modificateurs_relaches(&mut self) -> bool;
    /// `n` Retour arrière ; erreur : (envoyés, raison).
    fn effacer(&mut self, n: usize) -> Result<(), (usize, NotTypedReason)>;
    /// Tape `texte` ; erreur : (caractères tapés, raison).
    fn taper(&mut self, texte: &str) -> Result<(), (usize, NotTypedReason)>;
    /// Le champ qui a le focus, lu par UI Automation ; None : illisible. `n` : nombre de
    /// caractères cherchés à gauche du curseur (la lecture peut s'y borner).
    fn lire_champ(&mut self, n: usize) -> Option<Champ>;
    /// Relecture après la frappe : l'appli réel laisse à l'application le temps de la traiter.
    fn relire(&mut self, attendu: &str) -> Relecture {
        relecture(self.lire_champ(attendu.chars().count() + 2).as_ref(), attendu)
    }
}

/// Le champ vu par UI Automation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Champ {
    /// TextPattern : le texte qui précède le curseur (borné), et une sélection non vide.
    AvantCurseur { texte: String, selection: bool },
    /// ValuePattern seul : toute la valeur (position du curseur inconnue).
    Valeur(String),
}

/// Ce que dit la relecture du champ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relecture {
    /// Le texte qui précède le curseur finit par le texte attendu, sans sélection.
    Conforme,
    /// Il n'y finit pas, ou une sélection est posée : le champ n'est pas ce que croit le tampon.
    Different,
    /// Champ illisible par UI Automation.
    Illisible,
    /// ValuePattern seul : la valeur contient le texte attendu sans finir par lui (complétion en
    /// ligne ajoutée après lui, ou dictée au milieu d'un texte) : on ne sait pas ce que des Retour
    /// arrière effaceraient.
    Incertaine,
}

/// Caractère ramené à une forme commune pour la relecture : espace insécable lue comme une espace
/// (les éditeurs HTML en mettent une à la place d'une espace finale), apostrophe et guillemets
/// typographiques comme les droits, casse ignorée (majuscule de début de phrase mise par
/// l'application). Toujours un caractère pour un : le nombre de Retour arrière reste juste. Un
/// changement qui en change le nombre (« ... » → « … », « 1/2 » → « ½ », guillemets français avec
/// espaces) reste un écart.
fn commun(c: char) -> char {
    match c {
        '\u{A0}' | '\u{202F}' => ' ',
        '\u{2019}' | '\u{2018}' | '\u{02BC}' => '\'',
        '\u{201C}' | '\u{201D}' => '"',
        c => {
            let mut b = c.to_lowercase();
            match (b.next(), b.next()) {
                (Some(x), None) => x,
                _ => c,
            }
        }
    }
}

fn normal(s: &str) -> String {
    s.chars().map(commun).collect()
}

/// `texte` finit par `attendu`, aux écarts près de [`commun`].
fn finit_par(texte: &str, attendu: &str) -> bool {
    normal(texte).ends_with(&normal(attendu))
}

/// Le champ lu finit-il par `attendu` à gauche du curseur ?
pub fn relecture(champ: Option<&Champ>, attendu: &str) -> Relecture {
    match champ {
        None => Relecture::Illisible,
        // Complétion en ligne sélectionnée à droite du curseur : le premier Retour arrière
        // n'effacerait qu'elle.
        Some(Champ::AvantCurseur { selection: true, .. }) => Relecture::Different,
        Some(Champ::AvantCurseur { texte, .. }) if finit_par(texte, attendu) => Relecture::Conforme,
        Some(Champ::AvantCurseur { .. }) => Relecture::Different,
        Some(Champ::Valeur(v)) if finit_par(v, attendu) => Relecture::Conforme,
        // Complétion en ligne ajoutée après le texte, ou dictée au milieu d'un texte : le curseur
        // n'est peut-être pas au bout du texte, on ne sait pas.
        Some(Champ::Valeur(v)) if normal(v).contains(&normal(attendu)) => Relecture::Incertaine,
        Some(Champ::Valeur(_)) => Relecture::Different,
    }
}

/// Une réécriture à faire : dans `ctx`, le tampon doit valoir `attendu`, dont la fin `source`
/// (à partir de l'octet `debut`) devient `nouveau`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Demande {
    pub ctx: TypingContext,
    pub attendu: String,
    pub debut: usize,
    pub source: String,
    pub nouveau: String,
    /// Début (octets dans `source`, puis dans `nouveau`) de la première phrase que le modèle n'a
    /// pas jugée (délai dépassé, erreur, modèle absent) : la marque « corrigé jusqu'ici » s'arrête
    /// là, la phrase sera reprise. None : tout a été jugé.
    pub non_jugee: Option<(usize, usize)>,
    /// Mode auto : un champ qui ne se relit pas n'est pas réécrit (personne n'a rien demandé).
    pub relecture_exigee: bool,
}

impl Demande {
    /// Texte complet après la réécriture.
    pub fn resultat(&self) -> String {
        format!("{}{}", &self.attendu[..self.debut], self.nouveau)
    }

    /// Fin (octets dans le tampon) de ce qui a été jugé : tout, ou jusqu'à la première phrase non
    /// jugée. `reecrit` : le tampon vaut le résultat (`nouveau`), sinon toujours l'original.
    fn fin_jugee(&self, reecrit: bool) -> usize {
        match self.non_jugee {
            None => usize::MAX,
            Some((s, n)) => self.debut + if reecrit { n } else { s },
        }
    }
}

/// Pourquoi rien n'a été écrit (champ intact).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refus {
    /// Autre fenêtre, autre contrôle, frappe ou clic de l'utilisateur, écoute relancée.
    ContexteChange,
    /// Le tampon a changé depuis la demande (nouvelle phrase, « Fafao »…).
    TexteChange,
    /// Caractères composés dans la partie à réécrire (Retour arrière incertains).
    Composes,
    /// Demande incohérente (`source` n'est pas la fin de `attendu`).
    Incoherente,
    /// Correction annulée (autre phrase, ordre du pilote) pendant l'attente du clavier.
    Annulee,
    /// Tâche du pilote en cours : Freefall prendrait ces frappes pour l'utilisateur.
    TachePilote,
    /// Curseur Synergy sur une autre machine : les frappes partiraient dans la fenêtre Windows
    /// restée au premier plan, hors de la vue de l'utilisateur (la correction n'existe pas pour le
    /// relais).
    EcranDistant(String),
    /// Champ de mot de passe : texte masqué, que l'utilisateur ne peut pas relire.
    MotDePasse,
    /// Le champ relu ne finit pas par le texte du tampon, ou une sélection y est posée
    /// (complétion en ligne, mise en forme automatique, texte changé par l'application) : le
    /// tampon est vidé, il ne décrit plus le champ.
    ChampDifferent,
    /// Mode auto, champ illisible par UI Automation : rien n'est réécrit sans relecture, rien n'est
    /// marqué (« Amboary » pourra encore l'écrire).
    ChampIllisible,
    /// ValuePattern seul, valeur qui contient le texte sans finir par lui (complétion en ligne,
    /// dictée au milieu d'un texte) : des Retour arrière pourraient effacer autre chose. Rien n'est
    /// écrit, ni en mode auto ni pour « Amboary » ; le tampon est gardé, rien n'est marqué.
    PositionIncertaine,
    /// UI Automation n'a pas pu dire si le champ est un mot de passe (application qui ne répond
    /// pas, processus élevé) : rien n'est réécrit, rien n'est marqué.
    NatureInconnue,
}

/// Refus d'écrire vu une fois le clavier obtenu (sous `INPUT_LOCK`) : la correction a été annulée
/// pendant l'attente, une tâche du pilote tourne, ou le curseur Synergy est sur une autre machine.
pub fn bloque(annulee: bool, tache_pilote: bool, ecran: &ActiveScreen) -> Option<Refus> {
    if annulee {
        Some(Refus::Annulee)
    } else if tache_pilote {
        Some(Refus::TachePilote)
    } else if let ActiveScreen::Remote(nom) = ecran {
        Some(Refus::EcranDistant(nom.clone()))
    } else {
        None
    }
}

/// Vrai si, après une frappe interrompue, le nombre de caractères arrivés dans le champ est sûr.
/// Collage non confirmé : le Ctrl+V est parti, la cible peut encore le traiter ; SendInput refusé :
/// un paquet a pu passer en partie. Dans ces cas, rien n'est effacé ni retapé.
pub fn frappe_certaine(raison: &NotTypedReason) -> bool {
    !matches!(raison, NotTypedReason::PasteUnconfirmed | NotTypedReason::SendInputRefused(_))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resultat {
    /// Réécrit. `suivi` : le tampon suit toujours le champ (sinon, frappe de l'utilisateur
    /// pendant la frappe : plus d'annulation possible). `relu` : le champ relu avant et après
    /// montre le texte attendu (sinon il était illisible : la bulle ne dit pas « Corrigé » seul).
    Reecrit { garde: usize, avant: String, apres: String, efface: usize, suivi: bool, relu: bool },
    /// Rien ne change.
    Inchange,
    /// Rien n'a été écrit, le champ est intact.
    Refuse(Refus),
    /// Le premier Retour arrière a été refusé : champ intact.
    NonEcrit(NotTypedReason),
    /// La frappe a échoué, l'original a été retapé : le champ est comme avant.
    Restaure(NotTypedReason),
    /// Champ dans un état incertain : `original` (la fin d'origine) est à remettre à la main.
    Perdu { original: String, raison: NotTypedReason },
    /// Effacé et tapé, mais le champ relu ne montre pas le texte attendu (l'application l'a
    /// transformé) : à vérifier, `original` (la fin d'origine) à remettre si besoin. Tampon vidé.
    Different { original: String },
}

/// Fait la réécriture `d` (à appeler sous `INPUT_LOCK` et le verrou du tampon). Le tampon suit :
/// réécrit, rendu tel quel, ou vidé si le champ est incertain. La marque « corrigé jusqu'ici » est
/// posée quand le texte a été jugé (réécrit, inchangé, restauré, composé) : à la fin, ou au début de
/// la première phrase que le modèle n'a pas jugée (`Demande::non_jugee`).
pub fn reecrire(cl: &mut impl Clavier, buf: &mut TypedBuffer, d: &Demande) -> Resultat {
    if cl.contexte() != d.ctx {
        return Resultat::Refuse(Refus::ContexteChange);
    }
    if buf.text_in(&d.ctx) != Some(d.attendu.as_str()) {
        return Resultat::Refuse(Refus::TexteChange);
    }
    if d.attendu.get(d.debut..) != Some(d.source.as_str()) {
        return Resultat::Refuse(Refus::Incoherente);
    }
    let apres = d.resultat();
    let e = ecart(&d.attendu, &apres);
    if e.a_effacer.is_empty() && e.a_taper.is_empty() {
        buf.marquer_corrige(d.fin_jugee(false), &d.ctx);
        return Resultat::Inchange;
    }
    if composed_risk(e.a_effacer) || composed_risk(e.a_taper) {
        buf.marquer_corrige(d.fin_jugee(false), &d.ctx);
        return Resultat::Refuse(Refus::Composes);
    }
    let perdu = |buf: &mut TypedBuffer, raison| {
        buf.clear();
        Resultat::Perdu { original: e.a_effacer.to_string(), raison }
    };
    // Le champ, relu avant d'effacer : il doit finir par le tampon, curseur au bout, rien de
    // sélectionné.
    let avant_conforme = match relecture(cl.lire_champ(d.attendu.chars().count() + 2).as_ref(), &d.attendu) {
        Relecture::Conforme => true,
        Relecture::Different => {
            buf.clear();
            return Resultat::Refuse(Refus::ChampDifferent);
        }
        // Rien n'est marqué : « Amboary », qui écrit sans relecture, doit pouvoir encore la corriger
        // (le mode auto la reproposera à la phrase suivante, refusée de même, sans rien dire).
        Relecture::Illisible if d.relecture_exigee => return Resultat::Refuse(Refus::ChampIllisible),
        Relecture::Illisible => false,
        Relecture::Incertaine => return Resultat::Refuse(Refus::PositionIncertaine),
    };
    if !cl.modificateurs_relaches() {
        return Resultat::NonEcrit(NotTypedReason::ModifiersHeld);
    }
    // La lecture du champ et l'attente des touches prennent du temps (jusqu'à plusieurs secondes
    // pour une application lente) : un clic dans le même champ pendant ce temps déplace le curseur
    // sans changer de fenêtre. Revu juste avant le premier Retour arrière.
    if cl.contexte() != d.ctx {
        return Resultat::Refuse(Refus::ContexteChange);
    }
    match cl.effacer(e.efface) {
        Ok(()) => {}
        Err((0, r)) => return Resultat::NonEcrit(r),
        Err((_, r)) => return perdu(buf, r),
    }
    // Frappe ou clic de l'utilisateur pendant l'effacement : position incertaine, rien de plus.
    if cl.contexte() != d.ctx {
        return perdu(buf, NotTypedReason::SendInputRefused("saisie de l'utilisateur pendant la correction".into()));
    }
    match cl.taper(e.a_taper) {
        Ok(()) => {
            // Relu après la frappe : le champ montre-t-il le texte attendu ? Seulement si personne
            // n'a tapé ni cliqué depuis (sinon le champ ne finit plus par la correction, qui est
            // pourtant tapée), et revu après la relecture, qui prend du temps. Relu même quand la
            // lecture d'avant était illisible (valeur qui contient le texte sans finir par lui :
            // une complétion en ligne ajoutée après lui fausse le compte des Retour arrière).
            let mut suivi = cl.contexte() == d.ctx;
            let mut relu = false;
            if suivi {
                let r = cl.relire(&apres);
                suivi = cl.contexte() == d.ctx;
                match r {
                    _ if !suivi => {}
                    Relecture::Conforme => relu = avant_conforme,
                    Relecture::Illisible | Relecture::Incertaine => {}
                    Relecture::Different => {
                        buf.clear();
                        return Resultat::Different { original: e.a_effacer.to_string() };
                    }
                }
            }
            if suivi {
                buf.reecrire(e.garde, e.a_taper, d.ctx);
                buf.marquer_corrige(d.fin_jugee(true), &d.ctx);
            } else {
                buf.clear();
            }
            Resultat::Reecrit {
                garde: e.garde,
                avant: e.a_effacer.to_string(),
                apres: e.a_taper.to_string(),
                efface: e.efface,
                suivi,
                relu,
            }
        }
        Err((tapes, r)) => {
            // Effacer ce qui a été tapé, retaper l'original, seulement si rien n'a bougé, si l'on
            // sait combien de caractères sont arrivés, et touches de modification relâchées (la
            // frappe s'arrête justement quand l'utilisateur appuie sur Ctrl ou Alt).
            if cl.contexte() != d.ctx || !frappe_certaine(&r) || !cl.modificateurs_relaches() {
                return perdu(buf, r);
            }
            let tape: String = e.a_taper.chars().take(tapes).collect();
            if cl.effacer(clusters(&tape)).is_err() || cl.contexte() != d.ctx || cl.taper(e.a_effacer).is_err() {
                return perdu(buf, r);
            }
            buf.reecrire(e.garde, e.a_effacer, d.ctx);
            buf.marquer_corrige(d.fin_jugee(false), &d.ctx);
            Resultat::Restaure(r)
        }
    }
}

/// Demande d'annulation d'une réécriture réussie (retaper l'original), valable tant que le contexte
/// et le tampon n'ont pas changé. L'utilisateur a refusé la correction : tout est marqué jugé.
pub fn annulation(d: &Demande, garde: usize, avant: &str, apres: &str) -> Demande {
    Demande {
        ctx: d.ctx,
        attendu: d.resultat(),
        debut: garde,
        source: apres.to_string(),
        nouveau: avant.to_string(),
        non_jugee: None,
        relecture_exigee: false,
    }
}

/// Écart en court pour la bulle : les mots qui changent, « « avant » → « après » » (début et fin
/// communs retirés, chaque côté borné à `max` caractères).
pub fn resume(avant: &str, apres: &str, max: usize) -> String {
    let a: Vec<&str> = avant.split_whitespace().collect();
    let b: Vec<&str> = apres.split_whitespace().collect();
    let debut = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let fin = a[debut..].iter().rev().zip(b[debut..].iter().rev()).take_while(|(x, y)| x == y).count();
    let borne = |m: &[&str]| {
        let s = m.join(" ");
        if s.chars().count() > max { format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>()) } else { s }
    };
    let x = borne(&a[debut..a.len() - fin]);
    let y = borne(&b[debut..b.len() - fin]);
    match (x.is_empty(), y.is_empty()) {
        (true, true) => "espaces".into(),
        (false, true) => format!("« {x} » retiré"),
        (true, false) => format!("« {y} » ajouté"),
        (false, false) => format!("« {x} » → « {y} »"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(seq: u64) -> TypingContext {
        TypingContext { hwnd: 10, focus: 20, input_seq: seq, epoch: 1 }
    }

    /// Champ simulé : Retour arrière par caractère, frappe ajoutée à la fin, pannes programmées.
    #[derive(Default)]
    struct Faux {
        champ: String,
        seq: u64,
        /// La frappe s'arrête après N caractères (une fois).
        taper_casse: Option<usize>,
        /// Toutes les frappes échouent.
        taper_mort: bool,
        /// L'effacement s'arrête après N Retour arrière (une fois).
        effacer_casse: Option<usize>,
        /// L'utilisateur tape une touche pendant l'effacement.
        frappe_pendant_effacement: bool,
        /// Ctrl tenu : à partir de la N-ième attente des modificateurs (0 = la première), ils ne
        /// sont jamais relâchés.
        ctrl_tenu: Option<usize>,
        /// Raison de l'arrêt de `taper_casse` (par défaut : Ctrl enfoncé entre deux paquets).
        raison_casse: Option<NotTypedReason>,
        attentes: usize,
        appels: Vec<String>,
        /// UI Automation ne lit pas le champ.
        illisible: bool,
        /// Une sélection est posée (complétion en ligne).
        selection: bool,
        /// L'application transforme ce qui est tapé (mise en forme automatique) : (de, vers).
        deforme: Option<(&'static str, &'static str)>,
        /// Clic ou frappe de l'utilisateur pendant la N-ième lecture du champ (0 = celle d'avant).
        saisie_a_la_lecture: Option<usize>,
        lectures: usize,
        /// L'utilisateur tape ce texte pendant la frappe de la correction.
        saisie_pendant_frappe: Option<&'static str>,
        /// ValuePattern seul, avec une complétion en ligne sélectionnée après le texte : le premier
        /// Retour arrière n'efface qu'elle.
        suggestion: Option<&'static str>,
    }

    impl Clavier for Faux {
        fn contexte(&self) -> TypingContext {
            ctx(self.seq)
        }
        fn modificateurs_relaches(&mut self) -> bool {
            self.attentes += 1;
            self.ctrl_tenu.is_none_or(|k| self.attentes <= k)
        }
        fn effacer(&mut self, n: usize) -> Result<(), (usize, NotTypedReason)> {
            self.appels.push(format!("effacer {n}"));
            let k = self.effacer_casse.take().map_or(n, |c| c.min(n));
            let mut k_champ = k;
            if k > 0 && self.suggestion.take().is_some() {
                k_champ -= 1;
            }
            for _ in 0..k_champ {
                self.champ.pop();
            }
            if self.frappe_pendant_effacement {
                self.seq += 1;
            }
            if k < n { Err((k, NotTypedReason::ModifiersHeld)) } else { Ok(()) }
        }
        fn taper(&mut self, texte: &str) -> Result<(), (usize, NotTypedReason)> {
            self.appels.push(format!("taper {texte}"));
            if self.taper_mort {
                return Err((0, NotTypedReason::SendInputRefused("refus".into())));
            }
            match self.taper_casse.take() {
                Some(k) => {
                    self.champ.extend(texte.chars().take(k));
                    Err((k, self.raison_casse.clone().unwrap_or(NotTypedReason::ModifiersHeld)))
                }
                None => {
                    self.champ.push_str(texte);
                    if let Some((de, vers)) = self.deforme {
                        self.champ = self.champ.replace(de, vers);
                    }
                    if let Some(s) = self.saisie_pendant_frappe {
                        self.champ.push_str(s);
                        self.seq += 1;
                    }
                    Ok(())
                }
            }
        }
        fn lire_champ(&mut self, _n: usize) -> Option<Champ> {
            if self.saisie_a_la_lecture == Some(self.lectures) {
                self.seq += 1;
            }
            self.lectures += 1;
            if self.illisible {
                return None;
            }
            Some(match self.suggestion {
                Some(s) => Champ::Valeur(format!("{}{s}", self.champ)),
                None => Champ::AvantCurseur { texte: self.champ.clone(), selection: self.selection },
            })
        }
    }

    /// Champ « Avant. » + ce que Sooavoice a tapé, tampon à jour.
    fn monter(tape: &str) -> (Faux, TypedBuffer) {
        let mut b = TypedBuffer::default();
        b.record(ctx(0), tape, None);
        (Faux { champ: format!("Avant.{tape}"), ..Faux::default() }, b)
    }

    fn demande(attendu: &str, debut: usize, nouveau: &str) -> Demande {
        Demande {
            ctx: ctx(0),
            attendu: attendu.into(),
            debut,
            source: attendu[debut..].into(),
            nouveau: nouveau.into(),
            non_jugee: None,
            relecture_exigee: false,
        }
    }

    #[test]
    fn suffixe_seulement() {
        let e = ecart(" Je suis aller au cloud code.", " Je suis allé au Claude Code.");
        assert_eq!(e.garde, " Je suis all".len());
        assert_eq!(e.a_effacer, "er au cloud code.");
        assert_eq!(e.a_taper, "é au Claude Code.");
        assert_eq!(e.efface, e.a_effacer.chars().count());
        // Identiques, ajout et retrait en fin.
        assert_eq!(ecart("abc", "abc").efface, 0);
        assert_eq!(ecart("abc", "abcd").a_taper, "d");
        assert_eq!(ecart("abc.", "abc").a_effacer, ".");
        // Accents : frontière de caractère, jamais d'octet coupé.
        let e = ecart("déjà été", "déjà ete");
        assert_eq!((e.a_effacer, e.a_taper), ("été", "ete"));
        // Marque combinante : on ne coupe pas entre la lettre et son accent.
        let e = ecart("cafe\u{301} noir", "cafe\u{301}s noir");
        assert_eq!(e.a_effacer, " noir");
        let e = ecart("cafe\u{301}", "cafe\u{300}");
        assert_eq!((e.a_effacer, e.a_taper, e.efface), ("e\u{301}", "e\u{300}", 1));
        let e = ecart("cafe", "cafe\u{301}");
        assert_eq!((e.a_effacer, e.a_taper), ("e", "e\u{301}"));
    }

    #[test]
    fn reecrit_la_fin_et_met_le_tampon_a_jour() {
        let (mut k, mut b) = monter(" Euh je viens viens demain");
        let d = demande(" Euh je viens viens demain", 0, " Je viens demain");
        let r = reecrire(&mut k, &mut b, &d);
        assert!(matches!(&r, Resultat::Reecrit { garde: 1, suivi: true, .. }), "{r:?}");
        assert_eq!(k.champ, "Avant. Je viens demain");
        assert_eq!(b.text_in(&ctx(0)), Some(" Je viens demain"));
        // Marque posée : plus rien à corriger.
        assert_eq!(b.a_corriger(&ctx(0)), None);
        // Seule la partie corrigée est touchée (début gardé).
        let (mut k, mut b) = monter(" Bonjour. Il viens");
        let d = demande(" Bonjour. Il viens", 9, " Il vient");
        assert!(matches!(reecrire(&mut k, &mut b, &d), Resultat::Reecrit { efface: 1, .. }));
        assert_eq!(k.champ, "Avant. Bonjour. Il vient");
        assert_eq!(k.appels, ["effacer 1", "taper t"]);
    }

    #[test]
    fn inchange_marque_sans_rien_taper() {
        let (mut k, mut b) = monter(" Tout va bien.");
        let d = demande(" Tout va bien.", 0, " Tout va bien.");
        assert_eq!(reecrire(&mut k, &mut b, &d), Resultat::Inchange);
        assert!(k.appels.is_empty());
        assert_eq!(b.a_corriger(&ctx(0)), None);
    }

    #[test]
    fn refus_si_contexte_ou_texte_change() {
        // Frappe de l'utilisateur depuis la demande.
        let (mut k, mut b) = monter(" il viens");
        k.seq = 1;
        let d = demande(" il viens", 0, " il vient");
        assert_eq!(reecrire(&mut k, &mut b, &d), Resultat::Refuse(Refus::ContexteChange));
        assert!(k.appels.is_empty());
        assert_eq!(k.champ, "Avant. il viens");
        // Nouvelle phrase tapée depuis la demande.
        let (mut k, mut b) = monter(" il viens");
        b.record(ctx(0), " Et toi", None);
        k.champ.push_str(" Et toi");
        assert_eq!(reecrire(&mut k, &mut b, &d), Resultat::Refuse(Refus::TexteChange));
        assert!(k.appels.is_empty());
        assert_eq!(b.a_corriger(&ctx(0)), Some((0, " il viens Et toi")), "rien de marqué");
        // Demande incohérente.
        let (mut k, mut b) = monter(" il viens");
        let mut d2 = d.clone();
        d2.source = " autre".into();
        assert_eq!(reecrire(&mut k, &mut b, &d2), Resultat::Refuse(Refus::Incoherente));
        // Caractères composés : refus, mais jugé (le mode auto ne le reprendra pas).
        let (mut k, mut b) = monter(" ok 👍 cloud");
        let d = demande(" ok 👍 cloud", 0, " ok 👍 Claude");
        assert_eq!(reecrire(&mut k, &mut b, &d), Resultat::Reecrit {
            garde: " ok 👍 ".len(), avant: "cloud".into(), apres: "Claude".into(), efface: 5, suivi: true, relu: true
        }, "l'emoji est dans le début gardé : rien à craindre");
        let (mut k, mut b) = monter(" ok cloud 👍");
        let d = demande(" ok cloud 👍", 0, " ok Claude 👍");
        assert_eq!(reecrire(&mut k, &mut b, &d), Resultat::Refuse(Refus::Composes));
        assert!(k.appels.is_empty());
        assert_eq!(b.a_corriger(&ctx(0)), None);
    }

    #[test]
    fn annulation_retape_l_original() {
        let (mut k, mut b) = monter(" il viens demain");
        let d = demande(" il viens demain", 0, " Il vient demain");
        let Resultat::Reecrit { garde, avant, apres, .. } = reecrire(&mut k, &mut b, &d) else { panic!() };
        assert_eq!(k.champ, "Avant. Il vient demain");
        let u = annulation(&d, garde, &avant, &apres);
        assert!(matches!(reecrire(&mut k, &mut b, &u), Resultat::Reecrit { .. }));
        assert_eq!(k.champ, "Avant. il viens demain");
        assert_eq!(b.text_in(&ctx(0)), Some(" il viens demain"));
        assert_eq!(b.a_corriger(&ctx(0)), None, "jamais recorrigé après « Annuler »");
        // Annulation trop tard : une phrase a suivi.
        let (mut k, mut b) = monter(" il viens");
        let d = demande(" il viens", 0, " il vient");
        let Resultat::Reecrit { garde, avant, apres, .. } = reecrire(&mut k, &mut b, &d) else { panic!() };
        b.record(ctx(0), " Ensuite", None);
        k.champ.push_str(" Ensuite");
        let u = annulation(&d, garde, &avant, &apres);
        assert_eq!(reecrire(&mut k, &mut b, &u), Resultat::Refuse(Refus::TexteChange));
        assert_eq!(k.champ, "Avant. il vient Ensuite");
    }

    #[test]
    fn echec_a_mi_chemin_retape_l_original() {
        let (mut k, mut b) = monter(" il viens demain");
        k.taper_casse = Some(3);
        let d = demande(" il viens demain", 0, " il vient demain");
        let r = reecrire(&mut k, &mut b, &d);
        assert!(matches!(r, Resultat::Restaure(_)), "{r:?}");
        assert_eq!(k.champ, "Avant. il viens demain");
        assert_eq!(k.appels, ["effacer 8", "taper t demain", "effacer 3", "taper s demain"]);
        assert_eq!(b.text_in(&ctx(0)), Some(" il viens demain"));
        // Rien du tout ne passe : l'original est rendu à l'appelant, le tampon est vidé.
        let (mut k, mut b) = monter(" il viens");
        k.taper_mort = true;
        let d = demande(" il viens", 0, " il vient");
        assert_eq!(reecrire(&mut k, &mut b, &d), Resultat::Perdu {
            original: "s".into(),
            raison: NotTypedReason::SendInputRefused("refus".into())
        });
        assert_eq!(b.text_in(&ctx(0)), None);
    }

    /// Frappe arrêtée parce que Ctrl est enfoncé : rien n'est effacé tant qu'il reste tenu (Ctrl+
    /// Retour arrière effacerait des mots de l'utilisateur).
    #[test]
    fn ctrl_tenu_rien_n_est_efface() {
        let (mut k, mut b) = monter(" il viens demain");
        k.taper_casse = Some(3);
        k.ctrl_tenu = Some(1);
        let r = reecrire(&mut k, &mut b, &demande(" il viens demain", 0, " il vient demain"));
        assert!(matches!(&r, Resultat::Perdu { raison: NotTypedReason::ModifiersHeld, .. }), "{r:?}");
        assert_eq!(k.appels, ["effacer 8", "taper t demain"], "aucun Retour arrière avec Ctrl tenu");
        assert_eq!(b.text_in(&ctx(0)), None);
        // Tenu dès le départ : rien n'est touché.
        let (mut k, mut b) = monter(" il viens");
        k.ctrl_tenu = Some(0);
        let r = reecrire(&mut k, &mut b, &demande(" il viens", 0, " il vient"));
        assert_eq!(r, Resultat::NonEcrit(NotTypedReason::ModifiersHeld));
        assert!(k.appels.is_empty());
        assert_eq!(b.text_in(&ctx(0)), Some(" il viens"));
    }

    /// Collage non confirmé (la cible peut encore coller) ou SendInput refusé en partie : on ne
    /// sait pas ce qui est arrivé, l'original n'est pas retapé à la suite.
    #[test]
    fn frappe_incertaine_rien_n_est_retape() {
        for raison in [NotTypedReason::PasteUnconfirmed, NotTypedReason::SendInputRefused("2/4".into())] {
            let (mut k, mut b) = monter(" il viens demain");
            k.taper_casse = Some(0);
            k.raison_casse = Some(raison.clone());
            let r = reecrire(&mut k, &mut b, &demande(" il viens demain", 0, " il vient demain"));
            assert_eq!(r, Resultat::Perdu { original: "s demain".into(), raison });
            assert_eq!(k.appels, ["effacer 8", "taper t demain"]);
            assert_eq!(b.text_in(&ctx(0)), None);
        }
        assert!(frappe_certaine(&NotTypedReason::ModifiersHeld));
        assert!(!frappe_certaine(&NotTypedReason::PasteUnconfirmed));
    }

    #[test]
    fn bloque_annulee_tache_du_pilote_ou_ecran_distant() {
        let ici = ActiveScreen::Local;
        let portable = ActiveScreen::Remote("portable".into());
        assert_eq!(bloque(false, false, &ici), None);
        assert_eq!(bloque(true, false, &ici), Some(Refus::Annulee));
        assert_eq!(bloque(false, true, &ici), Some(Refus::TachePilote));
        assert_eq!(bloque(true, true, &ici), Some(Refus::Annulee));
        // Curseur Synergy sur une autre machine : rien n'est réécrit ici.
        assert_eq!(bloque(false, false, &portable), Some(Refus::EcranDistant("portable".into())));
        assert_eq!(bloque(false, true, &portable), Some(Refus::TachePilote));
    }

    /// Phrase que le modèle n'a pas jugée (délai, erreur, modèle absent) : la marque « corrigé
    /// jusqu'ici » s'arrête à son début, réécrit ou non ; elle sera reprise.
    #[test]
    fn marque_arretee_a_la_phrase_non_jugee() {
        // Rien ne change, la deuxième phrase n'a pas été vue : elle reste à corriger.
        let (mut k, mut b) = monter(" Bonjour. Il viens.");
        let d = Demande { non_jugee: Some((9, 9)), ..demande(" Bonjour. Il viens.", 0, " Bonjour. Il viens.") };
        assert_eq!(reecrire(&mut k, &mut b, &d), Resultat::Inchange);
        assert_eq!(b.a_corriger(&ctx(0)), Some((9, " Il viens.")));
        // Réécrite (la première phrase change de longueur) : la marque suit le nouveau texte.
        let (mut k, mut b) = monter(" Bonjour bonjour. Il viens.");
        let d = Demande { non_jugee: Some((17, 9)), ..demande(" Bonjour bonjour. Il viens.", 0, " Bonjour. Il viens.") };
        assert!(matches!(reecrire(&mut k, &mut b, &d), Resultat::Reecrit { suivi: true, .. }));
        assert_eq!(b.a_corriger(&ctx(0)), Some((9, " Il viens.")));
        // Tout jugé : plus rien à corriger.
        let (mut k, mut b) = monter(" Il viens.");
        assert_eq!(reecrire(&mut k, &mut b, &demande(" Il viens.", 0, " Il viens.")), Resultat::Inchange);
        assert_eq!(b.a_corriger(&ctx(0)), None);
    }

    #[test]
    fn effacement_interrompu() {
        // Premier Retour arrière refusé : champ intact, tampon gardé.
        let (mut k, mut b) = monter(" il viens");
        k.effacer_casse = Some(0);
        let d = demande(" il viens", 0, " il vient");
        assert_eq!(reecrire(&mut k, &mut b, &d), Resultat::NonEcrit(NotTypedReason::ModifiersHeld));
        assert_eq!(k.champ, "Avant. il viens");
        assert_eq!(b.text_in(&ctx(0)), Some(" il viens"));
        // En partie : rien n'est tapé, l'original est rendu.
        let (mut k, mut b) = monter(" aller au cloud");
        k.effacer_casse = Some(2);
        let d = demande(" aller au cloud", 0, " allé au Claude");
        let r = reecrire(&mut k, &mut b, &d);
        assert!(matches!(&r, Resultat::Perdu { original, .. } if original == "er au cloud"), "{r:?}");
        assert_eq!(k.appels, ["effacer 11"]);
        assert_eq!(b.text_in(&ctx(0)), None);
        // Frappe de l'utilisateur pendant l'effacement : rien n'est tapé.
        let (mut k, mut b) = monter(" il viens");
        k.frappe_pendant_effacement = true;
        let r = reecrire(&mut k, &mut b, &demande(" il viens", 0, " il vient"));
        assert!(matches!(r, Resultat::Perdu { .. }));
        assert_eq!(k.appels, ["effacer 1"]);
    }

    /// Le champ est relu par UI Automation avant d'effacer et après la frappe.
    #[test]
    fn champ_relu_avant_et_apres() {
        // Complétion en ligne sélectionnée : rien n'est effacé, le tampon est vidé.
        let (mut k, mut b) = monter(" il viens");
        k.selection = true;
        assert_eq!(reecrire(&mut k, &mut b, &demande(" il viens", 0, " il vient")), Resultat::Refuse(Refus::ChampDifferent));
        assert!(k.appels.is_empty());
        assert_eq!(b.text_in(&ctx(0)), None, "le tampon ne décrit plus le champ");
        // L'application a déjà transformé ce qui a été tapé (« ... » → « … ») : refus.
        let (mut k, mut b) = monter(" il viens...");
        k.champ = "Avant. il viens…".into();
        assert_eq!(reecrire(&mut k, &mut b, &demande(" il viens...", 0, " il vient...")), Resultat::Refuse(Refus::ChampDifferent));
        assert!(k.appels.is_empty());
        assert_eq!(k.champ, "Avant. il viens…");
        // Illisible, mode auto : rien n'est écrit ni marqué (contre-relecture : « Amboary » doit
        // pouvoir encore l'écrire, sans relecture).
        let (mut k, mut b) = monter(" il viens");
        k.illisible = true;
        let d = Demande { relecture_exigee: true, ..demande(" il viens", 0, " il vient") };
        assert_eq!(reecrire(&mut k, &mut b, &d), Resultat::Refuse(Refus::ChampIllisible));
        assert!(k.appels.is_empty());
        assert_eq!(b.a_corriger(&ctx(0)), Some((0, " il viens")), "rien de marqué");
        let r = reecrire(&mut k, &mut b, &demande(" il viens", 0, " il vient"));
        assert!(matches!(r, Resultat::Reecrit { relu: false, suivi: true, .. }), "{r:?}");
        assert_eq!(k.champ, "Avant. il vient");
        // Illisible, « Amboary » : écrit, mais « non relu ».
        let (mut k, mut b) = monter(" il viens");
        k.illisible = true;
        let r = reecrire(&mut k, &mut b, &demande(" il viens", 0, " il vient"));
        assert!(matches!(r, Resultat::Reecrit { relu: false, suivi: true, .. }), "{r:?}");
        assert_eq!(k.champ, "Avant. il vient");
        // Relu, conforme avant et après.
        let (mut k, mut b) = monter(" il viens");
        let r = reecrire(&mut k, &mut b, &demande(" il viens", 0, " il vient"));
        assert!(matches!(r, Resultat::Reecrit { relu: true, .. }), "{r:?}");
        // Transformé par l'application pendant la frappe : jamais « Corrigé », tampon vidé.
        let (mut k, mut b) = monter(" il viens");
        k.deforme = Some(("vient", "vient!"));
        let r = reecrire(&mut k, &mut b, &demande(" il viens", 0, " il vient"));
        assert_eq!(r, Resultat::Different { original: "s".into() });
        assert_eq!(b.text_in(&ctx(0)), None);
        // Valeur seule (ValuePattern) : à la fin, conforme ; au milieu, on ne sait pas ; absente, différent.
        assert_eq!(relecture(Some(&Champ::Valeur("Avant. il viens".into())), " il viens"), Relecture::Conforme);
        assert_eq!(relecture(Some(&Champ::Valeur("Avant. il viens, après".into())), " il viens"), Relecture::Incertaine);
        assert_eq!(relecture(Some(&Champ::Valeur("autre".into())), " il viens"), Relecture::Different);
        // Espace insécable de l'éditeur à la place d'une espace finale.
        assert_eq!(relecture(Some(&Champ::AvantCurseur { texte: "Bonjour\u{A0}".into(), selection: false }), "Bonjour "), Relecture::Conforme);
        assert_eq!(relecture(None, "x"), Relecture::Illisible);
    }

    /// Contre-relecture : clic pendant la lecture du champ (application lente) : rien n'est effacé.
    #[test]
    fn clic_pendant_la_relecture_rien_n_est_efface() {
        let (mut k, mut b) = monter(" il viens");
        k.saisie_a_la_lecture = Some(0);
        assert_eq!(reecrire(&mut k, &mut b, &demande(" il viens", 0, " il vient")), Resultat::Refuse(Refus::ContexteChange));
        assert!(k.appels.is_empty(), "aucun Retour arrière : {:?}", k.appels);
        assert_eq!(k.champ, "Avant. il viens");
    }

    /// Contre-relecture : l'utilisateur tape pendant la frappe ou pendant la relecture d'après : la
    /// correction est tapée, ce n'est pas un champ « différent » (ni avertissement ni presse-papiers).
    #[test]
    fn saisie_apres_la_frappe_pas_un_champ_different() {
        let (mut k, mut b) = monter(" il viens");
        k.saisie_pendant_frappe = Some(",");
        let r = reecrire(&mut k, &mut b, &demande(" il viens", 0, " il vient"));
        assert!(matches!(r, Resultat::Reecrit { suivi: false, relu: false, .. }), "{r:?}");
        assert_eq!(k.champ, "Avant. il vient,");
        assert_eq!(k.lectures, 1, "pas de relecture après une saisie");
        assert_eq!(b.text_in(&ctx(0)), None);
        // Saisie pendant la relecture d'après.
        let (mut k, mut b) = monter(" il viens");
        k.saisie_a_la_lecture = Some(1);
        let r = reecrire(&mut k, &mut b, &demande(" il viens", 0, " il vient"));
        assert!(matches!(r, Resultat::Reecrit { suivi: false, relu: false, .. }), "{r:?}");
        assert_eq!(b.text_in(&ctx(0)), None);
    }

    /// Contre-relecture : apostrophe ou guillemets typographiques, majuscule mise par l'application
    /// (même nombre de caractères) : le champ est conforme ; « ... » → « … » reste un écart.
    #[test]
    fn typographie_de_l_application_conforme() {
        let (mut k, mut b) = monter(" je l'ai vu hier, il viens");
        k.champ = "Avant. Je l\u{2019}ai vu hier, il viens".into();
        let r = reecrire(&mut k, &mut b, &demande(" je l'ai vu hier, il viens", 0, " je l'ai vu hier, il vient"));
        assert!(matches!(r, Resultat::Reecrit { relu: true, suivi: true, efface: 1, .. }), "{r:?}");
        assert_eq!(k.champ, "Avant. Je l\u{2019}ai vu hier, il vient");
        let t = |s: &str| Champ::AvantCurseur { texte: s.into(), selection: false };
        assert_eq!(relecture(Some(&t("Il a dit \u{201C}oui\u{201D}")), "il a dit \"oui\""), Relecture::Conforme);
        assert_eq!(relecture(Some(&t("Il viens\u{2026}")), "il viens..."), Relecture::Different);
        assert_eq!(relecture(Some(&Champ::Valeur("Je l\u{2019}ai vu, après".into())), "je l'ai vu"), Relecture::Incertaine);
    }

    /// Contre-relecture : ValuePattern seul, valeur qui contient le texte sans finir par lui
    /// (complétion en ligne ajoutée après lui) : rien n'est effacé, ni pour « Amboary » ni en mode
    /// auto (avant : « il vienst »). Le tampon est gardé, rien n'est marqué.
    #[test]
    fn valeur_qui_ne_finit_pas_par_le_texte_rien_n_est_efface() {
        for auto in [false, true] {
            let (mut k, mut b) = monter(" il viens");
            k.suggestion = Some("t-on");
            let d = Demande { relecture_exigee: auto, ..demande(" il viens", 0, " il vient") };
            assert_eq!(reecrire(&mut k, &mut b, &d), Resultat::Refuse(Refus::PositionIncertaine));
            assert!(k.appels.is_empty(), "{:?}", k.appels);
            assert_eq!(k.champ, "Avant. il viens");
            assert_eq!(b.a_corriger(&ctx(0)), Some((0, " il viens")));
        }
    }

    #[test]
    fn resume_court() {
        assert_eq!(resume(" Je suis aller au cloud code.", " Je suis allé au Claude Code.", 40), "« aller au cloud code. » → « allé au Claude Code. »");
        assert_eq!(resume("euh je viens", "je viens", 40), "« euh » retiré");
        assert_eq!(resume("je viens", "je viens.", 40), "« viens » → « viens. »");
        assert_eq!(resume("a  b", "a b", 40), "espaces");
        assert_eq!(resume("un deux trois", "un deux trois quatre", 40), "« quatre » ajouté");
        let long = "mot ".repeat(30);
        assert!(resume(&long, "autre", 10).starts_with("« mot mot m… »"));
    }
}

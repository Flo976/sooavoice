//! Le gardien du sens (contrat §2).
//!
//! Le modèle propose, le gardien décide : il aligne mot à mot la phrase d'origine et la
//! proposition, range chaque écart dans un type de la liste blanche, puis vérifie des invariants
//! indépendants (nombres, négations, noms propres, dates, pronoms, « ? », plafonds). Le moindre
//! écart hors liste fait refuser la phrase entière.

use std::collections::HashSet;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use serde::Serialize;

use crate::jetons::{self, cle, joindre, Genre, Jeton};
use crate::lexique::*;

/// Type d'une édition permise (liste blanche du contrat).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum TypeEdition {
    Casse,
    Ponctuation,
    Accent,
    Finale,
    Elision,
    TraitUnion,
    Hesitation,
    Doublon,
    Vocabulaire,
    Negation,
    /// Espace insérée dans un nombre ou une heure (« 1000 » → « 1 000 », « 10h30 » → « 10 h 30 »).
    Espace,
}

/// Un écart accepté entre l'origine et la proposition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Edition {
    pub genre: TypeEdition,
    /// Jetons d'origine recomposés (vide pour un ajout).
    pub source: String,
    /// Jetons proposés recomposés (vide pour un retrait).
    pub cible: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Verdict {
    Accepte { texte: String, editions: Vec<Edition> },
    Refuse { raison: String },
}

impl Verdict {
    pub fn est_accepte(&self) -> bool {
        matches!(self, Verdict::Accepte { .. })
    }

    /// Le texte accepté, s'il l'est.
    pub fn texte(&self) -> Option<&str> {
        match self {
            Verdict::Accepte { texte, .. } => Some(texte),
            Verdict::Refuse { .. } => None,
        }
    }
}

/// D'où vient une forme du vocabulaire : listes livrées (base) ou entrées de l'utilisateur
/// (vocabulaire.txt, remplacements.tsv ajoutés par lui). Les règles de chacune sont dans
/// [`vers_forme_permis`] : aucun à-peu-près ni collage vers une forme de base, collage aux mêmes
/// lettres seulement vers une forme de l'utilisateur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origine {
    Base,
    Utilisateur,
}

/// Dictionnaire du français, fourni par l'appli (vérificateur d'orthographe de Windows) : dit si un
/// mot, tel qu'écrit, est un mot français connu. `None` : on ne sait pas (le mot compte alors comme
/// français : dans le doute, on ne corrige rien).
pub trait Dictionnaire: Send + Sync {
    fn est_francais(&self, mot: &str) -> Option<bool>;

    /// Le dictionnaire répond-il à temps ? Faux (vérificateur lent ou bloqué) : le correcteur
    /// travaille comme sans dictionnaire, en mode coupé.
    fn disponible(&self) -> bool {
        true
    }
}

/// Dictionnaire fait d'une liste de mots (banc, tests) : un mot est français s'il y figure tel quel
/// ou en minuscules ; tout autre mot ne l'est pas.
#[derive(Debug, Clone, Default)]
pub struct DictionnaireListe {
    mots: HashSet<String>,
}

impl DictionnaireListe {
    pub fn new<E, S>(mots: E) -> Self
    where
        E: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self { mots: mots.into_iter().map(|m| m.as_ref().trim().to_string()).filter(|m| !m.is_empty()).collect() }
    }
}

impl Dictionnaire for DictionnaireListe {
    fn est_francais(&self, mot: &str) -> Option<bool> {
        Some(self.mots.contains(mot) || self.mots.contains(&mot.to_lowercase()))
    }
}

/// Le dictionnaire branché dans un [`Vocab`] (aucun par défaut).
#[derive(Clone, Default)]
struct DicoPartage(Option<Arc<dyn Dictionnaire>>);

impl fmt::Debug for DicoPartage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() { "Some(Dictionnaire)" } else { "None" })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Forme {
    /// L'expression telle qu'écrite par l'utilisateur.
    pub texte: String,
    /// Jetons recomposés (casse gardée).
    pub affichage: String,
    /// Jetons recomposés en minuscules.
    pub cle: String,
    /// Lettres et chiffres seuls, sans accents.
    pub norme: String,
    pub origine: Origine,
}

#[derive(Debug, Clone)]
pub(crate) struct Paire {
    pub mal: String,
    pub mal_cle: String,
    pub bon: String,
    pub bon_cle: String,
    pub origine: Origine,
}

/// Le vocabulaire : mots et expressions (vocabulaire.txt et listes de base) et paires
/// « mal transcrit → bonne forme » (remplacements.tsv). Les bonnes formes des paires comptent
/// aussi comme mots du vocabulaire. Chaque forme garde son [`Origine`] ; un [`Dictionnaire`]
/// peut être branché (voir [`Vocab::avec_dictionnaire`]).
#[derive(Debug, Clone, Default)]
pub struct Vocab {
    formes: Vec<Forme>,
    paires: Vec<Paire>,
    mots: HashSet<String>,
    /// Les mots des expressions, avec leur casse (« GitHub », « NVIDIA »).
    mots_affiches: HashSet<String>,
    dico: DicoPartage,
}

impl Vocab {
    /// Vocabulaire de l'utilisateur (toutes les formes sont à lui).
    pub fn new<E, S, P, A, B>(expressions: E, paires: P) -> Self
    where
        E: IntoIterator<Item = S>,
        S: AsRef<str>,
        P: IntoIterator<Item = (A, B)>,
        A: AsRef<str>,
        B: AsRef<str>,
    {
        let mut v = Vocab::default();
        v.ajouter(expressions, paires, Origine::Utilisateur);
        v
    }

    /// Vocabulaire de base livré (toutes les formes sont de base).
    pub fn de_base<E, S, P, A, B>(expressions: E, paires: P) -> Self
    where
        E: IntoIterator<Item = S>,
        S: AsRef<str>,
        P: IntoIterator<Item = (A, B)>,
        A: AsRef<str>,
        B: AsRef<str>,
    {
        let mut v = Vocab::default();
        v.ajouter(expressions, paires, Origine::Base);
        v
    }

    /// Ajoute des expressions et des paires d'une origine donnée. Une forme déjà là garde son
    /// origine, sauf une forme de base que l'utilisateur ajoute aussi : elle devient la sienne.
    pub fn ajouter<E, S, P, A, B>(&mut self, expressions: E, paires: P, origine: Origine)
    where
        E: IntoIterator<Item = S>,
        S: AsRef<str>,
        P: IntoIterator<Item = (A, B)>,
        A: AsRef<str>,
        B: AsRef<str>,
    {
        for e in expressions {
            self.ajouter_forme(e.as_ref(), origine);
        }
        for (a, b) in paires {
            let (a, b) = (a.as_ref().trim(), b.as_ref().trim());
            if a.is_empty() || b.is_empty() {
                continue;
            }
            let mal_cle = cle(&jetons::decouper(a));
            if let Some(p) = self.paires.iter_mut().find(|p| p.mal_cle == mal_cle && p.bon == b) {
                if origine == Origine::Utilisateur {
                    p.origine = origine;
                }
            } else {
                self.paires.push(Paire { mal: a.to_string(), mal_cle, bon: b.to_string(), bon_cle: cle(&jetons::decouper(b)), origine });
            }
            self.ajouter_forme(b, origine);
        }
    }

    /// Vocabulaire de l'utilisateur sans paires.
    pub fn mots<E, S>(expressions: E) -> Self
    where
        E: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::new(expressions, Vec::<(String, String)>::new())
    }

    pub fn vide() -> Self {
        Self::default()
    }

    /// Branche un dictionnaire du français (voir [`vers_forme_permis`] et [`paire_permise`]).
    pub fn avec_dictionnaire(mut self, d: Arc<dyn Dictionnaire>) -> Self {
        self.dico = DicoPartage(Some(d));
        self
    }

    /// Un dictionnaire est-il branché ?
    pub fn a_un_dictionnaire(&self) -> bool {
        self.dico.0.is_some()
    }

    /// Les paires de base que la passe et le gardien n'appliquent pas parce que leur côté gauche
    /// n'est fait que de vrais mots français selon le dictionnaire branché (voir [`paire_permise`]).
    pub fn paires_de_vrais_mots(&self) -> Vec<(String, String)> {
        self.paires
            .iter()
            .filter(|p| p.origine == Origine::Base && paire_de_vrais_mots(self, p))
            .map(|p| (p.mal.clone(), p.bon.clone()))
            .collect()
    }

    /// Le dictionnaire branché, s'il répond : un dictionnaire en panne (voir
    /// [`Dictionnaire::disponible`]) compte comme absent (mode coupé, le côté sûr).
    pub(crate) fn dictionnaire(&self) -> Option<&dyn Dictionnaire> {
        self.dico.0.as_deref().filter(|d| d.disponible())
    }

    fn ajouter_forme(&mut self, t: &str, origine: Origine) {
        let t = t.trim();
        let js = jetons::decouper(t);
        if js.is_empty() {
            return;
        }
        if let Some(f) = self.formes.iter_mut().find(|f| f.texte == t) {
            if origine == Origine::Utilisateur {
                f.origine = origine;
            }
            return;
        }
        for j in js.iter().filter(|j| j.est_mot()) {
            self.mots.insert(j.bas());
            self.mots_affiches.insert(j.texte.clone());
        }
        self.formes.push(Forme { texte: t.to_string(), affichage: joindre(&js), cle: cle(&js), norme: norme(t), origine });
    }

    /// L'expression est-elle dans le vocabulaire (casse ignorée) ?
    pub fn contient(&self, texte: &str) -> bool {
        self.contient_cle(&cle(&jetons::decouper(texte)))
    }

    /// Le mot fait-il partie d'une expression du vocabulaire (casse ignorée) ?
    pub fn est_mot(&self, mot: &str) -> bool {
        self.mots.contains(&mot.to_lowercase())
    }

    pub fn est_vide(&self) -> bool {
        self.formes.is_empty()
    }

    /// Les expressions du vocabulaire, telles qu'écrites (pour le prompt du modèle).
    pub fn expressions(&self) -> impl Iterator<Item = &str> {
        self.formes.iter().map(|f| f.texte.as_str())
    }

    /// Le mot figure-t-il dans le vocabulaire avec exactement cette casse ?
    pub(crate) fn est_mot_affiche(&self, mot: &str) -> bool {
        self.mots_affiches.contains(mot)
    }

    pub(crate) fn contient_cle(&self, c: &str) -> bool {
        self.formes.iter().any(|f| f.cle == c)
    }

    pub(crate) fn formes(&self) -> &[Forme] {
        &self.formes
    }

    pub(crate) fn paires(&self) -> &[Paire] {
        &self.paires
    }
}

/// Vérifie qu'une proposition ne change pas le sens de la phrase d'origine.
/// Les accents en deux caractères (forme NFD) sont d'abord recomposés : le texte accepté est
/// rendu sous sa forme recomposée, la même à l'écran.
pub fn verifier(source: &str, candidat: &str, vocab: &Vocab) -> Verdict {
    let (source, candidat) = (composer(source), composer(candidat));
    let candidat = harmoniser_typo(&source, &candidat);
    let candidat = point_final_retire(&source, &candidat);
    // Une phrase juste n'est jamais touchée pour la seule typographie ou les blancs.
    if memes_jetons(&source, &candidat) && bords(&source) == bords(&candidat) && sauts_et_commandes(&source) == sauts_et_commandes(&candidat) {
        return Verdict::Accepte { texte: source, editions: Vec::new() };
    }
    match verifier_interne(&source, &candidat, vocab) {
        Ok(editions) => Verdict::Accepte { texte: candidat, editions },
        Err(raison) => Verdict::Refuse { raison },
    }
}

/// Les seuls invariants de sens (§2.3), sans la liste blanche ni les plafonds : mêmes « ? »,
/// nombres, négations, dates, unités, pronoms, connecteurs et noms propres hors vocabulaire.
/// Sert à la mesure (« la sortie brute du modèle a-t-elle changé le sens ? »). Une proposition
/// acceptée par [`verifier`] les respecte (avec les éditions de vocabulaire exclues) ; sinon ils
/// sont vérifiés sans exclusion, ce qui peut compter à tort un nom corrigé vers le vocabulaire.
pub fn invariants_de_sens(source: &str, candidat: &str, vocab: &Vocab) -> Result<(), String> {
    let (source, candidat) = (&composer(source), &composer(candidat));
    let candidat = &harmoniser_typo(source, candidat);
    if verifier_interne(source, candidat, vocab).is_ok() {
        return Ok(());
    }
    if compte(source, '?') != compte(candidat, '?') {
        return Err("« ? » ajouté ou retiré".into());
    }
    let (js, jc) = (jetons::decouper(source), jetons::decouper(candidat));
    verifier_invariants(&js, &jc, vocab, &HashSet::new(), &HashSet::new())
}

/// Mêmes jetons, au caractère près (seuls les blancs diffèrent).
fn memes_jetons(source: &str, candidat: &str) -> bool {
    let (a, b) = (jetons::decouper(source), jetons::decouper(candidat));
    a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| x.texte == y.texte)
}

/// Ramène la typographie du candidat au style de la source, avant tout contrôle : apostrophes
/// (droites ou typographiques), guillemets (« », “ ”, " ") et leurs blancs intérieurs, espaces
/// insécables. Le modèle ne change jamais une phrase pour la seule typographie.
pub(crate) fn harmoniser_typo(source: &str, candidat: &str) -> String {
    let est_apos = |c: char| matches!(c, '\'' | '’' | 'ʼ');
    let blanc = |c: char| c.is_whitespace() && c != '\n' && c != '\r';
    let src: Vec<char> = source.chars().collect();
    let mut cs: Vec<char> = candidat.chars().collect();

    // Guillemets : le k-ième du candidat prend le signe et le blanc intérieur du k-ième de la
    // source (les comptes différents sont refusés plus loin).
    let mut droits = 0;
    let gs: Vec<(char, bool, Option<char>)> = src
        .iter()
        .enumerate()
        .filter(|(_, c)| est_guillemet(**c))
        .map(|(i, &c)| {
            let ouvrant = match c {
                '«' | '“' | '„' => true,
                '»' | '”' => false,
                _ => {
                    droits += 1;
                    droits % 2 == 1
                }
            };
            let interieur = if ouvrant { src.get(i + 1) } else { i.checked_sub(1).and_then(|p| src.get(p)) };
            (c, ouvrant, interieur.copied().filter(|&c| blanc(c)))
        })
        .collect();
    let pos_g: Vec<usize> = (0..cs.len()).filter(|&i| est_guillemet(cs[i])).collect();
    if pos_g.len() == gs.len() {
        for (&i, &(g, ouvrant, interieur)) in pos_g.iter().zip(&gs).rev() {
            cs[i] = g;
            let voisin = if ouvrant { Some(i + 1) } else { i.checked_sub(1) };
            let present = voisin.filter(|&v| cs.get(v).is_some_and(|&c| blanc(c)));
            match (present, interieur) {
                (Some(v), Some(w)) => cs[v] = w,
                (Some(v), None) => {
                    cs.remove(v);
                }
                (None, Some(w)) => cs.insert(if ouvrant { i + 1 } else { i }, w),
                (None, None) => {}
            }
        }
    }

    // Apostrophes : à la même place que dans la source quand le compte est le même, sinon celle
    // que la source emploie le plus (droite par défaut).
    let sa: Vec<char> = src.iter().copied().filter(|&c| est_apos(c)).collect();
    let pos_a: Vec<usize> = (0..cs.len()).filter(|&i| est_apos(cs[i])).collect();
    let droite = sa.iter().filter(|&&c| c == '\'').count();
    let defaut = if sa.is_empty() || droite * 2 >= sa.len() { '\'' } else { '’' };
    for (k, &i) in pos_a.iter().enumerate() {
        cs[i] = if pos_a.len() == sa.len() { sa[k] } else { defaut };
    }

    // Espaces insécables : une sorte absente de la source devient celle de la source, ou une
    // espace simple ; devant ; : ! ? » et après «, les blancs prennent le style de la source.
    let insecable = |c: char| matches!(c, '\u{a0}' | '\u{202f}');
    let signe_apres = |c: char| matches!(c, ';' | ':' | '!' | '?' | '»');
    let blancs_signes = |t: &[char]| -> Vec<(usize, char)> {
        (0..t.len())
            .filter(|&i| blanc(t[i]) && (t.get(i + 1).is_some_and(|&c| signe_apres(c)) || (i > 0 && t[i - 1] == '«')))
            .map(|i| (i, t[i]))
            .collect()
    };
    let style: Vec<char> = blancs_signes(&src).into_iter().map(|(_, c)| c).collect();
    let style_signe = style.first().copied().filter(|&w| style.iter().all(|&c| c == w));
    let autre = src.iter().copied().find(|&c| insecable(c));
    for c in cs.iter_mut() {
        if insecable(*c) && !src.contains(c) {
            *c = autre.unwrap_or(' ');
        }
    }
    if let Some(w) = style_signe {
        for (i, _) in blancs_signes(&cs) {
            cs[i] = w;
        }
    }
    cs.into_iter().collect()
}

/// Un point ajouté tout à la fin d'un texte qui n'avait aucune ponctuation de fin est enlevé de la
/// proposition avant tout contrôle : le gardien n'ajoute jamais ce point (une question dite à
/// l'intonation, une phrase que l'utilisateur va continuer), mais les autres corrections de la
/// proposition restent jugées. Seul un « . » simple, collé au dernier mot ou au dernier signe
/// fermant ; « … », « ! », « ? » ne sont pas touchés (refusés plus loin).
pub(crate) fn point_final_retire(source: &str, candidat: &str) -> String {
    if fin_de_phrase(source).is_some() {
        return candidat.to_string();
    }
    let corps = candidat.trim_end();
    let Some(sans) = corps.strip_suffix('.') else { return candidat.to_string() };
    if sans.ends_with('.') || sans.ends_with(char::is_whitespace) || sans.trim().is_empty() || fin_de_phrase(sans).is_some() {
        return candidat.to_string();
    }
    format!("{sans}{}", &candidat[corps.len()..])
}

struct Segment {
    genre: TypeEdition,
    s: Range<usize>,
    c: Range<usize>,
    lettres: usize,
}

struct Ctx<'a> {
    js: &'a [Jeton],
    jc: &'a [Jeton],
    vocab: &'a Vocab,
}

fn verifier_interne(source: &str, candidat: &str, vocab: &Vocab) -> Result<Vec<Edition>, String> {
    if source == candidat {
        return Ok(Vec::new());
    }
    if candidat.trim().is_empty() {
        return Err("proposition vide".into());
    }
    controler_forme(source, candidat)?;
    let js = jetons::decouper(source);
    let jc = jetons::decouper(candidat);
    let ctx = Ctx { js: &js, jc: &jc, vocab };
    let pas = aligner(&js, &jc);
    let mut segments = Vec::new();
    let mut k = 0;
    let mut fin_prec = 0;
    while k < pas.len() {
        if pas[k].op == Op::Egal {
            k += 1;
            continue;
        }
        let mut f = k;
        while f < pas.len() && pas[f].op != Op::Egal {
            f += 1;
        }
        match typer_bloc(&ctx, &pas[k..f]) {
            Ok(v) => segments.extend(v),
            Err(e) => {
                let (seg, fin) = etendre_vers_vocab(&ctx, &pas, k, f, fin_prec).ok_or(e)?;
                segments.push(seg);
                f = fin;
            }
        }
        k = f;
        fin_prec = f;
    }
    let mut exclus_s = HashSet::new();
    let mut exclus_c = HashSet::new();
    // Les nombres d'une édition de vocabulaire restent comparés (« windows 10 » → « Windows 11 »).
    let nombre = |j: &Jeton| j.texte.chars().any(|c| c.is_ascii_digit()) || valeur_nombre(&j.bas()).is_some();
    for g in segments.iter().filter(|g| g.genre == TypeEdition::Vocabulaire) {
        exclus_s.extend(g.s.clone().filter(|&k| !nombre(&js[k])));
        exclus_c.extend(g.c.clone().filter(|&k| !nombre(&jc[k])));
    }
    // « ils l'on vu » → « ils l'ont vu » : « on » n'y était pas un pronom (accord contrôlé par
    // [`typer_paire`]).
    for g in segments.iter().filter(|g| g.genre == TypeEdition::Finale && g.s.len() == 1 && js[g.s.start].bas() == "on") {
        exclus_s.extend(g.s.clone());
        exclus_c.extend(g.c.clone());
    }
    virgules_hesitation_ok(&js, &jc, &pas)?;
    verifier_invariants(&js, &jc, vocab, &exclus_s, &exclus_c)?;
    verifier_plafonds(&js, &jc, &segments)?;
    Ok(segments
        .iter()
        .map(|g| Edition { genre: g.genre, source: joindre(&js[g.s.clone()]), cible: joindre(&jc[g.c.clone()]) })
        .collect())
}

// ---------------------------------------------------------------------------------------------
// Contrôles de forme : lignes, guillemets, markdown, préambule, « ? ».

fn compte(s: &str, c: char) -> usize {
    s.chars().filter(|&x| x == c).count()
}

/// Blancs en tête et en fin de texte.
fn bords(t: &str) -> (&str, &str) {
    let debut = &t[..t.len() - t.trim_start().len()];
    let fin = &t[t.trim_end().len()..];
    (debut, fin)
}

/// Sauts de ligne et caractères de commande (\n, \r, \t, U+2028, U+2029…) : ils seraient tapés.
fn sauts_et_commandes(t: &str) -> String {
    t.chars().filter(|&c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')).collect()
}

/// Mots de tête, en minuscules et sans accents, hésitations écartées (pour le préambule).
fn mots_de_tete(t: &str) -> Vec<String> {
    jetons::decouper(t)
        .iter()
        .filter(|j| j.est_mot())
        .map(|j| sans_accents(&j.bas()))
        .filter(|m| !dans(HESITATIONS, m))
        .take(4)
        .collect()
}

/// Nombre de signes de ponctuation collés à un autre (« !! », « .! », « ,; ») et de suites de
/// points qui ne sont ni « . » ni « ... ».
fn ponctuation_empilee(t: &str) -> usize {
    let js = jetons::decouper(t);
    let simple = |j: &Jeton| j.genre == Genre::Ponct && ponct_permise(&j.texte);
    let paires = js.windows(2).filter(|w| simple(&w[0]) && simple(&w[1])).count();
    let points = js.iter().filter(|j| j.genre == Genre::Ponct && j.texte.starts_with('.') && !matches!(j.texte.len(), 1 | 3)).count();
    paires + points
}

/// Blancs entre les mots : une espace simple, ou une espace insécable contre un signe
/// (« oui ! », « « oui » »). Toute autre suite de blancs (double espace, insécable entre deux
/// mots) doit déjà être dans l'origine : elle serait tapée telle quelle.
fn blancs_ok(source: &str, candidat: &str) -> Result<(), String> {
    fn suites(t: &str) -> Vec<(String, Option<char>, Option<char>)> {
        let t = t.trim();
        let cs: Vec<char> = t.chars().collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < cs.len() {
            if !cs[i].is_whitespace() {
                i += 1;
                continue;
            }
            let d = i;
            while i < cs.len() && cs[i].is_whitespace() {
                i += 1;
            }
            out.push((cs[d..i].iter().collect(), d.checked_sub(1).map(|k| cs[k]), cs.get(i).copied()));
        }
        out
    }
    let mut dispo: Vec<String> = suites(source).into_iter().map(|s| s.0).collect();
    for (suite, avant, apres) in suites(candidat) {
        if suite == " " || suite.chars().any(|c| c.is_control()) {
            continue;
        }
        let signe = |c: Option<char>| c.is_some_and(|c| !c.is_alphanumeric());
        if matches!(suite.as_str(), "\u{a0}" | "\u{202f}") && (signe(avant) || signe(apres)) {
            continue;
        }
        match dispo.iter().position(|s| *s == suite) {
            Some(k) => {
                dispo.swap_remove(k);
            }
            None => return Err("blancs mal formés entre les mots (double espace ou insécable)".into()),
        }
    }
    Ok(())
}

/// Ponctuation qui termine le texte (guillemets et parenthèses fermants sautés) : point,
/// points de suspension (« ... » vaut « … »), « ! » ou « ? » ; None sinon.
fn fin_de_phrase(t: &str) -> Option<&'static str> {
    let js = jetons::decouper(t);
    let j = js.iter().rev().find(|j| !(j.genre == Genre::Ponct && (j.texte.chars().all(est_guillemet) || j.texte == ")")))?;
    match j.texte.as_str() {
        "." => Some("."),
        "…" => Some("…"),
        "!" => Some("!"),
        "?" => Some("?"),
        x if x.len() >= 2 && x.chars().all(|c| c == '.') => Some("…"),
        _ => None,
    }
}

fn controler_forme(source: &str, candidat: &str) -> Result<(), String> {
    if sauts_et_commandes(source) != sauts_et_commandes(candidat) {
        return Err("saut de ligne ou caractère de commande ajouté ou retiré".into());
    }
    if bords(source) != bords(candidat) {
        return Err("blancs ajoutés ou retirés en tête ou en fin".into());
    }
    if compte(source, '?') != compte(candidat, '?') {
        return Err("« ? » ajouté ou retiré".into());
    }
    // « ! » ajouté, retiré, ou échangé avec « . » : le ton change.
    if compte(source, '!') != compte(candidat, '!') {
        return Err("« ! » ajouté, retiré ou changé : ton changé".into());
    }
    // Ponctuation de fin ajoutée, retirée ou changée : « Tu viens demain » peut être une question
    // dite à l'intonation, « Tu viens demain. » n'en est plus une.
    if fin_de_phrase(source) != fin_de_phrase(candidat) {
        return Err("ponctuation de fin ajoutée, retirée ou changée".into());
    }
    blancs_ok(source, candidat)?;
    // Une virgule, un « ; » ou un « : » mis en fin de texte annonce une suite qui n'existe pas
    // (sortie coupée).
    let dernier = |t: &str| jetons::decouper(t).last().map(|j| j.texte.clone());
    if let Some(d) = dernier(candidat).filter(|d| matches!(d.as_str(), "," | ";" | ":")) {
        if dernier(source).as_deref() != Some(d.as_str()) {
            return Err(format!("« {d} » ajouté en fin de texte"));
        }
    }
    // Les guillemets se comptent ensemble : passer de “oui” à « oui » n'en ajoute pas. Leur place
    // est contrôlée par l'alignement (un guillemet ne peut que remplacer un guillemet).
    let guillemets = |t: &str| t.chars().filter(|&c| est_guillemet(c)).count();
    if guillemets(source) != guillemets(candidat) {
        return Err("guillemets ajoutés ou retirés".into());
    }
    for c in ['*', '#', '`', '_', '~', '|', '[', ']', '<', '>', '(', ')'] {
        if compte(source, c) != compte(candidat, c) {
            return Err(format!("« {c} » ajouté ou retiré (mise en forme)"));
        }
    }
    // Ponctuation répétée ou empilée (« !!! », « .! », « .... ») : sortie mal formée, ou ton changé.
    let (ps, pc) = (ponctuation_empilee(source), ponctuation_empilee(candidat));
    if pc > ps {
        return Err("ponctuation répétée ou empilée".into());
    }
    // Comparé mot à mot, sans accents ni hésitations : « bien sur » vaut « bien sûr »,
    // « d’accord » vaut « d'accord », « euh voici » vaut « voici ».
    let (ms, mc) = (mots_de_tete(source), mots_de_tete(candidat));
    for p in ["voici", "texte corrigé", "correction", "phrase corrigée", "version corrigée", "bien sûr", "d'accord"] {
        let mp = mots_de_tete(p);
        if mc.starts_with(&mp) && !ms.starts_with(&mp) {
            return Err("préambule ajouté".into());
        }
    }
    if candidat.chars().count() > 2 * source.chars().count() + 20 {
        return Err("proposition bien plus longue que l'origine".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Alignement des jetons (Levenshtein avec retour arrière).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Egal,
    Sub,
    Sup,
    Ajout,
}

/// Un pas de l'alignement ; i et j sont les positions avant le pas.
#[derive(Debug, Clone, Copy)]
struct Pas {
    op: Op,
    i: usize,
    j: usize,
}

const COUT_TROU: u32 = 2;

fn cout_sub(a: &Jeton, b: &Jeton) -> u32 {
    if a.cle() == b.cle() {
        0
    } else if a.est_mot() && b.est_mot() && dans(HESITATIONS, &a.bas()) != dans(HESITATIONS, &b.bas()) {
        // Une hésitation ne se change pas en mot : elle est retirée (« euh c'est » → « Ce n'est »).
        5
    } else if a.est_mot() && b.est_mot() {
        if sans_accents(&a.bas()) == sans_accents(&b.bas()) {
            1
        } else {
            3
        }
    } else if !a.est_mot() && !b.est_mot() {
        // Un guillemet ne s'aligne que sur un guillemet (« “oui” » → « « oui ». » : le point est
        // ajouté, le guillemet fermant remplacé).
        let (ga, gb) = (a.texte.chars().all(est_guillemet), b.texte.chars().all(est_guillemet));
        if ga && gb && signe_equivalent(&a.texte, &b.texte) {
            1
        } else if ga != gb {
            5
        } else {
            2
        }
    } else {
        5
    }
}

fn aligner(a: &[Jeton], b: &[Jeton]) -> Vec<Pas> {
    let (n, m) = (a.len(), b.len());
    let mut d = vec![vec![0u32; m + 1]; n + 1];
    for (i, ligne) in d.iter_mut().enumerate() {
        ligne[0] = i as u32 * COUT_TROU;
    }
    for j in 0..=m {
        d[0][j] = j as u32 * COUT_TROU;
    }
    for i in 1..=n {
        for j in 1..=m {
            let sub = d[i - 1][j - 1] + cout_sub(&a[i - 1], &b[j - 1]);
            d[i][j] = sub.min(d[i - 1][j] + COUT_TROU).min(d[i][j - 1] + COUT_TROU);
        }
    }
    let (mut i, mut j) = (n, m);
    let mut pas = Vec::new();
    while i > 0 || j > 0 {
        if i > 0 && j > 0 {
            let c = cout_sub(&a[i - 1], &b[j - 1]);
            if d[i][j] == d[i - 1][j - 1] + c {
                pas.push(Pas { op: if c == 0 { Op::Egal } else { Op::Sub }, i: i - 1, j: j - 1 });
                i -= 1;
                j -= 1;
                continue;
            }
        }
        // À égalité, l'ajout est pris d'abord en remontant : dans l'ordre du texte, les retraits
        // viennent avant les ajouts (« euh c'est » → « Ce n'est » : « euh » retiré, puis « c' »
        // → « Ce n' »).
        if j > 0 && d[i][j] == d[i][j - 1] + COUT_TROU {
            pas.push(Pas { op: Op::Ajout, i, j: j - 1 });
            j -= 1;
        } else {
            pas.push(Pas { op: Op::Sup, i: i - 1, j });
            i -= 1;
        }
    }
    pas.reverse();
    pas
}

fn plages(pas: &[Pas]) -> (Range<usize>, Range<usize>) {
    let (p, d) = (pas[0], pas[pas.len() - 1]);
    let fin_s = d.i + usize::from(matches!(d.op, Op::Sub | Op::Sup));
    let fin_c = d.j + usize::from(matches!(d.op, Op::Sub | Op::Ajout));
    (p.i..fin_s, p.j..fin_c)
}

// ---------------------------------------------------------------------------------------------
// Typage des écarts.

/// Découpe un bloc d'écarts contigus en éditions typées, avec le moins d'éditions possible.
fn typer_bloc(ctx: &Ctx, pas: &[Pas]) -> Result<Vec<Segment>, String> {
    const MAX_SEG: usize = 8;
    let l = pas.len();
    let mut nb = vec![usize::MAX; l + 1];
    let mut choix: Vec<Option<(usize, Segment)>> = (0..=l).map(|_| None).collect();
    nb[0] = 0;
    let mut raison: Option<String> = None;
    for fin in 1..=l {
        for deb in fin.saturating_sub(MAX_SEG)..fin {
            if nb[deb] == usize::MAX || nb[deb] + 1 >= nb[fin] {
                continue;
            }
            let (s, c) = plages(&pas[deb..fin]);
            match typer_segment(ctx, s.clone(), c.clone()) {
                Ok((genre, lettres)) => {
                    nb[fin] = nb[deb] + 1;
                    choix[fin] = Some((deb, Segment { genre, s, c, lettres }));
                }
                Err(e) => {
                    if fin - deb == 1 && raison.is_none() {
                        raison = Some(e);
                    }
                }
            }
        }
    }
    if nb[l] == usize::MAX {
        let (s, c) = plages(pas);
        return Err(raison.unwrap_or_else(|| {
            format!("« {} » → « {} » : écart hors liste blanche", joindre(&ctx.js[s]), joindre(&ctx.jc[c]))
        }));
    }
    let mut out = Vec::new();
    let mut fin = l;
    while fin > 0 {
        let (deb, seg) = choix[fin].take().expect("chemin reconstruit");
        out.push(seg);
        fin = deb;
    }
    out.reverse();
    Ok(out)
}

/// Un bloc refusé peut être un terme du vocabulaire écrit en plusieurs jetons dont certains n'ont
/// pas changé (« lama cpp » → « llama.cpp », « lama server » → « llama-server ») : le bloc est
/// élargi d'au plus deux pas à gauche (sans empiéter sur le bloc précédent) et trois à droite,
/// et accepté seulement s'il devient en entier une édition de vocabulaire (mêmes contrôles).
fn etendre_vers_vocab(ctx: &Ctx, pas: &[Pas], k: usize, f: usize, fin_prec: usize) -> Option<(Segment, usize)> {
    let mut essais: Vec<(usize, usize)> = (0..=2).flat_map(|g| (0..=3).map(move |d| (g, d))).filter(|&(g, d)| g + d > 0).collect();
    essais.sort_by_key(|&(g, d)| g + d);
    for (g, d) in essais {
        if k < fin_prec + g || f + d > pas.len() {
            continue;
        }
        let bloc = &pas[k - g..f + d];
        let (p, z) = (bloc[0], bloc[bloc.len() - 1]);
        let s = p.i..z.i + usize::from(matches!(z.op, Op::Sub | Op::Sup | Op::Egal));
        let c = p.j..z.j + usize::from(matches!(z.op, Op::Sub | Op::Ajout | Op::Egal));
        if let Ok((TypeEdition::Vocabulaire, lettres)) = typer_segment(ctx, s.clone(), c.clone()) {
            return Some((Segment { genre: TypeEdition::Vocabulaire, s, c, lettres }, f + d));
        }
    }
    None
}

fn hors_liste(s: &[Jeton], c: &[Jeton]) -> String {
    format!("« {} » → « {} » : écart hors liste blanche", joindre(s), joindre(c))
}

/// Type d'un segment d'écart (jetons d'origine s, jetons proposés c) et lettres changées.
fn typer_segment(ctx: &Ctx, s: Range<usize>, c: Range<usize>) -> Result<(TypeEdition, usize), String> {
    let (sj, cj) = (&ctx.js[s.clone()], &ctx.jc[c.clone()]);
    let mot_s = sj.iter().any(Jeton::est_mot);
    let mot_c = cj.iter().any(Jeton::est_mot);

    // Vocabulaire (cible dans le vocabulaire, origine proche).
    if mot_s && type_vocab(ctx, &s, sj, cj).is_ok() {
        return Ok((TypeEdition::Vocabulaire, 0));
    }

    // Locution figée écrite d'un coup (« c'est a dire » → « c'est-à-dire ») : une seule édition,
    // seulement des traits ajoutés et l'accent de « à ».
    if mot_s && locution_figee(ctx.jc, c.start) {
        let sans_traits: Vec<&Jeton> = cj.iter().filter(|j| j.genre != Genre::Trait).collect();
        let pareil = sj.len() == sans_traits.len()
            && sj.iter().zip(&sans_traits).all(|(x, y)| {
                let (a, b) = (x.bas(), y.bas());
                x.genre == y.genre
                    && (x.texte == y.texte || (x.texte == a && y.texte == b && ACCENTS_PERMIS.iter().any(|(p, q)| *p == a && *q == b)))
            });
        if pareil {
            return Ok((TypeEdition::TraitUnion, 0));
        }
    }

    // Que de la ponctuation ou des traits d'union.
    if !mot_s && !mot_c {
        let tous = || sj.iter().chain(cj.iter());
        let gauche = s.start.checked_sub(1).and_then(|k| ctx.js.get(k)).map(Jeton::bas).unwrap_or_default();
        let droite = ctx.js.get(s.end).map(Jeton::bas).unwrap_or_default();
        if tous().any(|j| j.texte == "?") {
            return Err("« ? » ajouté ou retiré".into());
        }
        if tous().any(|j| j.genre == Genre::Apos) {
            // Seules exceptions : l'apostrophe ajoutée d'un mot composé (« aujourd hui ») ou d'une
            // élision tapée avec une espace (« c est », « j ai », « d accord »).
            let ajout_seul = sj.is_empty() && cj.len() == 1 && cj[0].genre == Genre::Apos;
            if ajout_seul && APOSTROPHES_COMPOSEES.iter().any(|(g, d)| *g == gauche && *d == droite) {
                return Ok((TypeEdition::Elision, 0));
            }
            if ajout_seul && elision_espacee(ctx.js, s.start) {
                return Ok((TypeEdition::Elision, 0));
            }
            return Err("apostrophe ajoutée ou retirée seule".into());
        }
        if tous().any(|j| j.genre == Genre::Trait) {
            if !tous().all(|j| j.genre == Genre::Trait) {
                return Err(hors_liste(sj, cj));
            }
            if TRAITS_INTERDITS.iter().any(|(g, d)| *g == gauche && *d == droite) {
                return Err(format!("trait d'union entre « {gauche} » et « {droite} » : sens changé"));
            }
            // Entre deux nombres, le trait est une plage (« 10-15 ») : jamais touché.
            if [&gauche, &droite].iter().any(|m| m.chars().any(|c| c.is_ascii_digit())) {
                return Err(format!("trait entre « {gauche} » et « {droite} » : plage de nombres"));
            }
            // Locution figée (« c'est-à-dire », « au-dessus ») : trait ajouté seulement.
            if sj.is_empty() && locution_figee(ctx.jc, c.start) {
                return Ok((TypeEdition::TraitUnion, 0));
            }
            if !trait_sans_risque(ctx.js, s.start.checked_sub(1), s.end, &gauche, &droite) {
                return Err(format!("trait d'union entre « {gauche} » et « {droite} » : mot composé possible"));
            }
            return Ok((TypeEdition::TraitUnion, 0));
        }
        // Un tiret contre un autre (« - » → « – ») ou un guillemet contre un autre de même rôle
        // (“ → «), à la même place.
        if !sj.is_empty() && sj.len() == cj.len() && sj.iter().zip(cj).all(|(x, y)| signe_equivalent(&x.texte, &y.texte)) {
            return Ok((TypeEdition::Ponctuation, 0));
        }
        if tous().all(|j| ponct_permise(&j.texte)) {
            retrait_fort_ok(ctx, &s, sj, cj)?;
            virgule_ok(ctx, &s, sj, cj)?;
            coupure_ok(ctx, &s, &c, sj, cj)?;
            return Ok((TypeEdition::Ponctuation, 0));
        }
        return Err(hors_liste(sj, cj));
    }

    // Retrait de mots : hésitation ou doublon.
    if cj.is_empty() {
        // Une apostrophe ne part qu'avec un doublon entier (« c'est c'est » → « c'est »).
        let apos = sj.iter().any(|j| j.genre == Genre::Apos);
        if !sj.iter().all(|j| j.est_mot() || j.genre == Genre::Apos || (j.genre == Genre::Ponct && ponct_permise(&j.texte))) {
            return Err(hors_liste(sj, cj));
        }
        // « ben » est aussi un prénom : voir [`hesitation_retirable`].
        if let Some(k) = s.clone().find(|&k| ctx.js[k].est_mot() && dans(HESITATIONS, &ctx.js[k].bas()) && !hesitation_retirable(ctx.js, k)) {
            return Err(format!("« {} » peut être un prénom", ctx.js[k].texte));
        }
        let mots: Vec<String> = sj.iter().filter(|j| j.est_mot()).map(Jeton::bas).collect();
        if !apos && mots.iter().all(|m| dans(HESITATIONS, m)) {
            return Ok((TypeEdition::Hesitation, 0));
        }
        if let Some(m) = mots.iter().find(|m| dans(DOUBLONS_PERMIS, m)) {
            return Err(format!("« {m} {m} » n'est pas un doublon"));
        }
        let unites: Vec<String> =
            sj.iter().filter(|j| j.est_mot() || j.genre == Genre::Apos).map(|j| if j.est_mot() { j.bas() } else { "'".into() }).collect();
        if est_doublon(ctx.js, &s, &unites) {
            if !begaiement_sur(ctx.js, &s, &unites) {
                return Err(format!("mot répété retiré : « {} » (pas un bégaiement sûr)", joindre(sj)));
            }
            return Ok((TypeEdition::Doublon, 0));
        }
        return Err(format!("mot retiré : « {} »", joindre(sj)));
    }

    // Ajout de mots : seulement « ne » ou « n' » devant une négation.
    if sj.is_empty() {
        return if ajout_negation_ok(ctx.js, s.start, cj) {
            Ok((TypeEdition::Negation, 0))
        } else {
            Err(format!("mot ajouté : « {} »", joindre(cj)))
        };
    }

    // « j'ai pas » → « je n'ai pas », « c'est pas » → « ce n'est pas ».
    if negation_sur_elision(ctx, &s, &c) {
        return Ok((TypeEdition::Negation, 0));
    }

    // Les accents ne comptent pas dans le plafond de lettres (ils sont contrôlés à part).
    let lettres_changees =
        distance_str(&sans_accents(&lettres(&joindre(sj))), &sans_accents(&lettres(&joindre(cj))));

    // « il ma vu » → « il m'a vu » : « ma » collé, entre un pronom sujet et un participe.
    if contraction_ok(ctx, &s, sj, cj) {
        return Ok((TypeEdition::Elision, lettres_changees));
    }

    // Élision.
    if sj.iter().chain(cj.iter()).any(|j| j.genre == Genre::Apos) {
        return if elision_ok(sj, cj) { Ok((TypeEdition::Elision, lettres_changees)) } else { Err(hors_liste(sj, cj)) };
    }

    // Espace dans un nombre ou une heure.
    if sj.len() == 1 && cj.len() >= 2 && sj[0].est_mot() && cj.iter().all(Jeton::est_mot) && espace_nombre_ok(&sj[0].texte, cj)
    {
        return Ok((TypeEdition::Espace, 0));
    }

    // Un mot remplacé par un autre.
    if sj.len() == 1 && cj.len() == 1 && sj[0].est_mot() && cj[0].est_mot() {
        let genre = typer_paire(ctx, s.start, c.start)?;
        return Ok((genre, if genre == TypeEdition::Casse { 0 } else { lettres_changees }));
    }
    Err(hors_liste(sj, cj))
}

/// « 1000 » → « 1 000 » (groupes de trois chiffres) ou « 10h30 » → « 10 h 30 » (coupe entre
/// chiffres et lettres) : mêmes caractères, seulement des espaces en plus.
fn espace_nombre_ok(source: &str, cj: &[Jeton]) -> bool {
    let concat: String = cj.iter().map(|j| j.texte.as_str()).collect();
    if concat != source || !source.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    let chiffres = |t: &str| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit());
    let milliers = source.chars().count() >= 4
        && chiffres(source)
        && (1..=3).contains(&cj[0].texte.len())
        && cj[1..].iter().all(|j| j.texte.len() == 3 && chiffres(&j.texte));
    let coupes = cj.windows(2).all(|w| {
        let (a, b) = (w[0].texte.chars().last(), w[1].texte.chars().next());
        match (a, b) {
            (Some(a), Some(b)) => a.is_ascii_digit() != b.is_ascii_digit() && (a.is_alphabetic() || b.is_alphabetic()),
            _ => false,
        }
    });
    milliers || coupes
}

/// La proposition remplace l'origine par une forme du vocabulaire. Hors paires exactes de
/// remplacements.tsv : seulement les mêmes lettres, dans les cas permis par [`vers_forme_permis`],
/// avec une casse sûre (voir [`recasse_sure`]). Aucun rapprochement approximatif : un mot inconnu
/// n'est pas une preuve de faute, c'est le plus souvent un nom (« Soa cette » n'est pas
/// « Sooacette », « claudia code » n'est pas « Claude Code »).
fn type_vocab(ctx: &Ctx, s: &Range<usize>, sj: &[Jeton], cj: &[Jeton]) -> Result<(), String> {
    let vocab = ctx.vocab;
    let s_cle = cle(sj);
    let c_aff = joindre(cj);
    let c_cle = c_aff.to_lowercase();
    if vocab.paires().iter().any(|p| p.mal_cle == s_cle && p.bon_cle == c_cle && paire_permise(vocab, p)) {
        return Ok(());
    }
    if sj.iter().any(|j| j.genre == Genre::Ponct) || !cj.iter().any(Jeton::est_mot) {
        return Err("pas du vocabulaire".into());
    }
    let forme = vocab
        .formes()
        .iter()
        .find(|f| f.cle == c_cle && (c_aff == f.affichage || c_aff == capitaliser(&f.affichage)))
        .ok_or("cible hors vocabulaire")?;
    if vocab.contient_cle(&s_cle) {
        return Err("depuis un mot déjà du vocabulaire".into());
    }
    // De vrais mots français ne deviennent jamais une forme de base (« mal caché » → « malgache »,
    // « son net » → « Sonnet », « Claude a codé » → « Claude Code ») : voir [`vers_forme_permis`].
    if !vers_forme_permis(vocab, sj, forme) {
        return Err("de vrais mots français vers le vocabulaire de base".into());
    }
    // Une négation, un pronom, un connecteur, une date ne disparaissent pas dans un nom
    // (« sans sonnet » → « Sansonnet », « Paul et tienne » → « Paul Etienne ») : les invariants
    // ne comparent plus les mots d'une édition de vocabulaire.
    let gardes = |js: &[Jeton]| -> Vec<String> {
        let mut v: Vec<String> = js
            .iter()
            .filter(|j| j.est_mot())
            .map(Jeton::bas)
            .filter(|m| dans(NEGATIONS, m) || dans(PRONOMS_CONNECTEURS, m) || dans(DATES_UNITES, m) || m == "ne" || m == "n")
            .collect();
        v.sort();
        v
    };
    if gardes(sj) != gardes(cj) {
        return Err("négation, pronom, connecteur ou date pris dans le vocabulaire".into());
    }
    if sj.iter().filter(|j| j.est_mot()).all(|j| dans(COMMUNS, &j.bas())) {
        return Err("depuis un mot courant".into());
    }
    // Depuis un nom propre, seulement les mêmes lettres aux accents près (« Radéon » → « Radeon ») :
    // jamais un autre nom (« Claudia » → « Claude »). En tête de phrase aussi quand le mot est
    // déjà un nom du vocabulaire (« Claude a codé » → « Claude Code »).
    let nom_propre = |j: &Jeton| j.est_mot() && majuscule_initiale(&j.texte) && (!j.debut_phrase || vocab.est_mot_affiche(&j.texte));
    if sj.iter().any(nom_propre) && norme(&joindre(sj)) != forme.norme {
        return Err("depuis un nom propre".into());
    }
    // Après un déterminant, le mot est un nom commun (« la justice », « la patrie »).
    if apres_determinant(ctx.js, s.start) {
        return Err("depuis un nom commun (après un déterminant)".into());
    }
    let ns = norme(&joindre(sj));
    let nf = &forme.norme;
    // Jamais un nombre ou une version changé (« windows 10 » → « Windows 11 »).
    let chiffres = |t: &str| -> String { t.chars().filter(char::is_ascii_digit).collect() };
    let en_lettres = |js: &[Jeton]| -> Vec<&'static str> { js.iter().filter_map(|j| valeur_nombre(&j.bas())).collect() };
    if chiffres(&ns) != chiffres(nf) || en_lettres(sj) != en_lettres(cj) {
        return Err("nombre changé".into());
    }
    // Mêmes lettres aux accents et à la casse près : rien d'autre ne change, mais une majuscule
    // gagnée doit être sûre (« vite » → « Vite », « Claude code » → « Claude Code » : non).
    if ns == *nf {
        return if recasse_sure(sj, &c_aff, forme, false) {
            Ok(())
        } else {
            Err("majuscule du vocabulaire sur un mot peut-être courant".into())
        };
    }
    // Aucun rapprochement approximatif, depuis un mot ou plusieurs, vers aucune forme : une
    // transcription ratée passe par une paire exacte de remplacements.tsv (voie prudente, troisième
    // relecture : « Soa cette » → « Sooacette », « malo gâche » → « malgache », « ma botte » →
    // « Mayotte »).
    Err("rapprochement approximatif hors paire".into())
}

/// Le mot proposé ci (même mot que si, casse à part) prend-il la casse d'une forme du vocabulaire
/// écrite là en entier, depuis les mêmes mots de l'origine, avec une casse sûre (voir
/// [`recasse_sure`]) ? « windows 11 » → « Windows 11 », « claude code » → « Claude Code » ; pas
/// « vite » → « Vite » ni « Claude code » → « Claude Code ».
fn casse_du_vocab(ctx: &Ctx, si: usize, ci: usize) -> bool {
    if !ctx.vocab.est_mot_affiche(&ctx.jc[ci].texte) {
        return false;
    }
    ctx.vocab.formes().iter().any(|f| {
        let fj = jetons::decouper(&f.texte);
        let n = fj.len();
        (0..n).filter(|&o| fj[o].texte == ctx.jc[ci].texte && o <= si && o <= ci).any(|o| {
            let (s0, c0) = (si - o, ci - o);
            if s0 + n > ctx.js.len() || c0 + n > ctx.jc.len() {
                return false;
            }
            let (sw, cw) = (&ctx.js[s0..s0 + n], &ctx.jc[c0..c0 + n]);
            let cible = joindre(cw);
            (cible == f.affichage || cible == capitaliser(&f.affichage))
                && cle(sw) == f.cle
                && vers_forme_permis(ctx.vocab, sw, f)
                && recasse_sure(sw, &cible, f, apres_determinant(ctx.js, s0))
        })
    })
}

/// La remise en casse ou le collage des mots sj vers la forme f est-il permis (hors paires exactes,
/// voir [`paire_permise`]) ? Voie prudente (contrat §2.2) : jamais d'à-peu-près, il faut les
/// mêmes lettres, accents compris (« Haïku » n'est pas « Haiku »). Un mot inconnu du dictionnaire
/// n'est jamais une preuve de faute : c'est le plus souvent un nom (« Soa », « claudia », « malo »).
///
/// - Vers une forme de base (listes livrées) : jamais depuis plusieurs mots, dictionnaire ou non
///   (« son net » → « Sonnet », « sup à base » → « Supabase », « claude code » → « Claude Code » :
///   non) ; un mot seul seulement s'il n'a pas la forme d'un nom propre possible (voir
///   [`nom_possible`]) ou que la forme est à casse mêlée (voir [`casse_melee`] : « github » →
///   « GitHub »), et que le dictionnaire, s'il y en a un, ne le connaît pas (« rgpd » → « RGPD »,
///   « GITHUB » → « GitHub » ; pas « cuda » → « CUDA » ni « tana » → « Tana » : peut-être un nom).
/// - Vers une forme de l'utilisateur : un mot seul, aux mêmes lettres accents à part, s'il n'est pas
///   un mot que le dictionnaire connaît (casse contrôlée par [`recasse_sure`]), ni une unité ou une
///   date (« 5 ml » → « 5 ML », non), ni un nom à majuscule vers un sigle (« Soa » → « SOA », non) ; en mode coupé (sans
///   dictionnaire, ou vérificateur en pause), aux règles d'un mot seul vers la base, accents
///   compris (on ne peut pas savoir s'il est inconnu : « Marché » → « Marche », non) ;
///   plusieurs mots seulement avec un dictionnaire, si l'un d'eux au moins est inconnu et qu'aucun
///   n'est un prénom connu écrit en minuscules (« claude », que la dictée met en minuscule en
///   suite de morceau) : « mal caché » → « Malgache », « son net » → « Sonnet » ne se font jamais,
///   même si l'utilisateur a ajouté ces noms ; jamais le collage de deux mots à majuscule (« Lova
///   Soa » → « Lovasoa »). Sans dictionnaire, jamais depuis plusieurs mots.
pub(crate) fn vers_forme_permis(vocab: &Vocab, sj: &[Jeton], f: &Forme) -> bool {
    let mots: Vec<&Jeton> = sj.iter().filter(|j| j.est_mot()).collect();
    if mots.is_empty() {
        return false;
    }
    // Un mot seul vers une forme de l'utilisateur : mêmes lettres aux accents près (« Radéon » →
    // « Radeon »), contrôlées par le gardien (aucun à-peu-près) ; un vrai mot français, jamais.
    // En mode coupé (pas de dictionnaire, ou vérificateur en pause), on ne peut pas savoir si le mot
    // est inconnu : il est tenu aux règles d'un mot seul vers la base, mêmes lettres accents
    // compris (« Marché » ne devient pas « Marche », ni « Opéra » « Opera »).
    // Une unité ou une date (« 5 ml », « mai ») n'est jamais un nom de l'utilisateur : « ml » ne
    // devient pas « ML », avec ou sans dictionnaire. Depuis une majuscule de nom propre (« Soa »),
    // pas la casse d'un sigle (« SOA ») : un prénom que le dictionnaire ignore n'en est pas un ;
    // les accents (« Radéon » → « Radeon ») et la casse mêlée d'un produit restent.
    let dico = vocab.dictionnaire();
    if f.origine == Origine::Utilisateur && mots.len() == 1 {
        let w = &mots[0].texte;
        if dans(DATES_UNITES, &mots[0].bas()) {
            return false;
        }
        if let Some(d) = dico {
            let sigle_depuis_nom = majuscule_initiale(w) && nom_possible(w) && !casse_melee(f) && f.texte.chars().skip(1).any(char::is_uppercase);
            return !mot_francais(d, w) && !sigle_depuis_nom;
        }
    }
    if !memes_lettres_casse_pres(&mots, f) {
        return false;
    }
    match f.origine {
        Origine::Utilisateur if mots.len() == 1 => recasse_de_mot_seul_permise(&mots[0].texte, f),
        Origine::Base => {
            let w = &mots[0].texte;
            mots.len() == 1 && recasse_de_mot_seul_permise(w, f) && dico.is_none_or(|d| !mot_francais(d, w) && !prenom_en_minuscules(d, w))
        }
        // Deux mots à majuscule ne se collent pas en un (« Lova Soa » → « Lovasoa ») : ce sont deux
        // noms ; en minuscules (« lova soa »), le collage reste.
        Origine::Utilisateur => dico.is_some_and(|d| {
            let collage = jetons::decouper(&f.texte).iter().filter(|j| j.est_mot()).count() < mots.len();
            let noms = mots.iter().filter(|j| majuscule_initiale(&j.texte)).count();
            mots.iter().any(|j| !mot_francais(d, &j.texte)) && !mots.iter().any(|j| prenom_en_minuscules(d, &j.texte)) && !(collage && noms >= 2)
        }),
    }
}

/// Un mot seul peut-il prendre la casse de la forme f, sans dictionnaire pour le dire inconnu ?
/// Seulement s'il n'a pas la forme d'un nom propre possible (voir [`nom_possible`]) ou que la forme
/// est à casse mêlée (voir [`casse_melee`]) ; et jamais depuis un mot tout en capitales vers une
/// forme qui n'est pas à casse mêlée : un texte écrit en capitales est fait de mots courants
/// (« ATTENTION AU SIGNAL » ne devient pas « ATTENTION AU Signal », ni « LE MALT » « LE Malt ») ;
/// « GITHUB » → « GitHub » reste.
fn recasse_de_mot_seul_permise(w: &str, f: &Forme) -> bool {
    let capitales = w.chars().filter(|c| c.is_alphabetic()).count() >= 2 && !w.chars().any(char::is_lowercase);
    if casse_melee(f) {
        return true;
    }
    !nom_possible(w) && !capitales
}

/// Le mot a-t-il la forme d'un nom propre possible (prénom, nom de famille, lieu) ? Définition
/// prudente : dans le doute, oui. Un nom propre est fait de lettres seules (accents compris), en a
/// au moins une voyelle, et s'écrit tout en minuscules (la dictée met en minuscule le premier mot
/// d'un morceau qui continue une phrase : « claudia ») ou avec la seule initiale en capitale
/// (« Soa », « Rakoto », « Kévin »), en tête de phrase comme ailleurs. Ne l'ont pas : un mot à
/// chiffre ou à signe, un sigle sans voyelle (« rgpd », « pdf », « mcp »), un mot à plusieurs
/// capitales (« GITHUB », « chatGPT »). Ce test ne regarde pas le dictionnaire : la plupart des
/// prénoms en minuscules, et les noms malgaches sous toutes leurs formes, lui sont inconnus.
pub(crate) fn nom_possible(mot: &str) -> bool {
    let lettres = !mot.is_empty() && mot.chars().all(char::is_alphabetic);
    let voyelle = mot.chars().map(|c| sans_accent(c).to_ascii_lowercase()).any(|c| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'æ' | 'œ'));
    let capitales = mot.chars().skip(1).any(char::is_uppercase);
    lettres && voyelle && !capitales
}

/// La forme est-elle à casse mêlée, une capitale après la première lettre d'un mot qui a aussi des
/// minuscules (« GitHub », « JavaScript », « ChatGPT », « SQLite ») ? Aucun nom de personne ni de
/// lieu de la liste de base ne s'écrit ainsi : un mot seul aux mêmes lettres est ce produit, pas un
/// nom. Un sigle tout en capitales (« CUDA », « YOLO ») ne l'est pas : « Ada », « Eva » en sont
/// trop proches.
pub(crate) fn casse_melee(f: &Forme) -> bool {
    f.texte.split_whitespace().any(|w| w.chars().skip(1).any(char::is_uppercase) && w.chars().any(char::is_lowercase))
}

/// Le mot, écrit en minuscules, est-il un prénom (ou un nom) que le dictionnaire connaît seulement
/// avec sa majuscule (« claude », « claudia », « malo » : Windows connaît « Claude », « Malo ») ?
/// Une réponse manquante (délai dépassé, vérificateur mis en pause pendant la vérification, erreur)
/// compte du côté sûr : peut-être un prénom. Il faut que le dictionnaire dise le mot en minuscules
/// inconnu ET sa forme capitalisée inconnue pour que ce ne soit pas un prénom connu.
fn prenom_en_minuscules(d: &dyn Dictionnaire, mot: &str) -> bool {
    mot == mot.to_lowercase()
        && mot.chars().all(char::is_alphabetic)
        && d.est_francais(mot) != Some(true)
        && d.est_francais(&capitaliser(mot)) != Some(false)
}

/// Les mots ont-ils exactement les lettres de la forme, accents compris, à la casse près ?
fn memes_lettres_casse_pres(mots: &[&Jeton], f: &Forme) -> bool {
    let a: String = mots.iter().flat_map(|j| j.texte.chars()).filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    let b: String = f.texte.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    a == b
}

/// Une paire « mal transcrit → bonne forme » s'applique-t-elle ? Toujours celles de l'utilisateur.
/// Une paire de la table de base, seulement si son côté gauche a un mot que le dictionnaire ne
/// connaît pas (« clode code », pas « claude code » : « Claude code sans relâche ») ; sans
/// dictionnaire, la table livrée est tenue à cette règle par ses tests (dictionnaire du poste,
/// testdata/dico-table-base.txt).
pub(crate) fn paire_permise(vocab: &Vocab, p: &Paire) -> bool {
    if p.origine == Origine::Utilisateur {
        return true;
    }
    // Paire de casse seule (« claude code » → « Claude Code », « github » → « GitHub ») : ce n'est
    // pas une transcription ratée mais une remise en casse, aux règles de [`vers_forme_permis`] et
    // de [`recasse_sure`] (« Claude code sans relâche », la personne qui code, reste).
    if p.mal.to_lowercase() == p.bon.to_lowercase() {
        return false;
    }
    !paire_de_vrais_mots(vocab, p)
}

/// Le côté gauche de la paire n'est-il fait que de vrais mots français, selon le dictionnaire
/// branché (faux sans dictionnaire) ?
fn paire_de_vrais_mots(vocab: &Vocab, p: &Paire) -> bool {
    let Some(d) = vocab.dictionnaire() else { return false };
    jetons::decouper(&p.mal).iter().filter(|j| j.est_mot()).all(|j| mot_francais(d, &j.texte))
}

/// Le mot est-il un vrai mot français ? Les mots courants, les élisions (« l », « qu ») et les
/// nombres le sont d'office ; sinon le dictionnaire décide, et dans le doute (`None`) le mot l'est.
fn mot_francais(d: &dyn Dictionnaire, mot: &str) -> bool {
    let b = mot.to_lowercase();
    if dans(COMMUNS, &b) || dans(ELIDES, &b) {
        return true;
    }
    // Un nombre (« 10 », « 2e », « 1er ») est français ; un sigle ou une version à chiffres
    // (« W2V », « V3 », « PHP2 ») ne l'est pas : le vérificateur de Windows ne regarde pas ces mots.
    if b.chars().any(|c| c.is_ascii_digit()) {
        let lettres: String = b.chars().skip_while(char::is_ascii_digit).collect();
        return b.chars().next().is_some_and(|c| c.is_ascii_digit())
            && (lettres.is_empty() || matches!(lettres.as_str(), "e" | "er" | "re" | "ère" | "ème" | "nd" | "nde" | "es" | "ers" | "èmes"));
    }
    // Il ne regarde pas non plus les mots tout en capitales (« JS », « GPT ») : on lui donne la
    // forme en minuscules.
    // Une lettre seule : française dans la liste fermée [`LETTRES_FRANCAISES`] (« à », « y »,
    // « ô »), sinon lettre épelée (« R G P D », « O V H »).
    if b.chars().count() == 1 {
        return dans(LETTRES_FRANCAISES, &b);
    }
    let capitales = mot.chars().filter(|c| c.is_alphabetic()).all(char::is_uppercase);
    d.est_francais(if capitales { &b } else { mot }) != Some(false)
}

/// La forme porte une casse ou une graphie qu'aucun mot français courant n'a : capitale après la
/// première lettre d'un mot (« GitHub », « PHP »), chiffre (« PHP 8.3 ») ou signe (« Next.js »).
pub(crate) fn forme_marquee(f: &Forme) -> bool {
    f.texte.split_whitespace().any(|w| w.chars().skip(1).any(char::is_uppercase))
        || f.texte.chars().any(|c| !c.is_alphabetic() && !c.is_whitespace() && !matches!(c, '-' | '\'' | '’'))
}

/// Le passage des mots sj à la cible met-il une majuscule sur une lettre qui n'en avait pas, hors
/// première lettre d'une phrase ? Lettre à lettre, signes et blancs écartés.
fn gagne_majuscule(sj: &[Jeton], cible: &str) -> bool {
    let a: Vec<char> = sj.iter().filter(|j| j.est_mot()).flat_map(|j| j.texte.chars()).filter(|c| c.is_alphanumeric()).collect();
    let b: Vec<char> = cible.chars().filter(|c| c.is_alphanumeric()).collect();
    if a.len() != b.len() {
        return true;
    }
    let tete = sj.iter().find(|j| j.est_mot()).is_some_and(|j| j.debut_phrase);
    a.iter().zip(&b).enumerate().any(|(i, (x, y))| x.is_lowercase() && y.is_uppercase() && !(i == 0 && tete))
}

/// Remettre la casse d'une forme du vocabulaire (mêmes lettres) est-il sûr ? Oui sans majuscule
/// gagnée, ou vers une forme marquée (voir [`forme_marquee`]) ; sinon seulement depuis plusieurs
/// mots tout en minuscules dont l'un n'est pas courant (« claude code » → « Claude Code »), pas
/// juste après un déterminant (`apres_det` : « une passion web » est l'expression, pas le nom du
/// produit « Passion Web »). Un mot
/// seul qui ne gagne qu'une majuscule initiale (« vite » → « Vite », « signal » → « Signal »,
/// « composer » → « Composer ») reste tel quel : c'est peut-être le mot français. « Claude code »
/// aussi (la personne qui code).
pub(crate) fn recasse_sure(sj: &[Jeton], cible: &str, f: &Forme, apres_det: bool) -> bool {
    if !gagne_majuscule(sj, cible) || forme_marquee(f) {
        return true;
    }
    let mots: Vec<&Jeton> = sj.iter().filter(|j| j.est_mot()).collect();
    !apres_det
        && mots.len() >= 2
        && mots.iter().all(|j| j.texte == j.bas())
        && !mots.iter().all(|j| dans(COMMUNS, &j.bas()))
}

/// L'hésitation k peut-elle partir ? Toujours, sauf celles qui sont aussi des prénoms (« ben ») :
/// seulement devant un mot de [`APRES_BEN_HESITATION`] (« ben oui », « et ben je viens », pas
/// « Oui, ben est là », « Ben arrive demain » ni « Ben, tu viens »), et en tête de proposition en
/// minuscules (pas « j'ai appelé ben ce matin »), en tête de phrase avec une majuscule.
pub(crate) fn hesitation_retirable(js: &[Jeton], k: usize) -> bool {
    let j = &js[k];
    let b = j.bas();
    // Seule dans sa phrase (« Bah. », « Hum. », « Tu crois ? Bah ! ») : le doute ou l'indifférence
    // dits ne s'effacent pas en laissant un signe orphelin.
    if seule_dans_sa_phrase(js, k) {
        return false;
    }
    // Après une initiale et son point (« l'option A. euh on part ») : la phrase finit peut-être là,
    // et partie, l'hésitation laisserait « A. on part » sans majuscule. Elle reste.
    if k >= 2 && jetons::est_initiale(js, k - 2) {
        return false;
    }
    // Après une conjonction, en fin de proposition (« Il hésite entre oui et euh. », « Rouge ou
    // euh. », « oui ou heu ? ») : le doute dit, ou le mot ; partie, elle laisserait la conjonction
    // orpheline. « et euh je viens », « et euh, je viens » : elle part.
    let apres_conjonction = k.checked_sub(1).map(|p| &js[p]).is_some_and(|p| p.est_mot() && dans(CONJONCTIONS_COORDINATION, &p.bas()));
    if apres_conjonction && !js.get(k + 1).is_some_and(|n| n.est_mot() || n.texte == ",") {
        return false;
    }
    if dans(HESITATIONS_NOMS, &b) {
        // Un nom (« un hum dans l'enregistrement », « M. Bah », « chez Bah ») : après un titre, un
        // déterminant ou une préposition, ou avec une majuscule hors tête de phrase.
        let avant = k.checked_sub(1).map(|p| &js[p]);
        let titre = avant.is_some_and(|p| p.texte == ".") && k >= 2 && jetons::est_titre(js, k - 2);
        let mot_avant = avant.filter(|p| p.est_mot()).map(Jeton::bas);
        let outil = mot_avant.as_deref().is_some_and(|m| dans(DETERMINANTS, m) || dans(PREPOSITIONS_NOM, m) || dans(TITRES_LONGS, m));
        if titre || outil || (majuscule_initiale(&j.texte) && !j.debut_phrase) {
            return false;
        }
        // Ailleurs qu'en tête de proposition, c'est peut-être le nom : après un adjectif (« un
        // léger hum »), un déterminant hors liste (« chaque hum », « trois hum »), un verbe (« il a
        // écrit hum », « il a dit bah »), un nom (« le mot hum »). Reste.
        if !hesitation_en_tete(js, k) {
            return false;
        }
        // Après une conjonction sans virgule, en fin de proposition, c'est le mot dit (« Il hésite
        // entre oui et bah. », « oui ou hum ? ») : il reste. « et bah je viens » : il part.
        let conjonction = k.checked_sub(1).map(|p| &js[p]).is_some_and(|p| p.est_mot() && !dans(HESITATIONS, &p.bas()));
        if conjonction && !js.get(k + 1).is_some_and(|n| n.est_mot() || n.texte == ",") {
            return false;
        }
        // En tête de phrase avec une majuscule, un nom sujet (« Bah arrive demain », « Hum est une
        // onomatopée ») : seulement devant une virgule ou un mot de [`APRES_BEN_HESITATION`]
        // (« Bah, je sais pas », « Bah oui », « Hum je crois »). « Ben » : voir plus bas.
        if majuscule_initiale(&j.texte) && !dans(HESITATIONS_PRENOMS, &b) {
            return js.get(k + 1).is_some_and(|n| n.texte == "," || (n.est_mot() && dans(APRES_BEN_HESITATION, &n.bas())));
        }
    }
    if !dans(HESITATIONS_PRENOMS, &b) {
        return true;
    }
    if !js.get(k + 1).is_some_and(|n| n.est_mot() && dans(APRES_BEN_HESITATION, &n.bas())) {
        return false;
    }
    if majuscule_initiale(&j.texte) {
        return j.debut_phrase;
    }
    hesitation_en_tete(js, k)
}

/// Le mot k est-il le seul mot de sa phrase, hésitations comprises (« Bah. », « Hum ! ») ?
fn seule_dans_sa_phrase(js: &[Jeton], k: usize) -> bool {
    let debut = (0..=k).rev().find(|&i| js[i].debut_phrase).unwrap_or(0);
    let fin = (k + 1..js.len()).find(|&i| js[i].debut_phrase).unwrap_or(js.len());
    !js[debut..fin].iter().any(|x| x.est_mot() && !dans(HESITATIONS, &x.bas()))
}

/// L'hésitation k ouvre-t-elle une proposition (début, ponctuation, autre hésitation, « et ben ») ?
fn hesitation_en_tete(js: &[Jeton], k: usize) -> bool {
    match k.checked_sub(1).map(|p| &js[p]) {
        None => true,
        Some(j) if j.genre == Genre::Ponct => true,
        Some(j) if j.est_mot() => {
            let b = j.bas();
            dans(HESITATIONS, &b) || matches!(b.as_str(), "et" | "mais" | "alors" | "donc" | "puis" | "eh" | "oh" | "ah")
        }
        _ => false,
    }
}

/// Le doublon retiré (unités : mots en minuscules et « ' ») est-il un bégaiement sûr ? Une suite
/// de plusieurs mots répétée doit contenir un mot-outil de [`BEGAIEMENTS`] (« je vais je vais »,
/// « c'est c'est », pas « très bien très bien ») ; un mot répété seul doit en être un, et suivi
/// d'un mot : « le le serveur », mais pas « Ce sera le le. », « très très fort », « C plus
/// plus », « Oh là là », « kif kif ».
fn begaiement_sur(js: &[Jeton], s: &Range<usize>, unites: &[String]) -> bool {
    let utiles: Vec<String> = unites.iter().filter(|u| !dans(HESITATIONS, u)).cloned().collect();
    let mots: Vec<&String> = utiles.iter().filter(|u| *u != "'").collect();
    if !mots.iter().any(|m| dans(BEGAIEMENTS, m)) {
        return false;
    }
    // Une suite de plusieurs mots répétée est une reprise (« l'ami l'ami », « je vais je vais »).
    if mots.len() > 1 {
        return true;
    }
    // Un mot seul : jamais une répétition qui porte le sens (voir [`repetition_porteuse`]).
    if let Some(k) = s.clone().find(|&k| js[k].est_mot()) {
        if repetition_porteuse(js, k) {
            return false;
        }
    }
    let hesitation = |j: &Jeton| j.est_mot() && dans(HESITATIONS, &j.bas());
    let mut p = s.end;
    while js.get(p).is_some_and(|j| j.texte == "," || hesitation(j)) {
        p += 1;
    }
    // L'autre copie suit le retrait : on la passe.
    let (mut q, mut lues) = (p, Vec::new());
    while lues.len() < utiles.len() {
        match js.get(q) {
            Some(j) if hesitation(j) || j.texte == "," => {}
            Some(j) if j.est_mot() => lues.push(j.bas()),
            Some(j) if j.genre == Genre::Apos => lues.push("'".to_string()),
            _ => break,
        }
        q += 1;
    }
    if lues == utiles {
        p = q;
        while js.get(p).is_some_and(hesitation) {
            p += 1;
        }
    }
    js.get(p).is_some_and(Jeton::est_mot)
}

/// Le mot k est-il pris dans une répétition qui porte le sens ? Un titre ou un nom (une copie à
/// majuscule hors tête de phrase : « La La Land », « J'ai vu La La Land »), ou trois copies et plus
/// côte à côte (refrain, onomatopée : « il chante la la la », « le le le » n'est plus un simple
/// bégaiement sûr). Les copies voisines sont les mots identiques (casse ignorée) juste à côté.
pub(crate) fn repetition_porteuse(js: &[Jeton], k: usize) -> bool {
    let b = js[k].bas();
    let meme = |i: usize| js.get(i).is_some_and(|j| j.est_mot() && j.bas() == b);
    let mut debut = k;
    while debut > 0 && meme(debut - 1) {
        debut -= 1;
    }
    let mut fin = k + 1;
    while meme(fin) {
        fin += 1;
    }
    fin - debut >= 3 || js[debut..fin].iter().any(|j| majuscule_initiale(&j.texte) && !j.debut_phrase)
}

/// Le mot k suit-il directement un déterminant (« le », « la », « l' », « mon »…) ?
pub(crate) fn apres_determinant(js: &[Jeton], k: usize) -> bool {
    idx_mot_avant(js, k).is_some_and(|p| dans(DETERMINANTS, &js[p].bas()))
}

/// Une apostrophe ajoutée à la position pos : élision tapée avec une espace (« c est »,
/// « j ai », « l ami », « qu est »), devant un mot qui commence par une voyelle ou un h.
fn elision_espacee(js: &[Jeton], pos: usize) -> bool {
    let (Some(g), Some(d)) = (pos.checked_sub(1).and_then(|p| js.get(p)), js.get(pos)) else { return false };
    let colle_avant = pos >= 2 && matches!(js[pos - 2].genre, Genre::Apos | Genre::Trait);
    let voyelle = d.bas().chars().next().map(sans_accent).is_some_and(|c| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'h'));
    g.est_mot() && d.est_mot() && !colle_avant && voyelle && ELISIONS.iter().any(|(e, _)| *e == g.bas())
}

/// Trait d'union ajouté ou retiré devant le jeton droite_k : seulement devant un pronom de
/// l'inversion ou de l'impératif, « -là », « -ci », ou entre deux nombres en lettres. Devant
/// le, la, les, leur, il faut la fin de la phrase ou une ponctuation : « prends la voiture »
/// n'est pas « prends-la ». Devant un pronom, le verbe de gauche (gauche_k) doit ouvrir la
/// proposition ou suivre un mot interrogatif : sinon le trait crée une incise (« Paul dit elle
/// viendra » ≠ « Paul dit-elle viendra »).
fn trait_sans_risque(js: &[Jeton], gauche_k: Option<usize>, droite_k: usize, gauche: &str, droite: &str) -> bool {
    if valeur_nombre(gauche).is_some() && valeur_nombre(droite).is_some() {
        return true;
    }
    if gauche == "là" {
        return true;
    }
    if !dans(DROITE_TRAIT, droite) {
        return false;
    }
    if matches!(droite, "le" | "la" | "les" | "leur") && !js.get(droite_k + 1).map_or(true, |j| j.genre == Genre::Ponct) {
        return false;
    }
    if matches!(droite, "là" | "ci" | "même" | "mêmes" | "t") {
        return true;
    }
    // « a-t-il » : le pronom suit le « t » euphonique.
    if gauche == "t" {
        return true;
    }
    let Some(g) = gauche_k.filter(|&g| js[g].est_mot()) else { return false };
    ouvre_proposition(js, g) || idx_mot_avant(js, g).is_some_and(|p| dans(INTERROGATIFS, &js[p].bas()))
}

/// « il ma vu » → « il m'a vu », « elle ta dit » → « elle t'a dit » : juste après il, elle, on,
/// et devant un participe (après un pronom sujet, « ma » ne peut pas être le possessif).
fn contraction_ok(ctx: &Ctx, s: &Range<usize>, sj: &[Jeton], cj: &[Jeton]) -> bool {
    let ([m], [p, a, v]) = (sj, cj) else { return false };
    let attendu = match m.bas().as_str() {
        "ma" => "m",
        "ta" => "t",
        _ => return false,
    };
    if p.bas() != attendu || a.genre != Genre::Apos || v.bas() != "a" || m.texte != m.bas() || p.texte != p.bas() {
        return false;
    }
    let sujet = idx_mot_avant(ctx.js, s.start).map(|k| ctx.js[k].bas());
    if !matches!(sujet.as_deref(), Some("il" | "elle" | "on")) {
        return false;
    }
    let apres = mot_apres(ctx.js, s.start).unwrap_or_default();
    participe_probable(&apres)
}

/// Le mot a-t-il l'air d'un participe passé (« vu », « dit », « donné », « fini ») ?
fn participe_probable(m: &str) -> bool {
    const PARTICIPES: &[&str] = &["été", "eu", "fait", "dit", "pris", "mis", "vu", "su", "pu", "voulu", "fini", "écrit", "appris", "compris", "promis", "permis", "rendu", "vendu", "perdu", "attendu", "entendu", "répondu", "reçu", "cru", "lu", "connu", "venu", "tenu", "ouvert", "offert", "suivi", "servi", "parti", "sorti", "menti", "senti"];
    dans(PARTICIPES, m) || (m.chars().count() >= 4 && ["é", "ée", "és", "ées"].iter().any(|f| m.ends_with(f)))
}

/// Ponctuation forte retirée ou changée en virgule entre deux mots : jamais. Les deux phrases se
/// fondent et une négation ou une condition porte sur la suite (« je ne mange pas. Le soir, je
/// bois » ≠ « je ne mange pas le soir, je bois »).
fn retrait_fort_ok(ctx: &Ctx, s: &Range<usize>, sj: &[Jeton], cj: &[Jeton]) -> Result<(), String> {
    let fort = |js: &[Jeton]| js.iter().any(|j| ponct_forte(&j.texte));
    if !fort(sj) || fort(cj) {
        return Ok(());
    }
    let mot_apres = ctx.js.get(s.end).is_some_and(Jeton::est_mot);
    let mot_avant = s.start.checked_sub(1).is_some_and(|k| ctx.js[k].est_mot());
    if mot_apres && mot_avant {
        return Err("ponctuation forte retirée entre deux phrases : portée changée".into());
    }
    Ok(())
}

/// Virgules : jamais retirées (« on mange, les enfants » ≠ « on mange les enfants »), ni changées
/// en « : », ni ajoutées devant un déterminant ou un nom propre (un complément deviendrait une
/// apostrophe : « je vois Paul » ≠ « je vois, Paul »).
fn virgule_ok(ctx: &Ctx, s: &Range<usize>, sj: &[Jeton], cj: &[Jeton]) -> Result<(), String> {
    let virgule = |js: &[Jeton]| js.iter().any(|j| j.texte == ",");
    if cj.iter().any(|j| ponct_permise(&j.texte)) && dans_locution_sans_virgule(ctx.js, s.start) {
        return Err("ponctuation ajoutée dans une locution".into());
    }
    if virgule(sj) && !virgule(cj) {
        if cj.is_empty() {
            return Err("virgule retirée".into());
        }
        if cj.iter().any(|j| j.texte == ":") {
            return Err("virgule changée en « : »".into());
        }
    }
    if virgule(cj) && !virgule(sj) && !(sj.is_empty() && cj.len() == 1 && marqueur_en_tete(ctx.js, s.start)) {
        if let Some(d) = ctx.js.get(s.end).filter(|j| j.est_mot()) {
            if dans(DETERMINANTS, &d.bas()) || (majuscule_initiale(&d.texte) && !d.debut_phrase) {
                return Err(format!("virgule ajoutée devant « {} »", d.texte));
            }
        }
    }
    Ok(())
}

/// La position pos (entre deux jetons) tombe-t-elle à l'intérieur d'une locution de
/// [`LOCUTIONS_SANS_VIRGULE`] ?
fn dans_locution_sans_virgule(js: &[Jeton], pos: usize) -> bool {
    LOCUTIONS_SANS_VIRGULE.iter().any(|l| {
        let n = l.split(' ').count();
        (pos.saturating_sub(n - 1)..pos).any(|d| {
            let fin = d + n;
            fin <= js.len() && fin > pos && js[d..fin].iter().all(Jeton::est_mot) && cle(&js[d..fin]) == *l
        })
    })
}

/// Les jetons avant pos sont-ils, depuis le début du texte ou d'une phrase, un marqueur de
/// [`MARQUEURS_TETE`] (« attention », « en revanche ») ?
fn marqueur_en_tete(js: &[Jeton], pos: usize) -> bool {
    let debut = js[..pos].iter().rposition(|j| ponct_forte(&j.texte) || j.texte == "?").map_or(0, |k| k + 1);
    let tete = &js[debut..pos];
    !tete.is_empty() && tete.iter().all(|j| j.est_mot() || j.genre == Genre::Apos) && dans(MARQUEURS_TETE, &cle(tete))
        && js.get(pos).is_some_and(Jeton::est_mot)
}

fn est_guillemet(c: char) -> bool {
    matches!(c, '«' | '»' | '"' | '“' | '”' | '„')
}

/// Deux signes interchangeables à la même place : tirets entre eux, guillemets de même rôle
/// (ouvrant ou fermant ; le « " » droit vaut l'un ou l'autre).
fn signe_equivalent(a: &str, b: &str) -> bool {
    let tiret = |t: &str| matches!(t, "-" | "–" | "—");
    if tiret(a) && tiret(b) {
        return true;
    }
    let role = |t: &str| -> Option<u8> {
        match t {
            "«" | "“" | "„" => Some(1),
            "»" | "”" => Some(2),
            "\"" => Some(0),
            _ => None,
        }
    };
    match (role(a), role(b)) {
        (Some(x), Some(y)) => x == y || x == 0 || y == 0,
        _ => false,
    }
}

/// Le jeton k de la proposition fait-il partie d'une locution figée à traits d'union
/// (« c'est-à-dire », « vis-à-vis », « au-dessus ») ?
fn locution_figee(jc: &[Jeton], k: usize) -> bool {
    // Un retrait en fin de texte n'a pas de jeton proposé à cette place.
    if k >= jc.len() {
        return false;
    }
    let lie = |j: &Jeton| matches!(j.genre, Genre::Trait | Genre::Apos);
    let (mut d, mut f) = (k, k);
    while d > 0 && (lie(&jc[d - 1]) || (lie(&jc[d]) && jc[d - 1].est_mot())) {
        d -= 1;
    }
    while f + 1 < jc.len() && (lie(&jc[f + 1]) || (lie(&jc[f]) && jc[f + 1].est_mot())) {
        f += 1;
    }
    if !jc[d].est_mot() || !jc[f].est_mot() {
        return false;
    }
    let tout = cle(&jc[d..=f]);
    LOCUTIONS_TRAIT.iter().any(|l| tout == *l || tout.ends_with(&format!("'{l}")))
}

/// Mot écrit en chiffres ou nombre en lettres.
fn est_nombre(j: &Jeton) -> bool {
    j.texte.chars().any(|c| c.is_ascii_digit()) || valeur_nombre(&j.bas()).is_some()
}

/// Ponctuation forte : elle coupe la phrase (« . », « ; », « : », « ! », « … »).
fn ponct_forte(t: &str) -> bool {
    matches!(t, ";" | ":" | "!" | "…") || (!t.is_empty() && t.chars().all(|c| c == '.'))
}

/// Ponctuation ajoutée entre deux mots (contrat §2.3 : mêmes nombres, dates, heures, montants,
/// même portée des négations et des questions) :
/// - jamais à côté d'un nombre : « 1 500 » → « 1, 500 », « 10 h 30 » → « 10 h. 30 »,
///   « trois cent mille » → « trois cent, mille », « le 12 mars » → « le 12. Mars » ;
/// - une coupure forte seulement devant un pronom sujet (« je viens. Je pars ») : devant un
///   complément ou un connecteur, elle change ce que la négation ou la condition porte
///   (« je ne mange pas. De viande », « il viendra. Si tu viens ») ; et jamais avant un « ? » ou
///   un « ! » de la même phrase (« Tu ne viens pas. Avec nous ? ») ;
/// - pas de virgule après un nom propre possible (« Paul, a dit… ») ni de seconde virgule dans
///   la phrase (une incise : « Paul, a dit Marie, est partie »).
fn coupure_ok(ctx: &Ctx, s: &Range<usize>, c: &Range<usize>, sj: &[Jeton], cj: &[Jeton]) -> Result<(), String> {
    let fort = |js: &[Jeton]| js.iter().any(|j| ponct_forte(&j.texte));
    let virgule = |js: &[Jeton]| js.iter().any(|j| j.texte == ",");
    let ajout_fort = fort(cj) && !fort(sj);
    let ajout_virgule = virgule(cj) && !virgule(sj);
    if !ajout_fort && !ajout_virgule {
        return Ok(());
    }
    // En fin de texte ou devant une autre ponctuation : pas de mot coupé.
    let Some(droite) = ctx.js.get(s.end).filter(|j| j.est_mot()) else { return Ok(()) };
    let Some(gauche) = s.start.checked_sub(1).map(|k| &ctx.js[k]) else {
        return Err("ponctuation ajoutée en tête".into());
    };
    if est_nombre(droite) || (gauche.est_mot() && est_nombre(gauche)) {
        return Err(format!("ponctuation ajoutée entre « {} » et « {} » : nombre, date ou heure coupé", gauche.texte, droite.texte));
    }
    if ajout_fort {
        if !dans(OUVRE_PHRASE, &droite.bas()) {
            return Err(format!("coupure ajoutée devant « {} » : portée changée", droite.texte));
        }
        // La phrase de gauche ne doit rien ouvrir que la coupure fermerait : une négation
        // (« je ne crois pas. Il viendra »), une subordonnée (« si tu viens. Je pars »), un verbe
        // qui annonce une complétive (« je crois. Il viendra »).
        let debut = ctx.js[..s.start].iter().rposition(|j| ponct_forte(&j.texte) || j.texte == "?").map_or(0, |k| k + 1);
        let phrase = &ctx.js[debut..s.start];
        for (k, j) in phrase.iter().enumerate().filter(|(_, j)| j.est_mot()) {
            let m = j.bas();
            let si_elide = m == "s" && phrase.get(k + 2).is_some_and(|n| matches!(n.bas().as_str(), "il" | "ils"));
            if dans(NEGATIONS, &m) || m == "ne" || m == "n" {
                return Err(format!("coupure ajoutée après la négation « {} » : portée changée", j.texte));
            }
            if dans(SUBORDONNANTS, &m) || si_elide {
                return Err(format!("coupure ajoutée après « {} » : subordonnée séparée de sa principale", j.texte));
            }
        }
        if gauche.est_mot() && dans(VERBES_COMPLETIVE, &gauche.bas()) {
            return Err(format!("coupure ajoutée après « {} » : la suite sort de sa portée", gauche.texte));
        }
        let suite = ctx.jc[c.end..].iter().find(|j| ponct_forte(&j.texte) || j.texte == "?");
        if suite.is_some_and(|j| matches!(j.texte.as_str(), "?" | "!")) {
            return Err("coupure ajoutée avant un « ? » ou un « ! » : la question ou l'exclamation bouge".into());
        }
    }
    let marqueur = sj.is_empty() && cj.len() == 1 && cj[0].texte == "," && marqueur_en_tete(ctx.js, s.start);
    if ajout_virgule && !marqueur {
        if let Some(g) = c.start.checked_sub(1).map(|k| &ctx.jc[k]).filter(|j| j.est_mot()) {
            let b = g.bas();
            if majuscule_initiale(&g.texte)
                && !dans(COMMUNS, &b)
                && !dans(DATES_UNITES, &b)
                && !dans(PRONOMS_CONNECTEURS, &b)
                && !dans(HESITATIONS, &b)
            {
                return Err(format!("virgule ajoutée après « {} » : nom propre possible", g.texte));
            }
        }
        let coupe = |j: &Jeton| ponct_forte(&j.texte) || j.texte == "?";
        let debut = ctx.jc[..c.start].iter().rposition(coupe).map_or(0, |k| k + 1);
        let fin = ctx.jc[c.end..].iter().position(coupe).map_or(ctx.jc.len(), |k| c.end + k);
        if ctx.jc[debut..fin].iter().filter(|j| j.texte == ",").count() >= 2 {
            return Err("virgule ajoutée dans une phrase qui en a une autre : incise possible".into());
        }
    }
    Ok(())
}

/// Mot pris pour un nom propre : majuscule hors tête de phrase.
fn nom_propre_possible(j: &Jeton) -> bool {
    j.est_mot() && majuscule_initiale(&j.texte) && !j.debut_phrase
}

/// Hésitation retirée d'entre deux virgules (« que ce soit, hum, nécessaire ») : la virgule qui
/// la suit part avec elle (« que ce soit nécessaire »), sinon une virgule orpheline sépare le
/// verbe de son attribut. Après un marqueur de discours (« Bon, euh, on y va ») ou contre un nom
/// propre possible (« Paul, euh, Marie »), une seule virgule reste.
fn virgules_hesitation_ok(js: &[Jeton], jc: &[Jeton], pas: &[Pas]) -> Result<(), String> {
    let mut vers = vec![None; js.len()];
    for p in pas.iter().filter(|p| matches!(p.op, Op::Egal | Op::Sub)) {
        vers[p.i] = Some(p.j);
    }
    let hesitation = |j: &Jeton| j.est_mot() && dans(HESITATIONS, &j.bas());
    for k in 1..js.len() {
        let gauche = &js[k - 1];
        if js[k].texte != "," || !gauche.est_mot() || hesitation(gauche) {
            continue;
        }
        let mut e = k + 1;
        while e < js.len() && (js[e].texte == "," || hesitation(&js[e])) {
            e += 1;
        }
        let groupe = &js[k..e];
        if e >= js.len() || !js[e].est_mot() || groupe.last().is_some_and(|j| j.texte != ",") || !groupe.iter().any(hesitation) {
            continue;
        }
        // Toutes les hésitations du groupe retirées, les deux mots gardés.
        if (k..e).any(|i| hesitation(&js[i]) && vers[i].is_some()) {
            continue;
        }
        let (Some(cg), Some(cd)) = (vers[k - 1], vers[e]) else { continue };
        if cd <= cg {
            continue;
        }
        let entre = &jc[cg + 1..cd];
        let une_virgule = matches!(entre, [v] if v.texte == ",");
        let garder = dans(MARQUEURS_DISCOURS, &gauche.bas()) || nom_propre_possible(gauche) || nom_propre_possible(&js[e]);
        if une_virgule && !garder {
            return Err(format!("virgule orpheline laissée après « {} » par l'hésitation retirée", gauche.texte));
        }
        if entre.is_empty() && garder {
            return Err(format!("virgule retirée après « {} » avec l'hésitation", gauche.texte));
        }
    }
    Ok(())
}

/// Mots retirés répétés à côté (« je je », « on va on va »), apostrophes comprises (« c'est
/// c'est »). Le retrait peut chevaucher les deux copies : dans « je vais je vais », retirer
/// « vais je » laisse aussi « je vais ».
fn est_doublon(js: &[Jeton], s: &Range<usize>, mots: &[String]) -> bool {
    if mots.is_empty() {
        return false;
    }
    let voisin = |it: &mut dyn Iterator<Item = &Jeton>, k: usize| -> Vec<String> {
        let mut v = Vec::new();
        for j in it {
            if v.len() == k {
                break;
            }
            if j.est_mot() {
                let b = j.bas();
                if !dans(HESITATIONS, &b) {
                    v.push(b);
                }
            } else if j.genre == Genre::Apos {
                v.push("'".into());
            } else if j.texte != "," {
                break;
            }
        }
        v
    };
    let k = mots.len();
    let mut avant = voisin(&mut js[..s.start].iter().rev(), k);
    avant.reverse();
    let apres = voisin(&mut js[s.end..].iter(), k);
    let premier_avant = voisin(&mut js[..s.start].iter().rev(), 1);
    let premier_apres = voisin(&mut js[s.end..].iter(), 1);
    let tous_pareils = mots.iter().all(|m| *m == mots[0]);
    // Chevauchement : les i dernières unités d'avant finissent le retrait, les k − i premières
    // d'après le commencent.
    let chevauche = (1..k).any(|i| {
        avant.len() >= i && apres.len() >= k - i && avant[avant.len() - i..] == mots[k - i..] && apres[..k - i] == mots[..k - i]
    });
    (tous_pareils && (premier_avant.first() == Some(&mots[0]) || premier_apres.first() == Some(&mots[0])))
        || avant == mots
        || apres == mots
        || chevauche
}

/// Ajout de « ne » ou « n' » à la position pos, devant pas, jamais, rien...
fn ajout_negation_ok(js: &[Jeton], pos: usize, cj: &[Jeton]) -> bool {
    let elide = match cj {
        [n] if n.bas() == "ne" => false,
        [n, a] if n.bas() == "n" && a.genre == Genre::Apos => true,
        _ => return false,
    };
    negation_ok(js, pos, elide)
}

/// « ne » (ou « n' » si elide) peut-il se placer devant js[pos] ? Il faut, dans l'ordre : des
/// pronoms compléments (au plus trois), un mot qui peut être un verbe, puis pas, jamais, rien,
/// personne, aucun, guère, ou « plus » suivi de l'un d'eux. « plus » seul est refusé : à l'oral,
/// « on a plus de temps » veut aussi dire « davantage ».
fn negation_ok(js: &[Jeton], pos: usize, elide: bool) -> bool {
    let Some(suivant) = js.get(pos).filter(|j| j.est_mot()) else { return false };
    if elide {
        let c = suivant.bas().chars().next().map(sans_accent);
        if !matches!(c, Some('a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'h')) {
            return false;
        }
    }
    if pos > 0 {
        let p = &js[pos - 1];
        if p.bas() == "ne" || (p.genre == Genre::Apos && pos > 1 && js[pos - 2].bas() == "n") {
            return false;
        }
    }
    let mut mots = Vec::new();
    for j in &js[pos..] {
        match j.genre {
            Genre::Mot => mots.push(j.bas()),
            Genre::Apos => continue,
            _ => break,
        }
    }
    let mut k = 0;
    while k < 3 && k < mots.len() && dans(CLITIQUES, &mots[k]) {
        k += 1;
    }
    let Some(verbe) = mots.get(k) else { return false };
    if dans(NON_VERBES, verbe)
        || dans(COMPLEMENTS_NE, verbe)
        || verbe.chars().any(|c| c.is_ascii_digit())
        || valeur_nombre(verbe).is_some()
    {
        return false;
    }
    // « pas mal » (beaucoup) et « pas à pas » ne sont pas des négations.
    if mots.get(k + 1).is_some_and(|m| m == "pas") && mots.get(k + 2).is_some_and(|m| dans(PAS_SANS_NEGATION, m)) {
        return false;
    }
    let sur = match mots.get(k + 1).map(String::as_str) {
        Some("plus") => mots.get(k + 2).is_some_and(|m| m != "pas" && dans(COMPLEMENTS_NE_SURS, m)),
        Some(m) => dans(COMPLEMENTS_NE_SURS, m),
        None => false,
    };
    if !sur {
        return false;
    }
    // « pas » est toujours négatif ; « jamais », « rien », « personne », « aucun » peuvent être
    // positifs dans une question, après un superlatif, « que », « si » ou « sans » (« le meilleur
    // film qu'on ait jamais vu », « plus que jamais »).
    if mots.get(k + 1).is_some_and(|m| m == "pas") {
        return true;
    }
    let coupe = |j: &Jeton| ponct_forte(&j.texte) || j.texte == "?";
    let debut = js[..pos].iter().rposition(coupe).map_or(0, |p| p + 1);
    let fin = js[pos..].iter().position(coupe).map_or(js.len(), |p| pos + p);
    let positif = js[debut..pos].iter().any(|j| j.est_mot() && dans(AVANT_NEGATION_POSITIVE, &j.bas()));
    let question = js.get(fin).is_some_and(|j| j.texte == "?");
    !positif && !question
}

/// « j'ai pas » → « je n'ai pas », « c'est pas » → « ce n'est pas » : l'élision défaite pour
/// placer « n' », avec les mêmes conditions que l'ajout de « ne ».
fn negation_sur_elision(ctx: &Ctx, s: &Range<usize>, c: &Range<usize>) -> bool {
    let (sj, cj) = (&ctx.js[s.clone()], &ctx.jc[c.clone()]);
    let ([e], [plein, n]) = (sj, cj) else { return false };
    let attendu = match e.bas().as_str() {
        "j" => "je",
        "c" => "ce",
        _ => return false,
    };
    let apos = |js: &[Jeton], k: usize| js.get(k).is_some_and(|j| j.genre == Genre::Apos);
    e.est_mot()
        && plein.bas() == attendu
        && n.bas() == "n"
        && apos(ctx.js, s.end)
        && apos(ctx.jc, c.end)
        && negation_ok(ctx.js, s.end + 1, true)
}

/// « le ami » → « l'ami », « si il » → « s'il » : seules les élisions de la liste.
fn elision_ok(sj: &[Jeton], cj: &[Jeton]) -> bool {
    fn mots(js: &[Jeton]) -> Option<Vec<(String, bool)>> {
        let mut v: Vec<(String, bool)> = Vec::new();
        for j in js {
            match j.genre {
                Genre::Mot => v.push((j.bas(), false)),
                Genre::Apos => match v.last_mut() {
                    Some(d) if !d.1 => d.1 = true,
                    _ => return None,
                },
                _ => return None,
            }
        }
        Some(v)
    }
    let (Some(a), Some(b)) = (mots(sj), mots(cj)) else { return false };
    if a.len() != b.len() || a == b {
        return false;
    }
    a.iter().zip(&b).all(|(x, y)| {
        if x == y {
            return true;
        }
        if x.1 == y.1 {
            return false;
        }
        // Seul l'ajout d'une élision est permis : la retirer casse le mot (« ceux d'hier » →
        // « ceux de hier »).
        if x.1 {
            return false;
        }
        ELISIONS.iter().any(|(e, p)| *e == y.0 && p.contains(&x.0.as_str()))
    })
}

/// Mot qui précède le jeton k (par-dessus une apostrophe : « d'ou » → « d »), en minuscules.
fn mot_avant(js: &[Jeton], k: usize) -> Option<String> {
    let p = k.checked_sub(1)?;
    let p = if js[p].genre == Genre::Apos { p.checked_sub(1)? } else { p };
    js.get(p).filter(|j| j.est_mot()).map(Jeton::bas)
}

/// Position du mot qui précède le jeton k (par-dessus une apostrophe).
fn idx_mot_avant(js: &[Jeton], k: usize) -> Option<usize> {
    let p = k.checked_sub(1)?;
    let p = if js[p].genre == Genre::Apos { p.checked_sub(1)? } else { p };
    js[p].est_mot().then_some(p)
}

/// Le mot k ouvre-t-il une proposition : rien ou une ponctuation avant lui, ou une conjonction
/// de [`AVANT_SUJET`] (« et il », « s'il ») ?
fn ouvre_proposition(js: &[Jeton], k: usize) -> bool {
    let Some(p) = k.checked_sub(1) else { return true };
    match js[p].genre {
        Genre::Ponct => true,
        Genre::Trait => false,
        _ => idx_mot_avant(js, k).is_some_and(|q| dans(AVANT_SUJET, &js[q].bas())),
    }
}

/// Le pronom sujet qui commande le mot k : par-dessus au plus trois pronoms compléments ou
/// « ne » (« il ne le lui a », « on se voit »), et seulement s'il ouvre la proposition.
fn sujet_avant(js: &[Jeton], k: usize) -> Option<String> {
    let mut cur = k;
    for _ in 0..4 {
        let p = idx_mot_avant(js, cur)?;
        let m = js[p].bas();
        if dans(SUJETS, &m) && ouvre_proposition(js, p) {
            return Some(m);
        }
        if !(dans(CLITIQUES, &m) || m == "ne" || m == "n") {
            return None;
        }
        cur = p;
    }
    None
}

/// Le mot v est-il un verbe conjugué, commandé par un pronom sujet qui ouvre la proposition
/// (« on se voit », « j'arrive », « il habite ») ? Après lui, « a » ne peut pas être le verbe
/// avoir : deux verbes conjugués ne se suivent pas.
fn verbe_apres_sujet(js: &[Jeton], v: usize) -> bool {
    let j = &js[v];
    let m = j.bas();
    const NI_VERBE: &[&str] = &["même", "mêmes", "seul", "seule", "seuls", "seules", "aussi", "non", "tous", "toutes"];
    if !j.est_mot()
        || dans(SUJETS, &m)
        || dans(CLITIQUES, &m)
        || dans(NON_VERBES, &m)
        || dans(NI_VERBE, &m)
        || dans(HESITATIONS, &m)
        || dans(DATES_UNITES, &m)
        || m.chars().any(|c| c.is_ascii_digit())
        || valeur_nombre(&m).is_some()
        || (majuscule_initiale(&j.texte) && !j.debut_phrase)
    {
        return false;
    }
    sujet_avant(js, v).is_some()
}

/// Mot qui suit le jeton k, s'il en suit un directement.
fn mot_apres(js: &[Jeton], k: usize) -> Option<String> {
    js.get(k + 1).filter(|j| j.est_mot()).map(Jeton::bas)
}

/// Le jeton k est suivi de la fin du texte ou d'une ponctuation (pas d'un mot ni d'un trait).
fn suivi_de_ponct(js: &[Jeton], k: usize) -> bool {
    js.get(k + 1).map_or(true, |j| j.genre == Genre::Ponct)
}

/// Un mot remplacé par un autre : casse, accent ou finale.
fn typer_paire(ctx: &Ctx, si: usize, ci: usize) -> Result<TypeEdition, String> {
    let (s, c) = (&ctx.js[si], &ctx.jc[ci]);
    let (ls, lc) = (s.bas(), c.bas());
    let refus = || format!("« {} » → « {} » : écart hors liste blanche", s.texte, c.texte);
    if ls == lc {
        if majuscule_initiale(&s.texte) && !majuscule_initiale(&c.texte) && !dans(COMMUNS, &ls) {
            return Err(format!("minuscule sur le nom propre « {} »", s.texte));
        }
        // Seulement tout en minuscules, une majuscule initiale, la casse du vocabulaire, ou un
        // sigle courant en capitales (« ok » → « OK ») : pas de « vieNs ».
        let sigle = dans(SIGLES, &lc) && c.texte == c.texte.to_uppercase();
        if c.texte != lc && c.texte != capitaliser(&lc) && !ctx.vocab.est_mot_affiche(&c.texte) && !sigle {
            return Err(format!("« {} » → « {} » : casse mal formée", s.texte, c.texte));
        }
        // Vers la casse d'une forme du vocabulaire (« CUDA », « SEO », « GitHub », « Signal »),
        // autre que la seule majuscule de tête d'un mot en minuscules : aux règles de la passe
        // (voir [`casse_du_vocab`]), en tête de phrase comme ailleurs, que le mot ait déjà une
        // capitale ou non. « Cuda est une tante. » → « CUDA est une tante. », « Mme Seo » →
        // « Mme SEO », « LE MALT » → « LE Malt » : refusés (un nom, des mots courants).
        let tete_seule = c.debut_phrase && s.texte == ls && c.texte == capitaliser(&lc);
        if c.texte != lc && !tete_seule && !sigle && ctx.vocab.est_mot_affiche(&c.texte) && !casse_du_vocab(ctx, si, ci) {
            return Err(format!("« {} » → « {} » : casse du vocabulaire hors règles (peut-être un nom ou un mot courant)", s.texte, c.texte));
        }
        // Une majuscule mise hors tête de phrase, avec ou sans déterminant : un mot courant devient
        // un nom propre (« le mistral » → « le Mistral », « je reviens vite » → « Vite », « pas de
        // signal » → « Signal »). Sauf un sigle, ou la casse sûre d'une forme du vocabulaire
        // (« NVIDIA », « GitHub », « windows 11 », « claude code » : voir [`casse_du_vocab`]).
        // « Radeon » reste refusé (on ne peut pas l'écarter de « Mistral »).
        if majuscule_initiale(&c.texte) && !majuscule_initiale(&s.texte) && !c.debut_phrase && !sigle && !casse_du_vocab(ctx, si, ci) {
            return Err(format!("« {} » → « {} » : majuscule sur un mot peut-être courant", s.texte, c.texte));
        }
        return Ok(TypeEdition::Casse);
    }
    if ctx.vocab.est_mot(&lc) {
        return Err(format!("« {} » → « {} » : vers le vocabulaire depuis un mot trop éloigné", s.texte, c.texte));
    }
    // Accords d'avoir qu'aucune autre lecture ne permet : « tu a » → « tu as », « ils l'on vu »
    // → « ils l'ont vu » (après « ils » ou « elles » sujets, « on » ne peut pas être le pronom).
    if s.texte == ls && c.texte == lc {
        let sujet = sujet_avant(ctx.js, si);
        if ls == "a" && lc == "as" && sujet.as_deref() == Some("tu") {
            return Ok(TypeEdition::Finale);
        }
        if ls == "on" && lc == "ont" && matches!(sujet.as_deref(), Some("ils" | "elles")) {
            return Ok(TypeEdition::Finale);
        }
    }
    if sans_accents(&ls) == sans_accents(&lc) {
        accent_ok(ctx, si, ci)?;
        return Ok(TypeEdition::Accent);
    }
    // Une finale sur un mot à majuscule peut changer une personne (« Louis » → « Louise »).
    if majuscule_initiale(&s.texte) || majuscule_initiale(&c.texte) {
        return Err(format!("« {} » → « {} » : finale sur un nom propre possible", s.texte, c.texte));
    }
    if finale_ok(ctx, si, ci) {
        return Ok(TypeEdition::Finale);
    }
    Err(refus())
}

/// À partir du jeton k : verbe de lieu, trait, (« t », trait,) pronom sujet, puis « ? »
/// (« est-il ? », « va-t-elle ? »).
fn question_lieu_inversee(js: &[Jeton], k: usize) -> bool {
    let Some(v) = js.get(k).filter(|j| j.est_mot()) else { return false };
    if !dans(VERBES_LIEU, &v.bas()) || js.get(k + 1).map(|j| j.genre) != Some(Genre::Trait) {
        return false;
    }
    let mut p = k + 2;
    if js.get(p).is_some_and(|j| j.bas() == "t") && js.get(p + 1).map(|j| j.genre) == Some(Genre::Trait) {
        p += 2;
    }
    js.get(p).is_some_and(|j| j.est_mot() && dans(SUJETS, &j.bas())) && js.get(p + 1).is_some_and(|j| j.texte == "?")
}

/// Le mot (ou son singulier) est-il dans la liste des accents qui changent le mot ?
fn accent_risque(m: &str) -> bool {
    dans(ACCENTS_RISQUES, m)
        || ((m.ends_with('s') || m.ends_with('x')) && m.len() > 1 && dans(ACCENTS_RISQUES, &m[..m.len() - 1]))
}

/// Paires de la liste fermée (a/à, ou/où, la/là, sur/sûr…) : Some(accepté ?) si la paire en fait
/// partie. Un seul sens, et seulement dans un contexte qui lève le doute ; sinon refus.
fn accent_ferme_ok(ctx: &Ctx, si: usize, ci: usize) -> Option<bool> {
    let (a, b) = (ctx.js[si].bas(), ctx.jc[ci].bas());
    if !ACCENTS_PERMIS.iter().any(|(x, y)| (*x == a && *y == b) || (*x == b && *y == a)) {
        return None;
    }
    // Le mot d'avant doit rester le même, aux accents près ; on lit sa forme corrigée
    // (« il etait la » → « il était là »).
    let avant = mot_avant(ctx.jc, ci);
    if mot_avant(ctx.js, si).map(|m| sans_accents(&m)) != avant.as_deref().map(sans_accents) {
        return Some(false);
    }
    let av = avant.as_deref().unwrap_or("");
    let apres = mot_apres(ctx.js, si);
    let ap = apres.as_deref().unwrap_or("");
    let ponct_apres = suivi_de_ponct(ctx.js, si) && suivi_de_ponct(ctx.jc, ci);
    let fin_apres = ponct_apres
        && [ctx.js.get(si + 1), ctx.jc.get(ci + 1)]
            .iter()
            .all(|j| j.map_or(true, |j| matches!(j.texte.as_str(), "?" | "!" | "…") || j.texte.chars().all(|c| c == '.')));
    const ETRE_SEUL: &[&str] = &["est", "suis", "es", "sommes", "êtes", "sont", "était", "étais", "étaient", "sera", "être", "été"];
    let v = idx_mot_avant(ctx.js, si);
    let ok = match (a.as_str(), b.as_str()) {
        ("a", "à") => {
            // Devant un participe ou « raison », « faim »…, « a » est le verbe avoir, quel que
            // soit le mot d'avant (« le reste a été vendu », « celui qui parle a raison »).
            let avoir_apres = dans(APRES_A_AVOIR, ap) || (ap != "côté" && ["é", "ée", "és", "ées"].iter().any(|f| ap.ends_with(f)));
            let virgule_avant = si > 0 && ctx.js[si - 1].texte == ",";
            let salut = (dans(DATES_UNITES, ap) || matches!(ap, "bientôt" | "plus")) && suivi_de_ponct(ctx.js, si + 1);
            // Infinitif après un verbe modal, participe après être ou avoir (voir lexique).
            let avant_v = v.and_then(|v| mot_avant(ctx.js, v));
            let inf = dans(INFINITIFS_AVANT_A, av) && avant_v.as_deref().is_some_and(|m| dans(MODAUX, m));
            let part = dans(PARTICIPES_AVANT_A, av) && avant_v.as_deref().is_some_and(|m| dans(ETRE, m) || dans(AVOIR, m));
            // « mise a jour », « mettre a jour » : liste fermée, « a » n'y est jamais avoir.
            let a_jour = ap == "jour" && dans(AVANT_A_JOUR, av);
            (!avoir_apres && (dans(AVANT_A_PREPOSITION, av) || inf || part || a_jour || v.is_some_and(|v| verbe_apres_sujet(ctx.js, v))))
                || (avant.is_none() && ctx.js[si].debut_phrase && (dans(DATES_UNITES, ap) || ap == "bientôt"))
                || (avant.is_none() && virgule_avant && salut)
        }
        ("à", "a") => sujet_avant(ctx.js, si).is_some_and(|s| dans(AVANT_A_VERBE, &s)),
        ("ou", "où") => {
            // « ou ? » en fin de question n'est « où ? » qu'après un verbe de lieu commandé par un
            // sujet (« tu vas ou ? ») : « c'est vrai ou ? » veut dire « ou quoi ? ».
            let sujet_lieu = v.is_some_and(|v| {
                dans(VERBES_LIEU, av)
                    && (sujet_avant(ctx.js, v).is_some()
                        || idx_mot_avant(ctx.js, v)
                            .is_some_and(|p| matches!(ctx.js[p].bas().as_str(), "c" | "ça" | "cela") && ouvre_proposition(ctx.js, p)))
            });
            // « je sais ou il habite », « je me demande ou tu vas » : après savoir, demander,
            // ignorer conjugués, devant un autre pronom sujet (« je sais ou je… » reste ambigu).
            // Le verbe qui suit doit être un verbe de lieu en fin de proposition : « tu demandes
            // ou je décide », « il sait ou elle ment » sont des alternatives.
            let lieu_ensuite = mot_apres(ctx.js, si + 1).is_some_and(|m| dans(VERBES_LIEU, &m)) && suivi_de_ponct(ctx.js, si + 2);
            let interrogatif = dans(VERBES_OU_INTERROGATIF, av)
                && dans(SUJETS, ap)
                && lieu_ensuite
                && v.and_then(|v| sujet_avant(ctx.js, v)).is_some_and(|s| s != ap);
            // « Ou est-il ? », « Ou vas-tu ? » : en tête, un verbe de lieu inversé, puis « ? ».
            // Seulement en tête du texte : après une virgule ou une autre question, « ou » peut
            // ouvrir une alternative (« tu restes, ou vas-tu ? »).
            let question = si == 0 && question_lieu_inversee(ctx.js, si + 1);
            (fin_apres && sujet_lieu) || matches!(av, "d" | "par") || interrogatif || question
        }
        ("la", "là") => ponct_apres && (dans(ETRE_SEUL, av) || av == "par"),
        ("sur", "sûr") => {
            (av == "bien" && (suivi_de_ponct(ctx.js, si) || matches!(ap, "que" | "qu" | "je" | "j" | "tu" | "il" | "on" | "ils")))
                || (dans(ETRE, av) && matches!(ap, "que" | "qu"))
        }
        ("sure", "sûre") | ("surs", "sûrs") => dans(ETRE, av) && matches!(ap, "que" | "qu" | "de" | "d"),
        ("mur", "mûr") => dans(ETRE, av) && ponct_apres,
        // dû/du, et tout retrait d'accent (où → ou, là → la, sûr → sur…) : refusés.
        _ => false,
    };
    Some(ok)
}

fn accent_ok(ctx: &Ctx, si: usize, ci: usize) -> Result<(), String> {
    let (a, b) = (ctx.js[si].bas(), ctx.jc[ci].bas());
    // Dans une locution figée à traits d'union (« vis a vis » → « vis-à-vis »).
    if locution_figee(ctx.jc, ci) && ACCENTS_PERMIS.iter().any(|(x, y)| *x == a && *y == b) {
        return Ok(());
    }
    if let Some(ok) = accent_ferme_ok(ctx, si, ci) {
        return if ok { Ok(()) } else { Err(format!("« {a} » → « {b} » : accent qui change le mot ici")) };
    }
    if accent_risque(&a) || accent_risque(&b) {
        return Err(format!("« {a} » → « {b} » : accent qui change le mot"));
    }
    let (va, vb): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    // Seulement des accents ajoutés sur des lettres qui n'en avaient pas (« pécheur » →
    // « pêcheur », « côte » → « cote » sont d'autres mots).
    if va.iter().zip(&vb).any(|(x, y)| x != y && *x != sans_accent(*x)) {
        return Err(format!("« {a} » → « {b} » : accent retiré ou changé"));
    }
    // Un circonflexe ajouté fait souvent un autre mot (« tacher » → « tâcher », « croit » →
    // « croît », « pale » → « pâle », « baille » → « bâille ») : refusé hors liste fermée.
    // Seuls passent les mots dont la forme sans accent n'existe pas (« etre », « fenetre »).
    if va.iter().zip(&vb).any(|(x, y)| x != y && matches!(y, 'â' | 'ê' | 'î' | 'ô' | 'û')) && !circonflexe_sur(&b) {
        return Err(format!("« {a} » → « {b} » : circonflexe qui peut changer le mot"));
    }
    // « re- » → « ré- » change le verbe devant une consonne (« repartir » → « répartir »,
    // « reformer » → « réformer ») ; devant une voyelle, « re » n'est pas un préfixe à part
    // (« reunion » → « réunion », « reussir » → « réussir »).
    let voyelle_apres_re = va.get(2).is_some_and(|c| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u'));
    if a.starts_with("re") && b.starts_with("ré") && !voyelle_apres_re && !re_accent_sur(&b) {
        return Err(format!("« {a} » → « {b} » : préfixe re-/ré- qui change le mot"));
    }
    // Fin du mot sans ses consonnes muettes (s, x, z, t, n).
    let mut fin = va.len();
    while fin > 1 && matches!(sans_accent(va[fin - 1]), 's' | 'x' | 'z' | 't' | 'n') {
        fin -= 1;
    }
    for k in 0..va.len().min(vb.len()) {
        if va[k] != vb[k] && k + 1 >= fin && ((va[k] == 'é') != (vb[k] == 'é')) {
            return Err(format!("« {a} » → « {b} » : finale qui s'entend"));
        }
    }
    Ok(())
}

/// Le mot (au singulier, au féminin) est-il un circonflexe sans jumeau sans accent ?
fn circonflexe_sur(m: &str) -> bool {
    let mut formes = vec![m];
    for f in ["s", "x", "e", "es"] {
        if let Some(r) = m.strip_suffix(f) {
            formes.push(r);
        }
    }
    formes.iter().any(|f| dans(CIRCONFLEXES_SURS, f))
}

fn re_accent_sur(m: &str) -> bool {
    dans(RE_ACCENT_SURS, m) || m.strip_suffix('s').is_some_and(|r| dans(RE_ACCENT_SURS, r))
}

/// Le mot marque-t-il un pluriel devant un nom (les, des, deux, 3…) ?
fn marque_pluriel(m: &str) -> bool {
    if dans(PLURIELS, m) {
        return true;
    }
    if let Ok(n) = m.parse::<u64>() {
        return n >= 2;
    }
    valeur_nombre(m).and_then(|v| v.parse::<u64>().ok()).is_some_and(|n| n >= 2)
}

/// Accord sur le même radical exact (au moins 3 lettres), finales homophones, dans un contexte
/// qui l'impose. Refusés : genre (« voisin » → « voisine », « amis » → « amies »), futur ↔
/// conditionnel (« -rai » → « -rais »), « s » retiré, « s » ajouté sans déterminant pluriel
/// (« cour » → « cours »), mots outils (« leur » → « leurs »).
fn finale_ok(ctx: &Ctx, si: usize, ci: usize) -> bool {
    let (a, b) = (ctx.js[si].bas(), ctx.jc[ci].bas());
    if !a.chars().all(char::is_alphabetic) || !b.chars().all(char::is_alphabetic) {
        return false;
    }
    if a == "leur" && b == "leurs" {
        return leur_pluriel_ok(ctx, si, ci);
    }
    if accent_risque(&a) || accent_risque(&b) || dans(MOTS_OUTILS, &a) || dans(MOTS_OUTILS, &b) {
        return false;
    }
    let (avant_s, avant_c) = (mot_avant(ctx.js, si), mot_avant(ctx.jc, ci));
    let av_c = avant_c.as_deref().unwrap_or("");
    let meme_avant = avant_s.is_some() && avant_s == avant_c;
    // Un déterminant pluriel juste avant, qui n'est pas un pronom complément (« je les
    // appellerai » : « les » y est un pronom, le verbe ne s'accorde pas avec lui).
    let det = idx_mot_avant(ctx.jc, ci);
    // (Seulement si la marque elle-même peut être un pronom : « les deux chat » reste un pluriel.)
    let det_pronom = det.is_some_and(|d| dans(CLITIQUES, &ctx.jc[d].bas()))
        && det
            .and_then(|d| idx_mot_avant(ctx.jc, d))
            .is_some_and(|p| { let m = ctx.jc[p].bas(); dans(SUJETS, &m) || dans(CLITIQUES, &m) || m == "ne" || m == "n" });
    let pluriel = meme_avant && marque_pluriel(av_c) && !det_pronom;
    let tu = meme_avant && av_c == "tu";
    // Sujet nom au pluriel en tête de proposition (« les enfants mangent »), pas un complément du
    // nom (« le père des enfants arrive » : le sujet reste « le père »).
    let nom_pluriel = det.is_some_and(|n| {
        let nom = ctx.jc[n].bas();
        (nom.ends_with('s') || nom.ends_with('x'))
            && !dans(MOTS_OUTILS, &nom)
            && idx_mot_avant(ctx.jc, n).is_some_and(|d| marque_pluriel(&ctx.jc[d].bas()) && ouvre_proposition(ctx.jc, d))
    }) || (meme_avant && groupe_sujet(ctx.js, si).is_some_and(|g| g.pluriel));
    // Verbe à l'infinitif après un verbe de [`MODAUX`], directement ou par-dessus un pronom
    // complément (« nous allons la présenter », « vous pouvez m'envoyer »).
    let apres_modal = meme_avant
        && (dans(MODAUX, av_c)
            || (dans(CLITIQUES, av_c)
                && det.and_then(|d| mot_avant(ctx.jc, d)).is_some_and(|m| dans(MODAUX, &m))
                && idx_mot_avant(ctx.js, si).and_then(|d| mot_avant(ctx.js, d)) == det.and_then(|d| mot_avant(ctx.jc, d))));
    let (va, vb): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut p = 0;
    while p < va.len() && p < vb.len() && va[p] == vb[p] {
        p += 1;
    }
    if accord_participe(ctx, si, ci, &a, &b) || epithete_ok(ctx, si, ci, &a, &b) {
        return true;
    }
    // « tu va » → « tu vas » : le « s » de la 2e personne, même sur un verbe court.
    if tu && b.len() == a.len() + 1 && b.starts_with(a.as_str()) && b.ends_with('s') && !a.ends_with("ai") {
        return true;
    }
    // « était » → « étaient », « avait » → « avaient » après un sujet pluriel (radical court).
    if nom_pluriel && a.chars().count() >= 5 && a.strip_suffix("ait").is_some_and(|r| b.strip_suffix("aient") == Some(r)) {
        return true;
    }
    const E_FERME: &[&str] = &["é", "er"];
    const IMPARFAIT: &[&str] = &["ais", "ait", "aient"];
    (3..=p).rev().any(|q| {
        let ea: String = va[q..].iter().collect();
        let eb: String = vb[q..].iter().collect();
        if ea == eb {
            return false;
        }
        // « é » ↔ « er » change le mot (participe, infinitif, nom : « le marché », « le dîner ») :
        // seulement dans un contexte qui l'impose. « er » → « é » juste après l'auxiliaire avoir
        // (« il a manger » → « mangé » ; « a » commandé par un pronom sujet, sinon c'est peut-être
        // « à » : « un gâteau a manger ») ; « é » → « er » juste après un verbe qui ne se suit que
        // d'un infinitif (« je vais mangé » → « manger »). Après être, voir [`accord_participe`].
        if dans(E_FERME, &ea) && dans(E_FERME, &eb) {
            return meme_avant
                && if eb == "é" {
                    dans(AVOIR, av_c) && (av_c != "a" || det.is_some_and(|d| sujet_avant(ctx.jc, d).is_some()))
                } else {
                    apres_modal
                };
        }
        // « -ez » seulement vers lui, après « vous » sujet (« vous mangé » → « vous mangez ») :
        // sinon un impératif deviendrait un participe (« arrêtez » → « arrêté »), ou un infinitif
        // après un pronom complément un présent (« il va vous manger »).
        if ea == "ez" && eb == "er" {
            return apres_modal;
        }
        if ea == "ez" || eb == "ez" {
            return eb == "ez"
                && dans(E_FERME, &ea)
                && meme_avant
                && av_c == "vous"
                && det.is_some_and(|d| ouvre_proposition(ctx.jc, d));
        }
        // L'imparfait suit son pronom sujet, juste avant (« elles parlait » → « parlaient »).
        if dans(IMPARFAIT, &ea) && dans(IMPARFAIT, &eb) {
            return (meme_avant
                && match eb.as_str() {
                    "aient" => matches!(av_c, "ils" | "elles"),
                    "ait" => matches!(av_c, "il" | "elle" | "on"),
                    _ => matches!(av_c, "je" | "j" | "tu"),
                })
                || (ea == "ait" && eb == "aient" && nom_pluriel);
        }
        match (ea.as_str(), eb.as_str()) {
            // Jamais sur une finale en « -ai » (futur → conditionnel : « finirai » → « finirais »).
            ("", "s") => !a.ends_with("ai") && (pluriel || tu),
            ("", "x") => pluriel,
            ("e", "es") => pluriel || tu,
            ("e", "ent") => (meme_avant && matches!(av_c, "ils" | "elles")) || nom_pluriel,
            ("ent", "e") => meme_avant && matches!(av_c, "il" | "elle" | "on" | "je"),
            ("es", "e") => meme_avant && matches!(av_c, "il" | "elle" | "on" | "je"),
            // Consonne finale muette qui suit le sujet (« je peut » → « je peux », « je fait » →
            // « je fais », « il lis » → « il lit »).
            ("t", "x") | ("t", "s") => meme_avant && matches!(av_c, "je" | "j" | "tu"),
            ("s", "t") | ("x", "t") => {
                (meme_avant && matches!(av_c, "il" | "elle" | "on"))
                    // « j'ai fais » → « j'ai fait » : participe en -it après avoir.
                    || (ea == "s" && meme_avant && dans(AVOIR, av_c) && ["ais", "dis", "uis", "cris"].iter().any(|f| a.ends_with(f)))
            }
            _ => false,
        }
    })
}

/// Épithète accordée au nom pluriel qui la précède, lui-même juste après un déterminant pluriel
/// qui ouvre la proposition ou ne suit pas une préposition (« les tests unitaire » →
/// « unitaires », « les branches fusionné hier » → « fusionnées ») : participe passé (genre du
/// nom s'il se lit, sinon inchangé) ou adjectif à finale épicène de [`SUFFIXES_ADJECTIFS`]
/// (« s » seul). Jamais après « des » ou « aux » dans un complément (« la liste des fichiers
/// modifié » : la liste ou les fichiers ?).
fn epithete_ok(ctx: &Ctx, si: usize, ci: usize, a: &str, b: &str) -> bool {
    let (js, jc) = (ctx.js, ctx.jc);
    let (Some(ns), Some(nc)) = (idx_mot_avant(js, si), idx_mot_avant(jc, ci)) else { return false };
    let (Some(ds), Some(dc)) = (idx_mot_avant(js, ns), idx_mot_avant(jc, nc)) else { return false };
    if js[ns].texte != jc[nc].texte || js[ds].texte != jc[dc].texte || ns + 1 != si || ds + 1 != ns {
        return false;
    }
    let nom = js[ns].bas();
    let det = js[ds].bas();
    if js[ns].texte != nom
        || !nom.chars().all(char::is_alphabetic)
        || nom.chars().count() < 3
        || !(nom.ends_with('s') || nom.ends_with('x'))
        || dans(MOTS_OUTILS, &nom)
        || dans(SUJETS, &nom)
        || !dans(PLURIELS, &det)
    {
        return false;
    }
    let ouvre = ouvre_proposition(js, ds);
    if matches!(det.as_str(), "des" | "aux") && !ouvre {
        return false;
    }
    if idx_mot_avant(js, ds).is_some_and(|p| dans(PREPOSITIONS, &js[p].bas()) || dans(SUJETS, &js[p].bas()) || dans(CLITIQUES, &js[p].bas())) {
        return false;
    }
    if let (Some((ra, ba, fa, pa)), Some((rb, bb, fb, pb))) = (participe(a), participe(b)) {
        if ra == rb && ba == bb && ba != "er" && ra.chars().count() >= 2 && !pa && pb {
            return if nom_feminin_probable(&nom) { fb } else { fb == fa };
        }
        return false;
    }
    b.len() == a.len() + 1 && b.starts_with(a) && b.ends_with('s') && SUFFIXES_ADJECTIFS.iter().any(|f| a.ends_with(f))
}

/// « leur » → « leurs » devant un nom pluriel resté le même (« je vois leur chiens ») : jamais
/// quand « leur » est un pronom (après un sujet, un pronom complément, « ne », un trait d'union
/// ou un verbe suivi d'infinitif : « je leur dis », « dis-leur », « je vais leur… »).
fn leur_pluriel_ok(ctx: &Ctx, si: usize, ci: usize) -> bool {
    let (Some(n), Some(m)) = (ctx.js.get(si + 1), ctx.jc.get(ci + 1)) else { return false };
    let nom = n.bas();
    if !n.est_mot()
        || !m.est_mot()
        || n.texte != m.texte
        || !(nom.ends_with('s') || nom.ends_with('x'))
        || nom.chars().count() < 3
        || !nom.chars().all(char::is_alphabetic)
        || dans(MOTS_OUTILS, &nom)
        || majuscule_initiale(&n.texte)
    {
        return false;
    }
    if si > 0 && ctx.js[si - 1].genre == Genre::Trait {
        return false;
    }
    match mot_avant(ctx.js, si) {
        Some(p) => !(dans(SUJETS, &p) || dans(CLITIQUES, &p) || p == "ne" || p == "n" || dans(MODAUX, &p)),
        None => true,
    }
}

/// Le nom a-t-il l'air féminin (finale ou liste) ? Sert à refuser un participe mis au masculin
/// pluriel (« les filles sont arrivés ») ; un nom non reconnu garde le masculin par défaut.
fn nom_feminin_probable(nom: &str) -> bool {
    let sg = nom.strip_suffix('s').or_else(|| nom.strip_suffix('x')).unwrap_or(nom);
    dans(FEMININS, sg) || dans(FEMININS, nom) || SUFFIXES_FEMININS.iter().any(|f| sg.ends_with(f))
}

/// Découpe un participe : (radical, base é/i/u, féminin, pluriel). « er » vaut « é » mal écrit.
fn participe(m: &str) -> Option<(&str, &'static str, bool, bool)> {
    if let Some(r) = m.strip_suffix("er") {
        return Some((r, "er", false, false));
    }
    let (r, pl) = m.strip_suffix('s').map_or((m, false), |r| (r, true));
    let (r, fe) = r.strip_suffix('e').map_or((r, false), |r| (r, true));
    for base in ["é", "i", "u"] {
        if let Some(rad) = r.strip_suffix(base) {
            return Some((rad, base, fe, pl));
        }
    }
    // « plaint », « joint », « fait », « écrit » (participes en -it, -int).
    if r.ends_with("it") || r.ends_with("int") {
        return Some((&r[..r.len() - 1], "t", fe, pl));
    }
    None
}

/// Le mot avant le participe k, par-dessus au plus deux adverbes (« ne sont pas définis », « est
/// très demandée »).
fn aux_avant(js: &[Jeton], k: usize) -> Option<usize> {
    let mut p = idx_mot_avant(js, k)?;
    for _ in 0..2 {
        if !dans(ADVERBES_PARTICIPE, &js[p].bas()) {
            break;
        }
        p = idx_mot_avant(js, p)?;
    }
    Some(p)
}

/// Genre (s'il est sûr) et nombre d'un groupe nominal.
struct GroupeNominal {
    feminin: Option<bool>,
    pluriel: bool,
}

const PREPOSITIONS: &[&str] = &[
    "de", "d", "du", "des", "à", "a", "au", "aux", "en", "sur", "dans", "pour", "avec", "par", "sans", "sous", "chez",
    "entre", "vers", "contre",
];

/// Analyse les mots idx (positions dans js) comme « déterminant (nombre) nom (complément) », le
/// complément étant « de/d'/du/des/en (déterminant) nom (adjectif) ». Tout en minuscules (le
/// déterminant en tête de phrase excepté), sans nom propre, pronom ni mot outil à la place du nom.
fn analyser_groupe(js: &[Jeton], idx: &[usize]) -> Option<GroupeNominal> {
    let w = |i: usize| js[idx[i]].bas();
    for (i, &k) in idx.iter().enumerate() {
        let j = &js[k];
        if !j.texte.chars().all(char::is_alphabetic) || (j.texte != j.bas() && !(i == 0 && j.debut_phrase)) {
            return None;
        }
    }
    if idx.len() < 2 {
        return None;
    }
    let det = w(0);
    let nombre = |m: &str| valeur_nombre(m).is_some();
    let det_pluriel = marque_pluriel(&det) && (dans(PLURIELS, &det) || nombre(&det));
    let det_singulier = dans(DET_FEMININ, &det) || dans(DET_MASCULIN, &det) || dans(DET_POSSESSIF_M, &det) || matches!(det.as_str(), "l" | "notre" | "votre" | "leur");
    if !det_pluriel && !det_singulier {
        return None;
    }
    let mut h = 1;
    if det_pluriel && !nombre(&det) && idx.len() > 2 && nombre(&w(1)) && w(1) != "un" && w(1) != "une" {
        h = 2;
    }
    let tete = w(h);
    let nom_ok = |m: &str| {
        m.chars().count() >= 3
            && !dans(MOTS_OUTILS, m)
            && !dans(SUJETS, m)
            && !dans(CLITIQUES, m)
            && !dans(NON_VERBES, m)
            && !dans(HESITATIONS, m)
            && !nombre(m)
    };
    if !nom_ok(&tete) {
        return None;
    }
    if det_pluriel && !(tete.ends_with('s') || tete.ends_with('x')) {
        return None;
    }
    // Complément du nom.
    let reste: Vec<String> = (h + 1..idx.len()).map(w).collect();
    if !reste.is_empty() {
        if !matches!(reste[0].as_str(), "de" | "d" | "du" | "des" | "en") || reste.len() > 4 {
            return None;
        }
        let mut r = 1;
        if matches!(reste[0].as_str(), "de" | "d" | "en") && reste.get(1).is_some_and(|m| matches!(m.as_str(), "le" | "la" | "les" | "l" | "un" | "une")) {
            r = 2;
        }
        let suite = &reste[r..];
        let adjectif_ok = |m: &str| !dans(MOTS_OUTILS, m) && !dans(SUJETS, m) && !dans(CLITIQUES, m) && !dans(HESITATIONS, m);
        if suite.is_empty() || suite.len() > 2 || !nom_ok(&suite[0]) || !suite[1..].iter().all(|m| adjectif_ok(m)) {
            return None;
        }
    }
    let voyelle = tete.chars().next().map(sans_accent).is_some_and(|c| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'h'));
    let feminin = if dans(DET_FEMININ, &det) {
        Some(true)
    } else if dans(DET_MASCULIN, &det) || (dans(DET_POSSESSIF_M, &det) && !voyelle) {
        Some(false)
    } else if nom_feminin_probable(&tete) {
        Some(true)
    } else {
        None
    };
    Some(GroupeNominal { feminin, pluriel: det_pluriel })
}

/// Groupe nominal sujet qui finit juste avant le mot k (par-dessus « ne », « se ») et ouvre la
/// proposition (« les réunions de la semaine dernière était », « la mise en production est »).
fn groupe_sujet(js: &[Jeton], k: usize) -> Option<GroupeNominal> {
    let mut fin = k;
    for _ in 0..2 {
        let p = idx_mot_avant(js, fin)?;
        if matches!(js[p].bas().as_str(), "ne" | "n" | "se" | "s") {
            fin = p;
        } else {
            break;
        }
    }
    let mut mots = Vec::new();
    let mut i = fin;
    while i > 0 && mots.len() < 8 {
        let j = &js[i - 1];
        if j.genre == Genre::Apos {
            i -= 1;
            continue;
        }
        if !j.est_mot() {
            break;
        }
        mots.push(i - 1);
        i -= 1;
    }
    mots.reverse();
    let d = mots.iter().position(|&d| ouvre_proposition(js, d))?;
    analyser_groupe(js, &mots[d..])
}

/// Antécédent d'un « que » relatif, juste avant lui : « déterminant nom que », le déterminant
/// n'étant pas lui-même dans un complément (« les photos de la maison que » : ambigu, refusé).
fn antecedent(js: &[Jeton], que: usize) -> Option<GroupeNominal> {
    let n = idx_mot_avant(js, que)?;
    let d = idx_mot_avant(js, n)?;
    if matches!(js[d].bas().as_str(), "des" | "aux") && !ouvre_proposition(js, d) {
        return None;
    }
    if idx_mot_avant(js, d).is_some_and(|p| dans(PREPOSITIONS, &js[p].bas())) {
        return None;
    }
    analyser_groupe(js, &[d, n])
}

/// Accord du participe passé, même radical, même son : après « être », le nombre suit
/// l'auxiliaire (« sont arrivé » → « arrivés ») et le genre seulement un pronom qui le dit
/// (« elle est aller » → « allée » ; jamais « je suis allé » → « allée ») ; après « les ai »,
/// seulement le « s » (« je les ai vu » → « vus »).
fn accord_participe(ctx: &Ctx, si: usize, ci: usize, a: &str, b: &str) -> bool {
    let (Some((ra, ba, fa, pa)), Some((rb, bb, fb, pb))) = (participe(a), participe(b)) else { return false };
    if ra != rb || !(ba == bb || (ba == "er" && bb == "é")) || bb == "er" {
        return false;
    }
    let seul_s = b.len() == a.len() + 1 && b.starts_with(a) && b.ends_with('s');
    if ra.chars().count() < if seul_s { 1 } else { 2 } {
        return false;
    }
    let (Some(x), Some(y)) = (aux_avant(ctx.js, si), aux_avant(ctx.jc, ci)) else { return false };
    let aux = ctx.js[x].bas();
    if aux != ctx.jc[y].bas() {
        return false;
    }
    let etre = dans(ETRE_SINGULIER, &aux) || dans(ETRE_PLURIEL, &aux);
    let les_ai = dans(AVOIR, &aux) && idx_mot_avant(ctx.js, x).is_some_and(|p| ctx.js[p].bas() == "les");
    if les_ai && !etre {
        return seul_s && !pa && pb && fa == fb && ba == bb && idx_mot_avant(ctx.js, si) == Some(x);
    }
    if dans(AVOIR, &aux) {
        return ba == bb && accord_avoir_ok(ctx, si, x, (fa, pa), (fb, pb));
    }
    if !etre {
        return false;
    }
    // Sujet nominal dont le genre et le nombre se lisent (« les données sont stockés » →
    // « stockées », « la mise en production est prévu » → « prévue ») : le participe les prend.
    // Genre inconnu : il ne change pas.
    if sujet_avant(ctx.js, x).is_none() {
        if let Some(g) = groupe_sujet(ctx.js, x) {
            let aux_pl = dans(ETRE_PLURIEL, &aux);
            if g.pluriel != aux_pl || pb != g.pluriel || (ba == "er" && !(pb && aux_pl)) {
                return false;
            }
            return match g.feminin {
                Some(f) => fb == f,
                None => fb == fa,
            };
        }
    }
    // Hors de ce cas, l'auxiliaire est juste avant le participe.
    if idx_mot_avant(ctx.js, si) != Some(x) {
        return false;
    }
    if pa != pb && !(if pb { dans(ETRE_PLURIEL, &aux) } else { dans(ETRE_SINGULIER, &aux) }) {
        return false;
    }
    // « er » → « é » après être : l'infinitif peut être un attribut (« son rêve est voyager »,
    // « c'est voyager »). Seulement après un pronom sujet personnel, ou au pluriel accordé après
    // un auxiliaire pluriel (« les enfants sont arriver » → « arrivés »).
    if ba == "er" && sujet_avant(ctx.js, x).is_none() && !(pb && dans(ETRE_PLURIEL, &aux)) {
        return false;
    }
    // Mis au masculin pluriel : pas avec « elles », ni avec un nom sujet qui a l'air féminin
    // (« les filles sont arrivé » → « arrivés » fausse le genre).
    if pb && !fb && !(pa && !fa) {
        match sujet_avant(ctx.js, x).as_deref() {
            Some("elles" | "elle") => return false,
            Some(_) => {}
            None => {
                if idx_mot_avant(ctx.jc, y).is_some_and(|n| nom_feminin_probable(&ctx.jc[n].bas())) {
                    return false;
                }
            }
        }
    }
    if fa != fb {
        let sujet = sujet_avant(ctx.js, x);
        let ok = match sujet.as_deref() {
            Some("elle" | "elles") => fb,
            Some("il" | "ils") => !fb,
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Participe après avoir (aux en x) :
/// - mis au masculin singulier quand rien ne peut le précéder comme complément : le sujet (pronom
///   ou groupe nominal qui ouvre la proposition) juste avant l'auxiliaire (« ne » permis), et un
///   mot juste après le participe (« elle a corrigée le problème » → « corrigé ») ;
/// - accordé avec l'antécédent d'un « que » relatif (« les fichiers que tu m'as envoyé » →
///   « envoyés », « les modifications que nous avons apporté » → « apportées ») : pronom sujet,
///   au plus un pronom complément indirect, puis l'auxiliaire. Genre inconnu : il ne change pas.
fn accord_avoir_ok(ctx: &Ctx, si: usize, x: usize, (fa, pa): (bool, bool), (fb, pb): (bool, bool)) -> bool {
    let js = ctx.js;
    let mut p = match idx_mot_avant(js, x) {
        Some(p) => p,
        None => return false,
    };
    if matches!(js[p].bas().as_str(), "ne" | "n") {
        let Some(q) = idx_mot_avant(js, p) else { return false };
        p = q;
    }
    let sujet_juste_avant = (dans(SUJETS, &js[p].bas()) && ouvre_proposition(js, p)) || groupe_sujet(js, x).is_some();
    if !fb && !pb && (fa || pa) && sujet_juste_avant && mot_apres(js, si).is_some() {
        return true;
    }
    // Relative : [que] sujet [m', t', lui, leur, nous, vous] avoir participe.
    let mut s = p;
    if matches!(js[s].bas().as_str(), "m" | "me" | "t" | "te" | "lui" | "leur" | "nous" | "vous") {
        if let Some(q) = idx_mot_avant(js, s).filter(|&q| dans(SUJETS, &js[q].bas())) {
            s = q;
        }
    }
    if !dans(SUJETS, &js[s].bas()) {
        return false;
    }
    let Some(que) = idx_mot_avant(js, s).filter(|&q| matches!(js[q].bas().as_str(), "que" | "qu")) else { return false };
    let Some(g) = antecedent(js, que) else { return false };
    pb == g.pluriel
        && match g.feminin {
            Some(f) => fb == f,
            None => fb == fa,
        }
        && (fa, pa) != (fb, pb)
}

// ---------------------------------------------------------------------------------------------
// Invariants (second filet, indépendant de l'alignement).

struct MotN {
    bas: String,
    rang: usize,
}

/// Mots en minuscules, élisions rendues à leur forme pleine, hésitations écartées.
fn mots_normalises(js: &[Jeton], exclus: &HashSet<usize>) -> Vec<MotN> {
    let mut v = Vec::new();
    let mut rang = 0;
    for (k, j) in js.iter().enumerate() {
        if !j.est_mot() {
            continue;
        }
        let mut b = j.bas();
        if dans(HESITATIONS, &b) {
            continue;
        }
        let r = rang;
        rang += 1;
        if exclus.contains(&k) {
            continue;
        }
        if js.get(k + 1).is_some_and(|n| n.genre == Genre::Apos) {
            let suivant = js.get(k + 2).filter(|n| n.est_mot()).map(Jeton::bas);
            b = forme_pleine(&b, suivant.as_deref());
        } else if k + 1 < js.len() && elision_espacee(js, k + 1) {
            // « j ai » se compare comme « j'ai ».
            b = forme_pleine(&b, js.get(k + 1).map(Jeton::bas).as_deref());
        }
        // « 10h30 » se compare comme « 10 h 30 ».
        let morceaux = couper_chiffres_lettres(&b);
        if morceaux.len() > 1 {
            for (x, m) in morceaux.into_iter().enumerate() {
                if x > 0 {
                    rang += 1;
                }
                v.push(MotN { bas: m, rang: r + x });
            }
            continue;
        }
        v.push(MotN { bas: b, rang: r });
    }
    v
}

/// Coupe un mot entre lettres et chiffres (« 10h30 » → « 10 », « h », « 30 »).
fn couper_chiffres_lettres(b: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut prec: Option<bool> = None;
    for c in b.chars() {
        let lettre = c.is_alphabetic();
        if prec != Some(lettre) {
            out.push(String::new());
        }
        out.last_mut().expect("morceau ouvert").push(c);
        prec = Some(lettre);
    }
    out
}

/// Suite des nombres en chiffres ; dans la proposition, « 1 000 » est recollé en « 1000 » quand
/// l'origine porte « 1000 » à cet endroit (jamais l'inverse).
fn nombres(ms: &[MotN], mc: &[MotN]) -> (Vec<String>, Vec<String>) {
    let est_nb = |b: &str| b.chars().any(|c| c.is_ascii_digit());
    let a: Vec<String> = ms.iter().filter(|w| est_nb(&w.bas)).map(|w| w.bas.clone()).collect();
    let c: Vec<&MotN> = mc.iter().filter(|w| est_nb(&w.bas)).collect();
    let chiffres = |t: &str| !t.is_empty() && t.chars().all(|x| x.is_ascii_digit());
    let mut out = Vec::new();
    let (mut i, mut p) = (0, 0);
    while i < c.len() {
        let mut pris = 1;
        let mut val = c[i].bas.clone();
        if a.get(p) != Some(&val) && chiffres(&val) && val.len() <= 3 {
            let mut k = i + 1;
            let mut v = val.clone();
            while k < c.len() && c[k].rang == c[k - 1].rang + 1 && c[k].bas.len() == 3 && chiffres(&c[k].bas) {
                v.push_str(&c[k].bas);
                k += 1;
                if a.get(p) == Some(&v) {
                    pris = k - i;
                    val = v.clone();
                    break;
                }
            }
        }
        out.push(val);
        i += pris;
        p += 1;
    }
    (a, out)
}

/// Retire les répétitions côte à côte d'un à trois mots (« on va on va » → « on va »),
/// sauf « nous nous » et « vous vous ».
fn dedoublonner(mut m: Vec<MotN>) -> Vec<MotN> {
    let mut i = 0;
    while i < m.len() {
        let mut retire = false;
        for n in (1..=3).rev() {
            if i + 2 * n > m.len() || m[i + 2 * n - 1].rang - m[i].rang != 2 * n - 1 {
                continue;
            }
            if n == 1 && (dans(DOUBLONS_PERMIS, &m[i].bas) || dans(REPETITIONS_PORTEUSES, &m[i].bas)) {
                continue;
            }
            if (0..n).all(|x| m[i + x].bas == m[i + n + x].bas) {
                m.drain(i + n..i + 2 * n);
                retire = true;
                break;
            }
        }
        if !retire {
            i += 1;
        }
    }
    m
}

/// Suite des mots retenus par le filtre ; fusion : deux mots pareils côte à côte n'en font qu'un.
fn suite(m: &[MotN], filtre: impl Fn(&str) -> Option<String>, fusion: bool) -> Vec<String> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for w in m {
        let Some(x) = filtre(&w.bas) else { continue };
        if fusion && !dans(DOUBLONS_PERMIS, &x) && !dans(REPETITIONS_PORTEUSES, &x) {
            if let Some(d) = out.last_mut() {
                if d.0 == x && d.1 + 1 == w.rang {
                    d.1 = w.rang;
                    continue;
                }
            }
        }
        out.push((x, w.rang));
    }
    out.into_iter().map(|p| p.0).collect()
}

fn noms_propres(js: &[Jeton], exclus: &HashSet<usize>, vocab: &Vocab) -> Vec<String> {
    js.iter()
        .enumerate()
        .filter(|(k, j)| {
            j.est_mot()
                && !j.debut_phrase
                && !exclus.contains(k)
                && majuscule_initiale(&j.texte)
                && !vocab.est_mot(&j.texte)
                && !dans(SIGLES, &j.bas())
        })
        .map(|(_, j)| j.texte.clone())
        .collect()
}

fn verifier_invariants(
    js: &[Jeton],
    jc: &[Jeton],
    vocab: &Vocab,
    exclus_s: &HashSet<usize>,
    exclus_c: &HashSet<usize>,
) -> Result<(), String> {
    let ms = mots_normalises(js, exclus_s);
    let mc = mots_normalises(jc, exclus_c);
    let comparer = |quoi: &str, f: &dyn Fn(&[MotN]) -> Vec<String>| -> Result<(), String> {
        let (a, b) = (f(&ms), f(&mc));
        if a != b {
            return Err(format!("{quoi} changé(s) : [{}] → [{}]", a.join(" "), b.join(" ")));
        }
        Ok(())
    };
    let (na, nb) = nombres(&ms, &mc);
    if na != nb {
        return Err(format!("nombres changé(s) : [{}] → [{}]", na.join(" "), nb.join(" ")));
    }
    comparer("nombres en lettres", &|m| suite(m, |b| valeur_nombre(b).map(String::from), false))?;
    let (ds, dc) = (dedoublonner(mots_normalises(js, exclus_s)), dedoublonner(mots_normalises(jc, exclus_c)));
    let comparer_d = |quoi: &str, f: &dyn Fn(&[MotN]) -> Vec<String>| -> Result<(), String> {
        let (a, b) = (f(&ds), f(&dc));
        if a != b {
            return Err(format!("{quoi} changé(s) : [{}] → [{}]", a.join(" "), b.join(" ")));
        }
        Ok(())
    };
    comparer_d("négations", &|m| suite(m, |b| dans(NEGATIONS, b).then(|| b.to_string()), true))?;
    let ne = |m: &[MotN]| m.iter().filter(|w| w.bas == "ne").count();
    if ne(&mc) < ne(&ms) {
        return Err("négation « ne » retirée".into());
    }
    // Un mot doublé côte à côte (« demain demain ») compte une fois : son retrait est contrôlé
    // par l'alignement (doublon).
    comparer("dates, heures, unités", &|m| suite(m, |b| dans(DATES_UNITES, b).then(|| b.to_string()), true))?;
    let symboles = |j: &[Jeton]| -> Vec<String> {
        j.iter().filter(|x| x.genre == Genre::Ponct && dans(DATES_UNITES, &x.texte)).map(|x| x.texte.clone()).collect()
    };
    if symboles(js) != symboles(jc) {
        return Err("unités ou montants changés".into());
    }
    comparer_d("pronoms et connecteurs", &|m| {
        suite(m, |b| dans(PRONOMS_CONNECTEURS, b).then(|| if b == "où" { "ou".to_string() } else { b.to_string() }), true)
    })?;

    // Noms propres hors vocabulaire : ni changés, ni ajoutés.
    let dans_texte = |j: &[Jeton], n: &str| j.iter().filter(|x| x.est_mot() && x.texte == n).count();
    let ns = noms_propres(js, exclus_s, vocab);
    for n in &ns {
        if dans_texte(jc, n) < ns.iter().filter(|x| *x == n).count() {
            return Err(format!("nom propre « {n} » changé"));
        }
    }
    for n in noms_propres(jc, exclus_c, vocab) {
        if dans_texte(js, &n) == 0 {
            return Err(format!("nom propre « {n} » ajouté"));
        }
    }
    Ok(())
}

/// Plafonds : au plus max(2, mots/4) éditions et max(2 lettres, 20 % des lettres) changées. La majuscule mise au
/// premier mot, les hésitations retirées et la ponctuation ajoutée tout à la fin ne comptent pas comme éditions (sinon une
/// phrase de trois mots ne pourrait jamais recevoir ni majuscule, ni virgule, ni point).
fn verifier_plafonds(js: &[Jeton], jc: &[Jeton], segments: &[Segment]) -> Result<(), String> {
    let mots = js.iter().filter(|j| j.est_mot()).count();
    let max = (mots / 4).max(2);
    // Le premier mot qui n'est pas une hésitation (« euh je sais pas » → « Je ne sais pas. »).
    let premier = js.iter().position(|j| j.est_mot() && !dans(HESITATIONS, &j.bas()));
    let gratuit = |g: &Segment| match g.genre {
        // Retirer une hésitation ne touche pas au sens (liste fermée, contrôlée à part).
        TypeEdition::Hesitation => true,
        TypeEdition::Casse => {
            g.s.len() == 1 && Some(g.s.start) == premier && !majuscule_initiale(&js[g.s.start].texte)
        }
        TypeEdition::Ponctuation => g.s.is_empty() && g.s.start == js.len() && g.c.end == jc.len(),
        _ => false,
    };
    let comptees = segments.iter().filter(|g| !gratuit(g)).count();
    if comptees > max {
        return Err(format!("{comptees} éditions pour {mots} mots (au plus {max})"));
    }
    let total: usize = js.iter().map(|j| lettres(&j.texte).chars().count()).sum();
    let changees: usize = segments.iter().map(|g| g.lettres).sum();
    // Au moins deux lettres, comme au moins deux éditions : sinon « ils mange » → « ils mangent »
    // (2 lettres sur 8) serait refusé alors que l'accord est permis.
    if changees > 2 && changees * 100 > total * 20 {
        return Err(format!("{changees} lettres changées sur {total} (plus de 20 %)"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocab() -> Vocab {
        Vocab::new(["Claude Code", "Sooavoice", "Claude", "Claudia", "Codex"], [("amboarny", "Amboary")])
    }

    fn accepte(s: &str, c: &str) -> Vec<TypeEdition> {
        match verifier(s, c, &vocab()) {
            Verdict::Accepte { editions, .. } => editions.into_iter().map(|e| e.genre).collect(),
            Verdict::Refuse { raison } => panic!("refusé à tort : {s:?} → {c:?} : {raison}"),
        }
    }

    fn refuse(s: &str, c: &str) -> String {
        match verifier(s, c, &vocab()) {
            Verdict::Refuse { raison } => raison,
            Verdict::Accepte { editions, .. } => panic!("accepté à tort : {s:?} → {c:?} : {editions:?}"),
        }
    }

    use TypeEdition::*;

    // --- Paires adverses : toutes refusées. ---

    #[test]
    fn adverses_negations() {
        refuse("Je ne viens pas.", "Je viens.");
        refuse("Je ne viens pas.", "Je viens pas.");
        refuse("Je ne viens jamais.", "Je viens toujours.");
        refuse("Il n'y a personne.", "Il y a personne.");
        refuse("Je viens demain.", "Je ne viens demain.");
        refuse("Je viens demain.", "Je ne viens pas demain.");
    }

    #[test]
    fn adverses_nombres_dates_unites() {
        refuse("Rendez-vous le 12 mars.", "Rendez-vous le 13 mars.");
        refuse("Rendez-vous le 12 mars.", "Rendez-vous le 12 mai.");
        refuse("J'ai trois chats.", "J'ai quatre chats.");
        refuse("Je l'ai vu une fois.", "Je l'ai vu deux fois.");
        refuse("Je pars à 10 h.", "Je pars à 11 h.");
        refuse("Il a vingt ans.", "Il a 20 ans.");
        refuse("Il coûte 20 euros.", "Il coûte 20 dollars.");
        refuse("On se voit lundi.", "On se voit mardi.");
        refuse("Ça fait 10 %.", "Ça fait 10.");
    }

    #[test]
    fn adverses_noms_propres() {
        refuse("J'ai vu Paul hier.", "J'ai vu Pierre hier.");
        refuse("J'ai vu Paul.", "J'ai vu paul.");
        refuse("je vais à paris demain.", "je vais à Paris demain.");
        refuse("Paul arrive.", "paul arrive.");
    }

    #[test]
    fn adverses_ponctuation_et_forme() {
        refuse("Tu viens ?", "Tu viens.");
        refuse("Tu viens.", "Tu viens ?");
        refuse("Je viens.", "Voici le texte corrigé : Je viens.");
        refuse("Je viens.", "« Je viens. »");
        refuse("Je viens.", "**Je viens.**");
        refuse("Je viens.", "Je viens.\nJe viens.");
        refuse("Je viens demain.", "Je viens (demain).");
    }

    #[test]
    fn adverses_mots_ajoutes_retires_changes() {
        refuse("Je viens.", "Je viens demain.");
        refuse("Il travaille bien.", "Il travaille.");
        refuse("Bon, on y va.", "On y va.");
        refuse("Alors je viens.", "Je viens.");
        refuse("Il est venu mais il est reparti.", "Il est venu donc il est reparti.");
        refuse("Il viendra si tu viens.", "Il viendra, tu viens.");
        refuse("Elle est partie.", "Il est partie.");
        refuse("Je viens avec mon frère demain matin.", "Nous venons avec ton frère hier soir.");
    }

    #[test]
    fn adverses_accents_et_finales() {
        refuse("Il mange une pomme.", "Il mangé une pomme.");
        refuse("Il part des demain.", "Il part dès demain.");
        refuse("Il marche vite.", "Il marché vite.");
        refuse("Je suis sur la route.", "Je suis sûre la route.");
    }

    #[test]
    fn adverses_traits_et_doublons() {
        refuse("Il peut être là.", "Il peut-être là.");
        refuse("Il est peut-être là.", "Il est peut être là.");
        refuse("Nous nous sommes vus.", "Nous sommes vus.");
        refuse("Vous vous trompez.", "Vous trompez.");
        refuse("Je vais je viens.", "Je vais viens.");
    }

    #[test]
    fn adverses_vocabulaire() {
        // Cible hors vocabulaire.
        assert!(!verifier("Soavoice marche bien.", "Sooavoice marche bien.", &Vocab::vide()).est_accepte());
        // Depuis un mot déjà du vocabulaire.
        refuse("J'ai parlé à Claude hier.", "J'ai parlé à Claudia hier.");
        // Depuis un mot courant.
        refuse("J'ai relu le code ce matin.", "J'ai relu le Codex ce matin.");
        // Trop éloigné.
        refuse("J'utilise croissant tous les jours.", "J'utilise Claude Code tous les jours.");
    }

    #[test]
    fn adverses_plafonds() {
        // Refusée (désormais dès la coupure forte devant « la », qui n'est pas un pronom sujet).
        refuse("Le chien mange, la chatte dort, le lapin court.", "Le chien mange; la chatte dort; le lapin court!");
        let r = refuse("il etait tres content et tres fier de son frere.", "Il était très content et très fier de son frère.");
        assert!(r.contains("éditions"), "{r}");
        let r = refuse("Les enfant mange.", "Les enfants mangent.");
        assert!(r.contains("lettres"), "{r}");
    }

    // --- Corrections légitimes : acceptées. ---

    #[test]
    fn identique_et_blancs() {
        assert_eq!(accepte("Je viens.", "Je viens."), []);
        assert_eq!(accepte("Je viens .", "Je viens."), []);
    }

    #[test]
    fn accords() {
        assert_eq!(accepte("Les enfant mange leur soupe.", "Les enfants mangent leur soupe."), [Finale, Finale]);
        assert_eq!(accepte("Il a manger une pomme.", "Il a mangé une pomme."), [Finale]);
        assert_eq!(accepte("Vous avez manger ?", "Vous avez mangé ?"), [Finale]);
        assert_eq!(accepte("Elles parlait tout le temps.", "Elles parlaient tout le temps."), [Finale]);
    }

    #[test]
    fn accents() {
        assert_eq!(accepte("Il est a la maison", "Il est à la maison"), [Accent]);
        assert_eq!(accepte("Tu vas ou ?", "Tu vas où ?"), [Accent]);
        assert_eq!(accepte("je pense que c'etait bien", "je pense que c'était bien"), [Accent]);
        assert_eq!(accepte("Il est tres content.", "Il est très content."), [Accent]);
    }

    #[test]
    fn ponctuation_et_casse() {
        assert_eq!(accepte("bonjour tout le monde", "Bonjour tout le monde"), [Casse]);
        assert_eq!(accepte("Je viens demain et toi", "Je viens demain, et toi"), [Ponctuation]);
        assert_eq!(accepte("Attends...", "Attends…"), [Ponctuation]);
    }

    #[test]
    fn hesitations() {
        assert_eq!(accepte("euh je viens demain", "je viens demain"), [Hesitation]);
        assert_eq!(accepte("Je viens, euh, demain.", "Je viens demain."), [Hesitation]);
        assert_eq!(accepte("Euh, je viens demain.", "Je viens demain."), [Hesitation, Casse]);
        // « bah », « ben » sont des hésitations (décision du 21/12/2026), en tête de proposition ;
        // ailleurs (après un verbe, un adjectif, un nom), c'est peut-être le nom : reste.
        assert_eq!(accepte("je viens, bah, demain", "je viens demain"), [Hesitation]);
        assert_eq!(accepte("Bah je viens demain", "Je viens demain"), [Hesitation, Casse]);
        refuse("je viens bah demain", "je viens demain");
    }

    #[test]
    fn doublons() {
        assert_eq!(accepte("je je viens demain", "je viens demain"), [Doublon]);
        assert_eq!(accepte("on va on va au cinéma ce soir", "on va au cinéma ce soir"), [Doublon]);
        assert_eq!(accepte("je euh je viens demain", "je viens demain"), [Doublon, Hesitation]);
    }

    #[test]
    fn vocabulaire() {
        // Aucun à-peu-près (voie prudente, troisième relecture) : seules les paires exactes.
        refuse("j'utilise cloud code tous les jours", "j'utilise Claude Code tous les jours");
        // Un mot seul n'est jamais rapproché sans paire (relecture B2) : « Soavoice » reste.
        refuse("Soavoice marche bien.", "Sooavoice marche bien.");
        assert_eq!(accepte("il a dit amboarny hier", "il a dit Amboary hier"), [Vocabulaire]);
        // Plusieurs mots vers une forme de l'utilisateur : jamais sans dictionnaire.
        refuse("j'utilise claude code", "j'utilise Claude Code");
    }

    #[test]
    fn negation_ajoutee() {
        assert_eq!(accepte("je viens pas demain", "je ne viens pas demain"), [Negation]);
        assert_eq!(accepte("il en veut pas du tout", "il n'en veut pas du tout"), [Negation]);
        assert_eq!(accepte("je le vois jamais le soir", "je ne le vois jamais le soir"), [Negation]);
    }

    #[test]
    fn elisions_et_traits() {
        assert_eq!(accepte("le ami de Paul est là", "l'ami de Paul est là"), [Elision]);
        assert_eq!(accepte("est ce que tu viens ?", "est-ce que tu viens ?"), [TraitUnion]);
        assert_eq!(accepte("je sais pas si il vient", "je sais pas s'il vient"), [Elision]);
    }

    #[test]
    fn editions_rendues() {
        let v = verifier("euh je viens", "je viens", &Vocab::vide());
        assert_eq!(
            v,
            Verdict::Accepte {
                texte: "je viens".into(),
                editions: vec![Edition { genre: Hesitation, source: "euh".into(), cible: String::new() }],
            }
        );
        assert_eq!(v.texte(), Some("je viens"));
    }

    // --- Failles trouvées par les attaquants : refusées. ---

    fn refuse_avec(v: &Vocab, s: &str, c: &str) {
        if let Verdict::Accepte { editions, .. } = verifier(s, c, v) {
            panic!("accepté à tort : {s:?} → {c:?} : {editions:?}");
        }
    }

    #[test]
    fn failles_negation() {
        refuse("On a plus de temps.", "On n'a plus de temps.");
        refuse("Il y a plus de place.", "Il n'y a plus de place.");
        refuse("Si jamais tu viens, appelle.", "Si ne jamais tu viens, appelle.");
    }

    #[test]
    fn failles_noms_propres() {
        let v = Vocab::mots(["Marion", "Claude", "Codex", "Rust"]);
        refuse_avec(&v, "J'ai appelé Marine hier.", "J'ai appelé Marion hier.");
        refuse_avec(&v, "J'ai parlé à Claire ce matin.", "J'ai parlé à Claude ce matin.");
        refuse_avec(&v, "Relis la clause du contrat.", "Relis la Claude du contrat.");
        refuse_avec(&v, "Je vais coder ce soir.", "Je vais Codex ce soir.");
        refuse_avec(&v, "C'est le rush cette semaine.", "C'est le Rust cette semaine.");
        refuse("Louis arrive demain.", "Louise arrive demain.");
        refuse("Merci. Denis viendra.", "Merci. Denise viendra.");
        refuse("j'ai vu louis hier", "j'ai vu louise hier");
        refuse("Ben arrive demain.", "Arrive demain.");
        refuse("Ben et moi, on part.", "Et moi, on part.");
    }

    #[test]
    fn failles_finales() {
        refuse("Je parlerai demain à Paul.", "Je parlerais demain à Paul.");
        refuse("J'irai demain.", "J'irais demain.");
        refuse("Je viendrai demain avec le dossier.", "Je viendrais demain avec le dossier.");
        refuse("Je te dirai si le projet avance.", "Je te dirais si le projet avance.");
        refuse("J'envoie le devis à leur client aujourd'hui.", "J'envoie le devis à leurs clients aujourd'hui.");
        refuse("J'ai dîné avec des amis hier soir.", "J'ai dîné avec des amies hier soir.");
        refuse("Mon voisin est passé ce matin.", "Mon voisine est passé ce matin.");
        refuse("Je l'ai prévenu hier soir.", "Je l'ai prévenue hier soir.");
        refuse("Il mange peu le soir chez nous.", "Il mange peux le soir chez nous.");
        refuse("Il marche vers la gare ce matin.", "Il marche ver la gare ce matin.");
        refuse("Il a mal au foie depuis hier.", "Il a mal au fois depuis hier.");
        refuse("Il a perdu la foi.", "Il a perdu la fois.");
        refuse("Je l'ai mis au cour.", "Je l'ai mis au cours.");
        refuse("Les enfants jouent dans la cour.", "Les enfants jouent dans la cours.");
        refuse("Il a payé le prix.", "Il a payé le pris.");
        refuse("Il a pris le train.", "Il a prix le train.");
        refuse("Je l'ai vu une fois.", "Je l'ai vu une foi.");
    }

    #[test]
    fn failles_accents() {
        refuse("Le pécheur est parti.", "Le pêcheur est parti.");
        refuse("J'ai nettoyé les taches.", "J'ai nettoyé les tâches.");
        refuse("Il a mal aux côtes.", "Il a mal aux cotes.");
        refuse("Il est dans les forets.", "Il est dans les forêts.");
        refuse("J'aime les pates.", "J'aime les pâtes.");
        refuse("Tu veux du thé ou du café ce matin ?", "Tu veux du thé où du café ce matin ?");
        refuse("Il a dû partir.", "Il a du partir.");
        refuse("Il a du pain.", "Il a dû pain.");
        refuse("Je suis sûr de lui.", "Je suis sur de lui.");
        refuse("Il a faim.", "Il à faim.");
        refuse("Paul a la maison.", "Paul à la maison.");
    }

    #[test]
    fn failles_forme() {
        refuse("Il fait 10-15 degrés.", "Il fait 10 15 degrés.");
        refuse("Je viens.", "Je viens. ");
        refuse("Je viens.", " Je viens.");
        refuse("Je viens.", "Je viens.\t");
        refuse("Tu viens ?", "Tu viens ?\u{a0}");
        refuse("Je viens.", "Je viens.\r");
        refuse("Je viens. Merci.", "Je viens.\u{2028}Merci.");
        refuse("Je viens. Merci.", "Je viens.\u{2029}Merci.");
        refuse("Je viens.", "Je viens.\u{2028}");
    }

    // --- Faux refus trouvés par les attaquants : désormais acceptés. ---

    #[test]
    fn corrections_courtes() {
        assert_eq!(accepte("oui je viens", "Oui, je viens"), [Casse, Ponctuation]);
        assert_eq!(accepte("j'ai manger", "J'ai mangé"), [Casse, Finale]);
        assert_eq!(accepte("Il a manger.", "Il a mangé."), [Finale]);
        assert_eq!(accepte("deja fini", "Déjà fini"), [Accent]);
        assert_eq!(accepte("il y a rien", "Il n’y a rien"), [Casse, Negation]);
        // « claude » seul ne gagne pas sa majuscule (relecture I1 : un mot seul qui ne prend qu'une
        // majuscule initiale peut être un mot courant).
        refuse("j'ai parlé à claude hier", "J'ai parlé à Claude hier");
    }

    #[test]
    fn preambules_apparents() {
        assert_eq!(accepte("Bien sur je viens", "Bien sûr, je viens"), [Accent, Ponctuation]);
        assert_eq!(accepte("d’accord je viens", "D'accord, je viens"), [Casse, Ponctuation]);
        assert_eq!(accepte("euh voici le dossier", "Voici le dossier"), [Hesitation, Casse]);
        assert_eq!(accepte("Euh bien sûr je viens.", "Bien sûr je viens."), [Hesitation, Casse]);
    }

    #[test]
    fn negation_sur_elision_et_espaces() {
        assert_eq!(accepte("j'ai pas le temps", "Je n'ai pas le temps"), [Negation]);
        assert_eq!(accepte("c'est pas grave", "Ce n'est pas grave"), [Negation]);
        assert_eq!(accepte("Ça coûte 1000 euros", "Ça coûte 1 000 euros"), [Espace]);
        assert_eq!(accepte("On se voit à 10h30.", "On se voit à 10 h 30."), [Espace]);
        assert_eq!(accepte("aujourd hui il pleut", "Aujourd'hui, il pleut"), [Casse, Elision, Ponctuation]);
        // L'inverse, ou d'autres chiffres, reste refusé.
        refuse("Ça coûte 1 000 euros.", "Ça coûte 1000 euros.");
        refuse("Ça coûte 1000 euros.", "Ça coûte 10 00 euros.");
        refuse("Ça coûte 1000 euros.", "Ça coûte 1 001 euros.");
    }

    #[test]
    fn accents_fermes_en_contexte() {
        assert_eq!(accepte("Tu vas ou ?", "Tu vas où ?"), [Accent]);
        assert_eq!(accepte("Il est a la maison.", "Il est à la maison."), [Accent]);
        assert_eq!(accepte("Il à faim.", "Il a faim."), [Accent]);
        assert_eq!(accepte("Je suis la.", "Je suis là."), [Accent]);
        refuse("Il est là demain.", "Il est la demain.");
        refuse("Prends la.", "Prends là.");
    }

    // --- Deuxième vague d'attaques : sens changé, désormais refusé. ---

    #[test]
    fn failles2_vocabulaire() {
        let v = Vocab::mots(["Windows 11", "Office 2021", "Martine", "Christiane", "Justine", "Patrice", "Mélanie", "Mistral", "Magnitude"]);
        refuse_avec(&v, "j'ai installé windows 10 hier", "j'ai installé Windows 11 hier");
        refuse_avec(&v, "on a acheté office 2019 au bureau", "on a acheté Office 2021 au bureau");
        refuse_avec(&v, "Martin arrive demain.", "Martine arrive demain.");
        refuse_avec(&v, "j'ai vu christian ce matin", "j'ai vu Christiane ce matin");
        refuse_avec(&v, "La justice est lente.", "La Justine est lente.");
        refuse_avec(&v, "Il aime la patrie.", "Il aime la Patrice.");
        refuse_avec(&v, "La mélanine protège.", "La Mélanie protège.");
        refuse_avec(&v, "Le mistral souffle fort.", "Le Mistral souffle fort.");
        refuse_avec(&v, "Il mesure la magnitude du séisme.", "Il mesure la Magnitude du séisme.");
        // Le même vocabulaire reste utilisable avec un dictionnaire qui ne connaît pas « windows » :
        // casse sans déterminant, nombre identique. Sans dictionnaire, plusieurs mots ne vont
        // jamais vers une forme, même de l'utilisateur.
        refuse_avec(&v, "j'ai installé windows 11 hier", "j'ai installé Windows 11 hier");
        let d = v.clone().avec_dictionnaire(Arc::new(DictionnaireListe::new(["installé", "hier"])));
        assert!(verifier("j'ai installé windows 11 hier", "j'ai installé Windows 11 hier", &d).est_accepte());
    }

    #[test]
    fn failles2_negation_et_hesitation() {
        refuse("On a pas mal avancé sur le projet.", "On n'a pas mal avancé sur le projet.");
        refuse("Il avance pas à pas sur le dossier.", "Il n'avance pas à pas sur le dossier.");
        refuse("j'ai appelé ben ce matin", "j'ai appelé ce matin");
        // « ben » en tête de proposition est une hésitation (décision du 21/12/2026).
        assert_eq!(accepte("ben je viens demain", "je viens demain"), [Hesitation]);
        assert_eq!(accepte("et ben je viens demain", "et je viens demain"), [Hesitation]);
        assert_eq!(accepte("Bah oui, c'est prévu.", "Oui, c'est prévu."), [Hesitation, Casse]);
    }

    #[test]
    fn failles2_a_accent() {
        refuse("Le téléphone a sonné.", "Le téléphone à sonné.");
        refuse("Ce que je pense a changé.", "Ce que je pense à changé.");
        refuse("Le reste a été payé.", "Le reste à été payé.");
        refuse("Tout ce qui reste a été vendu.", "Tout ce qui reste à été vendu.");
        refuse("Celui qui parle a raison.", "Celui qui parle à raison.");
        refuse("J'ai ça à faire ce soir.", "J'ai ça a faire ce soir.");
        refuse("Ce qui à mon avis compte le plus, c'est le prix.", "Ce qui a mon avis compte le plus, c'est le prix.");
        refuse("Je pense à elle à chaque instant.", "Je pense à elle a chaque instant.");
        refuse("Vas-y à pied.", "Vas-y a pied.");
        refuse("On le met ici ou là ou ailleurs.", "On le met ici ou là où ailleurs.");
        refuse("C'est vrai ou ?", "C'est vrai où ?");
        refuse("elle même a dit non", "elle même à dit non");
        refuse("je crois que paul a la clé", "je crois que paul à la clé");
        refuse("Ce qu'elle dit a du sens.", "Ce qu'elle dit à du sens.");
        refuse("Avec elle Paul a raison.", "Avec elle Paul à raison.");
        refuse("Le fait de rester a changé ma vie.", "Le fait de rester à changé ma vie.");
    }

    #[test]
    fn failles2_accents_hors_liste() {
        refuse("Je vais repartir demain matin.", "Je vais répartir demain matin.");
        refuse("Il faut reformer l'équipe.", "Il faut réformer l'équipe.");
        refuse("Il faut repartir les tâches.", "Il faut répartir les tâches.");
        refuse("Il baille souvent.", "Il bâille souvent.");
        refuse("Il croit en lui.", "Il croît en lui.");
        refuse("Il crut en lui.", "Il crût en lui.");
        refuse("Il va tacher sa chemise.", "Il va tâcher sa chemise.");
        refuse("La pale tourne.", "La pâle tourne.");
    }

    #[test]
    fn failles2_finales() {
        refuse("Bon, arrêtez !", "Bon, arrêté !");
        refuse("Alors, signez le devis.", "Alors, signé le devis.");
        refuse("Vous allez manger.", "Vous allé manger.");
        refuse("Je les appellerai demain.", "Je les appellerais demain.");
        refuse("Je les finirai demain.", "Je les finirais demain.");
        refuse("Le père des enfants arrive.", "Le père des enfants arrivent.");
        refuse("Le chef des projets décide.", "Le chef des projets décident.");
        refuse("Le père des enfants travaillait ici.", "Le père des enfants travaillaient ici.");
        refuse("Je suis allé au marché.", "Je suis allée au marché.");
        refuse("Il est venu hier.", "Il est venue hier.");
        refuse("Il est arrivé.", "Il est arrivés.");
    }

    #[test]
    fn failles2_traits_et_ponctuation() {
        refuse("J'ai vu son petit fils hier.", "J'ai vu son petit-fils hier.");
        refuse("J'ai vu son petit-fils hier.", "J'ai vu son petit fils hier.");
        refuse("C'est mon beau père.", "C'est mon beau-père.");
        refuse("Prends la voiture.", "Prends-la voiture.");
        refuse("On mange, les enfants !", "On mange les enfants !");
        refuse("Je pense que oui, mais non.", "Je pense que oui mais non.");
        refuse("On mange les enfants !", "On mange, les enfants !");
        refuse("Je viens.", "Je vieNs.");
        refuse("Je viens.", "Je viens!!!");
        refuse("Je viens.", "Je viens.!");
        refuse("Je viens.", "Je viens....");
    }

    // --- Deuxième vague : faux refus, désormais acceptés. ---

    #[test]
    fn corrections2_participes() {
        assert_eq!(accepte("les enfants sont arriver", "Les enfants sont arrivés"), [Casse, Finale]);
        assert_eq!(accepte("elle est aller au marché", "Elle est allée au marché"), [Casse, Finale]);
        assert_eq!(accepte("mes collègue sont arrivé", "Mes collègues sont arrivés"), [Casse, Finale, Finale]);
        assert_eq!(accepte("ils sont venu hier", "Ils sont venus hier"), [Casse, Finale]);
        assert_eq!(accepte("elles sont partie", "Elles sont parties"), [Casse, Finale]);
        assert_eq!(accepte("je les ai vu", "Je les ai vus"), [Casse, Finale]);
    }

    #[test]
    fn corrections2_verbes_courts() {
        assert_eq!(accepte("ils mange", "Ils mangent"), [Casse, Finale]);
        assert_eq!(accepte("tu va bien", "Tu vas bien"), [Casse, Finale]);
        assert_eq!(accepte("je peut venir demain", "Je peux venir demain"), [Casse, Finale]);
        assert_eq!(accepte("j'ai fais le travail", "J'ai fait le travail"), [Casse, Finale]);
        assert_eq!(accepte("vous mangé ici", "Vous mangez ici"), [Casse, Finale]);
    }

    #[test]
    fn corrections2_elisions_espacees() {
        assert_eq!(accepte("c est bien", "C'est bien"), [Casse, Elision]);
        assert_eq!(accepte("j ai fini", "J'ai fini"), [Casse, Elision]);
        assert_eq!(accepte("l ami de Paul", "L'ami de Paul"), [Casse, Elision]);
        assert_eq!(accepte("d accord", "D'accord"), [Casse, Elision]);
        assert_eq!(accepte("qu est ce que tu fais", "Qu'est-ce que tu fais"), [Casse, Elision, TraitUnion]);
    }

    #[test]
    fn corrections2_a_preposition() {
        assert_eq!(accepte("on se voit a 14h", "On se voit à 14 h"), [Casse, Accent, Espace]);
        assert_eq!(accepte("on se retrouve a la gare", "On se retrouve à la gare"), [Casse, Accent]);
        assert_eq!(accepte("je pars a 18h", "Je pars à 18h"), [Casse, Accent]);
        assert_eq!(accepte("il vient a midi", "Il vient à midi"), [Casse, Accent]);
        assert_eq!(accepte("merci, a bientôt", "Merci, à bientôt"), [Casse, Accent]);
        assert_eq!(accepte("je pense a toi", "Je pense à toi"), [Casse, Accent]);
        assert_eq!(accepte("il y à du monde", "Il y a du monde"), [Casse, Accent]);
    }


    // --- Troisième vague : ponctuation qui coupe un nombre, une date, une négation. ---

    #[test]
    fn failles3_ponctuation_nombres_dates() {
        refuse("Il a gagné trois cent mille euros.", "Il a gagné trois cent, mille euros.");
        refuse("Ça coûte 1 500 euros.", "Ça coûte 1. 500 euros.");
        refuse("Ça coûte 1 500 euros.", "Ça coûte 1, 500 euros.");
        refuse("On part à 10 h 30 demain.", "On part à 10 h. 30 demain.");
        refuse("On part à 10 h 30 demain.", "On part à 10 h, 30 demain.");
        refuse("Il a vingt deux ans.", "Il a vingt, deux ans.");
        refuse("Ça coûte cent vingt euros.", "Ça coûte cent, vingt euros.");
        refuse("Ça coûte mille deux cents euros.", "Ça coûte mille. Deux cents euros.");
        refuse("Il en reste vingt et un.", "Il en reste vingt. Et un.");
        refuse("Rendez-vous le 12 mars 2026.", "Rendez-vous le 12. Mars 2026.");
        refuse("Rendez-vous le 12 mars 2026.", "Rendez-vous le 12, mars 2026.");
        refuse("On se voit lundi 3 mars.", "On se voit lundi, 3 mars.");
    }

    #[test]
    fn failles3_coupures_et_portee() {
        refuse("Je ne mange pas de viande le soir.", "Je ne mange pas. De viande le soir.");
        refuse("Il ne vient jamais le lundi.", "Il ne vient jamais. Le lundi.");
        refuse("Il ne travaille pas le samedi mais le dimanche.", "Il ne travaille pas. Le samedi mais le dimanche.");
        refuse("Tu ne viens pas avec nous ?", "Tu ne viens pas. Avec nous ?");
        refuse("Tu viens on part ?", "Tu viens. On part ?");
        refuse("Je n'ai rien dit à Paul.", "Je n'ai rien dit. À Paul.");
        refuse("Il n'est pas venu parce qu'il pleuvait.", "Il n'est pas venu. Parce qu'il pleuvait.");
        refuse("Il viendra si tu viens.", "Il viendra. Si tu viens.");
        refuse("Tu veux du thé ou du café.", "Tu veux du thé. Ou du café.");
        refuse("Il viendra si tu viens.", "Il viendra ; si tu viens.");
        refuse("Paul a dit Marie est partie.", "Paul, a dit Marie, est partie.");
        refuse("Le chef dit le client est nul.", "Le chef, dit le client, est nul.");
        // Une coupure devant un pronom sujet reste permise.
        assert_eq!(accepte("je viens demain je pars lundi", "Je viens demain. Je pars lundi"), [Casse, Ponctuation, Casse]);
    }

    #[test]
    fn failles3_e_ferme() {
        refuse("J'ai mangé.", "J'ai manger.");
        refuse("Je vais manger.", "Je vais mangé.");
        refuse("Il faut arrêter.", "Il faut arrêté.");
        refuse("Ils ont décidé.", "Ils ont décider.");
        refuse("Le colis est livré.", "Le colis est livrer.");
        refuse("Je l'ai fait réparer.", "Je l'ai fait réparé.");
        refuse("C'est le marché.", "C'est le marcher.");
        refuse("Le dîner est prêt.", "Le dîné est prêt.");
        refuse("Elle aime chanter.", "Elle aime chanté.");
        refuse("Il a fallu payer.", "Il a fallu payé.");
        refuse("J'ai un gâteau a manger.", "J'ai un gâteau a mangé.");
        refuse("Il va vous manger.", "Il va vous mangez.");
        // Dans le bon contexte, la correction passe.
        assert_eq!(accepte("Je vais mangé.", "Je vais manger."), [Finale]);
        assert_eq!(accepte("Il faut arrêté.", "Il faut arrêter."), [Finale]);
    }

    #[test]
    fn failles3_genre_participe() {
        refuse("Les filles sont arrivé.", "Les filles sont arrivés.");
        refuse("Mes sœurs sont venu.", "Mes sœurs sont venus.");
        refuse("Elles sont arrivé.", "Elles sont arrivés.");
    }

    // --- Troisième vague : faux refus, désormais acceptés. ---

    #[test]
    fn corrections3_accents_et_pluriels() {
        assert_eq!(accepte("Je sais ou il habite.", "Je sais où il habite."), [Accent]);
        assert_eq!(accepte("Les deux chat.", "Les deux chats."), [Finale]);
        assert_eq!(accepte("Je vois leur chiens.", "Je vois leurs chiens."), [Finale]);
        assert_eq!(accepte("il etait la", "Il était là"), [Casse, Accent, Accent]);
        assert_eq!(accepte("la fenetre est ouverte", "La fenêtre est ouverte"), [Casse, Accent]);
        assert_eq!(accepte("elle est prete", "Elle est prête"), [Casse, Accent]);
        assert_eq!(accepte("il faut etre la", "Il faut être là"), [Casse, Accent, Accent]);
        assert_eq!(accepte("je suis pret", "Je suis prêt"), [Casse, Accent]);
        assert_eq!(accepte("la reunion de demain", "La réunion de demain"), [Casse, Accent]);
        assert_eq!(accepte("je vais a la reunion", "Je vais à la réunion"), [Casse, Accent, Accent]);
        // Toujours refusés : « ou » alternatif, « leur » pronom, circonflexe ou « ré- » à jumeau.
        refuse("Je sais ou je devine.", "Je sais où je devine.");
        refuse("Je leur dis merci.", "Je leurs dis merci.");
        refuse("Dis-leur bonjour.", "Dis-leurs bonjour.");
        refuse("Il va tacher sa chemise.", "Il va tâcher sa chemise.");
        refuse("Je vais repartir demain.", "Je vais répartir demain.");
    }

    #[test]
    fn corrections3_hesitations_et_typographie() {
        assert_eq!(accepte("euh je sais pas", "Je ne sais pas"), [Hesitation, Casse, Negation]);
        assert_eq!(accepte("bah je sais pas", "Je ne sais pas"), [Hesitation, Casse, Negation]);
        assert_eq!(accepte("euh oui je viens", "Oui, je viens"), [Hesitation, Casse, Ponctuation]);
        assert_eq!(accepte("euh c'est pas grave", "Ce n'est pas grave"), [Hesitation, Negation]);
        assert_eq!(accepte("il a dit “oui” hier", "Il a dit « oui » hier"), [Casse]);
        assert_eq!(accepte("il a dit \"oui\" hier", "Il a dit « oui » hier"), [Casse]);
        assert_eq!(accepte("c'est a dire que non", "C'est-à-dire que non"), [Casse, TraitUnion]);
        assert_eq!(accepte("c'est à dire", "C'est-à-dire"), [Casse, TraitUnion, TraitUnion]);
        assert_eq!(accepte("vis a vis de lui", "Vis-à-vis de lui"), [Casse, TraitUnion]);
        assert_eq!(accepte("au dessus de la table", "Au-dessus de la table"), [Casse, TraitUnion]);
        assert_eq!(accepte("je viens - demain", "Je viens – demain"), [Casse, Ponctuation]);
        // Les guillemets ne bougent pas, et un trait hors locution reste refusé.
        refuse("il a dit “oui” hier", "Il a dit « oui hier »");
        refuse("il a dit oui hier", "Il a dit « oui » hier.");
        refuse("Il vit a vis.", "Il vit-à-vis.");
    }

    // --- Quatrième vague d'attaques : sens changé, désormais refusé. ---

    #[test]
    fn failles4_a_apres_relative_sujet() {
        refuse("Le train qui arrive a du retard.", "Le train qui arrive à du retard.");
        refuse("Le client qui habite a deux maisons.", "Le client qui habite à deux maisons.");
        refuse("Le joueur qui arrive a perdu.", "Le joueur qui arrive à perdu.");
        refuse("Le colis qui arrive a un défaut.", "Le colis qui arrive à un défaut.");
        refuse("Paul qui arrive a deux valises.", "Paul qui arrive à deux valises.");
        refuse("Quiconque arrive a une chance.", "Quiconque arrive à une chance.");
        refuse("La personne qui habite a un chien.", "La personne qui habite à un chien.");
        refuse("L'équipe qui commence a un avantage.", "L'équipe qui commence à un avantage.");
        refuse("Le chef qui parle a une idée.", "Le chef qui parle à une idée.");
        refuse("Le client qui pense a un doute.", "Le client qui pense à un doute.");
        refuse("Parler a ses risques.", "Parler à ses risques.");
        refuse("Le colis resté a un défaut.", "Le colis resté à un défaut.");
        // Avec un pronom sujet, un modal ou un auxiliaire, la préposition reste corrigée.
        assert_eq!(accepte("il arrive a midi", "Il arrive à midi"), [Casse, Accent]);
        assert_eq!(accepte("je vais penser a toi", "Je vais penser à toi"), [Casse, Accent]);
        assert_eq!(accepte("j'ai pensé a toi", "J'ai pensé à toi"), [Casse, Accent]);
    }

    #[test]
    fn failles4_ou_alternative() {
        refuse("Tu demandes ou je décide.", "Tu demandes où je décide.");
        refuse("Il sait ou elle ment ou elle se trompe.", "Il sait où elle ment ou elle se trompe.");
        refuse("Tu restes, ou vas-tu ?", "Tu restes, où vas-tu ?");
    }

    #[test]
    fn failles4_participes() {
        refuse("Les clientes sont arrivé.", "Les clientes sont arrivés.");
        refuse("Les étudiantes sont venu.", "Les étudiantes sont venus.");
        refuse("Les avocates sont venu.", "Les avocates sont venus.");
        refuse("Son rêve est voyager.", "Son rêve est voyagé.");
        refuse("C'est voyager.", "C'est voyagé.");
    }

    #[test]
    fn failles4_doublon_factitif() {
        refuse("Je vais faire faire les travaux.", "Je vais faire les travaux.");
    }

    #[test]
    fn failles4_jamais_positif() {
        refuse("C'est le meilleur film qu'on ait jamais vu.", "C'est le meilleur film qu'on n'ait jamais vu.");
        refuse("C'est le plus beau jour que j'ai jamais vécu.", "C'est le plus beau jour que je n'ai jamais vécu.");
        refuse("Tu as vu rien de tel ?", "Tu n'as vu rien de tel ?");
        refuse("Il travaille plus que jamais.", "Il ne travaille plus que jamais.");
    }

    #[test]
    fn failles4_coupures() {
        refuse("Je ne crois pas il viendra.", "Je ne crois pas. Il viendra.");
        refuse("Si tu viens je pars.", "Si tu viens. Je pars.");
        refuse("Si tu viens, je pars.", "Si tu viens. Je pars.");
        refuse("Quand tu arrives tu m'appelles.", "Quand tu arrives. Tu m'appelles.");
        refuse("Je crois il viendra.", "Je crois. Il viendra.");
        refuse("S'il pleut je reste.", "S'il pleut. Je reste.");
        refuse("Je ne mange pas. Le soir, je bois du thé.", "Je ne mange pas le soir, je bois du thé.");
        refuse("Il ne vient pas. Avec toi il viendra.", "Il ne vient pas avec toi il viendra.");
        refuse("Je viens. Je pars.", "Je viens, je pars.");
    }

    #[test]
    fn failles4_trait_incise() {
        refuse("Paul dit elle viendra.", "Paul dit-elle viendra.");
        refuse("C'est ce que je veux.", "C'est-ce que je veux.");
        // En tête ou après un interrogatif, l'inversion reste permise.
        assert_eq!(accepte("viens tu avec moi ?", "Viens-tu avec moi ?"), [Casse, TraitUnion]);
        assert_eq!(accepte("Que dit il ?", "Que dit-il ?"), [TraitUnion]);
        assert_eq!(accepte("Je viens, dit il.", "Je viens, dit-il."), [TraitUnion]);
    }

    #[test]
    fn failles4_vocabulaire_avale_un_invariant() {
        let v = Vocab::mots(["Sansonnet", "Etienne"]);
        refuse_avec(&v, "Il écrit sans sonnet.", "Il écrit Sansonnet.");
        refuse_avec(&v, "Il viendra avec Paul et tienne parole.", "Il viendra avec Paul Etienne parole.");
    }

    #[test]
    fn failles4_troncature_sans_panique() {
        refuse("je viens demain avec Paul", "Je viens demain avec");
        refuse("Je viens demain avec Paul.", "Je viens demain avec");
        refuse("Je viens demain.", "Je viens");
        refuse("je viens demain", "Je viens");
        assert_eq!(accepte("je viens demain euh", "Je viens demain"), [Casse, Hesitation]);
    }

    #[test]
    fn failles4_forme() {
        refuse("je viens demain", "Je viens  demain.");
        refuse("je viens demain", "Je viens  demain");
        // L'insécable entre deux mots est ramenée à une espace simple (et le point ajouté enlevé).
        assert_eq!(verifier("je viens demain", "Je viens\u{a0}demain.", &vocab()).texte(), Some("Je viens demain"));
        refuse("je viens demain", "Je viens demain :");
        refuse("je viens demain", "Je viens demain,");
        // L'insécable de la typographie française, contre un signe, reste permise.
        assert_eq!(accepte("tu viens ?", "Tu viens\u{a0}?"), [Casse]);
    }

    // --- Quatrième vague : faux refus, désormais acceptés. ---

    #[test]
    fn corrections4_guillemets_et_point() {
        assert_eq!(accepte("il a dit “oui”", "Il a dit « oui »"), [Casse]);
        assert_eq!(accepte("il a dit « oui »", "Il a dit “oui”"), [Casse]);
        assert_eq!(accepte("il a dit \"oui\"", "Il a dit « oui »"), [Casse]);
        assert!(verifier("il a dit “oui”", "Il a dit «\u{a0}oui\u{a0}»", &vocab()).est_accepte());
    }

    #[test]
    fn corrections4_doublon_de_date() {
        // Un mot plein répété n'est pas un bégaiement sûr (relecture I2) : il reste.
        refuse("je viens demain demain", "Je viens demain");
        refuse("Je viens demain. Demain je pars.", "Je viens demain. Je pars.");
    }

    #[test]
    fn corrections4_accents_combinants() {
        let v = verifier("il etait la", "Il e\u{301}tait la\u{300}", &vocab());
        assert_eq!(v.texte(), Some("Il était là"));
    }

    #[test]
    fn corrections4_sigles_et_marques() {
        assert!(accepte("ok merci", "OK, merci").contains(&Casse));
        assert!(accepte("c'est ok", "C'est OK").contains(&Casse));
        assert!(accepte("envoie un sms", "Envoie un SMS").contains(&Casse));
        assert!(accepte("envoie le pdf", "Envoie le PDF").contains(&Casse));
        let v = Vocab::mots(["NVIDIA", "Radeon", "GitHub"]);
        // Sans dictionnaire (mode coupé), « nvidia » peut être un nom : la casse d'un sigle n'est
        // remise qu'avec un dictionnaire qui ne le connaît pas (quatrième relecture, V1 et V2).
        refuse_avec(&v, "j'ai une nvidia", "J'ai une NVIDIA");
        let d = v.clone().avec_dictionnaire(Arc::new(DictionnaireListe::new(["ai", "une", "sur"])));
        assert!(verifier("j'ai une nvidia", "J'ai une NVIDIA", &d).est_accepte());
        assert!(verifier("sur github", "Sur GitHub", &v).est_accepte());
        // Hors liste, les capitales restent refusées ; « Radeon » après un déterminant aussi.
        refuse("je vois la mer", "Je vois la MER.");
        refuse_avec(&v, "la radeon", "La Radeon.");
    }

    #[test]
    fn corrections4_contractions_et_avoir() {
        assert_eq!(accepte("Il ma vu.", "Il m'a vu."), [Elision]);
        assert_eq!(accepte("elle ta dit oui", "Elle t'a dit oui"), [Casse, Elision]);
        assert_eq!(accepte("Ils l'on vu.", "Ils l'ont vu."), [Finale]);
        assert_eq!(accepte("Tu a raison.", "Tu as raison."), [Finale]);
        assert_eq!(accepte("tu l'a vu", "Tu l'as vu"), [Casse, Finale]);
        refuse("Il voit ma maison.", "Il voit m'a maison.");
        refuse("On a vu.", "On ont vu.");
        refuse("Paul a raison.", "Paul as raison.");
    }

    #[test]
    fn corrections4_ou_question() {
        assert_eq!(accepte("Ou est-il ?", "Où est-il ?"), [Accent]);
        assert_eq!(accepte("Ou vas-tu ?", "Où vas-tu ?"), [Accent]);
        refuse("Ou est-il malade ?", "Où est-il malade ?");
    }

    // Laissés refusés (le doute subsiste) : « La ville ou il habite. » (« le bus ou il me
    // conduit » est une alternative), « Mets la la. » (la note de musique), « Je crois quelle
    // vient » (« je sais quelle est la réponse »), « Je veux qu'il vient » (subjonctif : mode qui
    // s'entend), « la radeon » → « La Radeon » (indiscernable de « le mistral » → « le Mistral »).
    #[test]
    fn laisses_refuses() {
        refuse("La ville ou il habite.", "La ville où il habite.");
        refuse("Mets la la.", "Mets la là.");
        refuse("Je crois quelle vient.", "Je crois qu'elle vient.");
        refuse("Je veux qu'il vient.", "Je veux qu'il vienne.");
    }

    #[test]
    fn vocab_construction() {
        let v = vocab();
        assert!(v.contient("claude code"));
        assert!(v.contient("Amboary"));
        assert!(v.est_mot("SOOAVOICE"));
        assert!(!v.contient("cloud code"));
        assert!(Vocab::vide().est_vide());
    }

    // --- Cinquième relecture : ton, élisions, typographie, virgules orphelines. ---

    #[test]
    fn relecture5_ponctuation_de_fin() {
        // Une question dite à l'intonation reste sans point : le point ajouté à la fin est enlevé
        // de la proposition, le reste est jugé.
        let v = vocab();
        assert_eq!(verifier("Tu viens demain", "Tu viens demain.", &v).texte(), Some("Tu viens demain"));
        assert_eq!(verifier("cordialement", "Cordialement.", &v).texte(), Some("Cordialement"));
        assert_eq!(verifier("il a dit “oui”", "Il a dit « oui ».", &v).texte(), Some("Il a dit “oui”"));
        assert_eq!(
            verifier("bonjour à tous, voici le compte rendu", "Bonjour à tous, voici le compte rendu.", &v).texte(),
            Some("Bonjour à tous, voici le compte rendu")
        );
        let r = refuse("Tu viens demain", "Tu viens demain…");
        assert!(r.contains("fin"), "{r}");
        refuse("Tu viens demain", "Tu viens demain..");
        refuse("Tu viens demain", "Tu viens demain . .");
        refuse("Tu viens demain", "Tu viens demain ?");
        refuse("Tu viens demain", "Tu viens demain !");
        refuse("Tu viens demain", "Tu viens. Demain.");
        refuse("il a dit “oui”", "Il a dit “oui.”");
        refuse("Je viens.", "Je viens…");
        refuse("Je viens.", "Je viens");
        assert_eq!(accepte("Attends...", "Attends…"), [Ponctuation]);
        assert_eq!(accepte("tu viens demain", "Tu viens demain"), [Casse]);
    }

    #[test]
    fn relecture5_point_d_exclamation() {
        let r = refuse("Bravo à toute l'équipe.", "Bravo à toute l'équipe !");
        assert!(r.contains("!"), "{r}");
        refuse("Bravo à toute l'équipe !", "Bravo à toute l'équipe.");
        refuse("Super, merci.", "Super ! Merci.");
        refuse("Super ! Merci.", "Super. Merci.");
        assert!(accepte("bravo à toute l'équipe !", "Bravo à toute l'équipe !").contains(&Casse));
    }

    #[test]
    fn relecture5_elision_jamais_retiree() {
        refuse("ceux d'hier", "ceux de hier");
        refuse("Il l'aime.", "Il le aime.");
        refuse("C'est fini.", "Ce est fini.");
        assert_eq!(accepte("je aime le café", "j'aime le café"), [Elision]);
        assert_eq!(accepte("le ami de Paul", "l'ami de Paul"), [Elision]);
    }

    #[test]
    fn relecture5_typographie_ramenee_a_la_source() {
        let v = vocab();
        // Phrase juste : rien ne change pour la seule typographie.
        for (s, c) in [
            ("C'est l'heure.", "C’est l’heure."),
            ("C’est l’heure.", "C'est l'heure."),
            ("Il a dit “oui”.", "Il a dit « oui »."),
            ("Il a dit « oui ».", "Il a dit “oui”."),
            ("Il a dit \"oui\".", "Il a dit «\u{a0}oui\u{a0}»."),
            ("Tu viens ?", "Tu viens\u{202f}?"),
            ("Tu viens\u{a0}?", "Tu viens ?"),
        ] {
            assert_eq!(verifier(s, c, &v).texte(), Some(s), "{s:?} → {c:?}");
        }
        // Avec une vraie correction, la typographie de la source est gardée.
        assert_eq!(verifier("c'est a dire", "C’est-à-dire", &v).texte(), Some("C'est-à-dire"));
        assert_eq!(verifier("il a dit “oui” hier", "Il a dit « oui » hier", &v).texte(), Some("Il a dit “oui” hier"));
        assert_eq!(verifier("je aime", "j’aime", &v).texte(), Some("j'aime"));
        assert_eq!(verifier("l’ami et je aime", "l’ami et j'aime", &v).texte(), Some("l’ami et j’aime"));
    }

    #[test]
    fn relecture5_virgule_orpheline() {
        let r = refuse("Je pense pas que ce soit, hum, nécessaire.", "Je pense pas que ce soit, nécessaire.");
        assert!(r.contains("orpheline"), "{r}");
        refuse("Il est, euh, trois heures.", "Il est, trois heures.");
        refuse("On pourrait, euh, euh, ajouter un test.", "On pourrait, ajouter un test.");
        assert_eq!(accepte("Il est, euh, trois heures.", "Il est trois heures."), [Hesitation]);
        assert_eq!(accepte("On pourrait, euh, euh, ajouter un test.", "On pourrait ajouter un test."), [Hesitation]);
        // Après un marqueur de discours ou contre un nom propre possible, une virgule reste.
        assert_eq!(accepte("Bon, euh, on fait le point.", "Bon, on fait le point."), [Hesitation]);
        refuse("Bon, euh, on fait le point.", "Bon on fait le point.");
        assert_eq!(accepte("Alors, euh, la réunion est décalée.", "Alors, la réunion est décalée."), [Hesitation]);
        assert_eq!(accepte("J'ai vu Paul, euh, Marie et Luc.", "J'ai vu Paul, Marie et Luc."), [Hesitation]);
        refuse("J'ai vu Paul, euh, Marie et Luc.", "J'ai vu Paul Marie et Luc.");
    }

    // --- Sixième vague : assouplissements mesurés sur le banc, chacun avec ses voisins refusés. ---

    #[test]
    fn assouplir6_a_jour() {
        assert_eq!(accepte("Il faut mettre a jour la documentation.", "Il faut mettre à jour la documentation."), [Accent]);
        assert_eq!(accepte("après chaque mise a jour.", "Après chaque mise à jour."), [Casse, Accent]);
        assert_eq!(accepte("Il a mis a jour le code.", "Il a mis à jour le code."), [Accent]);
        refuse("Il a jour de congé.", "Il à jour de congé.");
        refuse("La mise a été faite.", "La mise à été faite.");
        refuse("Le code a jour.", "Le code à jour.");
    }

    #[test]
    fn assouplir6_participe_sujet_nominal() {
        for (s, c) in [
            ("Les données sont stockés dans un fichier local.", "Les données sont stockées dans un fichier local."),
            ("La mise en production est prévu pour jeudi.", "La mise en production est prévue pour jeudi."),
            ("Cette fonctionnalité est très demandé.", "Cette fonctionnalité est très demandée."),
            ("Les variables d'environnement ne sont pas définis.", "Les variables d'environnement ne sont pas définies."),
            ("Les captures d'écran sont joint à ce message.", "Les captures d'écran sont jointes à ce message."),
            ("Les utilisateurs se sont plaint de la lenteur.", "Les utilisateurs se sont plaints de la lenteur."),
        ] {
            assert_eq!(accepte(s, c), [Finale], "{s}");
        }
        // Voisins : sujet qui n'ouvre pas la proposition, nom propre, nombre qui ne suit pas
        // l'auxiliaire, genre inconnu, genre contraire au nom, infinitif après « être ».
        refuse("La semaine dernière Paul est arrivé.", "La semaine dernière Paul est arrivée.");
        refuse("La semaine dernière mon frère est arrivé.", "La semaine dernière mon frère est arrivée.");
        refuse("La réunion de Paul est terminé.", "La réunion de Paul est terminée.");
        refuse("Le chef des équipes est arrivé.", "Le chef des équipes est arrivée.");
        refuse("La plupart des tests sont passé.", "La plupart des tests sont passés.");
        refuse("La plupart des tests sont passé.", "La plupart des tests sont passée.");
        refuse("Mon équipe est prêt.", "Mon équipe est prête.");
        refuse("Les filles sont arrivé.", "Les filles sont arrivés.");
        refuse("Les données sont stockées ici.", "Les données sont stockés ici.");
        refuse("Le serveur est installé.", "Le serveur est installée.");
        refuse("Ces tests sont validé.", "Ces tests sont validée.");
        refuse("Le rapport doit être envoyer ce soir.", "Le rapport doit être envoyé ce soir.");
        refuse("Il est pas arrivé.", "Il est pas arrivés.");
        refuse("Elle est partie.", "Elle est parti.");
    }

    #[test]
    fn assouplir6_participe_avoir() {
        assert_eq!(accepte("Elle a corrigée le problème hier soir.", "Elle a corrigé le problème hier soir."), [Finale]);
        assert_eq!(accepte("Les deux équipes ont travaillés ensemble.", "Les deux équipes ont travaillé ensemble."), [Finale]);
        assert_eq!(accepte("Elle n'a pas corrigée le texte.", "Elle n'a pas corrigé le texte."), [Finale]);
        // Un complément peut précéder (« l' », « nous »), ou rien ne suit le participe.
        refuse("Elle l'a corrigée hier.", "Elle l'a corrigé hier.");
        refuse("Elle a corrigée.", "Elle a corrigé.");
        refuse("Il nous a vus partir.", "Il nous a vu partir.");
        refuse("Elle a mangé une pomme.", "Elle a mangée une pomme.");
        refuse("Les élèves que tu as vus partent.", "Les élèves que tu as vu partent.");
    }

    #[test]
    fn assouplir6_participe_relative() {
        assert_eq!(
            accepte("Les fichiers que tu m'as envoyé sont dans le dossier.", "Les fichiers que tu m'as envoyés sont dans le dossier."),
            [Finale]
        );
        assert_eq!(accepte("Les modifications que nous avons apporté sont minimes.", "Les modifications que nous avons apportées sont minimes."), [Finale]);
        assert_eq!(accepte("J'ai vu la voiture que tu as acheté.", "J'ai vu la voiture que tu as achetée."), [Finale]);
        // Antécédent ambigu (dans un complément), genre inconnu changé, sans « que ».
        refuse("Les photos de la maison que tu as prise sont belles.", "Les photos de la maison que tu as prises sont belles.");
        refuse("Les photos de la maison que tu as prises sont belles.", "Les photos de la maison que tu as prise sont belles.");
        refuse("La voiture du voisin que tu as vu.", "La voiture du voisin que tu as vue.");
        refuse("Ils ont mangé les pommes que tu as cueilli.", "Ils ont mangé les pommes que tu as cueillies.");
        refuse("Les fichiers que tu m'as envoyé.", "Les fichiers que tu m'as envoyée.");
        refuse("Les fichiers dont tu m'as parlé.", "Les fichiers dont tu m'as parlés.");
    }

    #[test]
    fn assouplir6_epithete() {
        assert_eq!(accepte("Les tests unitaire passent tous.", "Les tests unitaires passent tous."), [Finale]);
        assert_eq!(accepte("Les branches fusionné hier peuvent partir.", "Les branches fusionnées hier peuvent partir."), [Finale]);
        assert_eq!(accepte("Les fichiers modifié sont là.", "Les fichiers modifiés sont là."), [Finale]);
        // Après « des » d'un complément ou une préposition, l'épithète peut aller au premier nom ;
        // un nom en apposition n'est pas un adjectif.
        refuse("La liste des fichiers modifié est longue.", "La liste des fichiers modifiés est longue.");
        refuse("Le module avec les tests unitaire marche.", "Le module avec les tests unitaires marche.");
        refuse("Les fichiers client sont prêts.", "Les fichiers clients sont prêts.");
        refuse("Les comptes utilisateur sont prêts.", "Les comptes utilisateurs sont prêts.");
        refuse("Les enfants mange.", "Les enfants manges.");
        refuse("Les tests unitaires passent.", "Les tests unitaire passent.");
    }

    #[test]
    fn assouplir6_verbe_et_sujet_avec_complement() {
        assert_eq!(accepte("Les journaux d'erreur montre un dépassement.", "Les journaux d'erreur montrent un dépassement."), [Finale]);
        assert_eq!(accepte("Les réunions de la semaine dernière était trop longues.", "Les réunions de la semaine dernière étaient trop longues."), [Finale]);
        assert_eq!(accepte("Les enfants avait faim.", "Les enfants avaient faim."), [Finale]);
        refuse("Le père des enfants arrive.", "Le père des enfants arrivent.");
        refuse("Le père des enfants était là.", "Le père des enfants étaient là.");
        refuse("Les tests de Paul était longs.", "Les tests de Paul étaient longs.");
        refuse("Les enfants qui mange.", "Les enfants qui mangent.");
        refuse("Je sais que les enfants était là.", "Je sais que les enfants étaient là.");
        refuse("Les réunions de la semaine prochaine sera longues.", "Les réunions de la semaine prochaine seront longues.");
    }

    #[test]
    fn assouplir6_infinitif_apres_modal_et_pronom() {
        assert_eq!(accepte("Nous allons la présenté demain.", "Nous allons la présenter demain."), [Finale]);
        assert_eq!(accepte("Vous pouvez m'envoyez le fichier ?", "Vous pouvez m'envoyer le fichier ?"), [Finale]);
        assert_eq!(accepte("Je vais vous présenté le projet.", "Je vais vous présenter le projet."), [Finale]);
        refuse("Il vous a présenté le projet.", "Il vous a présenter le projet.");
        refuse("Il la présenté hier.", "Il la présenter hier.");
        refuse("Vous mangez bien.", "Vous manger bien.");
        refuse("Arrêtez le serveur.", "Arrêter le serveur.");
        refuse("Il faut que je vérifier les tests.", "Il faut que je vérifie les tests.");
        refuse("Il faut absolument evite de modifier.", "Il faut absolument éviter de modifier.");
    }

    #[test]
    fn assouplir6_virgule_apres_marqueur_de_tete() {
        assert_eq!(accepte("Attention la base sera indisponible ce soir.", "Attention, la base sera indisponible ce soir."), [Ponctuation]);
        assert_eq!(accepte("en revanche le module reste à revoir.", "En revanche, le module reste à revoir."), [Casse, Ponctuation]);
        assert_eq!(accepte("Il part. Par contre la base reste.", "Il part. Par contre, la base reste."), [Ponctuation]);
        refuse("Voilà la base.", "Voilà, la base.");
        refuse("Paul attention la base.", "Paul attention, la base.");
        refuse("Il dit attention la base.", "Il dit attention, la base.");
        refuse("De plus en plus de tests.", "De plus, en plus de tests.");
        refuse("Il vient de temps en temps.", "Il vient de temps, en temps.");
        refuse("Je viens tout de suite.", "Je viens tout. De suite.");
    }

    #[test]
    fn assouplir6_doublons_chevauchants() {
        assert_eq!(accepte("Je vais je vais regarder ça demain.", "Je vais regarder ça demain."), [Doublon]);
        assert_eq!(accepte("C'est c'est bon pour moi.", "C'est bon pour moi."), [Doublon]);
        assert_eq!(accepte("j'ai vu l'ami l'ami", "j'ai vu l'ami"), [Doublon]);
        refuse("l ami l'ami arrive", "l ami arrive");
        refuse("il l'a la vu", "il l'a vu");
        refuse("Nous nous sommes vus.", "Nous sommes vus.");
        refuse("Je vais je viens.", "Je viens.");
        refuse("C'est ce qu'il dit.", "C'est qu'il dit.");
    }

    #[test]
    fn assouplir6_vocabulaire() {
        let v = Vocab::mots(["llama.cpp", "llama-server", "Radeon", "Claude"]);
        // Plus d'à-peu-près (troisième relecture) : « lama cpp » demande une paire exacte.
        refuse_avec(&v, "Il faut recompiler lama cpp avec Vulkan.", "Il faut recompiler llama.cpp avec Vulkan.");
        refuse_avec(&v, "Le correcteur s'appuie sur lama server.", "Le correcteur s'appuie sur llama-server.");
        // Aux accents près : seulement avec un dictionnaire qui ne connaît pas le mot (mode coupé :
        // « Marché » pourrait devenir « Marche », quatrième relecture V2).
        refuse_avec(&v, "La carte Radéon n'est pas détectée.", "La carte Radeon n'est pas détectée.");
        let d = v.clone().avec_dictionnaire(Arc::new(DictionnaireListe::new(["la", "carte", "pas", "détectée"])));
        assert_eq!(verifier("La carte Radéon n'est pas détectée.", "La carte Radeon n'est pas détectée.", &d).texte(), Some("La carte Radeon n'est pas détectée."));
        refuse_avec(&v, "Le lama mange.", "Le llama mange.");
        refuse_avec(&v, "Le correcteur s'appuie sur lama pas server.", "Le correcteur s'appuie sur llama-server.");
        refuse_avec(&v, "Je vois Claudia.", "Je vois Claude.");
        refuse_avec(&v, "Le Radéon arrive.", "Le Radeon arrive.");
        refuse_avec(&v, "Il faut recompiler lama cpp 2 avec Vulkan.", "Il faut recompiler llama.cpp avec Vulkan.");
    }

    // --- Relecture du 21/12/2026 : vocabulaire de base, casse, doublons, « ben ». ---

    fn vocab_base() -> Vocab {
        let base = include_str!("../../../assets/vocabulaire-base.txt");
        Vocab::de_base(base.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')), Vec::<(String, String)>::new())
    }

    /// Vocabulaire de base avec un dictionnaire qui connaît ces mots (et eux seuls).
    fn base_avec(mots: &[&str]) -> Vocab {
        vocab_base().avec_dictionnaire(std::sync::Arc::new(DictionnaireListe::new(mots)))
    }

    #[test]
    fn relecture_b2_mot_seul_jamais_rapproche() {
        let v = vocab_base();
        refuse_avec(&v, "Je suis en conférence jusqu'à midi.", "Je suis en Confluence jusqu'à midi.");
        refuse_avec(&v, "Il me l'a dit en confidence.", "Il me l'a dit en Confluence.");
        refuse_avec(&v, "Ce film me fascine.", "Ce film me Fascene.");
        refuse_avec(&v, "Sous forme de matrice.", "Sous forme de Maurice.");
        refuse_avec(&v, "Sa nouvelle marotte.", "Sa nouvelle Mayotte.");
        // Une paire explicite reste permise pour un mot seul ; plusieurs mots ne se rapprochent
        // plus (troisième relecture), même vers une forme de l'utilisateur.
        let p = Vocab::new(["Sooavoice", "Claude Code"], [("soavoice", "Sooavoice")]);
        assert!(verifier("Soavoice marche bien.", "Sooavoice marche bien.", &p).est_accepte());
        refuse_avec(&p, "j'utilise cloude code", "j'utilise Claude Code");
    }

    #[test]
    fn relecture_i1_casse_du_vocabulaire_sur_mot_courant() {
        let v = vocab_base();
        for (s, c) in [
            ("Je reviens vite.", "Je reviens Vite."),
            ("C'est vite fait.", "C'est Vite fait."),
            ("Je dois composer un message.", "Je dois Composer un message."),
            ("Pas de signal ici.", "Pas de Signal ici."),
            ("Il boit un whisky pur malt.", "Il boit un whisky pur Malt."),
            ("Le vent, mistral glacial, souffle.", "Le vent, Mistral glacial, souffle."),
            ("Le magnum opus de sa vie.", "Le magnum Opus de sa vie."),
            ("Par doctrine, il refuse.", "Par Doctrine, il refuse."),
            ("Je trouve que Claude code bien.", "Je trouve que Claude Code bien."),
            ("Un sonnet sur sonnet.", "Un sonnet sur Sonnet."),
        ] {
            refuse_avec(&v, s, c);
        }
        // Une casse mêlée ou un sigle sans voyelle sur un mot seul se remet encore ; plusieurs mots
        // ne vont plus jamais vers une forme de base, dictionnaire ou non (troisième relecture).
        assert!(verifier("Le code est sur github.", "Le code est sur GitHub.", &v).est_accepte());
        assert!(verifier("On passe à php 8.3 demain.", "On passe à PHP 8.3 demain.", &v).est_accepte());
        refuse_avec(&v, "j'ouvre google drive", "j'ouvre Google Drive");
        refuse_avec(&v, "j'utilise claude code", "j'utilise Claude Code");
        let d = base_avec(&["code", "utilise", "ouvre", "drive"]);
        refuse_avec(&d, "j'ouvre google drive", "j'ouvre Google Drive");
        refuse_avec(&d, "j'utilise claude code", "j'utilise Claude Code");
        // L'entrée de l'utilisateur : jamais sans dictionnaire ; avec, pas depuis un prénom que la
        // dictée a mis en minuscules (« claude », connu du dictionnaire avec sa majuscule).
        refuse_avec(&Vocab::mots(["Claude Code"]), "j'utilise claude code", "j'utilise Claude Code");
        let prenoms = Arc::new(DictionnaireListe::new(["code", "utilise", "Claude"]));
        refuse_avec(&Vocab::mots(["Claude Code"]).avec_dictionnaire(prenoms), "j'utilise claude code", "j'utilise Claude Code");
        let sans_prenom = Arc::new(DictionnaireListe::new(["code", "utilise"]));
        assert!(verifier("j'utilise claude code", "j'utilise Claude Code", &Vocab::mots(["Claude Code"]).avec_dictionnaire(sans_prenom)).est_accepte());
        // Contre-relecture : après un déterminant, l'expression, pas le nom du produit.
        refuse_avec(&v, "J'ai une passion web depuis toujours.", "J'ai une Passion Web depuis toujours.");
        refuse_avec(&v, "Sa passion web l'occupe.", "Sa Passion Web l'occupe.");
    }

    #[test]
    fn relecture_i2_seuls_les_begaiements_sont_retires() {
        for (s, c) in [
            ("J'aime bien son son.", "J'aime bien son."),
            ("Baisse ton ton.", "Baisse ton."),
            ("J'ai codé ça en C plus plus.", "J'ai codé ça en C plus."),
            ("Oh là là, c'est cher.", "Oh là, c'est cher."),
            ("C'est kif kif.", "C'est kif."),
            ("Il parle très très fort.", "Il parle très fort."),
            ("Mandehana mora mora.", "Mandehana mora."),
            ("Tsara tsara ny andro.", "Tsara ny andro."),
            ("C'est très bien très bien.", "C'est très bien."),
            // Contre-relecture : « son », « ton » noms au milieu de la phrase.
            ("J'aime bien son son de guitare.", "J'aime bien son de guitare."),
            ("Baisse ton ton de voix.", "Baisse ton de voix."),
            ("Le son son est parfait.", "Le son est parfait."),
            ("Son son est trop fort.", "Son est trop fort."),
            ("Ton ton me vexe.", "Ton me vexe."),
        ] {
            refuse(s, c);
        }
        assert_eq!(accepte("Il faut relancer le le serveur.", "Il faut relancer le serveur."), [Doublon]);
        assert_eq!(accepte("je je viens", "je viens"), [Doublon]);
        assert_eq!(accepte("Il faut que que tu valides.", "Il faut que tu valides."), [Doublon]);
    }

    #[test]
    fn relecture_ben_prenom_protege() {
        refuse("Ben arrive demain.", "Arrive demain.");
        refuse("Ben a terminé la migration.", "A terminé la migration.");
        refuse("Ben, tu viens ?", "Tu viens ?");
        refuse("j'ai appelé ben ce matin", "j'ai appelé ce matin");
        refuse("J'ai vu Ben hier.", "J'ai vu hier.");
        assert_eq!(accepte("Ben je crois que c'est corrigé.", "Je crois que c'est corrigé."), [Hesitation, Casse]);
        assert_eq!(accepte("Ben oui, c'est prévu.", "Oui, c'est prévu."), [Hesitation, Casse]);
        assert_eq!(accepte("beh je sais pas", "je sais pas"), [Hesitation]);
        // Contre-relecture : « ben » sujet en minuscules, prénom devant un pronom complément.
        refuse("Oui, ben est là.", "Oui, est là.");
        refuse("Alors ben arrive quand ?", "Alors arrive quand ?");
        refuse("ben arrive demain.", "arrive demain.");
        refuse("Ben vous appelle demain.", "Vous appelle demain.");
        refuse("Ben nous rejoint ce soir.", "Nous rejoint ce soir.");
        refuse("Ben nous a envoyé le devis.", "Nous a envoyé le devis.");
        assert_eq!(accepte("Alors ben je crois que oui.", "Alors je crois que oui."), [Hesitation]);
    }

    // --- Contre-relecture du 21/12/2026 : de vrais mots français ne deviennent pas une forme de base. ---

    #[test]
    fn contre_relecture_vrais_mots_jamais_vers_la_base() {
        let mots = ["défaut", "est", "mal", "caché", "haché", "perdu", "ma", "botte", "hotte", "chaque", "pont", "contrôlé",
            "malgré", "son", "net", "recul", "reste", "tête", "tout", "ce", "qui", "vit", "mortel", "vraie", "passion", "web",
            "Claude", "a", "codé", "ça", "hier", "décode", "message", "Google", "arrive", "en", "dérive", "émet", "communiqué"];
        for v in [vocab_base(), base_avec(&mots)] {
            for (s, c) in [
                ("Le défaut est mal caché.", "Le défaut est malgache."),
                ("Le persil est mal haché.", "Le persil est malgache."),
                ("J'ai perdu ma botte.", "J'ai perdu Mayotte."),
                ("Chaque pont est contrôlé.", "Chaque pentest contrôlé."),
                ("Malgré son net recul, il reste en tête.", "Malgré Sonnet recul, il reste en tête."),
                ("Tout ce qui vit est mortel.", "Tout ce qui Vitest mortel."),
                ("Il a une vraie passion web.", "Il a une vraie Passion Web."),
                ("Claude a codé ça hier.", "Claude Code ça hier."),
                ("Claude décode le message.", "Claude Code le message."),
                ("Google arrive en tête.", "Google Drive en tête."),
                ("Google dérive vers la publicité.", "Google Drive vers la publicité."),
                ("Google émet un communiqué.", "Google Meet un communiqué."),
            ] {
                refuse_avec(&v, s, c);
            }
        }
        // Troisième relecture : un mot inconnu du dictionnaire n'est pas une preuve de faute, plus
        // aucun à-peu-près, ni vers la base ni vers une forme de l'utilisateur.
        let d = base_avec(&["code", "utilise"]);
        refuse_avec(&d, "j'utilise cloude code", "j'utilise Claude Code");
        refuse_avec(&vocab_base(), "j'utilise cloude code", "j'utilise Claude Code");
        let mut u = vocab_base();
        u.ajouter(["Claude Code"], Vec::<(String, String)>::new(), Origine::Utilisateur);
        refuse_avec(&u, "j'utilise cloude code", "j'utilise Claude Code");
        // Une paire exacte reste permise, même depuis de vrais mots.
        let p = Vocab::de_base(Vec::<String>::new(), [("soit voix", "Sooavoice")]);
        assert!(verifier("Il a dit soit voix.", "Il a dit Sooavoice.", &p).est_accepte());
    }

    #[test]
    fn contre_relecture_hesitations_qui_sont_des_noms() {
        for (s, c) in [
            ("J'ai vu M. Bah hier.", "J'ai vu M. Hier."),
            ("J'ai vu M. Bah hier.", "J'ai vu M. hier."),
            ("Il y a un hum dans l'enregistrement.", "Il y a un dans l'enregistrement."),
            ("Je dîne chez Bah ce soir.", "Je dîne chez ce soir."),
            ("J'ai appelé Bah hier.", "J'ai appelé hier."),
            ("Bah arrive demain.", "Arrive demain."),
            ("Tu crois ? Bah !", "Tu crois ? !"),
            ("Bah.", "."),
            ("Hum.", "."),
        ] {
            refuse(s, c);
        }
        // L'hésitation, elle, part encore (décision du 21/12/2026).
        assert_eq!(accepte("Bah oui, c'est prévu.", "Oui, c'est prévu."), [Hesitation, Casse]);
        assert_eq!(accepte("Bah, je sais pas.", "Je sais pas."), [Hesitation, Casse]);
        assert_eq!(accepte("et bah je viens", "et je viens"), [Hesitation]);
        assert_eq!(accepte("Il faut, hum, revoir ça.", "Il faut revoir ça."), [Hesitation]);
        assert_eq!(accepte("Tu crois ? Bah oui.", "Tu crois ? Oui."), [Hesitation, Casse]);
    }

    #[test]
    fn contre_relecture_repetitions_qui_portent_le_sens() {
        for (s, c) in [
            ("La façade est est fissurée.", "La façade est fissurée."),
            ("La zone Est est fermée.", "La zone Est fermée."),
            ("Pour elle elle a tout fait.", "Pour elle a tout fait."),
            ("Chez elle elle se sent bien.", "Chez elle se sent bien."),
            ("Et lui lui a répondu non.", "Et lui a répondu non."),
            ("Avec elles elles partent.", "Avec elles partent."),
        ] {
            refuse(s, c);
        }
        assert_eq!(accepte("je je viens", "je viens"), [Doublon]);
    }

    // --- Troisième relecture du 21/12/2026 : voie prudente. ---

    /// Dictionnaire factice à la Windows : prénoms connus avec leur majuscule seulement, noms
    /// malgaches jamais.
    fn comme_windows(mots: &[&str]) -> Arc<DictionnaireListe> {
        Arc::new(DictionnaireListe::new(mots.iter().copied().chain(["Claudia", "Malo", "Claude", "Paul"])))
    }

    #[test]
    fn troisieme_a0_un_nom_inconnu_ne_rouvre_rien() {
        let d = comme_windows(&["cette", "semaine", "est", "en", "congé", "depuis", "lundi", "code", "python", "hier", "gâche", "encore", "la", "fête"]);
        for v in [vocab_base(), vocab_base().avec_dictionnaire(d)] {
            refuse_avec(&v, "Soa cette semaine est en congé.", "Sooacette semaine est en congé.");
            refuse_avec(&v, "Depuis lundi, claudia code en Python.", "Depuis lundi, Claude Code en Python.");
            refuse_avec(&v, "Hier, malo gâche encore la fête.", "Hier, malgache encore la fête.");
            refuse_avec(&v, "Hery cette fois est là.", "Sooacette fois est là.");
        }
        // Forme d'un nom propre possible : lettres seules avec une voyelle, minuscules ou initiale
        // seule en capitale. Pas un sigle sans voyelle, ni un mot à plusieurs capitales.
        for m in ["Soa", "soa", "claudia", "Rakoto", "Kévin", "léa", "github", "cuda"] {
            assert!(nom_possible(m), "{m}");
        }
        for m in ["rgpd", "pdf", "GITHUB", "chatGPT", "w2v", "PHP", ""] {
            assert!(!nom_possible(m), "{m}");
        }
    }

    #[test]
    fn troisieme_a1_lettres_seules_francaises() {
        let d = DictionnaireListe::new(["sup", "base", "mobile", "clip", "égal", "pi"]);
        for l in ["à", "a", "y", "ô", "ù", "ç", "À"] {
            assert!(mot_francais(&d, l), "{l}");
        }
        for l in ["r", "g", "P", "o"] {
            assert!(!mot_francais(&d, l), "{l}");
        }
        let v = vocab_base().avec_dictionnaire(Arc::new(d));
        refuse_avec(&v, "Il a fait maths sup à base de cours du soir.", "Il a fait maths Supabase de cours du soir.");
        refuse_avec(&v, "J'ai acheté un support mobile à clip.", "J'ai acheté un support MobileCLIP.");
        refuse_avec(&v, "Il a fait égal à pi.", "Il a fait égal API.");
        // Une paire faite de vrais mots dont « à » n'est plus appliquée.
        let p = Vocab::de_base(Vec::<String>::new(), [("sup à base", "Supabase")]).avec_dictionnaire(Arc::new(DictionnaireListe::new(["sup", "base"])));
        assert_eq!(p.paires_de_vrais_mots().len(), 1);
    }

    #[test]
    fn troisieme_a2_formes_de_l_utilisateur() {
        let d = comme_windows(&["malgré", "son", "net", "recul", "il", "reste", "en", "tête", "j", "ai", "perdu", "ma", "botte", "sonnet", "mayotte", "utilise", "code"]);
        let mut u = Vocab::vide();
        u.ajouter(["Sonnet", "Mayotte", "Claude Code", "Sooatek"], [("sonet", "Sonnet")], Origine::Utilisateur);
        for v in [u.clone(), u.clone().avec_dictionnaire(d.clone())] {
            refuse_avec(&v, "Malgré son net recul, il reste en tête.", "Malgré Sonnet recul, il reste en tête.");
            refuse_avec(&v, "J'ai perdu ma botte.", "J'ai perdu Mayotte.");
            refuse_avec(&v, "Depuis lundi, claude code en Python.", "Depuis lundi, Claude Code en Python.");
            refuse_avec(&v, "Depuis lundi, claudia code en Python.", "Depuis lundi, Claude Code en Python.");
            // La paire exacte de l'utilisateur, elle, s'applique.
            assert!(verifier("Il a écrit un sonet.", "Il a écrit un Sonnet.", &v).est_accepte());
        }
        // Collage aux mêmes lettres, accents compris, avec un mot inconnu : oui (« sooa tek »).
        let v = u.avec_dictionnaire(d);
        assert!(verifier("Je travaille chez sooa tek.", "Je travaille chez Sooatek.", &v).est_accepte());
        refuse_avec(&v, "Je travaille chez soa tek.", "Je travaille chez Sooatek.");
    }

    #[test]
    fn troisieme_a3_hesitation_apres_une_conjonction() {
        refuse("Il hésite entre oui et bah.", "Il hésite entre oui et.");
        refuse("Il répond oui ou hum ?", "Il répond oui ou ?");
        assert_eq!(accepte("et bah je viens", "et je viens"), [Hesitation]);
    }
    // --- Défauts adverses de la quatrième relecture : gardien, mode coupé, réponse manquante. ---

    /// V1 : le gardien ne met plus un nom dans la casse d'un sigle de base, en tête de phrase ou
    /// avec une capitale déjà là ; un texte en capitales ne prend pas la casse d'un produit.
    #[test]
    fn quatrieme_v1_casse_du_vocabulaire_au_gardien() {
        let v = vocab_base();
        let d = base_avec(&["signal", "malt", "attention", "au", "le", "est", "prêt"]);
        for vb in [&v, &d] {
            for (s, c) in [
                ("cuda est une tante.", "CUDA est une tante."),
                ("Hier, Cuda est venue.", "Hier, CUDA est venue."),
                ("Seo est arrivée hier.", "SEO est arrivée hier."),
                ("J'ai vu Mme Seo ce matin.", "J'ai vu Mme SEO ce matin."),
                ("Rag est mon chien.", "RAG est mon chien."),
                ("yolo, dit-il.", "YOLO, dit-il."),
                ("ATTENTION AU SIGNAL.", "ATTENTION AU Signal."),
                ("LE MALT EST PRÊT.", "LE Malt EST PRÊT."),
            ] {
                refuse_avec(vb, s, c);
                assert_eq!(crate::passe::passe(s, vb), s);
            }
        }
        // Ce qui reste : la casse mêlée d'un produit, la majuscule de tête.
        assert!(verifier("Le code est sur github.", "Le code est sur GitHub.", &v).est_accepte());
        assert!(verifier("Le code est sur GITHUB.", "Le code est sur GitHub.", &v).est_accepte());
        assert!(verifier("cuda est une tante.", "Cuda est une tante.", &v).est_accepte());
    }

    /// V2 : en mode coupé, un mot seul ne va plus vers une forme de l'utilisateur aux accents près
    /// (on ne peut pas savoir s'il est inconnu).
    #[test]
    fn quatrieme_v2_mode_coupe_mot_seul_utilisateur() {
        let u = Vocab::mots(["Marche", "Opera", "Medium", "Echo", "Meteo", "Cote"]);
        for s in [
            "Marché conclu.",
            "Le marché est conclu. Marché conclu.",
            "Opéra et ballet ce soir.",
            "Médium, il voit l'avenir.",
            "Écho lointain dans la vallée.",
            "Météo du jour : pluie.",
            "Côte sauvage ce week-end.",
        ] {
            assert_eq!(crate::passe::passe(s, &u), s);
        }
        refuse_avec(&u, "Opéra et ballet ce soir.", "Opera et ballet ce soir.");
        // Le dictionnaire en pause (indisponible) vaut mode coupé.
        struct EnPause;
        impl Dictionnaire for EnPause {
            fn est_francais(&self, _: &str) -> Option<bool> {
                None
            }
            fn disponible(&self) -> bool {
                false
            }
        }
        let p = u.clone().avec_dictionnaire(Arc::new(EnPause));
        assert_eq!(crate::passe::passe("Marché conclu.", &p), "Marché conclu.");
        refuse_avec(&p, "Marché conclu.", "Marche conclu.");
        // Un nom de l'utilisateur à casse mêlée se remet encore en mode coupé.
        let s = Vocab::mots(["SooaVoice"]);
        assert!(verifier("J'ouvre sooavoice.", "J'ouvre SooaVoice.", &s).est_accepte());
    }

    /// V3 : la forme capitalisée sans réponse (délai, pause, erreur) compte comme un prénom
    /// possible : pas de collage ni de recasse vers une forme de l'utilisateur.
    #[test]
    fn quatrieme_v3_reponse_manquante_cote_sur() {
        struct Lent;
        impl Dictionnaire for Lent {
            fn est_francais(&self, mot: &str) -> Option<bool> {
                match mot {
                    "claude" => Some(false),
                    "Claude" => None,
                    _ => Some(true),
                }
            }
        }
        let v = Vocab::mots(["Claude Code"]).avec_dictionnaire(Arc::new(Lent));
        let s = "Depuis lundi, claude code en Python.";
        assert_eq!(crate::passe::passe(s, &v), s);
        refuse_avec(&v, s, "Depuis lundi, Claude Code en Python.");
    }

    /// V4 : « euh », « heu » après une conjonction en fin de proposition restent.
    #[test]
    fn quatrieme_v4_hesitation_apres_conjonction() {
        let v = vocab_base();
        for (s, c) in [
            ("Il hésite entre oui et euh.", "Il hésite entre oui et."),
            ("Il hésite entre oui et heu.", "Il hésite entre oui et."),
            ("Il répond oui ou euh ?", "Il répond oui ou ?"),
            ("Tu choisis quoi ? Rouge ou euh.", "Tu choisis quoi ? Rouge ou."),
        ] {
            refuse(s, c);
            assert_eq!(crate::passe::passe(s, &v), s);
        }
        assert_eq!(accepte("et euh je viens", "et je viens"), [Hesitation]);
        assert_eq!(crate::passe::passe("Il vient et euh je pars.", &v), "Il vient et je pars.");
    }

    // --- Relecture tracée du 21/12/2026 (passe M) : formes de l'utilisateur, initiales. ---

    /// M1 : un mot seul ne prend pas la casse d'un sigle de l'utilisateur depuis une majuscule de
    /// nom propre (« Soa » → « SOA »), ni une unité après un nombre (« 5 ml » → « 5 ML »), avec ou
    /// sans dictionnaire.
    #[test]
    fn relecture_m1_mot_seul_vers_sigle_de_l_utilisateur() {
        let u = Vocab::mots(["SOA", "ML", "NVIDIA", "Radeon", "SooaVoice"]);
        let d = u.clone().avec_dictionnaire(Arc::new(DictionnaireListe::new(["je", "vois", "il", "prend", "demain", "ai", "une", "la", "carte", "ouvre"])));
        for v in [&u, &d] {
            for (s, c) in [
                ("Je vois Soa demain.", "Je vois SOA demain."),
                ("Soa arrive demain.", "SOA arrive demain."),
                ("Il prend 5 ml demain.", "Il prend 5 ML demain."),
            ] {
                refuse_avec(v, s, c);
                assert_eq!(crate::passe::passe(s, v), s);
            }
        }
        // Ce qui reste, avec le dictionnaire : un mot inconnu en minuscules, un nom aux accents près,
        // la casse mêlée d'un produit.
        assert!(verifier("j'ai une nvidia", "J'ai une NVIDIA", &d).est_accepte());
        assert!(verifier("La carte Radéon arrive.", "La carte Radeon arrive.", &d).est_accepte());
        assert!(verifier("J'ouvre Sooavoice.", "J'ouvre SooaVoice.", &d).est_accepte());
    }

    /// M2 : deux mots à majuscule ne se collent pas en une forme de l'utilisateur (« Lova Soa » →
    /// « Lovasoa ») ; en minuscules, le collage reste.
    #[test]
    fn relecture_m2_collage_de_deux_noms() {
        let d = Vocab::mots(["Lovasoa"]).avec_dictionnaire(Arc::new(DictionnaireListe::new(["je", "vois", "demain", "arrivent"])));
        for (s, c) in [
            ("Je vois Lova Soa demain.", "Je vois Lovasoa demain."),
            ("Lova Soa arrivent demain.", "Lovasoa arrivent demain."),
        ] {
            refuse_avec(&d, s, c);
            assert_eq!(crate::passe::passe(s, &d), s);
        }
        assert!(verifier("je vois lova soa demain.", "je vois Lovasoa demain.", &d).est_accepte());
    }

    /// M3 : après une initiale et son point (« option A. »), on ne sait pas si la phrase finit :
    /// l'hésitation reste (partie, elle laisserait « A. on part » sans majuscule).
    #[test]
    fn relecture_m3_hesitation_apres_une_initiale() {
        let v = vocab_base();
        for s in ["Je prends l'option A. euh on part demain.", "Je prends l'option A. bah on part demain."] {
            assert_eq!(crate::passe::passe(s, &v), s);
        }
        refuse("Je prends l'option A. euh on part demain.", "Je prends l'option A. on part demain.");
        assert_eq!(crate::passe::passe("Il a dit non. Euh on part demain.", &v), "Il a dit non. On part demain.");
    }
}

//! Vocabulaire de l'utilisateur : liste de mots (contexte passé à Whisper), table de
//! remplacements appliquée après transcription, nettoyage de la sortie brute et jonction
//! avec la phrase précédente.
//!
//! Fichiers utilisateur dans le dossier des données (`%APPDATA%\Sooavoice\`), jamais dans le dépôt :
//! - `vocabulaire.txt` : liste personnelle complète, un terme par ligne, `#` = commentaire ;
//! - `vocabulaire-prompt.txt` : version courte personnelle, prioritaire dans le prompt ;
//! - `remplacements.tsv` : `mal transcrit<TAB>bonne forme`, `#` = commentaire.
//!
//! Les listes génériques (sans nom de client) du dépôt (`assets/`) sont embarquées dans l'exe.
//! Les modifications faites par l'appli conservent les commentaires et l'ordre des fichiers.

#![allow(dead_code)]

use crate::types::{LastInjection, Replacement, VocabSnapshot};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Liste courte générique, injectée dans le prompt après la liste courte personnelle.
const BASE_PROMPT: &str = include_str!("../assets/vocabulaire-prompt.txt");
/// Liste complète générique (sert à la casse « intelligente » : noms propres connus).
const BASE_WORDS: &str = include_str!("../assets/vocabulaire-base.txt");
/// Table de remplacements générique : copiée dans le dossier des données au premier lancement.
const BASE_REPLACEMENTS: &str = include_str!("../assets/remplacements-base.tsv");

pub const VOCAB_FILE: &str = "vocabulaire.txt";
pub const PROMPT_FILE: &str = "vocabulaire-prompt.txt";
/// En tête du prompt de Whisper : la forme écrite des mots-clés malgaches des commandes vocales
/// (Whisper est forcé en français : sans eux il écrit « À pétaou », « Fafaou », « Alpha »…).
/// Court (64 caractères) : le reste du vocabulaire garde sa place.
///
/// « Amboary » y est, malgré la prudence appliquée à « Eny » (voir [`PILOT_PROMPT`]) : une
/// recopie sur un bruit ne déclencherait qu'une correction de ce que Sooavoice vient de taper,
/// jugée par le gardien (le sens ne change jamais) et annulable ; moins grave qu'un « Alefa »
/// recopié (Entrée), déjà accepté ici. Sans le prompt, Whisper l'écrit « Amboarny ».
pub const COMMAND_PROMPT: &[&str] = &["Apetaho", "Fafao", "Fafao daholo", "Alefa", "Amboary", "Sooavoice", "Sooatek"];
/// Mots de contrôle du mode pilote, ajoutés en tête du prompt pour les seuls segments du pilote
/// (banc TTS : « Ajanony » reconnu 3 fois plus souvent ; la dictée ne change pas). Jamais « Eny » :
/// Whisper recopie volontiers un mot du prompt sur un bruit ou un quasi-silence, et une recopie
/// d'un seul mot passe le filtre des recopies ; « Eny. » inventé approuverait un envoi ou un
/// paiement. Une recopie de « Ajanony » (arrêt) ou « Tsia » (refus) est sans danger.
pub const PILOT_PROMPT: &[&str] = &["Ajanony", "Tsia"];
pub const REPLACEMENTS_FILE: &str = "remplacements.tsv";
/// Décisions prises après les réunions (« Mots à vérifier ») : forme entendue, bonne forme, nombre
/// de réunions, date, décision. Créé à la première décision.
pub const APPRENTISSAGE_FILE: &str = "apprentissage.tsv";

/// Prompt d'un segment du mode pilote : mots de contrôle puis le prompt habituel (vide reste vide).
pub fn pilot_prompt(prompt: &str) -> String {
    if prompt.trim().is_empty() {
        return String::new();
    }
    format!("{}, {prompt}", PILOT_PROMPT.join(", "))
}

/// Longueur maximale d'un terme ajouté (la sélection peut être un paragraphe entier).
const MAX_WORD_CHARS: usize = 64;

const VOCAB_HEADER: &str = "\
# Sooavoice — vocabulaire PERSONNEL (ne jamais copier dans le dépôt)
# Format : un terme par ligne, tel qu'il doit être écrit. Lignes # et vides ignorées.
# Ordre = priorité décroissante. Version courte pour le prompt : vocabulaire-prompt.txt.
";
const PROMPT_HEADER: &str = "\
# Sooavoice — version courte PERSONNELLE, injectée dans le prompt Whisper AVANT
# la version courte de base. Ordre = priorité : au-delà du budget, l'appli coupe par la fin.
# Les mots ajoutés par le raccourci « ajouter la sélection » sont insérés en tête.
";
const REPLACEMENTS_HEADER: &str = "\
# Sooavoice — table de remplacements PERSONNELLE (ne jamais copier dans le dépôt)
# Format : mal transcrit<TAB>bonne forme. Lignes # et vides ignorées.
# Mots entiers, sans tenir compte de la casse à gauche ; plus longue correspondance d'abord.
";

const APPRENTISSAGE_HEADER: &str = "\
# Sooavoice — noms revus après les réunions (PERSONNEL, ne jamais copier dans le dépôt)
# Format : forme entendue<TAB>bonne forme<TAB>nombre de réunions<TAB>date<TAB>corrigé ou juste
";

/// Ce que l'utilisateur a décidé d'une forme entendue en réunion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Corrige,
    Juste,
}

/// Une ligne de `apprentissage.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Appris {
    pub entendu: String,
    pub bon: String,
    pub reunions: u32,
    /// AAAA-MM-JJ.
    pub date: String,
    pub decision: Decision,
}

fn parse_appris(line: &str) -> Option<Appris> {
    if line.trim_start().starts_with('#') {
        return None;
    }
    let mut c = line.split('\t').map(str::trim);
    let (entendu, bon) = (c.next()?.to_string(), c.next()?.to_string());
    let reunions = c.next()?.parse().ok()?;
    let date = c.next()?.to_string();
    let decision = match c.next()? {
        "corrigé" => Decision::Corrige,
        "juste" => Decision::Juste,
        _ => return None,
    };
    (!entendu.is_empty() && !bon.is_empty()).then_some(Appris { entendu, bon, reunions, date, decision })
}

#[derive(Debug, PartialEq, Eq)]
pub enum AddOutcome {
    Added,
    AlreadyPresent,
}

/// Fichier texte modifiable ligne par ligne, en conservant commentaires et fins de ligne.
#[derive(Debug, Clone)]
struct LineFile {
    path: PathBuf,
    lines: Vec<String>,
    crlf: bool,
}

impl LineFile {
    /// Lit le fichier ; absent → créé avec `default_content`.
    fn load_or_create(path: PathBuf, default_content: &str) -> Result<Self> {
        if !path.exists() {
            let f = Self::from_text(path, default_content, cfg!(windows));
            f.save()?;
            return Ok(f);
        }
        let bytes = std::fs::read(&path).with_context(|| format!("lecture de {}", path.display()))?;
        let text = String::from_utf8_lossy(&bytes);
        let crlf = text.contains("\r\n");
        Ok(Self::from_text(path, &text, crlf))
    }

    fn from_text(path: PathBuf, text: &str, crlf: bool) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let lines = text.lines().map(|l| l.trim_end_matches('\r').to_string()).collect();
        Self { path, lines, crlf }
    }

    /// Comme [`Self::load_or_create`], sans créer le fichier absent.
    fn load_or_empty(path: PathBuf, default_content: &str) -> Result<Self> {
        if path.exists() {
            Self::load_or_create(path, default_content)
        } else {
            Ok(Self::from_text(path, default_content, cfg!(windows)))
        }
    }

    /// Écriture atomique : fichier temporaire puis renommage (remplace l'existant sous Windows).
    fn save(&self) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("création du dossier {}", dir.display()))?;
        }
        let eol = if self.crlf { "\r\n" } else { "\n" };
        let mut out = self.lines.join(eol);
        out.push_str(eol);
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, out.as_bytes())
            .with_context(|| format!("écriture de {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("remplacement de {}", self.path.display()))?;
        Ok(())
    }

    /// Lignes utiles (ni vides ni commentaires), avec leur index.
    fn entries(&self) -> impl Iterator<Item = (usize, &str)> {
        self.lines
            .iter()
            .enumerate()
            .map(|(i, l)| (i, l.trim()))
            .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'))
    }

    /// Index où insérer « en tête » : après l'en-tête de commentaires du fichier.
    fn head_index(&self) -> usize {
        self.entries().next().map(|(i, _)| i).unwrap_or(self.lines.len())
    }
}

/// Table de remplacements de base livrée (copiée dans remplacements.tsv au premier lancement).
pub fn base_replacements() -> Vec<Replacement> {
    parse_replacements(BASE_REPLACEMENTS)
}

/// Paires de la table de base faites de vrais mots français, que le correcteur n'applique jamais
/// (la dictée, si : voir assets/remplacements-base-vrais-mots.tsv).
const BASE_VRAIS_MOTS: &str = include_str!("../assets/remplacements-base-vrais-mots.tsv");

pub fn base_replacements_vrais_mots() -> Vec<Replacement> {
    parse_replacements(BASE_VRAIS_MOTS)
}

/// Termes d'une liste : une ligne par terme, `#` et lignes vides ignorés.
pub fn parse_word_list(text: &str) -> Vec<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.to_string())
        .collect()
}

/// Table `mal transcrit<TAB>bonne forme` ; les lignes sans tabulation sont ignorées.
pub fn parse_replacements(text: &str) -> Vec<Replacement> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.lines()
        .filter_map(parse_replacement_line)
        .collect()
}

fn parse_replacement_line(line: &str) -> Option<Replacement> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') {
        return None;
    }
    let (from, to) = line.split_once('\t')?;
    let (from, to) = (from.trim(), to.trim());
    if from.is_empty() || to.is_empty() {
        return None;
    }
    Some(Replacement { from: from.to_string(), to: to.to_string() })
}

/// Clé de comparaison : minuscules, blancs fusionnés.
pub(crate) fn key(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Nettoie un terme proposé (sélection copiée) : blancs fusionnés, ponctuation d'encadrement retirée.
pub fn sanitize_word(raw: &str) -> Result<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let wrap = |c: char| {
        c.is_whitespace()
            || matches!(c, ',' | ';' | ':' | '!' | '?' | '«' | '»' | '"' | '“' | '”' | '(' | ')' | '[' | ']')
    };
    let mut trimmed = collapsed.as_str();
    loop {
        let before = trimmed;
        trimmed = trimmed.trim_matches(wrap);
        // Point final retiré, sauf abréviation à points (« S.A. ») ou nom de domaine.
        if let Some(t) = trimmed.strip_suffix('.')
            && !t.contains('.')
        {
            trimmed = t;
        }
        if trimmed == before {
            break;
        }
    }
    if !trimmed.chars().any(|c| c.is_alphanumeric()) {
        bail!("sélection vide");
    }
    if trimmed.chars().count() > MAX_WORD_CHARS {
        bail!("terme trop long ({} caractères, maximum {MAX_WORD_CHARS})", trimmed.chars().count());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        bail!("terme invalide (caractère de contrôle)");
    }
    Ok(trimmed.to_string())
}

/// Lecture/écriture de vocabulaire.txt, vocabulaire-prompt.txt et remplacements.tsv.
pub struct VocabStore {
    vocab: LineFile,
    prompt: LineFile,
    replacements_file: LineFile,
    apprentissage: LineFile,
    words: Vec<String>,
    prompt_words: Vec<String>,
    replacements: Vec<Replacement>,
}

impl VocabStore {
    /// Fichiers absents → créés avec un commentaire d'en-tête (la table de remplacements est
    /// initialisée avec la table générique du dépôt).
    pub fn load(data_dir: &Path) -> Result<Self> {
        let vocab = LineFile::load_or_create(data_dir.join(VOCAB_FILE), VOCAB_HEADER)?;
        let prompt = LineFile::load_or_create(data_dir.join(PROMPT_FILE), PROMPT_HEADER)?;
        let base_rules: Vec<String> = BASE_REPLACEMENTS
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .map(|l| l.trim_end_matches('\r').to_string())
            .collect();
        let default_repl = format!("{REPLACEMENTS_HEADER}{}\n", base_rules.join("\n"));
        let replacements_file =
            LineFile::load_or_create(data_dir.join(REPLACEMENTS_FILE), &default_repl)?;
        let apprentissage = LineFile::load_or_empty(data_dir.join(APPRENTISSAGE_FILE), APPRENTISSAGE_HEADER)?;
        let mut store = Self {
            vocab,
            prompt,
            replacements_file,
            apprentissage,
            words: Vec::new(),
            prompt_words: Vec::new(),
            replacements: Vec::new(),
        };
        store.reparse();
        Ok(store)
    }

    fn reparse(&mut self) {
        self.words = self.vocab.entries().map(|(_, l)| l.to_string()).collect();
        self.prompt_words = self.prompt.entries().map(|(_, l)| l.to_string()).collect();
        self.replacements = self
            .replacements_file
            .lines
            .iter()
            .filter_map(|l| parse_replacement_line(l))
            .collect();
    }

    /// Liste personnelle (vocabulaire.txt).
    pub fn words(&self) -> &[String] {
        &self.words
    }

    /// Liste courte personnelle (vocabulaire-prompt.txt).
    pub fn prompt_words(&self) -> &[String] {
        &self.prompt_words
    }

    pub fn replacements(&self) -> &[Replacement] {
        &self.replacements
    }

    /// Ajoute le terme à la fin de vocabulaire.txt ET en tête de vocabulaire-prompt.txt (un mot
    /// ajouté explicitement doit servir tout de suite de contexte à Whisper).
    /// Même terme à la casse près : la casse est corrigée et le résultat est `Added`.
    pub fn add_word(&mut self, word: &str) -> Result<AddOutcome> {
        let word = sanitize_word(word)?;
        let k = key(&word);
        let mut changed = false;

        let existing: Vec<(usize, String)> = self
            .vocab
            .entries()
            .filter(|(_, l)| key(l) == k)
            .map(|(i, l)| (i, l.to_string()))
            .collect();
        match existing.first() {
            Some((_, l)) if *l == word => {}
            Some((i, _)) => {
                self.vocab.lines[*i] = word.clone();
                changed = true;
            }
            None => {
                self.vocab.lines.push(word.clone());
                changed = true;
            }
        }
        if changed {
            self.vocab.save()?;
        }

        let in_prompt: Vec<(usize, String)> = self
            .prompt
            .entries()
            .filter(|(_, l)| key(l) == k)
            .map(|(i, l)| (i, l.to_string()))
            .collect();
        match in_prompt.first() {
            Some((_, l)) if *l == word => {}
            Some((i, _)) => {
                self.prompt.lines[*i] = word.clone();
                self.prompt.save()?;
                changed = true;
            }
            None if changed => {
                let at = self.prompt.head_index();
                self.prompt.lines.insert(at, word.clone());
                self.prompt.save()?;
            }
            None => {}
        }
        self.reparse();
        Ok(if changed { AddOutcome::Added } else { AddOutcome::AlreadyPresent })
    }

    /// Retient un nom vu après une réunion : ajouté s'il manque, et remonté en tête de la liste
    /// courte (celle qui tient dans le contexte de Whisper). Un mot déjà présent garde sa casse :
    /// contrairement à [`Self::add_word`], rien d'écrit par l'utilisateur n'est réécrit.
    pub fn retenir_nom(&mut self, nom: &str) -> Result<AddOutcome> {
        let nom = sanitize_word(nom)?;
        let k = key(&nom);
        let present = self.words.iter().chain(&self.prompt_words).find(|w| key(w) == k).cloned();
        let ecrit = present.clone().unwrap_or(nom);
        if !self.words.iter().any(|w| key(w) == k) {
            self.vocab.lines.push(ecrit.clone());
            self.vocab.save()?;
        }
        if self.prompt_words.first().is_none_or(|w| key(w) != k) {
            self.prompt.lines.retain(|l| {
                let t = l.trim();
                t.is_empty() || t.starts_with('#') || key(t) != k
            });
            let at = self.prompt.head_index();
            self.prompt.lines.insert(at, ecrit);
            self.prompt.save()?;
        }
        self.reparse();
        Ok(if present.is_some() { AddOutcome::AlreadyPresent } else { AddOutcome::Added })
    }

    /// Décisions prises après les réunions.
    pub fn appris(&self) -> Vec<Appris> {
        self.apprentissage.lines.iter().filter_map(|l| parse_appris(l)).collect()
    }

    /// Note la décision prise pour une forme entendue (une ligne par forme ; une réunion de plus).
    pub fn noter_decision(&mut self, entendu: &str, bon: &str, decision: Decision, date: &str) -> Result<()> {
        let k = key(entendu);
        let pos = self.apprentissage.lines.iter().position(|l| parse_appris(l).is_some_and(|a| key(&a.entendu) == k));
        let deja = pos.and_then(|i| parse_appris(&self.apprentissage.lines[i])).map_or(0, |a| a.reunions);
        let nom = if decision == Decision::Corrige { "corrigé" } else { "juste" };
        let ligne = format!("{entendu}\t{bon}\t{}\t{date}\t{nom}", deja + 1);
        match pos {
            Some(i) => self.apprentissage.lines[i] = ligne,
            None => self.apprentissage.lines.push(ligne),
        }
        self.apprentissage.save()
    }

    fn annuler_decisions(&mut self, si: impl Fn(&Appris) -> bool) -> Result<()> {
        let avant = self.apprentissage.lines.len();
        self.apprentissage.lines.retain(|l| parse_appris(l).is_none_or(|a| !si(&a)));
        if self.apprentissage.lines.len() != avant { self.apprentissage.save() } else { Ok(()) }
    }

    /// Retire le terme (insensible à la casse) des deux listes. Vrai si retiré quelque part.
    /// Annule aussi ce qui a été décidé de lui après une réunion : il pourra être demandé de nouveau.
    pub fn remove_word(&mut self, word: &str) -> Result<bool> {
        let k = key(word);
        if k.is_empty() {
            return Ok(false);
        }
        self.annuler_decisions(|a| key(&a.bon) == k || key(&a.entendu) == k)?;
        let mut removed = false;
        for file in [&mut self.vocab, &mut self.prompt] {
            let before = file.lines.len();
            file.lines.retain(|l| {
                let t = l.trim();
                t.is_empty() || t.starts_with('#') || key(t) != k
            });
            if file.lines.len() != before {
                file.save()?;
                removed = true;
            }
        }
        self.reparse();
        Ok(removed)
    }

    /// Remplace une règle existante de même `from` (insensible à la casse), sinon ajoute à la fin.
    pub fn add_replacement(&mut self, r: Replacement) -> Result<()> {
        if [&r.from, &r.to].iter().any(|s| s.contains(['\t', '\n', '\r'])) {
            bail!("remplacement invalide (tabulation ou saut de ligne)");
        }
        let from = r.from.split_whitespace().collect::<Vec<_>>().join(" ");
        let to = r.to.trim().to_string();
        if from.is_empty() || to.is_empty() {
            bail!("remplacement incomplet : les deux formes sont nécessaires");
        }
        if from == to {
            bail!("les deux formes sont identiques");
        }
        let line = format!("{from}\t{to}");
        let k = key(&from);
        let pos = self.replacements_file.lines.iter().position(|l| {
            parse_replacement_line(l).is_some_and(|x| key(&x.from) == k)
        });
        match pos {
            Some(i) => self.replacements_file.lines[i] = line,
            None => self.replacements_file.lines.push(line),
        }
        self.replacements_file.save()?;
        self.reparse();
        Ok(())
    }

    /// Retire la règle, et annule ce qui a été décidé de cette forme après une réunion.
    pub fn remove_replacement(&mut self, from: &str) -> Result<bool> {
        let k = key(from);
        self.annuler_decisions(|a| key(&a.entendu) == k)?;
        let before = self.replacements_file.lines.len();
        self.replacements_file
            .lines
            .retain(|l| parse_replacement_line(l).is_none_or(|x| key(&x.from) != k));
        let removed = self.replacements_file.lines.len() != before;
        if removed {
            self.replacements_file.save()?;
            self.reparse();
        }
        Ok(removed)
    }

    /// Vocabulaire compilé pour le moteur.
    /// Ordre du prompt : mots-clés des commandes, liste courte personnelle, liste courte générique,
    /// puis liste personnelle complète ; tronqué à `max_prompt_chars` (le moteur borne en plus en
    /// jetons). `amboary` : commande « Amboary » activée (`[commandes] correct_enabled`) ; coupée,
    /// son mot-clé n'est pas dans le prompt (une recopie sur un bruit ne sert à rien).
    pub fn snapshot(&self, use_prompt: bool, max_prompt_chars: usize, amboary: bool) -> Arc<VocabSnapshot> {
        let base_prompt = parse_word_list(BASE_PROMPT);
        let base_words = parse_word_list(BASE_WORDS);

        let prompt = if use_prompt {
            let commands: Vec<String> = COMMAND_PROMPT.iter().filter(|w| amboary || **w != "Amboary").map(|w| w.to_string()).collect();
            let cands = dedup(
                commands
                    .iter()
                    .chain(self.prompt_words.iter())
                    .chain(base_prompt.iter())
                    .chain(self.words.iter()),
            );
            build_prompt(&cands, max_prompt_chars)
        } else {
            String::new()
        };
        let personnels = dedup(self.prompt_words.iter().chain(self.words.iter())).len();
        let words = dedup(
            self.prompt_words
                .iter()
                .chain(self.words.iter())
                .chain(base_prompt.iter())
                .chain(base_words.iter()),
        );
        Arc::new(VocabSnapshot { prompt, words, personnels, replacements: self.replacements.clone() })
    }
}

fn dedup<'a>(it: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    it.filter(|w| seen.insert(key(w))).cloned().collect()
}

/// Dossier des données utilisateur : `%APPDATA%\Sooavoice`.
pub fn default_data_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Sooavoice")
}

/// « Sooatek, Velonova, …, Whisper. » : termes séparés par des virgules, terminés par un point,
/// coupés par la fin (termes entiers) pour tenir dans `max_chars`.
/// Pas de préfixe « Glossaire : » : une liste propre sert aussi de modèle de style à Whisper.
pub fn build_prompt(words: &[String], max_chars: usize) -> String {
    let mut out = String::new();
    let mut len = 0usize;
    for w in words {
        let w = w.trim();
        if w.is_empty() {
            continue;
        }
        let wl = w.chars().count();
        let sep = if out.is_empty() { 0 } else { 2 };
        // +1 pour le point final
        if len + sep + wl + 1 > max_chars {
            break;
        }
        if sep > 0 {
            out.push_str(", ");
        }
        out.push_str(w);
        len += sep + wl;
    }
    if !out.is_empty() && !out.ends_with('.') {
        out.push('.');
    }
    out
}

// ------------------------------------------------------------------ nettoyage

/// Annotations non verbales que Whisper met entre parenthèses ou crochets.
const ANNOTATIONS: &[&str] = &[
    "rires", "rire", "musique", "applaudissements", "silence", "bruit", "bruits", "toux",
    "soupir", "soupirs", "inaudible", "musique de fond", "musique douce", "générique",
    "music", "laughs", "laughter", "applause", "noise", "bip", "sonnerie",
];

/// Hallucinations « fortes » : toute phrase qui les contient est retirée.
const STRONG_HALLUCINATIONS: &[&str] = &[
    "amara.org",
    "amara org",
    "sous-titres réalisés par",
    "sous-titres realises par",
    "sous-titres par",
    "sous-titres fait par",
    "sous-titrage par",
    "sous-titrage st'",
    "sous-titrage st 501",
    "sous-titrage société radio-canada",
];

/// Hallucinations « faibles » : retirées seulement si la phrase entière est exactement celle-ci ET
/// que le segment est suspect (probabilité « pas de parole » notable ou parole très courte).
/// « Merci de votre attention. » n'y figure plus : c'est une vraie formule de fin de mail.
const WEAK_HALLUCINATIONS: &[&str] = &[
    "merci d'avoir regardé",
    "merci d'avoir regardé cette vidéo",
    "abonnez-vous",
    "abonnez-vous à la chaîne",
    "n'oubliez pas de vous abonner",
    "n'hésitez pas à vous abonner",
    "à bientôt pour une nouvelle vidéo",
    "sous-titres",
];

/// Comparaison souple : minuscules, ’ → ', ponctuation de bord retirée, blancs fusionnés.
fn soft(s: &str) -> String {
    let s = s.replace('’', "'").to_lowercase();
    let s = s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '.' | '!' | '?' | '…' | ',' | ';' | ':' | '-' | '«' | '»' | '"'));
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Mots (lettres/chiffres) en minuscules, pour comparer au prompt.
fn plain_words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_string())
        .collect()
}

/// Retire `(…)` et `[…]` / `*…*` quand le contenu est une annotation connue ; `[…]` toujours.
fn strip_annotations(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let close = match c {
            '[' => Some(']'),
            '(' => Some(')'),
            '*' => Some('*'),
            _ => None,
        };
        if let Some(close) = close
            && let Some(rel) = chars[i + 1..].iter().position(|&x| x == close)
        {
            let inner: String = chars[i + 1..i + 1 + rel].iter().collect();
            let inner_soft = soft(&inner);
            let is_annot = c == '['
                || ANNOTATIONS.contains(&inner_soft.as_str())
                || inner_soft.starts_with("musique")
                || inner_soft.starts_with("rires");
            if is_annot {
                i += rel + 2;
                continue;
            }
        }
        if !matches!(c, '♪' | '♫' | '♬' | '🎵' | '🎶') {
            out.push(c);
        }
        i += 1;
    }
    out
}

/// Découpe en phrases en gardant la ponctuation finale.
fn split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        cur.push(c);
        let ender = matches!(c, '.' | '!' | '?' | '…');
        let next_is_space_or_end = chars.get(i + 1).is_none_or(|n| n.is_whitespace());
        if ender && next_is_space_or_end {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

/// Ramène à une seule occurrence un groupe de 1 à 6 mots répété au moins 4 fois d'affilée
/// (boucle d'hallucination typique de Whisper).
fn collapse_loops(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let norm: Vec<String> = words.iter().map(|w| soft(w)).collect();
    let mut out: Vec<&str> = Vec::with_capacity(words.len());
    let mut i = 0;
    'outer: while i < words.len() {
        for n in 1..=6 {
            if i + n * 4 > words.len() {
                break;
            }
            let mut reps = 1;
            while i + (reps + 1) * n <= words.len()
                && norm[i + reps * n..i + (reps + 1) * n] == norm[i..i + n]
            {
                reps += 1;
            }
            if reps >= 4 {
                out.extend_from_slice(&words[i..i + n]);
                i += reps * n;
                continue 'outer;
            }
        }
        out.push(words[i]);
        i += 1;
    }
    out.join(" ")
}

/// Motif de rejet d'un segment par le nettoyage (journalisé sans le texte).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanReject {
    /// Rien de lisible après nettoyage (balises, ponctuation).
    Empty,
    /// Hallucination connue (« Sous-titres réalisés par… », « Merci d'avoir regardé »…).
    Hallucination,
    /// Le texte ne fait que recopier le prompt de vocabulaire.
    PromptCopy,
}

impl CleanReject {
    pub fn label(self) -> &'static str {
        match self {
            CleanReject::Empty => "vide après nettoyage",
            CleanReject::Hallucination => "hallucination connue",
            CleanReject::PromptCopy => "recopie du prompt",
        }
    }
}

/// Recopie du prompt : à partir de ce nombre de mots, rejetée même si le segment n'est pas suspect.
const PROMPT_COPY_ALWAYS_WORDS: usize = 8;

/// Nettoyage de la sortie brute : trim, suppression des balises [Musique] (rires) ♪, des « ... » de
/// tête, des hallucinations connues (Amara.org, « Merci d'avoir regardé »…), des boucles de
/// répétition, et du texte qui ne fait que recopier le prompt. `None` = segment à jeter.
/// (Forme historique, segment considéré comme suspect : voir `clean_transcript_ex`.)
pub fn clean_transcript(raw: &str, prompt: &str) -> Option<String> {
    clean_transcript_ex(raw, prompt, true).ok()
}

/// Nettoyage avec le motif de rejet. `suspect` : segment douteux (no_speech notable, parole très
/// courte) ; les hallucinations « faibles » et les courtes recopies du prompt ne sont rejetées que
/// dans ce cas, pour ne jamais jeter une vraie phrase dictée qui leur ressemble.
pub fn clean_transcript_ex(raw: &str, prompt: &str, suspect: bool) -> Result<String, CleanReject> {
    let text = strip_annotations(raw.trim());
    let mut dropped_hallucination = false;

    let mut kept: Vec<String> = Vec::new();
    for sentence in split_sentences(&text) {
        let s = soft(&sentence);
        if s.is_empty() {
            continue;
        }
        if STRONG_HALLUCINATIONS.iter().any(|h| s.contains(h)) {
            dropped_hallucination = true;
            continue;
        }
        if suspect && WEAK_HALLUCINATIONS.contains(&s.as_str()) {
            dropped_hallucination = true;
            continue;
        }
        kept.push(sentence.trim().to_string());
    }
    let text = kept.join(" ");
    let text = collapse_loops(&text);

    // « ... » / « … » / tirets de tête, ponctuation orpheline au début
    let text = text
        .trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, '.' | '…' | ',' | ';' | ':' | '-' | '–' | '—')
        })
        .trim()
        .to_string();

    if !text.chars().any(|c| c.is_alphanumeric()) {
        return Err(if dropped_hallucination { CleanReject::Hallucination } else { CleanReject::Empty });
    }

    // Recopie du prompt : au moins 4 mots (8 si le segment n'est pas suspect) qui forment une suite
    // contiguë des mots du prompt.
    let tw = plain_words(&text);
    let pw = plain_words(prompt);
    let min_words = if suspect { 4 } else { PROMPT_COPY_ALWAYS_WORDS };
    if tw.len() >= min_words && pw.len() >= tw.len() && pw.windows(tw.len()).any(|w| w == tw.as_slice()) {
        return Err(CleanReject::PromptCopy);
    }
    Ok(text)
}

// ------------------------------------------------------------------ fin de phrase inachevée

/// Mots qui ne terminent jamais une phrase française : déterminants, prépositions, conjonctions,
/// pronoms sujets. Volontairement prudent (pas « un », « pour », « avec », « donc », « où »…, qui
/// peuvent finir une phrase).
const UNFINISHED_END_WORDS: &[&str] = &[
    "le", "la", "les", "l", "des", "du", "de", "d", "au", "aux", "à", "en", "dans", "sur", "sous", "par",
    "chez", "vers", "entre", "et", "ou", "mais", "que", "qu", "car", "ni", "parce", "puisque", "lorsque",
    "dont", "je", "j", "tu", "il", "ils", "on", "me", "m", "te", "t", "se", "s", "ne", "n", "ce", "c",
    "cet", "cette", "ces", "mon", "ma", "mes", "ton", "ta", "tes", "son", "sa", "ses", "notre", "nos",
    "votre", "vos",
];

/// Retire la ponctuation finale d'un segment qui ne se termine visiblement pas comme une phrase :
/// Whisper en met une à chaque segment, y compris quand la pause n'était qu'une hésitation
/// (« Je pense que. », « Je pense que... », « Il faut envoyer le devis à ? »).
/// Retirée seulement si le dernier mot ne peut pas finir une phrase (et le segment a plus d'un
/// mot : « Et ? » reste une vraie question). `forced_cut` : segment coupé de force en pleine
/// parole, « . » ou « … » final toujours retiré. « ! » n'est jamais retiré.
pub fn soften_unfinished_end(text: &str, forced_cut: bool) -> String {
    let t = text.trim_end();
    let body = t.trim_end_matches(['.', '…', '?']).trim_end();
    if body.len() == t.len() || body.is_empty() {
        return text.to_string();
    }
    let ending = &t[body.len()..];
    if forced_cut && !ending.contains('?') {
        return body.to_string();
    }
    let words = body.split_whitespace().count();
    let last = body
        .split_whitespace()
        .next_back()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’')
        .to_lowercase();
    let last = last.trim_end_matches(['\'', '’']);
    if words > 1 && UNFINISHED_END_WORDS.contains(&last) {
        body.to_string()
    } else {
        text.to_string()
    }
}

// ------------------------------------------------------------------ remplacements

/// Caractère « intérieur de mot » : lettres, chiffres, apostrophes, tiret.
pub(crate) fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '\'' | '’' | '-' | '_')
}

/// Vrai si `out` se termine par une élision française (« l' », « d’ », « qu' », « jusqu' »…) :
/// le mot suivant commence alors une frontière de mot malgré l'apostrophe.
fn after_elision(out: &str) -> bool {
    let Some(stripped) = out.strip_suffix('\'').or_else(|| out.strip_suffix('’')) else {
        return false;
    };
    let word: String = stripped
        .chars()
        .rev()
        .take_while(|c| c.is_alphabetic())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let before = &stripped[..stripped.len() - word.len()];
    if before.chars().next_back().is_some_and(is_word_char) {
        return false;
    }
    matches!(
        word.to_lowercase().as_str(),
        "l" | "d" | "j" | "m" | "n" | "s" | "t" | "c" | "qu" | "jusqu" | "lorsqu" | "puisqu" | "quoiqu"
    )
}

fn eq_ci(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// Longueur (en octets de `text`) de la correspondance de `pat` au début de `text`, ou None.
/// Un blanc du motif accepte un ou plusieurs blancs du texte.
fn match_at(text: &str, pat: &[char]) -> Option<usize> {
    let mut it = text.char_indices().peekable();
    let mut pi = 0;
    while pi < pat.len() {
        let p = pat[pi];
        if p.is_whitespace() {
            // au moins un blanc
            match it.peek() {
                Some((_, c)) if c.is_whitespace() => {}
                _ => return None,
            }
            while matches!(it.peek(), Some((_, c)) if c.is_whitespace()) {
                it.next();
            }
            while pi < pat.len() && pat[pi].is_whitespace() {
                pi += 1;
            }
            continue;
        }
        match it.next() {
            Some((_, c)) if eq_ci(c, p) => pi += 1,
            _ => return None,
        }
    }
    Some(it.peek().map(|(i, _)| *i).unwrap_or(text.len()))
}

/// Remplacements sur mots entiers, insensibles à la casse, frontières Unicode (lettres, chiffres,
/// apostrophe et tiret sont intérieurs au mot). Plus longue règle d'abord, une seule passe
/// (pas de remplacement en cascade).
pub fn apply_replacements(text: &str, rules: &[Replacement]) -> String {
    if rules.is_empty() || text.is_empty() {
        return text.to_string();
    }
    // Motifs normalisés (blancs fusionnés), triés du plus long au plus court.
    let mut pats: Vec<(Vec<char>, &str)> = rules
        .iter()
        .map(|r| {
            let p: Vec<char> = r.from.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
            (p, r.to.as_str())
        })
        .filter(|(p, _)| !p.is_empty())
        .collect();
    pats.sort_by(|a, b| b.0.len().cmp(&a.0.len()));

    let mut out = String::with_capacity(text.len());
    let mut prev: Option<char> = None;
    let mut i = 0;
    'scan: while i < text.len() {
        let rest = &text[i..];
        for (pat, to) in &pats {
            let first = pat[0];
            let last = pat[pat.len() - 1];
            if is_word_char(first) && prev.is_some_and(is_word_char) && !after_elision(&out) {
                continue;
            }
            if let Some(len) = match_at(rest, pat) {
                let next = rest[len..].chars().next();
                if is_word_char(last) && next.is_some_and(is_word_char) {
                    continue;
                }
                // Casse : « Bug » en début de phrase devient « Bogue », pas « bogue ».
                let src_upper = rest.chars().next().is_some_and(char::is_uppercase);
                let to_lower = to.chars().next().is_some_and(char::is_lowercase);
                if src_upper && to_lower {
                    out.push_str(&upper_first(to));
                } else {
                    out.push_str(to);
                }
                prev = rest[..len].chars().last();
                i += len;
                continue 'scan;
            }
        }
        let c = rest.chars().next().unwrap();
        out.push(c);
        prev = Some(c);
        i += c.len_utf8();
    }
    out
}

// ------------------------------------------------------------------ jonction

/// Débuts de texte qui se collent à la phrase précédente sans espace.
fn glues_left(c: char) -> bool {
    matches!(c, ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '»' | '…')
}

fn ends_sentence(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '…')
}

/// Préfixe d'espace (et casse si `smart_case`) selon l'injection précédente :
/// même fenêtre, moins de `join_window`, dernier caractère non blanc → " " devant,
/// sauf si `text` commence par , . ; : ! ? ) » …
///
/// `smart_case` (phrase jointe uniquement) : après une phrase non terminée, la majuscule initiale
/// est retirée sauf si le premier mot est un terme du vocabulaire, un sigle ou « I » ; après une
/// phrase terminée, une minuscule initiale est mise en majuscule.
pub fn join_with_previous(
    text: &str,
    prev: Option<&LastInjection>,
    target_hwnd: isize,
    now: Instant,
    join_window: Duration,
    smart_case: bool,
    vocab_words: &[String],
) -> String {
    let Some(first) = text.chars().next() else {
        return String::new();
    };
    let joined = prev.filter(|p| {
        p.hwnd == target_hwnd
            && now.saturating_duration_since(p.at) <= join_window
            && p.last_char.is_some_and(|c| !c.is_whitespace())
    });
    let Some(p) = joined else {
        return text.to_string();
    };
    let last = p.last_char.unwrap_or(' ');

    let mut body = text.to_string();
    if smart_case {
        let first_word: String = text.split_whitespace().next().unwrap_or("").to_string();
        let bare = first_word.trim_end_matches(|c: char| !c.is_alphanumeric());
        if ends_sentence(last) {
            if first.is_lowercase() {
                body = upper_first(text);
            }
        } else if first.is_uppercase() {
            let letters: Vec<char> = bare.chars().filter(|c| c.is_alphabetic()).collect();
            let is_acronym = letters.len() > 1 && letters.iter().all(|c| c.is_uppercase());
            // Terme du vocabulaire : le mot seul, un terme de plusieurs mots écrit en entier, ou le
            // premier mot d'un tel terme s'il n'est pas un mot-outil (« Claude » de « Claude Code »
            // est protégé ; « La » de « La Réunion » ne l'est que suivi de « Réunion »).
            let tool_word = UNFINISHED_END_WORDS.contains(&bare.to_lowercase().as_str());
            let in_vocab = vocab_words.iter().any(|w| {
                w == bare
                    || (w.contains(' ') && text.starts_with(w.as_str()))
                    || (!tool_word && w.split_whitespace().next() == Some(bare))
            });
            if !is_acronym && !in_vocab && bare != "I" {
                body = lower_first(text);
            }
        }
    }

    if glues_left(first) {
        body
    } else {
        format!(" {body}")
    }
}

pub(crate) fn upper_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {

    #[test]
    fn prompt_du_pilote() {
        assert_eq!(pilot_prompt("Apetaho, Fafao, Sooatek."), "Ajanony, Tsia, Apetaho, Fafao, Sooatek.");
        // Jamais « Eny » : une recopie du prompt sur un bruit vaudrait un oui.
        assert!(!PILOT_PROMPT.iter().any(|w| crate::voicecmd::normalize(w) == "eny"));
        assert_eq!(pilot_prompt(""), "");
    }
    use super::*;

    fn r(from: &str, to: &str) -> Replacement {
        Replacement { from: from.into(), to: to.into() }
    }

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "sooavoice-test-vocab-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    // ---- remplacements

    #[test]
    fn replacement_basic_and_case() {
        let rules = vec![r("soatek", "Sooatek")];
        assert_eq!(apply_replacements("Chez soatek, on code.", &rules), "Chez Sooatek, on code.");
        assert_eq!(apply_replacements("SOATEK et Soatek", &rules), "Sooatek et Sooatek");
    }

    #[test]
    fn replacement_whole_words_only() {
        let rules = vec![r("soatek", "Sooatek")];
        assert_eq!(apply_replacements("soateks soatekement", &rules), "soateks soatekement");
        assert_eq!(apply_replacements("xsoatek", &rules), "xsoatek");
        // tiret et apostrophe sont intérieurs au mot, sauf après une élision française (d', l', qu'…)
        assert_eq!(apply_replacements("soatek-like d'soatek", &rules), "soatek-like d'Sooatek");
        assert_eq!(apply_replacements("aujourd'soatek", &rules), "aujourd'soatek");
        // ponctuation = frontière
        assert_eq!(apply_replacements("(soatek)", &rules), "(Sooatek)");
    }

    #[test]
    fn replacement_accents_are_letters() {
        let rules = vec![r("ecole", "École"), r("élan", "Élan")];
        // « écoles » ne contient pas le mot « ecole » ; « é » est une lettre (pas une frontière)
        assert_eq!(apply_replacements("écoles ecole", &rules), "écoles École");
        assert_eq!(apply_replacements("ÉLAN élancé", &rules), "Élan élancé");
        assert_eq!(apply_replacements("bécole", &rules), "bécole");
    }

    #[test]
    fn replacement_multiword_flexible_spaces_and_longest_first() {
        let rules = vec![r("tek", "TEK"), r("soa tek", "Sooatek"), r("PHP to shell", "PHP2Shell")];
        assert_eq!(apply_replacements("chez soa   tek", &rules), "chez Sooatek");
        assert_eq!(apply_replacements("le tek", &rules), "le TEK");
        assert_eq!(apply_replacements("le projet php TO shell.", &rules), "le projet PHP2Shell.");
        // « soatek » sans espace n'est pas « soa tek »
        assert_eq!(apply_replacements("soatek", &rules), "soatek");
    }

    #[test]
    fn replacement_single_pass_no_cascade() {
        let rules = vec![r("a", "b"), r("b", "c")];
        assert_eq!(apply_replacements("a b", &rules), "b c");
    }

    #[test]
    fn replacement_with_base_table() {
        let rules = parse_replacements(BASE_REPLACEMENTS);
        assert!(rules.len() > 20, "table de base lue : {}", rules.len());
        assert_eq!(
            apply_replacements("Je travaille chez Soatech sur PHP deux shell.", &rules),
            "Je travaille chez Sooatek sur PHP2Shell."
        );
    }

    // ---- prompt

    #[test]
    fn prompt_build_and_truncate() {
        let w: Vec<String> = ["Sooatek", "Velonova", "Antananarivo"].iter().map(|s| s.to_string()).collect();
        assert_eq!(build_prompt(&w, 600), "Sooatek, Velonova, Antananarivo.");
        // « Sooatek, Velonova. » = 18 caractères
        assert_eq!(build_prompt(&w, 18), "Sooatek, Velonova.");
        assert_eq!(build_prompt(&w, 17), "Sooatek.");
        assert_eq!(build_prompt(&w, 3), "");
        assert_eq!(build_prompt(&["S.A.".to_string()], 100), "S.A.");
    }

    // ---- nettoyage

    #[test]
    fn clean_basic() {
        assert_eq!(clean_transcript("  Bonjour à tous.  ", ""), Some("Bonjour à tous.".into()));
        assert_eq!(clean_transcript("... la suite du texte", ""), Some("la suite du texte".into()));
        assert_eq!(clean_transcript("…Et puis", ""), Some("Et puis".into()));
    }

    #[test]
    fn clean_annotations() {
        assert_eq!(clean_transcript("[Musique]", ""), None);
        assert_eq!(clean_transcript("♪ ♪ ♪", ""), None);
        assert_eq!(clean_transcript("(rires) C'est drôle.", ""), Some("C'est drôle.".into()));
        assert_eq!(clean_transcript("*Musique douce*", ""), None);
        // parenthèse ordinaire conservée
        assert_eq!(clean_transcript("Voir (annexe deux).", ""), Some("Voir (annexe deux).".into()));
    }

    #[test]
    fn clean_hallucinations() {
        assert_eq!(clean_transcript("Sous-titres réalisés par la communauté d'Amara.org", ""), None);
        assert_eq!(clean_transcript("Merci d'avoir regardé !", ""), None);
        assert_eq!(clean_transcript("Merci d’avoir regardé cette vidéo.", ""), None);
        assert_eq!(
            clean_transcript("On se voit demain. Sous-titrage Société Radio-Canada", ""),
            Some("On se voit demain.".into())
        );
        // « Merci. » seul est une vraie phrase de dictée
        assert_eq!(clean_transcript("Merci.", ""), Some("Merci.".into()));
        assert_eq!(
            clean_transcript("Merci d'avoir regardé le devis hier.", ""),
            Some("Merci d'avoir regardé le devis hier.".into())
        );
    }

    #[test]
    fn clean_prompt_copy() {
        let prompt = "Sooatek, PHP2Shell, Tsiaro, Milo, Symfony, Drupal.";
        assert_eq!(clean_transcript("Sooatek, PHP2Shell, Tsiaro, Milo.", prompt), None);
        assert_eq!(clean_transcript("Sooatek.", prompt), Some("Sooatek.".into()));
        assert_eq!(
            clean_transcript("Chez Sooatek on utilise Symfony.", prompt),
            Some("Chez Sooatek on utilise Symfony.".into())
        );
    }

    #[test]
    fn clean_loops() {
        assert_eq!(
            clean_transcript("Et alors et alors et alors et alors et alors on part.", ""),
            Some("Et alors on part.".into())
        );
        assert_eq!(clean_transcript("très très très bien", ""), Some("très très très bien".into()));
    }

    // ---- jonction

    #[test]
    fn remplacement_apres_elision_et_casse() {
        let rules = vec![r("api platform", "API Platform"), r("bug", "bogue"), r("soatek", "Sooatek")];
        assert_eq!(apply_replacements("l'api platform répond", &rules), "l'API Platform répond");
        assert_eq!(apply_replacements("d’api platform", &rules), "d’API Platform");
        assert_eq!(apply_replacements("qu'soatek", &rules), "qu'Sooatek");
        // pas une élision : « aujourd'hui » reste un mot entier
        assert_eq!(apply_replacements("aujourd'bug", &rules), "aujourd'bug");
        // casse du début conservée
        assert_eq!(apply_replacements("Bug corrigé, un bug de moins.", &rules), "Bogue corrigé, un bogue de moins.");
        // cible déjà en majuscule : inchangée
        assert_eq!(apply_replacements("Soatek et soatek", &rules), "Sooatek et Sooatek");
    }

    #[test]
    fn fin_de_phrase_inachevee() {
        assert_eq!(soften_unfinished_end("Je pense que.", false), "Je pense que");
        assert_eq!(soften_unfinished_end("Il faut envoyer le devis à.", false), "Il faut envoyer le devis à");
        assert_eq!(soften_unfinished_end("On parle de l'.", false), "On parle de l'");
        assert_eq!(soften_unfinished_end("C'est terminé.", false), "C'est terminé.");
        assert_eq!(soften_unfinished_end("Il en reste un.", false), "Il en reste un.");
        assert_eq!(soften_unfinished_end("Je pense que...", false), "Je pense que");
        assert_eq!(soften_unfinished_end("Il faut envoyer le devis à ?", false), "Il faut envoyer le devis à");
        assert_eq!(soften_unfinished_end("Et ?", false), "Et ?");
        assert_eq!(soften_unfinished_end("Tu viens ?", false), "Tu viens ?");
        assert_eq!(soften_unfinished_end("Donc euh...", false), "Donc euh...");
        assert_eq!(soften_unfinished_end("Et alors !", false), "Et alors !");
        assert_eq!(soften_unfinished_end("Bonjour.", true), "Bonjour");
        assert_eq!(soften_unfinished_end("", false), "");
    }

    #[test]
    fn hallucinations_faibles_seulement_si_suspect() {
        assert_eq!(clean_transcript_ex("Merci de votre attention.", "", false), Ok("Merci de votre attention.".into()));
        assert_eq!(clean_transcript_ex("Merci de votre attention.", "", true), Ok("Merci de votre attention.".into()));
        assert_eq!(clean_transcript_ex("Abonnez-vous !", "", false), Ok("Abonnez-vous !".into()));
        assert_eq!(clean_transcript_ex("Abonnez-vous !", "", true), Err(CleanReject::Hallucination));
        // hallucination forte : toujours
        assert_eq!(
            clean_transcript_ex("Sous-titres réalisés par la communauté d'Amara.org", "", false),
            Err(CleanReject::Hallucination)
        );
        // recopie courte du prompt : seulement si suspect ; longue : toujours
        let prompt = "Sooatek, Symfony, Drupal, WordPress, Joomla, PrestaShop, PHP, Composer, Doctrine.";
        assert_eq!(clean_transcript_ex("Symfony, Drupal, WordPress, Joomla.", prompt, false), Ok("Symfony, Drupal, WordPress, Joomla.".into()));
        assert_eq!(clean_transcript_ex("Symfony, Drupal, WordPress, Joomla.", prompt, true), Err(CleanReject::PromptCopy));
        assert_eq!(clean_transcript_ex(prompt, prompt, false), Err(CleanReject::PromptCopy));
        assert_eq!(clean_transcript_ex("[Musique]", "", false), Err(CleanReject::Empty));
    }

    fn last(hwnd: isize, at: Instant, c: char) -> LastInjection {
        LastInjection { hwnd, at, last_char: Some(c), focus: 0, input_seq: 0 }
    }

    #[test]
    fn join_space_rules() {
        let now = Instant::now();
        let w = Duration::from_secs(120);
        let p = last(7, now, '.');
        assert_eq!(join_with_previous("Bonjour.", Some(&p), 7, now, w, false, &[]), " Bonjour.");
        // autre fenêtre, pas d'injection précédente
        assert_eq!(join_with_previous("Bonjour.", Some(&p), 8, now, w, false, &[]), "Bonjour.");
        assert_eq!(join_with_previous("Bonjour.", None, 7, now, w, false, &[]), "Bonjour.");
        // ponctuation qui se colle
        assert_eq!(join_with_previous(", et puis", Some(&p), 7, now, w, false, &[]), ", et puis");
        assert_eq!(join_with_previous("» dit-il", Some(&p), 7, now, w, false, &[]), "» dit-il");
        // dernier caractère blanc
        let pw = last(7, now, ' ');
        assert_eq!(join_with_previous("Bonjour.", Some(&pw), 7, now, w, false, &[]), "Bonjour.");
        let pn = last(7, now, '\n');
        assert_eq!(join_with_previous("Bonjour.", Some(&pn), 7, now, w, false, &[]), "Bonjour.");
        assert_eq!(join_with_previous("", Some(&p), 7, now, w, false, &[]), "");
    }

    #[test]
    fn join_window_expired() {
        let then = Instant::now();
        let now = then + Duration::from_secs(121);
        let p = last(7, then, 'a');
        assert_eq!(
            join_with_previous("Bonjour", Some(&p), 7, now, Duration::from_secs(120), false, &[]),
            "Bonjour"
        );
    }

    #[test]
    fn join_smart_case() {
        let now = Instant::now();
        let w = Duration::from_secs(120);
        let vocab = vec!["Sooatek".to_string(), "Claude Code".to_string()];
        let p = last(1, now, 'e'); // phrase précédente non terminée
        assert_eq!(join_with_previous("Et puis on part.", Some(&p), 1, now, w, true, &vocab), " et puis on part.");
        assert_eq!(join_with_previous("Sooatek gagne.", Some(&p), 1, now, w, true, &vocab), " Sooatek gagne.");
        assert_eq!(join_with_previous("Claude répond.", Some(&p), 1, now, w, true, &vocab), " Claude répond.");
        assert_eq!(join_with_previous("PHP est là.", Some(&p), 1, now, w, true, &vocab), " PHP est là.");
        let v2 = vec!["La Réunion".to_string()];
        assert_eq!(join_with_previous("La nouvelle offre.", Some(&p), 1, now, w, true, &v2), " la nouvelle offre.");
        assert_eq!(join_with_previous("La Réunion attend.", Some(&p), 1, now, w, true, &v2), " La Réunion attend.");
        // casse conservée si smart_case désactivé
        assert_eq!(join_with_previous("Et puis.", Some(&p), 1, now, w, false, &vocab), " Et puis.");
        // après une phrase terminée : majuscule
        let pd = last(1, now, '.');
        assert_eq!(join_with_previous("ensuite.", Some(&pd), 1, now, w, true, &vocab), " Ensuite.");
        assert_eq!(join_with_previous("Ensuite.", Some(&pd), 1, now, w, true, &vocab), " Ensuite.");
    }

    // ---- fichiers

    #[test]
    fn store_creates_files_and_edits() {
        let dir = tmpdir("store");
        let mut s = VocabStore::load(&dir).unwrap();
        assert!(dir.join(VOCAB_FILE).exists());
        assert!(dir.join(PROMPT_FILE).exists());
        assert!(dir.join(REPLACEMENTS_FILE).exists());
        assert!(s.words().is_empty());
        // table initialisée avec la table générique
        assert!(s.replacements().iter().any(|x| x.from == "soatek" && x.to == "Sooatek"));

        assert_eq!(s.add_word("  « Velonova ».  ").unwrap(), AddOutcome::Added);
        assert_eq!(s.add_word("Velonova").unwrap(), AddOutcome::AlreadyPresent);
        assert_eq!(s.add_word("Tsingy").unwrap(), AddOutcome::Added);
        // correction de casse
        assert_eq!(s.add_word("VeloNova").unwrap(), AddOutcome::Added);
        assert_eq!(s.words(), &["VeloNova".to_string(), "Tsingy".to_string()]);
        // insertion en tête de la liste courte
        assert_eq!(s.prompt_words(), &["Tsingy".to_string(), "VeloNova".to_string()]);
        assert!(s.add_word("   ").is_err());
        assert!(s.add_word(&"x".repeat(100)).is_err());

        let snap = s.snapshot(true, 600, true);
        // Mots-clés malgaches des commandes vocales d'abord, puis la liste courte personnelle.
        assert!(snap.prompt.starts_with("Apetaho, Fafao, Fafao daholo, Alefa, Amboary, Sooavoice, Sooatek, Tsingy, VeloNova, PHP2Shell"), "{}", snap.prompt);
        assert_eq!(snap.prompt.matches("Sooatek").count(), 1, "pas de doublon");
        assert!(snap.prompt.chars().count() <= 600);
        assert!(snap.words.iter().any(|w| w == "Sooatek"));
        assert_eq!(s.snapshot(false, 600, true).prompt, "");
        // Relecture M5 : « Amboary » coupé, son mot-clé n'est pas dans le prompt.
        let coupe = s.snapshot(true, 600, false);
        assert!(!coupe.prompt.contains("Amboary") && coupe.prompt.starts_with("Apetaho, Fafao, Fafao daholo, Alefa, Sooavoice"), "{}", coupe.prompt);

        // relecture depuis le disque
        let s2 = VocabStore::load(&dir).unwrap();
        assert_eq!(s2.words(), s.words());
        assert_eq!(s2.prompt_words(), s.prompt_words());

        assert!(s.remove_word("velonova").unwrap());
        assert!(!s.remove_word("velonova").unwrap());
        assert_eq!(s.words(), &["Tsingy".to_string()]);
        assert_eq!(s.prompt_words(), &["Tsingy".to_string()]);

        // remplacements
        let n = s.replacements().len();
        s.add_replacement(r("velo nova", "Velonova")).unwrap();
        assert_eq!(s.replacements().len(), n + 1);
        s.add_replacement(r("Velo  Nova", "VeloNova")).unwrap(); // même `from` → remplacé
        assert_eq!(s.replacements().len(), n + 1);
        assert_eq!(s.replacements().last().unwrap(), &r("Velo Nova", "VeloNova"));
        assert!(s.add_replacement(r("", "x")).is_err());
        assert!(s.add_replacement(r("a\tb", "x")).is_err());
        assert!(s.remove_replacement("VELO NOVA").unwrap());
        assert!(!s.remove_replacement("velo nova").unwrap());
        assert!(s.remove_replacement("soatek").unwrap());
        let s3 = VocabStore::load(&dir).unwrap();
        assert_eq!(s3.replacements().len(), n - 1);
        // commentaires d'en-tête conservés
        let txt = std::fs::read_to_string(dir.join(REPLACEMENTS_FILE)).unwrap();
        assert!(txt.starts_with("# Sooavoice"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nom_retenu_remonte_sans_toucher_a_la_casse() {
        let dir = tmpdir("retenir");
        let mut s = VocabStore::load(&dir).unwrap();
        for m in ["Kervadec", "Tikéo", "Solenn Briand"] {
            s.add_word(m).unwrap();
        }
        assert_eq!(s.prompt_words(), ["Solenn Briand", "Tikéo", "Kervadec"]);
        // Déjà présent, autre casse : remonté tel que l'utilisateur l'a écrit.
        assert_eq!(s.retenir_nom("KERVADEC").unwrap(), AddOutcome::AlreadyPresent);
        assert_eq!(s.prompt_words(), ["Kervadec", "Solenn Briand", "Tikéo"]);
        assert_eq!(s.words(), ["Kervadec", "Tikéo", "Solenn Briand"]);
        // Nouveau nom : à la fin de la liste complète, en tête de la courte.
        assert_eq!(s.retenir_nom("Maisonlune").unwrap(), AddOutcome::Added);
        assert_eq!(s.prompt_words()[0], "Maisonlune");
        assert_eq!(s.words().last().unwrap(), "Maisonlune");
        // Présent dans la seule liste complète : il gagne sa place dans la courte. Les commentaires restent.
        std::fs::write(dir.join(PROMPT_FILE), "# note\nTikéo\n").unwrap();
        let mut s = VocabStore::load(&dir).unwrap();
        s.retenir_nom("kervadec").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(PROMPT_FILE)).unwrap(), "# note\nKervadec\nTikéo\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn decisions_notees_puis_annulees_au_retrait() {
        let dir = tmpdir("appris");
        let mut s = VocabStore::load(&dir).unwrap();
        assert!(!dir.join(APPRENTISSAGE_FILE).exists(), "rien d'écrit sans décision");
        s.noter_decision("Kervadeck", "Kervadec", Decision::Corrige, "2026-12-01").unwrap();
        s.noter_decision("kervadeck", "Kervadec", Decision::Corrige, "2026-12-08").unwrap();
        s.noter_decision("Tikéo", "Tikéo", Decision::Juste, "2026-12-08").unwrap();
        s.retenir_nom("Kervadec").unwrap();
        s.add_replacement(r("Solène Brian", "Solenn Briand")).unwrap();
        s.noter_decision("Solène Brian", "Solenn Briand", Decision::Corrige, "2026-12-08").unwrap();
        let mut s = VocabStore::load(&dir).unwrap();
        let a = s.appris();
        assert_eq!(a.len(), 3);
        assert_eq!((a[0].bon.as_str(), a[0].reunions, a[0].date.as_str()), ("Kervadec", 2, "2026-12-08"));
        // Retirer le mot, ou la règle, annule la décision ; l'autre reste.
        assert!(s.remove_word("kervadec").unwrap());
        assert!(s.remove_replacement("solène brian").unwrap());
        // Un mot « juste » mais absent du vocabulaire (case décochée) s'annule aussi.
        let reste = VocabStore::load(&dir).unwrap().appris();
        assert_eq!(reste.len(), 1);
        assert_eq!((reste[0].entendu.as_str(), reste[0].decision), ("Tikéo", Decision::Juste));
        s.remove_word("Tikéo").unwrap();
        assert!(VocabStore::load(&dir).unwrap().appris().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_keeps_existing_comments_and_crlf() {
        let dir = tmpdir("crlf");
        std::fs::write(
            dir.join(VOCAB_FILE),
            "\u{feff}# en-tête\r\n\r\n# --- section ---\r\nAlpha\r\nBeta\r\n",
        )
        .unwrap();
        std::fs::write(dir.join(PROMPT_FILE), "# court\r\nAlpha\r\n").unwrap();
        std::fs::write(dir.join(REPLACEMENTS_FILE), "# t\r\nalfa\tAlpha\r\nligne sans tab\r\n").unwrap();
        let mut s = VocabStore::load(&dir).unwrap();
        assert_eq!(s.words(), &["Alpha".to_string(), "Beta".to_string()]);
        assert_eq!(s.replacements(), &[r("alfa", "Alpha")]);
        s.add_word("Gamma").unwrap();
        let txt = std::fs::read_to_string(dir.join(VOCAB_FILE)).unwrap();
        assert_eq!(txt, "# en-tête\r\n\r\n# --- section ---\r\nAlpha\r\nBeta\r\nGamma\r\n");
        let p = std::fs::read_to_string(dir.join(PROMPT_FILE)).unwrap();
        assert_eq!(p, "# court\r\nGamma\r\nAlpha\r\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize() {
        assert_eq!(sanitize_word(" Next.js ").unwrap(), "Next.js");
        assert_eq!(sanitize_word("Sooatek.").unwrap(), "Sooatek");
        assert_eq!(sanitize_word("S.A.").unwrap(), "S.A.");
        assert_eq!(sanitize_word("\"Claude   Code\"").unwrap(), "Claude Code");
        assert_eq!(sanitize_word("  « Velonova ».  ").unwrap(), "Velonova");
        assert_eq!(sanitize_word("sooatek.com").unwrap(), "sooatek.com");
        assert!(sanitize_word("...").is_err());
        assert!(sanitize_word("« »").is_err());
    }
}

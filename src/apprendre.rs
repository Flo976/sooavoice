//! Mode apprentissage des commandes vocales (`sooavoice.exe apprendre-commandes`, ou menu
//! « Apprendre les commandes vocales… »).
//!
//! Il n'existe aucune voix malgache de synthèse : c'est la voix de Florent qui dit comment Whisper
//! (forcé en français) écrit « Apetaho », « Fafao », « Fafao daholo », « Alefa » et « Amboary ». Pour chaque
//! mot-clé : 5 essais (Entrée pour commencer, Entrée pour finir, comme le banc), transcrits par
//! EXACTEMENT la chaîne de la dictée (micro → VAD Silero → découpage → modèle et prompt de
//! vocabulaire → nettoyage → remplacements). Les formes obtenues que les reconnaisseurs ne
//! connaissent pas encore sont proposées comme variantes (`[commands] apetaho_variants`…), après
//! vérification qu'elles ne sont pas du français courant (avertissement) ni une autre commande
//! (refus). Rapport : `%LOCALAPPDATA%\Sooavoice\banc\commandes-<date>.md`. Aucun audio n'est
//! enregistré.
//!
//! L'application est arrêtée pendant l'apprentissage (micro, carte graphique et config.toml
//! libres), puis relancée.

use crate::bench::{BenchOpts, Pipeline, ask};
use crate::config::{self, Config};
use crate::types::{CaptureSource, CommandSettings, PilotSettings};
use crate::voicecmd::{self, CleanCommand, CleanKind, CorrectCommand, EnterCommand, PasteCommand, PilotControl, PilotWords};
use anyhow::{Context, Result};
use std::time::{Duration, Instant};

/// Essais par mot-clé.
const TRIALS: usize = 5;

/// Un mot-clé à apprendre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyword {
    Apetaho,
    Fafao,
    FafaoDaholo,
    Alefa,
    Amboary,
}

impl Keyword {
    pub const ALL: [Keyword; 5] = [Self::Apetaho, Self::Fafao, Self::FafaoDaholo, Self::Alefa, Self::Amboary];

    pub fn name(self) -> &'static str {
        match self {
            Self::Apetaho => "Apetaho",
            Self::Fafao => "Fafao",
            Self::FafaoDaholo => "Fafao daholo",
            Self::Alefa => "Alefa",
            Self::Amboary => "Amboary",
        }
    }

    fn action(self) -> &'static str {
        match self {
            Self::Apetaho => "coller (Ctrl+V)",
            Self::Fafao => "effacer les derniers mots dictés",
            Self::FafaoDaholo => "tout effacer (ce que Sooavoice a tapé ici)",
            Self::Alefa => "Entrée (valider), après une pause",
            Self::Amboary => "corriger ce que Sooavoice vient de taper",
        }
    }

    fn pronunciation(self) -> &'static str {
        match self {
            Self::Apetaho => "« a-pé-ta-ou »",
            Self::Fafao => "« fa-fa-ou »",
            Self::FafaoDaholo => "« fa-fa-ou da-ou-lou »",
            Self::Alefa => "« a-lé-f » (le « a » final presque muet)",
            Self::Amboary => "« am-bou-ari »",
        }
    }

    fn meaning(self) -> &'static str {
        match self {
            Self::Apetaho => "« colle-le »",
            Self::Fafao => "« efface-le »",
            Self::FafaoDaholo => "« efface tout »",
            Self::Alefa => "« envoie », « vas-y »",
            Self::Amboary => "« répare-le »",
        }
    }

    /// Clé de `[commands]` qui reçoit les variantes.
    pub fn field(self) -> &'static str {
        match self {
            Self::Apetaho => "apetaho_variants",
            Self::Fafao => "fafao_variants",
            Self::FafaoDaholo => "fafao_daholo_variants",
            Self::Alefa => "alefa_variants",
            Self::Amboary => "amboary_variants",
        }
    }

    /// Limites de `config::sanitize` pour ces variantes (mots, caractères).
    fn limits(self) -> (usize, usize) {
        if self == Self::FafaoDaholo { (4, 28) } else { (3, 24) }
    }

    fn variants_mut(self, c: &mut CommandSettings) -> &mut Vec<String> {
        match self {
            Self::Apetaho => &mut c.apetaho_variants,
            Self::Fafao => &mut c.fafao_variants,
            Self::FafaoDaholo => &mut c.fafao_daholo_variants,
            Self::Alefa => &mut c.alefa_variants,
            Self::Amboary => &mut c.amboary_variants,
        }
    }
}

/// Reconnaisseurs de la configuration (comme le thread de sortie de l'appli), mots de contrôle
/// du pilote compris (réglages par défaut : « Ajanony », « Eny », « Tsia »).
struct Matchers {
    paste: PasteCommand,
    clean: CleanCommand,
    enter: EnterCommand,
    correct: CorrectCommand,
    pilot: PilotWords,
}

impl Matchers {
    fn new(c: &CommandSettings) -> Self {
        Self {
            paste: PasteCommand::from_settings(c),
            clean: CleanCommand::from_settings(c),
            enter: EnterCommand::from_settings(c),
            correct: CorrectCommand::from_settings(c),
            pilot: PilotWords::from_settings(&PilotSettings::default()),
        }
    }

    /// Mot de contrôle du pilote que ce texte serait, le cas échéant.
    fn pilot_word(&self, text: &str) -> Option<&'static str> {
        self.pilot.matches(text).map(|p| match p {
            PilotControl::Stop => "Ajanony",
            PilotControl::Yes => "Eny",
            PilotControl::No => "Tsia",
        })
    }

    /// Commande que ce texte déclencherait (garde-fous de pauses d'Entrée non compris).
    fn recognize(&self, text: &str) -> Option<Keyword> {
        if self.paste.matches(text) {
            return Some(Keyword::Apetaho);
        }
        if self.enter.form(text).is_some() {
            return Some(Keyword::Alefa);
        }
        if self.correct.matches(text) {
            return Some(Keyword::Amboary);
        }
        match self.clean.matches(text)? {
            CleanKind::Words => Some(Keyword::Fafao),
            CleanKind::All => Some(Keyword::FafaoDaholo),
        }
    }
}

/// Décision sur une forme transcrite, avant de la proposer comme variante.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Candidate {
    /// Déjà reconnue comme ce mot-clé : rien à ajouter.
    AlreadyKnown,
    /// Reconnue comme une AUTRE commande : jamais ajoutée.
    OtherCommand(Keyword),
    /// Vide, trop longue… : pas ajoutée.
    Unusable(String),
    /// À proposer ; `Some(motif)` = ressemble à du français courant (avertissement).
    Propose(Option<String>),
}

fn classify(m: &Matchers, kw: Keyword, text: &str) -> Candidate {
    let t = clean_form(text);
    if voicecmd::compact_form(&t).is_empty() {
        return Candidate::Unusable("rien de transcrit".into());
    }
    match m.recognize(&t) {
        Some(k) if k == kw => return Candidate::AlreadyKnown,
        Some(k) => return Candidate::OtherCommand(k),
        None => {}
    }
    // Un mot du pilote (« Eny » approuve un envoi) ne devient jamais une variante d'une commande.
    if let Some(p) = m.pilot_word(&t) {
        return Candidate::Unusable(format!("c'est le mot du pilote « {p} »"));
    }
    let (max_words, max_chars) = kw.limits();
    if t.split_whitespace().count() > max_words || t.chars().count() > max_chars {
        return Candidate::Unusable(format!("trop longue ({max_words} mots et {max_chars} caractères au plus)"));
    }
    Candidate::Propose(voicecmd::french_risk(&t))
}

/// Texte tel que Whisper l'a écrit, sans ponctuation finale ni espaces superflus.
fn clean_form(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['.', '!', '?', '…', ',', ';', ':'])
        .trim()
        .to_string()
}

/// Ce qu'un mot-clé a donné.
struct KeywordResult {
    kw: Keyword,
    trials: Vec<(String, String)>,
    added: Vec<String>,
    notes: Vec<String>,
}

/// Arrête l'instance en cours (si besoin) et attend qu'elle ait disparu.
fn stop_running_app(from_menu: bool) -> Result<bool> {
    if !crate::win::instance::is_running() {
        return Ok(false);
    }
    if !from_menu {
        println!("Sooavoice tourne : il doit être arrêté pendant l'apprentissage (micro, carte graphique,");
        println!("configuration), puis il sera relancé. Une réunion en cours serait arrêtée.");
        if ask("Arrêter Sooavoice maintenant ? (o/N) > ").as_deref() != Some("o") {
            anyhow::bail!("apprentissage annulé (Sooavoice tourne)");
        }
    }
    crate::win::instance::ask_running_to_quit();
    let t0 = Instant::now();
    while crate::win::instance::is_running() {
        if t0.elapsed() > Duration::from_secs(30) {
            anyhow::bail!("Sooavoice ne s'est pas arrêté en 30 s : quittez-le (menu > Quitter) puis relancez");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    // Le temps que le micro et la carte graphique soient libérés.
    std::thread::sleep(Duration::from_millis(1_500));
    println!("Sooavoice arrêté.");
    Ok(true)
}

/// Relance l'application, détachée de cette console.
fn relaunch_app() {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    let r = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .env_remove(crate::supervisor::ENV_SUPERVISED)
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
    });
    match r {
        Ok(_) => println!("Sooavoice relancé."),
        Err(e) => println!("Relance de Sooavoice impossible ({e}) : lancez-le à la main."),
    }
}

/// `sooavoice.exe apprendre-commandes`.
pub fn run(from_menu: bool) -> Result<()> {
    println!("Apprentissage des commandes vocales Sooavoice");
    println!("==============================================");
    let was_running = stop_running_app(from_menu)?;
    let result = learn();
    if was_running {
        relaunch_app();
    }
    result
}

fn learn() -> Result<()> {
    let cfg_path = config::config_path()?;
    let (cfg, warnings) = Config::load_or_default(&cfg_path);
    for w in warnings {
        println!("configuration : {w}");
    }
    let mut commands = cfg.commands.clone();
    println!("Chargement du modèle…");
    let mut p = Pipeline::new(&cfg, &BenchOpts::default(), false)?;
    let prompt_head: String = p.snapshot.prompt.chars().take(90).collect();
    println!("Moteur : {} — modèle {}, faisceau {}", p.backend_label(), p.model_label(), p.beam());
    println!("Prompt : {prompt_head}…");
    println!();
    println!("Pour chaque mot : 5 essais. Entrée, dites le mot SEUL d'une voix naturelle, puis Entrée.");
    println!("Rien n'est enregistré : seul le texte transcrit est gardé (rapport et variantes).");
    let mic = CaptureSource::Microphone(cfg.audio.device.clone());
    let mut results: Vec<KeywordResult> = Vec::new();
    'kw: for kw in Keyword::ALL {
        println!("\n── « {} » = {} ──", kw.name(), kw.action());
        println!("   Prononciation : {} ; en malgache : {}.", kw.pronunciation(), kw.meaning());
        match ask("   Entrée = commencer · s = passer ce mot · q = terminer > ").as_deref() {
            None | Some("q") => break 'kw,
            Some("s") => continue 'kw,
            _ => {}
        }
        let mut res = KeywordResult { kw, trials: Vec::new(), added: Vec::new(), notes: Vec::new() };
        let mut stop_all = false;
        for i in 1..=TRIALS {
            if i > 1 {
                match ask(&format!("   Essai {i}/{TRIALS} : Entrée = commencer · q = arrêter ce mot > ")).as_deref() {
                    None => {
                        stop_all = true;
                        break;
                    }
                    Some("q") => break,
                    _ => {}
                }
            }
            p.drain();
            p.audio().start(mic.clone());
            println!("   ● Dites « {} », puis Entrée.", kw.name());
            let stop = ask("");
            p.audio().stop();
            let c = p.collect(Duration::from_secs(60), &mut || {});
            let text = c.transcripts.iter().map(|t| t.text.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ");
            let m = Matchers::new(&commands);
            let status = if text.is_empty() {
                let why = c.discarded.first().or(c.errors.first()).cloned().unwrap_or_else(|| "rien entendu".into());
                format!("rien de transcrit ({why})")
            } else {
                match m.recognize(&text) {
                    Some(k) if k == kw => "reconnu".to_string(),
                    Some(k) => format!("reconnu comme « {} » !", k.name()),
                    None => "non reconnu".to_string(),
                }
            };
            println!("   → Whisper a écrit : « {} » — {status}", if text.is_empty() { "" } else { &text });
            res.trials.push((text, status));
            if stop.is_none() {
                stop_all = true;
                break;
            }
        }
        propose_variants(&mut res, &mut commands);
        results.push(res);
        if stop_all {
            break;
        }
    }
    p.shutdown();
    drop(p);

    let added: usize = results.iter().map(|r| r.added.len()).sum();
    if added > 0 {
        // Relu juste avant l'écriture : seules les variantes changent.
        let (mut cfg, _) = Config::load_or_default(&cfg_path);
        for r in &results {
            let list = r.kw.variants_mut(&mut cfg.commands);
            for v in &r.added {
                if !list.contains(v) {
                    list.push(v.clone());
                }
            }
        }
        cfg.save(&cfg_path).with_context(|| format!("écriture de {}", cfg_path.display()))?;
        println!("\n{added} variante(s) ajoutée(s) dans {}.", cfg_path.display());
    } else {
        println!("\nAucune variante ajoutée.");
    }
    if !results.is_empty() {
        let dir = config::bench_dir()?;
        let path = dir.join(format!("commandes-{}.md", chrono::Local::now().format("%Y-%m-%d_%Hh%M")));
        std::fs::write(&path, report(&results, &prompt_head)).with_context(|| format!("écriture de {}", path.display()))?;
        println!("Rapport : {}", path.display());
    }
    Ok(())
}

/// Propose les formes transcrites non reconnues comme variantes (et les ajoute à `commands`).
fn propose_variants(res: &mut KeywordResult, commands: &mut CommandSettings) {
    let mut seen: Vec<String> = Vec::new();
    let texts: Vec<String> = res.trials.iter().map(|(t, _)| t.clone()).collect();
    for text in texts {
        let form = clean_form(&text);
        let key = voicecmd::compact_form(&form);
        if key.is_empty() || seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let m = Matchers::new(commands);
        match classify(&m, res.kw, &form) {
            Candidate::AlreadyKnown => {}
            Candidate::Unusable(why) => {
                println!("   « {form} » : pas ajoutée, {why}.");
                res.notes.push(format!("« {form} » non ajoutée : {why}"));
            }
            Candidate::OtherCommand(k) => {
                println!("   « {form} » : pas ajoutée, c'est déjà la commande « {} ».", k.name());
                res.notes.push(format!("« {form} » non ajoutée : déjà la commande « {} »", k.name()));
            }
            Candidate::Propose(risk) => {
                if res.kw.variants_mut(commands).len() >= 20 {
                    println!("   « {form} » : pas ajoutée, 20 variantes au plus.");
                    continue;
                }
                let question = match &risk {
                    Some(why) => {
                        println!("   ATTENTION : {why} ; l'ajouter ferait une commande d'une phrase normale.");
                        format!("   Ajouter quand même « {form} » à {} ? (o/N) > ", res.kw.field())
                    }
                    None => format!("   Ajouter « {form} » à {} ? (O/n) > ", res.kw.field()),
                };
                let answer = ask(&question).unwrap_or_default();
                let yes = if risk.is_some() { answer == "o" } else { answer.is_empty() || answer == "o" };
                if yes {
                    res.kw.variants_mut(commands).push(form.clone());
                    res.added.push(form.clone());
                } else if let Some(why) = risk {
                    res.notes.push(format!("« {form} » non ajoutée (avertissement : {why})"));
                } else {
                    res.notes.push(format!("« {form} » non ajoutée (refusée)"));
                }
            }
        }
    }
}

fn report(results: &[KeywordResult], prompt_head: &str) -> String {
    let mut s = String::new();
    s.push_str(&format!("# Apprentissage des commandes vocales — {}\n\n", chrono::Local::now().format("%d/%m/%Y %H:%M")));
    s.push_str(&format!("Prompt (début) : {prompt_head}…\n\n"));
    s.push_str("Chaîne de la dictée (micro, VAD, modèle, prompt, nettoyage). Statut sans les garde-fous de pauses\n");
    s.push_str("d'Entrée (« Alefa » exige en plus 1,2 s de silence avant et une vraie pause après). Aucun audio conservé.\n\n");
    for r in results {
        s.push_str(&format!("## « {} » = {}\n\n", r.kw.name(), r.kw.action()));
        s.push_str("| Essai | Whisper a écrit | Statut |\n|---|---|---|\n");
        for (i, (t, st)) in r.trials.iter().enumerate() {
            s.push_str(&format!("| {} | {} | {} |\n", i + 1, t.replace('|', "\\|"), st));
        }
        let ok = r.trials.iter().filter(|(_, st)| st == "reconnu").count();
        s.push_str(&format!("\nReconnus avant apprentissage : {ok}/{}.\n", r.trials.len()));
        if r.added.is_empty() {
            s.push_str("Variantes ajoutées : aucune.\n");
        } else {
            s.push_str(&format!("Variantes ajoutées à `{}` : {}.\n", r.kw.field(), r.added.iter().map(|a| format!("« {a} »")).collect::<Vec<_>>().join(", ")));
        }
        for n in &r.notes {
            s.push_str(&format!("- {n}\n"));
        }
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m() -> Matchers {
        Matchers::new(&CommandSettings::default())
    }

    #[test]
    fn formes_deja_connues_ou_autres_commandes() {
        let m = m();
        assert_eq!(classify(&m, Keyword::Apetaho, "Apetaho."), Candidate::AlreadyKnown);
        assert_eq!(classify(&m, Keyword::Alefa, "Alpha."), Candidate::AlreadyKnown);
        // « Fafao » transcrit pendant l'essai de « Fafao daholo » : jamais ajouté (il effacerait tout).
        assert_eq!(classify(&m, Keyword::FafaoDaholo, "Fafao."), Candidate::OtherCommand(Keyword::Fafao));
        assert!(matches!(classify(&m, Keyword::Apetaho, "  "), Candidate::Unusable(_)));
        assert!(matches!(classify(&m, Keyword::Fafao, "Une phrase beaucoup trop longue pour une commande."), Candidate::Unusable(_)));
        assert_eq!(classify(&m, Keyword::Amboary, "Amboarny."), Candidate::AlreadyKnown);
        assert_eq!(classify(&m, Keyword::Amboary, "Alpha."), Candidate::OtherCommand(Keyword::Alefa));
        assert_eq!(classify(&m, Keyword::Alefa, "Amboary."), Candidate::OtherCommand(Keyword::Amboary));
        assert_eq!(classify(&m, Keyword::Amboary, "En bois rit."), Candidate::Propose(None));
    }

    /// Mots du pilote (Ajanony, Eny, Tsia) : jamais proposés comme variantes d'une commande.
    #[test]
    fn mots_du_pilote_jamais_ajoutes() {
        let m = m();
        for (kw, t) in [(Keyword::Amboary, "Eny."), (Keyword::Amboary, "Ajanony."), (Keyword::Fafao, "Tsia."), (Keyword::Apetaho, "Hé ni.")] {
            assert!(matches!(classify(&m, kw, t), Candidate::Unusable(_)), "{t}");
        }
        assert_eq!(Keyword::ALL.iter().map(|k| k.field()).collect::<std::collections::HashSet<_>>().len(), Keyword::ALL.len());
    }

    #[test]
    fn avertissement_francais_courant() {
        let m = m();
        assert_eq!(classify(&m, Keyword::Apetaho, "Pétaou."), Candidate::Propose(None));
        assert!(matches!(classify(&m, Keyword::Alefa, "À l'effet."), Candidate::Propose(Some(_))));
        assert!(matches!(classify(&m, Keyword::Fafao, "Fa fa."), Candidate::Propose(Some(_))));
        assert!(matches!(classify(&m, Keyword::FafaoDaholo, "Le fafa."), Candidate::Propose(Some(_))));
        assert_eq!(clean_form("  À  pétaou ! "), "À pétaou");
    }
}

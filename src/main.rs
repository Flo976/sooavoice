//! Sooavoice : dictée vocale locale.
//!
//! Sans argument : l'application (icône de notification, bouton flottant, raccourcis).
//! Sous-commandes en console : transcription de fichiers, banc de mesure, diagnostics.

// Pas de console en mode application ; les sous-commandes s'attachent à celle du terminal.
#![cfg_attr(not(test), windows_subsystem = "windows")]
// Portage : l'interface et la mise à jour hors de Windows ne sont que des bouchons, et du code commun
// n'y sert pas encore. À retirer quand ils seront écrits.
#![cfg_attr(not(windows), allow(dead_code))]

mod apercu;
mod en_direct;
mod app;
mod apprendre;
mod audio;
mod bench;
mod config;
mod correct;
mod correction_auto;
mod distant;
mod engine;
mod erase;
mod history;
mod logging;
mod maj;
mod malgache;
mod relay;
mod meeting;
#[cfg(not(windows))]
mod modeles;
#[cfg(windows)]
mod pilot;
#[cfg(not(windows))]
#[path = "pilot_absent.rs"]
mod pilot;
mod rapport;
mod reecriture;
mod supervisor;
mod sys;
mod types;
mod ui;
mod vad;
mod vocab;
mod voicecmd;
mod voix;
mod wer;
mod win;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use engine::{DecodeOptions, Engine, LoadRequest};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(name = "sooavoice", version, about = "Dictée vocale locale (Whisper)")]
struct Cli {
    #[cfg_attr(windows, doc = "Lancé par la clé Run de Windows (l'écoute est coupée au démarrage, comme toujours)")]
    #[cfg_attr(not(windows), doc = "Lancé à l'ouverture de la session (l'écoute est coupée au démarrage, comme toujours)")]
    #[arg(long)]
    autostart: bool,
    /// Relancé par le surveillant après un arrêt brutal (code de sortie du processus précédent)
    // « global » : la tâche administrateur lance « run », et le surveillant ajoute l'option après.
    #[arg(long, hide = true, global = true)]
    apres_plantage: Option<u32>,
    /// Relancé après une mise à jour (code de l'installateur)
    #[arg(long, hide = true, global = true)]
    apres_maj: Option<u32>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Lance l'application (comportement par défaut sans sous-commande)
    Run,
    /// Banc de mesure : lecture des textes de test au micro (ou rejeu --replay), WER et latence
    Bench(BenchArgs),
    /// Demande à l'instance en cours de s'arrêter proprement
    Quitter,
    /// Démarre ou arrête l'écoute de l'instance en cours : à lier à un raccourci du bureau, seul moyen sous
    /// Wayland
    #[cfg(not(windows))]
    Basculer,
    /// Apprentissage des commandes vocales (Apetaho, Fafao, Fafao daholo, Alefa, Amboary) : 5 essais par
    /// mot au micro, transcription comme en dictée, variantes proposées pour config.toml
    ApprendreCommandes {
        /// Lancé depuis le menu de l'application (qui est alors arrêtée sans confirmation)
        #[arg(long, hide = true)]
        depuis_menu: bool,
    },
    /// Dictée à distance : un PC puissant transcrit pour un autre, qui garde son modèle en secours
    Distant {
        #[command(subcommand)]
        action: distant::Action,
    },
    #[cfg_attr(windows, doc = "Rapport de problème dans un seul fichier .zip (Documents\\Sooavoice\\Rapports), même si l'application ne")]
    #[cfg_attr(target_os = "macos", doc = "Rapport de problème dans un seul fichier .zip (~/Sooavoice/Rapports), même si l'application ne")]
    #[cfg_attr(target_os = "linux", doc = "Rapport de problème dans un seul fichier .zip (Documents/Sooavoice/Rapports), même si l'application ne")]
    /// démarre plus. Ni texte dicté, ni son, ni nom, ni adresse ; rien n'est envoyé
    Rapport {
        /// Dossier où créer le fichier
        #[arg(long)]
        sortie: Option<PathBuf>,
    },
    #[cfg_attr(windows, doc = "Liste les micros vus par Windows")]
    #[cfg_attr(not(windows), doc = "Liste les micros vus par le système")]
    Micros,
    /// Télécharge et vérifie les modèles
    #[cfg(not(windows))]
    Modeles(modeles::Arguments),
    /// Mode pilote sans micro : la phrase est injectée dans le pilote de l'application en cours
    /// et suit la voie réelle (voix, historique, journal, conversation Claude) ; les événements et
    /// les durées sont affichés. Codes : 0 traité ou répondu, 1 refus ou échec, 3 délai sans
    /// réponse, 4 application absente. Avec --faux, --sans-action ou --local : pilote propre à
    /// cette commande, et les lignes tapées ensuite sont dites aussi (« Eny », « Tsia », « Ajanony »).
    #[cfg(windows)]
    PiloteEssai {
        phrase: String,
        /// Faux Freefall (testdata\faux-freefall.ps1), sans vérification du modèle : rien
        /// n'agit sur le bureau à part les ordres simples
        #[arg(long)]
        faux: bool,
        /// Décrit les ordres simples (et Échap Échap) sans les exécuter
        #[arg(long)]
        sans_action: bool,
        /// Phrase dite touche du pilote maintenue (adressée au pilote dans tous les états)
        #[arg(long)]
        touche: bool,
        /// Attente de la réponse de Claude, en secondes (essai dans l'application)
        #[arg(long, default_value_t = 180)]
        attendre: u32,
        /// Pilote propre à cette commande, même si l'application tourne (ni voix ni historique)
        #[arg(long)]
        local: bool,
    },
    /// Ordre simple exécuté par Sooavoice (fenêtres, applications, sites, ChatGPT), pour Claude
    /// Code : rien n'est jamais renvoyé à Claude. Code 2 : ordre non reconnu
    #[cfg(windows)]
    PiloteOrdre {
        ordre: String,
        /// Confie la tâche à Freefall (modèle local qui regarde l'écran) : dernier recours
        #[arg(long)]
        freefall: bool,
        /// Décrit l'ordre sans l'exécuter
        #[arg(long)]
        sans_action: bool,
        /// Avec « ChatGPT, <demande> » : attend la réponse et l'imprime entre « --- réponse de
        /// ChatGPT » et « --- fin ». Code 1 si elle n'a pas pu être lue
        #[arg(long)]
        lire: bool,
    },
    /// Ce que montre le bureau, pour Claude Code : fenêtres, écrans et session en texte, puis une
    /// capture PNG dans %TEMP%\sooavoice-pilote-ecran (supprimée après 10 minutes)
    #[cfg(windows)]
    PiloteEcran(pilot::outils::EcranArgs),
    /// UI Automation sur une fenêtre, pour Claude Code, sans souris ni clavier simulés et sans
    /// prendre le premier plan. Codes : 0 fait et constaté, 1 échec ou effet non constaté,
    /// 2 ambigu ou introuvable (élément, ou plusieurs fenêtres à égalité pour cliquer ou écrire),
    /// 3 rien n'a été fait : accord vocal non donné ou impossible à demander (envoi, paiement,
    /// suppression définitive), ou mot de passe à saisir
    #[cfg(windows)]
    PiloteUi {
        #[command(subcommand)]
        action: pilot::outils::UiAction,
    },
    /// Vrai geste de souris (clic, double, droit, survol) sur un élément nommé d'une fenêtre, ou
    /// désigné par son numéro sur une capture pilote-ecran --reperes, pour Claude Code : la fenêtre passe au premier plan, le curseur revient (sauf survol). L'élément
    /// sous le point est jugé par le verrou des gestes. defiler : une zone, la page ou le centre de
    /// la fenêtre, par l'accessibilité sinon par la molette. Codes : 0 fait et constaté, 1 non fait ou effet non
    /// constaté, 2 ambigu ou introuvable, 3 refusé (accord non donné, mot de passe…)
    #[cfg(windows)]
    PiloteSouris(pilot::outils::SourisArgs),
    /// Fichiers de l'utilisateur, pour Claude Code : recherche par le nom (lecture seule),
    /// ouverture constatée. Codes : 0 fait, 1 échec, 2 introuvable, 3 refusé (exécutable, script)
    #[cfg(windows)]
    PiloteFichier {
        #[command(subcommand)]
        action: pilot::outils::FichierAction,
    },
    /// Écrit dans la console de la conversation Claude du pilote (texte sur l'entrée standard)
    #[command(hide = true)]
    #[cfg(windows)]
    ClaudeEcrire { session: String, quoi: String },
    /// Hook « Stop » de cette conversation : dépose la réponse pour la bulle
    #[command(hide = true)]
    #[cfg(windows)]
    ClaudeReponse { dossier: PathBuf },
    /// Hooks « PreToolUse » et « PostToolUse » de cette conversation : le verrou (entrée du hook
    /// sur l'entrée standard, décision sur la sortie standard)
    #[command(hide = true)]
    #[cfg(windows)]
    ClaudeVerrou,
    /// Écrit la fenêtre qui affiche la console d'un processus (rangement : « le terminal »)
    #[command(hide = true)]
    #[cfg(windows)]
    ConsoleFenetre { pid: u32 },
    /// Base de connaissance du mode pilote : scan complet maintenant (applications, sites
    /// fréquents, profils Chrome, dossiers), puis %LOCALAPPDATA%\Sooavoice\connaissance\PC.md
    #[cfg(windows)]
    Connaissance,
    /// Dit un texte avec la voix du pilote, ou l'écrit dans un WAV sans rien jouer
    #[cfg(windows)]
    VoixEssai {
        texte: String,
        /// F1 à F5, M1 à M5, ou Windows
        #[arg(long, default_value = "F1")]
        voix: String,
        /// De 0.7 à 1.5
        #[arg(long, default_value_t = 1.0)]
        vitesse: f32,
        #[arg(long)]
        wav: Option<PathBuf>,
    },
    /// Essai de bout en bout : WAV → VAD → moteur → frappe dans une zone de texte de test
    #[command(hide = true)]
    EssaiSaisie {
        wav: PathBuf,
        /// Texte attendu (calcul du WER)
        #[arg(long)]
        reference: Option<String>,
        #[arg(long)]
        cpu: bool,
        /// Passe par le collage (presse-papiers, rendu différé) au lieu de la frappe Unicode
        #[arg(long)]
        collage: bool,
    },
    /// Transcrit un ou plusieurs fichiers WAV (rééchantillonnés en 16 kHz mono si besoin)
    Transcribe {
        #[arg(required = true)]
        files: Vec<PathBuf>,
        #[command(flatten)]
        engine: EngineArgs,
        #[cfg_attr(windows, doc = "Applique le vocabulaire de %APPDATA%\\Sooavoice (prompt si --prompt absent, nettoyage, remplacements)")]
        #[cfg_attr(not(windows), doc = "Applique le vocabulaire de l'application (prompt si --prompt absent, nettoyage, remplacements)")]
        #[arg(long)]
        vocab: bool,
    },
    /// Banc du moteur seul : transcrit les fichiers d'un TSV (fichier<TAB>texte de référence),
    /// calcule le WER et les latences d'inférence (sans VAD)
    BenchFichiers {
        /// Fichier TSV ; les chemins relatifs sont résolus depuis son dossier
        refs: PathBuf,
        #[command(flatten)]
        engine: EngineArgs,
        /// Nombre de passages sur l'ensemble (latences cumulées)
        #[arg(long, default_value_t = 1)]
        repeat: usize,
        /// N'afficher que le résumé
        #[arg(long)]
        quiet: bool,
        /// Moteur : whisper (défaut), malgache (modèle w2v-bert ; --threads pris en compte) ou
        /// whisper-mg (Whisper forcé en malgache, pour comparer)
        #[arg(long, default_value = "whisper", value_parser = ["whisper", "malgache", "whisper-mg"])]
        moteur: String,
    },
    /// Mesure du résumé de réunion sur des réunions inventées (testdata/resume) : faits trouvés,
    /// faits inventés, durée. Lance son propre serveur, et l'arrête
    BenchResume {
        /// Dossier des paires nom.txt / nom.json
        dossier: PathBuf,
        /// « 4b » (défaut) ou « 2b », pour comparer (résumé et points seulement ; l'application ne s'en sert pas)
        #[arg(long, default_value = "4b", value_parser = ["2b", "4b"])]
        modele: String,
        /// Sur le processeur, et non sur la carte
        #[arg(long)]
        cpu: bool,
        /// Dossier de llama-server (sous-dossiers vulkan et cpu) ; défaut : llama à côté de l'exe
        #[arg(long)]
        llama: Option<PathBuf>,
        /// Montre aussi les phrases, ce qui a été retiré, et pourquoi
        #[arg(long)]
        detail: bool,
    },
    #[cfg_attr(windows, doc = "Liste les périphériques de calcul vus par ggml (CPU, GPU CUDA, VRAM libre)")]
    #[cfg_attr(not(windows), doc = "Liste les périphériques de calcul vus par ggml (processeur, carte graphique, mémoire libre)")]
    Devices,
    /// Mode réunion sur fichiers : passe finale complète (VAD, diarisation, transcription,
    /// empreintes, fusion), écriture md/json, durées ; mesures si --reference
    ReunionFichier {
        /// Piste micro (moi), WAV
        micro: PathBuf,
        /// Piste son de l'ordinateur (les autres), WAV
        systeme: PathBuf,
        #[arg(long, default_value = "Réunion")]
        titre: String,
        #[cfg_attr(windows, doc = "Dossier racine des transcriptions (défaut : Documents\\Sooavoice\\Réunions)")]
        #[cfg_attr(target_os = "macos", doc = "Dossier racine des transcriptions (défaut : ~/Sooavoice/Réunions)")]
        #[cfg_attr(target_os = "linux", doc = "Dossier racine des transcriptions (défaut : Documents/Sooavoice/Réunions)")]
        #[arg(long)]
        sortie: Option<PathBuf>,
        /// Référence (reference.json de reunion-montage) : WER et attribution des intervenants
        #[arg(long)]
        reference: Option<PathBuf>,
        #[cfg_attr(windows, doc = "Dossier des empreintes (défaut : %LOCALAPPDATA%\\Sooavoice\\voix)")]
        #[cfg_attr(not(windows), doc = "Dossier des empreintes (défaut : celui de l'application)")]
        #[arg(long)]
        empreintes: Option<PathBuf>,
        /// Mémoriser des voix à la fin, ex. « s1=Marc,s2=Léa » (comme les cases cochées du nommage)
        #[arg(long)]
        memoriser: Option<String>,
        /// Forcer le CPU (modèle de secours)
        #[arg(long)]
        cpu: bool,
        /// Seuil de regroupement de la diarisation (défaut : config)
        #[arg(long)]
        seuil_diarisation: Option<f32>,
        /// Seuil de reconnaissance des voix mémorisées (défaut : config)
        #[arg(long)]
        seuil_empreinte: Option<f32>,
        /// Modèle d'empreinte de locuteur (fichier du dossier des modèles)
        #[arg(long)]
        modele_empreinte: Option<PathBuf>,
        /// Pas de la segmentation (fraction de 10 s ; défaut : config)
        #[arg(long)]
        pas_segmentation: Option<f32>,
        /// Faisceau de Whisper pour la passe finale (1 = glouton ; défaut : config)
        #[arg(long)]
        faisceau: Option<u32>,
        /// Interlocuteurs distants connus (0 = automatique ; défaut : config)
        #[arg(long)]
        interlocuteurs: Option<u32>,
        /// Similarité de re-fusion des groupes (défaut : config)
        #[arg(long)]
        seuil_fusion: Option<f32>,
        /// Groupe plus court (secondes) rattaché au grand groupe le plus proche (défaut : config)
        #[arg(long)]
        groupe_min: Option<f32>,
        /// Sans transcription : mesure de l'attribution seule (rapide)
        #[arg(long)]
        diarisation_seule: bool,
        /// Balayage de réglages de regroupement, ex. « fusion=0.4,0.5;groupe=0,20;n=1,2,3 »
        #[arg(long)]
        balayage: Option<String>,
        /// Fichier JSONL où ajouter les résultats du balayage
        #[arg(long)]
        balayage_sortie: Option<PathBuf>,
    },
    /// Cherche des mots ou une question dans tous les comptes rendus de réunion (sans modèle, lecture seule)
    ReunionsChercher {
        /// Ex. « qu'est-ce qu'on a dit sur le devis ? »
        #[arg(required = true)]
        question: Vec<String>,
        /// Dossier des réunions (défaut : celui des réglages)
        #[arg(long)]
        dossier: Option<PathBuf>,
    },
    /// Assemble une réunion synthétique : plan.json → micro.wav, systeme.wav, reference.json
    #[command(hide = true)]
    ReunionMontage { plan: PathBuf, dossier: PathBuf },
}

#[derive(Args, Clone)]
struct EngineArgs {
    /// Forcer le CPU (modèle de secours)
    #[arg(long)]
    cpu: bool,
    /// Modèle à utiliser (remplace le modèle par défaut du backend choisi)
    #[arg(long)]
    model: Option<PathBuf>,
    /// Contexte passé à Whisper (vocabulaire, noms propres)
    #[arg(long)]
    prompt: Option<String>,
    /// Taille du faisceau (0 ou 1 = décodage glouton)
    #[arg(long, default_value_t = 0)]
    beam: i32,
    /// Nombre de threads CPU
    #[arg(long)]
    threads: Option<i32>,
    /// Flash attention : on/off (défaut : activé sur GPU, désactivé sur CPU)
    #[arg(long)]
    flash_attn: Option<OnOff>,
    /// Fenêtre de l'encodeur : 0 = complète (30 s), -1 = auto selon la durée, n = fixe
    /// (défaut : 0 sur GPU, -1 sur CPU)
    #[arg(long, allow_negative_numbers = true)]
    audio_ctx: Option<i32>,
    /// Affiche les journaux de whisper.cpp / ggml
    #[arg(long)]
    verbose: bool,
}

impl EngineArgs {
    fn load(&self) -> Result<(Engine, DecodeOptions)> {
        if !self.verbose {
            whisper_rs::install_logging_hooks();
        }
        let mut req = LoadRequest {
            force_cpu: self.cpu,
            flash_attn: self.flash_attn.map(|v| v == OnOff::On),
            ..Default::default()
        };
        if self.cpu {
            req.cpu_model = self.model.clone();
        } else {
            req.gpu_model = self.model.clone();
        }
        let vram_before = gpu_free();
        let engine = Engine::load(&req)?;
        let vram_after = gpu_free();
        eprintln!(
            "Modèle : {} | backend : {} | flash attention : {} | chargement : {:.2} s",
            engine.model_path.display(),
            engine.backend.label(),
            if engine.flash_attn { "oui" } else { "non" },
            engine.load_time.as_secs_f64()
        );
        if let Some(r) = &engine.fallback_reason {
            eprintln!("Repli CPU : {r}");
        }
        if let (Some(b), Some(a)) = (vram_before, vram_after) {
            eprintln!(
                "VRAM libre avant/après chargement : {} / {} Mio (Δ {} Mio)",
                b / MIB,
                a / MIB,
                (b as i64 - a as i64) / MIB as i64
            );
        }
        let mut opts = DecodeOptions {
            beam_size: self.beam,
            prompt: self.prompt.clone(),
            audio_ctx: self.audio_ctx.unwrap_or(engine.default_audio_ctx()),
            ..Default::default()
        };
        if let Some(t) = self.threads {
            opts.threads = t;
        }
        Ok((engine, opts))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum OnOff {
    On,
    Off,
}

const MIB: u64 = 1024 * 1024;

fn gpu_free() -> Option<u64> {
    engine::list_devices()
        .into_iter()
        .find(|d| d.is_gpu)
        .map(|d| d.free_bytes)
}

#[derive(Args, Clone)]
struct BenchArgs {
    /// Rejoue une session enregistrée (dossier contenant session.json) au lieu de lire au micro
    #[arg(long)]
    replay: Option<PathBuf>,
    /// Rejeu au plus vite (sinon au rythme réel, pour une latence réaliste)
    #[arg(long)]
    rapide: bool,
    /// Fichier de textes (défaut : assets/banc/textes.txt intégré)
    #[arg(long)]
    textes: Option<PathBuf>,
    #[cfg_attr(windows, doc = "Textes personnels : %APPDATA%\\Sooavoice\\banc-perso.txt")]
    #[cfg_attr(not(windows), doc = "Textes personnels : banc-perso.txt, à côté de config.toml")]
    #[arg(long)]
    perso: bool,
    /// Forcer le CPU (modèle de secours)
    #[arg(long)]
    cpu: bool,
    /// Sans prompt de vocabulaire
    #[arg(long)]
    no_prompt: bool,
    /// Taille du faisceau sur GPU (1 = glouton)
    #[arg(long)]
    beam: Option<u32>,
    #[cfg_attr(windows, doc = "Modèle (fichier dans %LOCALAPPDATA%\\Sooavoice\\models ou chemin complet)")]
    #[cfg_attr(not(windows), doc = "Modèle (fichier du dossier des modèles, ou chemin complet)")]
    #[arg(long)]
    model: Option<PathBuf>,
    /// Nombre maximal de phrases
    #[arg(long)]
    limite: Option<usize>,
    /// Attente (secondes) entre le chargement du modèle et le rejeu : latence après inactivité
    #[arg(long)]
    attente: Option<u64>,
    /// Moteur de la dictée : whisper (défaut) ou malgache (modèle w2v-bert ; textes à donner par
    /// --textes ou --replay, ceux du banc intégré sont en français)
    #[arg(long, default_value = "whisper", value_parser = ["whisper", "malgache"])]
    moteur: String,
}

impl BenchArgs {
    fn opts(&self) -> bench::BenchOpts {
        bench::BenchOpts {
            textes: self.textes.clone(),
            perso: self.perso,
            replay: self.replay.clone(),
            rapide: self.rapide,
            cpu: self.cpu,
            no_prompt: self.no_prompt,
            beam: self.beam,
            model: self.model.clone(),
            limite: self.limite,
            attente_s: self.attente,
            malgache: self.moteur == "malgache",
        }
    }
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Verrou : lancé avant CHAQUE outil de la conversation Claude. Au plus court, sans console ni
    // analyse des arguments.
    #[cfg(windows)]
    if args.len() == 1 && args[0] == "claude-verrou" {
        return std::process::ExitCode::from(pilot::verrou_hook::executer() as u8);
    }
    // Gardien des processus enfants : une copie de l'exe, sans fenêtre ni modèle.
    #[cfg(unix)]
    if args.first().map(String::as_str) == Some(sys::processus::GARDIEN) {
        return std::process::ExitCode::from(sys::processus::gardien(&args[1..]) as u8);
    }
    // Relais d'une mise à jour : une copie de l'exe, sans ses bibliothèques ; rien d'autre n'est chargé.
    if args.first().map(String::as_str) == Some(maj::relais::COMMANDE) {
        return std::process::ExitCode::from(maj::relais::executer(&args[1..]) as u8);
    }
    let app_mode = args.is_empty()
        || args.iter().all(|a| a == "--autostart" || a.starts_with("--apres-plantage") || a.starts_with(maj::relais::OPTION))
        || args.first().map(String::as_str) == Some("run");
    if app_mode {
        // Identité explicite pour la barre des tâches : fenêtres regroupées et épingle stables
        // (icône de l'exe), quel que soit le processus (surveillant ou appli) qui les crée.
        sys::bureau::identite_application();
    }
    // Mode application : ce processus surveille une copie de lui-même (relance après un abort CUDA).
    // Le surveillant ne crée aucune fenêtre : pas d'entrée séparée dans la barre des tâches.
    if app_mode && supervisor::should_supervise() {
        if win::admin::relayer(&args) {
            return std::process::ExitCode::SUCCESS;
        }
        let code = supervisor::run(&args);
        return std::process::ExitCode::from((code as u32).min(255) as u8);
    }
    let mut own_console = false;
    if !app_mode {
        let interactive = (args.first().map(String::as_str) == Some("bench") && !args.iter().any(|a| a == "--replay"))
            || args.first().map(String::as_str) == Some("apprendre-commandes");
        own_console = sys::bureau::preparer_console(interactive);
    }
    let code = match real_main() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Erreur : {e:#}");
            if app_mode {
                sys::bureau::erreur_fatale(&format!("Sooavoice n'a pas pu démarrer :\n\n{e:#}"));
            }
            1
        }
    };
    if own_console {
        eprint!("\nAppuyez sur Entrée pour fermer cette fenêtre.");
        let mut s = String::new();
        let _ = std::io::stdin().read_line(&mut s);
    }
    std::process::ExitCode::from(code.clamp(0, 255) as u8)
}

fn real_main() -> Result<i32> {
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return Ok(if e.use_stderr() { 2 } else { 0 });
        }
    };
    match cli.cmd {
        None | Some(Cmd::Run) => {
            let args: Vec<String> = std::env::args().skip(1).collect();
            if let (Some(code), None) = (cli.apres_maj, cli.apres_plantage) {
                let _ = maj::relais::RETOUR.set(code);
            }
            return app::run(cli.autostart, cli.apres_plantage, win::admin::demande_la_fenetre(&args));
        }
        Some(Cmd::Quitter) => {
            if win::instance::ask_running_to_quit() {
                println!("Arrêt demandé à Sooavoice.");
            } else {
                println!("Aucune instance de Sooavoice dans cette session.");
                return Ok(1);
            }
        }
        #[cfg(not(windows))]
        Some(Cmd::Basculer) => {
            if !win::instance::basculer() {
                eprintln!("Sooavoice ne tourne pas dans cette session, ou démarre encore.");
                return Ok(1);
            }
        }
        Some(Cmd::Rapport { sortie }) => return rapport::commande(sortie),
        Some(Cmd::Micros) => {
            for d in audio::list_input_devices()? {
                println!("{}{}\t{}", if d.is_default { "* " } else { "  " }, d.name, d.id.0);
            }
        }
        #[cfg(not(windows))]
        Some(Cmd::Modeles(a)) => return modeles::commande(a),
        Some(Cmd::Bench(b)) => bench::run(b.opts())?,
        #[cfg(windows)]
        Some(Cmd::PiloteEssai { phrase, faux, sans_action, touche, attendre, local }) => {
            return pilot::essai(&phrase, faux, sans_action, touche, attendre, local);
        }
        // Un ordre agit dans ce processus (frappes injectées, raccourcis, tâche de Freefall) :
        // Sooavoice en est prévenu comme d'un geste, une fois l'ordre reconnu (voir
        // `capture::preavis_d_ordre`, pris dans `pilot::ordre`).
        #[cfg(windows)]
        Some(Cmd::PiloteOrdre { ordre, freefall, sans_action, lire }) => return pilot::ordre(&ordre, freefall, sans_action, lire),
        #[cfg(windows)]
        Some(Cmd::PiloteEcran(a)) => return Ok(pilot::outils::ecran::executer(&a)),
        // Les gestes annoncés à Sooavoice sont dits finis à la sortie (voir `capture::fin_des_gestes`).
        #[cfg(windows)]
        Some(Cmd::PiloteUi { action }) => {
            let code = pilot::outils::ui::executer(&action);
            pilot::outils::souris::capture::fin_des_gestes();
            return Ok(code);
        }
        #[cfg(windows)]
        Some(Cmd::PiloteSouris(a)) => {
            let code = pilot::outils::souris::executer(&a);
            pilot::outils::souris::capture::fin_des_gestes();
            return Ok(code);
        }
        #[cfg(windows)]
        Some(Cmd::PiloteFichier { action }) => return Ok(pilot::outils::fichier::executer(&action)),
        #[cfg(windows)]
        Some(Cmd::ClaudeEcrire { session, quoi }) => pilot::claude::write_console(&session, &quoi).map_err(|e| anyhow::anyhow!(e))?,
        #[cfg(windows)]
        Some(Cmd::ClaudeReponse { dossier }) => pilot::claude::hook_reply(&dossier)?,
        #[cfg(windows)]
        Some(Cmd::ClaudeVerrou) => return Ok(pilot::verrou_hook::executer()),
        #[cfg(windows)]
        Some(Cmd::ConsoleFenetre { pid }) => pilot::arrange::win::console_window_command(pid).map_err(|e| anyhow::anyhow!(e))?,
        #[cfg(windows)]
        Some(Cmd::Connaissance) => return pilot::connaissance(),
        #[cfg(windows)]
        Some(Cmd::VoixEssai { texte, voix, vitesse, wav }) => voix::essai(&texte, &voix, vitesse, wav.as_deref())?,
        Some(Cmd::ApprendreCommandes { depuis_menu }) => apprendre::run(depuis_menu)?,
        Some(Cmd::EssaiSaisie { wav, reference, cpu, collage }) => {
            let opts = bench::BenchOpts { cpu, ..Default::default() };
            if !bench::essai_saisie(&wav, reference.as_deref(), &opts, collage)? {
                return Ok(1);
            }
        }
        Some(Cmd::Distant { action }) => return distant::executer(action),
        Some(Cmd::Devices) => {
            for d in engine::list_devices() {
                println!(
                    "{:<8} {:<40} {} libre {} / {} Mio",
                    d.name,
                    d.description,
                    if d.is_gpu { "GPU" } else { "   " },
                    d.free_bytes / MIB,
                    d.total_bytes / MIB
                );
            }
        }
        Some(Cmd::Transcribe { files, engine, vocab }) => {
            let (eng, mut opts) = engine.load()?;
            // --vocab : même post-traitement que l'appli (engine::postprocess)
            let snap = if vocab {
                let s = vocab::VocabStore::load(&vocab::default_data_dir())?.snapshot(true, 600, true);
                if opts.prompt.is_none() {
                    opts.prompt = Some(eng.fit_prompt(&s.prompt));
                }
                eprintln!("Prompt : {}", opts.prompt.as_deref().unwrap_or(""));
                Some(s)
            } else {
                None
            };
            for f in files {
                let samples = audio::load_wav_16k_mono(&f)?;
                let t0 = Instant::now();
                let (raw, no_speech) = eng.transcribe_raw(&samples, &opts)?;
                let text = match &snap {
                    Some(s) => {
                        let p = opts.prompt.as_deref().unwrap_or("");
                        let (t, why) = engine::postprocess(&raw, no_speech, p, s, false, false);
                        eprintln!("brut : {raw}");
                        t.unwrap_or_else(|| format!("[jeté : {}]", why.unwrap_or_default()))
                    }
                    None => raw,
                };
                eprintln!(
                    "[{}] audio {:.2} s, transcription {} ms",
                    f.display(),
                    samples.len() as f64 / 16_000.0,
                    t0.elapsed().as_millis()
                );
                println!("{text}");
            }
        }
        Some(Cmd::ReunionFichier {
            micro,
            systeme,
            titre,
            sortie,
            reference,
            empreintes,
            memoriser,
            cpu,
            seuil_diarisation,
            seuil_empreinte,
            modele_empreinte,
            pas_segmentation,
            faisceau,
            interlocuteurs,
            seuil_fusion,
            groupe_min,
            diarisation_seule,
            balayage,
            balayage_sortie,
        }) => {
            return meeting::eval::run_files(&meeting::eval::FileRunArgs {
                mic: micro,
                sys: systeme,
                title: titre,
                out_root: sortie,
                reference,
                voiceprints_dir: empreintes,
                remember: memoriser.as_deref().map(meeting::eval::parse_remember).unwrap_or_default(),
                cpu,
                cluster_threshold: seuil_diarisation,
                voiceprint_threshold: seuil_empreinte,
                embedding_model: modele_empreinte,
                segmentation_step: pas_segmentation,
                beam: faisceau,
                remote_speakers: interlocuteurs,
                merge_similarity: seuil_fusion,
                min_group_seconds: groupe_min,
                diar_only: diarisation_seule,
                sweep: balayage,
                sweep_out: balayage_sortie,
            });
        }
        Some(Cmd::ReunionsChercher { question, dossier }) => return meeting::recherche::commande(&question.join(" "), dossier),
        Some(Cmd::ReunionMontage { plan, dossier }) => {
            let r = meeting::eval::montage(&plan, &dossier)?;
            println!("{} tours, {:.1} s → {}", r.turns.len(), r.duration, dossier.display());
        }
        Some(Cmd::BenchResume { dossier, modele, cpu, llama, detail }) => {
            let mut lieux = meeting::redacteur::Lieux::reels(&Default::default())?;
            if let Some(l) = llama {
                lieux.llama = l;
            }
            meeting::redacteur::mesurer(&dossier, lieux, modele == "4b", !cpu, detail).map_err(anyhow::Error::msg)?;
        }
        Some(Cmd::BenchFichiers {
            refs,
            engine,
            repeat,
            quiet,
            moteur,
        }) if moteur == "malgache" => bench::bench_files_malagasy(&refs, engine.threads, repeat, quiet)?,
        Some(Cmd::BenchFichiers {
            refs,
            engine,
            repeat,
            quiet,
            moteur,
        }) => bench_files(&refs, &engine, repeat, quiet, if moteur == "whisper-mg" { "mg" } else { "fr" })?,
    }
    Ok(0)
}

fn bench_files(refs: &PathBuf, args: &EngineArgs, repeat: usize, quiet: bool, language: &str) -> Result<()> {
    let content = std::fs::read_to_string(refs)
        .with_context(|| format!("lecture de {}", refs.display()))?;
    let base = refs.parent().map(PathBuf::from).unwrap_or_default();
    let mut items = Vec::new();
    for line in content.lines() {
        let line = line.trim_start_matches('\u{feff}');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((file, text)) = line.split_once('\t') else {
            bail!("ligne TSV invalide : {line}");
        };
        let path = base.join(file);
        let samples = audio::load_wav_16k_mono(&path)?;
        items.push((file.to_string(), text.to_string(), samples));
    }
    if items.is_empty() {
        bail!("aucune entrée dans {}", refs.display());
    }

    let (eng, opts) = args.load()?;
    // Échauffement (premier appel CUDA plus lent : allocation, compilation des noyaux)
    let t0 = Instant::now();
    eng.transcribe_raw_lang(&items[0].2, &opts, language)?;
    eprintln!("Échauffement : {} ms", t0.elapsed().as_millis());

    let mut latencies: Vec<Duration> = Vec::new();
    let (mut errors, mut words) = (0usize, 0usize);
    let mut audio_secs = 0.0;
    for pass in 0..repeat {
        for (file, reference, samples) in &items {
            let t = Instant::now();
            let hyp = eng.transcribe_raw_lang(samples, &opts, language)?.0;
            let dt = t.elapsed();
            latencies.push(dt);
            if pass == 0 {
                let r = wer::normalize(reference);
                let h = wer::normalize(&hyp);
                let e = wer::word_errors(&r, &h);
                errors += e;
                words += r.len();
                audio_secs += samples.len() as f64 / 16_000.0;
                if !quiet || e > 0 {
                    println!(
                        "{}\t{} ms\t{} err\t{}{}",
                        file,
                        dt.as_millis(),
                        e,
                        hyp,
                        if e > 0 { format!("\t[réf : {reference}]") } else { String::new() }
                    );
                }
            }
        }
    }
    latencies.sort();
    let pct = |p: f64| latencies[((latencies.len() - 1) as f64 * p).round() as usize];
    let mean = latencies.iter().sum::<Duration>() / latencies.len() as u32;
    println!("---");
    println!(
        "Backend : {} | modèle : {} | faisceau : {} | threads : {} | audio_ctx : {} | prompt : {}",
        eng.backend.label(),
        eng.model_path.file_name().unwrap_or_default().to_string_lossy(),
        opts.beam_size,
        opts.threads,
        opts.audio_ctx,
        opts.prompt.as_deref().unwrap_or("-")
    );
    println!(
        "Phrases : {} ({:.1} s d'audio) | WER : {:.2} % ({} erreurs / {} mots)",
        items.len(),
        audio_secs,
        100.0 * errors as f64 / words as f64,
        errors,
        words
    );
    println!(
        "Latence par phrase : médiane {} ms | p90 {} ms | max {} ms | moyenne {} ms ({} mesures)",
        pct(0.5).as_millis(),
        pct(0.9).as_millis(),
        latencies.last().unwrap().as_millis(),
        mean.as_millis(),
        latencies.len()
    );
    println!("Chargement du modèle : {:.2} s", eng.load_time.as_secs_f64());
    Ok(())
}

#[cfg(test)]
mod tests_relance {
    use super::*;

    /// Relances du surveillant et du relais, pour chaque façon de lancer l'application.
    #[test]
    fn options_de_relance_acceptees() {
        for debut in [&[][..], &["run"], &["--autostart"], &["--autostart", "run"]] {
            for (option, plantage, maj) in [("--apres-plantage=3221226505", Some(3221226505), None), ("--apres-maj=0", None, Some(0))] {
                let args = ["sooavoice"].iter().chain(debut).chain([&option]);
                let c = Cli::try_parse_from(args).unwrap_or_else(|e| panic!("{debut:?} {option} : {e}"));
                assert!(matches!(c.cmd, None | Some(Cmd::Run)));
                assert_eq!((c.apres_plantage, c.apres_maj.map(|n| n as u32)), (plantage, maj));
            }
        }
    }
}

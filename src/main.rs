//! Sooavoice : dictée vocale locale pour Windows.
//!
//! Pour l'instant : outils en ligne de commande pour valider le moteur
//! (transcription de fichiers, banc d'essai WER/latence, liste des périphériques).

mod audio;
mod engine;
mod wer;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use engine::{DecodeOptions, Engine, LoadRequest};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(name = "sooavoice", version, about = "Dictée vocale locale (Whisper)")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Transcrit un ou plusieurs fichiers WAV (rééchantillonnés en 16 kHz mono si besoin)
    Transcribe {
        #[arg(required = true)]
        files: Vec<PathBuf>,
        #[command(flatten)]
        engine: EngineArgs,
    },
    /// Banc d'essai : transcrit les fichiers d'un TSV (fichier<TAB>texte de référence),
    /// calcule le WER et les latences
    Bench {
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
    },
    /// Liste les périphériques de calcul vus par ggml (CPU, GPU CUDA, VRAM libre)
    Devices,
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

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Devices => {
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
        Cmd::Transcribe { files, engine } => {
            let (eng, opts) = engine.load()?;
            for f in files {
                let samples = audio::load_wav_16k_mono(&f)?;
                let t0 = Instant::now();
                let text = eng.transcribe(&samples, &opts)?;
                eprintln!(
                    "[{}] audio {:.2} s, transcription {} ms",
                    f.display(),
                    samples.len() as f64 / 16_000.0,
                    t0.elapsed().as_millis()
                );
                println!("{text}");
            }
        }
        Cmd::Bench {
            refs,
            engine,
            repeat,
            quiet,
        } => bench(&refs, &engine, repeat, quiet)?,
    }
    Ok(())
}

fn bench(refs: &PathBuf, args: &EngineArgs, repeat: usize, quiet: bool) -> Result<()> {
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
    eng.transcribe(&items[0].2, &opts)?;
    eprintln!("Échauffement : {} ms", t0.elapsed().as_millis());

    let mut latencies: Vec<Duration> = Vec::new();
    let (mut errors, mut words) = (0usize, 0usize);
    let mut audio_secs = 0.0;
    for pass in 0..repeat {
        for (file, reference, samples) in &items {
            let t = Instant::now();
            let hyp = eng.transcribe(samples, &opts)?;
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

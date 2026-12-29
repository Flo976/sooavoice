//! Journaux : fichier tournant quotidien dans `%LOCALAPPDATA%\Sooavoice\logs` (7 fichiers au plus).
//!
//! Le texte dicté n'est jamais journalisé (seulement longueurs, latences, application cible), sauf si
//! `log_text = true` dans la configuration. Les journaux de whisper.cpp sont coupés à la source par
//! `whisper_rs::install_logging_hooks()` (sans la feature `tracing_backend`, ils sont jetés) : le VAD
//! Silero en écrirait ~90 lignes par seconde d'écoute.

use anyhow::{Context, Result};
use std::path::Path;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::{EnvFilter, Layer};
use tracing_subscriber::fmt::time::ChronoLocal;
use tracing_subscriber::prelude::*;

fn horloge() -> ChronoLocal {
    ChronoLocal::new("%Y-%m-%d %H:%M:%S%.3f".to_string())
}

/// Format des lignes du fichier : relu par `rapport::journal`.
fn couche_fichier<S>(writer: tracing_appender::non_blocking::NonBlocking) -> impl Layer<S>
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(false)
        .with_target(false)
        .with_thread_names(true)
        .with_timer(horloge())
}

/// Le même journal, pour un seul fil d'essai.
#[cfg(test)]
pub fn abonne_de_fichier(logs_dir: &Path, level: &str) -> Result<(impl tracing::Subscriber + Send + Sync, WorkerGuard)> {
    let (writer, guard) = tracing_appender::non_blocking(tracing_appender::rolling::never(logs_dir, "sooavoice.essai.log"));
    Ok((tracing_subscriber::registry().with(EnvFilter::try_new(level)?).with(couche_fichier(writer)), guard))
}

/// Fichier tournant quotidien (7 fichiers) ; le garde doit vivre jusqu'à la fin de main.
/// `console` : copie des journaux sur la sortie d'erreur (sous-commandes en console).
pub fn init(logs_dir: &Path, level: &str, console: bool) -> Result<WorkerGuard> {
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("sooavoice")
        .filename_suffix("log")
        .max_log_files(7)
        .build(logs_dir)
        .with_context(|| format!("journal dans {}", logs_dir.display()))?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let filter = EnvFilter::try_new(format!("{level},whisper_rs=warn"))
        .unwrap_or_else(|_| EnvFilter::new("info,whisper_rs=warn"));
    let file_layer = couche_fichier(writer);
    let console_layer = console.then(|| {
        tracing_subscriber::fmt::layer()
            .with_writer(std::io::stderr)
            .with_ansi(false)
            .with_target(false)
            .with_timer(horloge())
    });
    tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(console_layer)
        .try_init()
        .context("initialisation des journaux")?;
    Ok(guard)
}

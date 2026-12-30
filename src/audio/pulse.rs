//! Enregistrement par PulseAudio (ou pipewire-pulse), sans passer par le flux de cpal.
//!
//! cpal 0.18.2 donne la même taille au bloc demandé et à la file gardée par le serveur. Au moindre retard, le
//! serveur jette alors tout ce qui dépasse : mesuré sur le son du PC, une réunion pouvait en perdre la moitié.
//! Ici, le bloc reste court et la file garde plusieurs secondes : un retard n'est plus qu'un retard.

use super::*;
use pulseaudio::protocol::{self, stream::{BufferAttr, StreamFlags}};

/// Bloc demandé. Sans taille fixée, PulseAudio livre avec jusqu'à 2 s de retard.
const BLOC_MS: u64 = 40;
/// Retard du serveur, ou de cette application, supporté sans rien perdre.
const FILE_MS: u64 = 4_000;

/// Retard à prendre, une fois, en lisant le prochain bloc.
#[cfg(test)]
pub(super) static RETARD_MS: AtomicU64 = AtomicU64::new(0);

pub(super) struct Enregistrement(pulseaudio::RecordStream);

/// Le fil de la connexion lâche ses flux quand le serveur disparaît : c'est le seul signe donné.
struct Fin(Sender<cpal::Error>);

impl Drop for Fin {
    fn drop(&mut self) {
        // Fermé par nous, plus personne n'écoute.
        let _ = self.0.send(cpal::Error::with_message(cpal::ErrorKind::StreamInvalidated, "connexion au serveur de son perdue"));
    }
}

/// La connexion, une seule pour tout le programme : elle ne se ferme pas (voir `hote`). Celle de cpal n'est
/// pas accessible. Remplacée quand le serveur ne répond plus.
fn connexion() -> std::result::Result<pulseaudio::Client, pulseaudio::ClientError> {
    static CONNEXION: std::sync::Mutex<Option<pulseaudio::Client>> = std::sync::Mutex::new(None);
    let garde = || CONNEXION.lock().unwrap_or_else(|e| e.into_inner());
    // Verrou rendu avant d'attendre le serveur.
    let connue = garde().clone();
    if let Some(c) = connue
        && pollster::block_on(c.server_info()).is_ok()
    {
        return Ok(c);
    }
    // Nom montré par les réglages de son du bureau.
    let neuve = pulseaudio::Client::from_env(c"Sooavoice")?;
    *garde() = Some(neuve.clone());
    Ok(neuve)
}

impl Enregistrement {
    /// Ouvre la source et attend son premier son, sans limite de temps : à appeler par `demarrer`.
    /// Fréquence du son livré : `hz`, quelle que soit celle de la source.
    pub(super) fn ouvrir(source: &str, hz: u32, tx: Sender<Chunk>, err_tx: Sender<cpal::Error>, perdus: Arc<AtomicU64>) -> std::result::Result<Self, cpal::Error> {
        let client = connexion()?;
        let nom = std::ffi::CString::new(source).unwrap_or_default();
        let info = pollster::block_on(client.source_info_by_name(nom))?;
        let voies = info.channel_map.num_channels().max(1);
        // Le serveur convertit : beaucoup de micros USB sont en 24 bits.
        let sample_spec = protocol::SampleSpec { format: protocol::SampleFormat::Float32Le, channels: voies, sample_rate: hz };
        let trame = voies as u64 * 4;
        let octets = |ms: u64| (hz as u64 * ms / 1000 * trame).min(protocol::MAX_MEMBLOCKQ_LENGTH as u64 / trame * trame) as u32;
        let params = protocol::RecordStreamParams {
            sample_spec,
            channel_map: info.channel_map,
            source_index: Some(info.index),
            buffer_attr: BufferAttr { max_length: octets(FILE_MS), fragment_size: octets(BLOC_MS), ..Default::default() },
            flags: StreamFlags { start_corked: true, adjust_latency: true, ..Default::default() },
            ..Default::default()
        };
        let fin = Fin(err_tx);
        let ecrire = move |octets: &[u8]| {
            let _ = &fin;
            #[cfg(test)]
            std::thread::sleep(Duration::from_millis(RETARD_MS.swap(0, Ordering::Relaxed)));
            let at = Instant::now();
            let mono = octets
                .chunks_exact(trame as usize)
                .map(|t| t.as_chunks::<4>().0.iter().map(|o| f32::from_le_bytes(*o)).sum::<f32>() / voies as f32)
                .collect();
            if tx.try_send(Chunk { mono, at }).is_err() {
                perdus.fetch_add(1, Ordering::Relaxed);
            }
        };
        let flux = pollster::block_on(client.create_record_stream(params, ecrire))?;
        pollster::block_on(flux.uncork())?;
        pollster::block_on(flux.started())?;
        Ok(Self(flux))
    }

    /// Le serveur a fermé cet enregistrement sans prévenir (source retirée, enregistrement coupé).
    pub(super) fn ferme(&self) -> bool {
        pollster::block_on(self.0.timing_info()).is_err()
    }
}

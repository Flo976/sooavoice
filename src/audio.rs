//! Lecture de fichiers WAV et conversion en PCM f32 mono 16 kHz (format attendu par Whisper).

use anyhow::{Context, Result, bail};
use rubato::{FftFixedIn, Resampler};
use std::path::Path;

/// Fréquence d'échantillonnage attendue par Whisper.
pub const WHISPER_SAMPLE_RATE: u32 = 16_000;

/// Charge un WAV (PCM entier 8/16/24/32 bits ou flottant 32 bits, mono ou multicanal)
/// et renvoie des échantillons f32 mono à 16 kHz.
pub fn load_wav_16k_mono(path: &Path) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path)
        .with_context(|| format!("ouverture du WAV {}", path.display()))?;
    let spec = reader.spec();
    let channels = spec.channels as usize;
    if channels == 0 {
        bail!("WAV sans canal : {}", path.display());
    }

    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 * scale))
                .collect::<Result<_, _>>()?
        }
    };

    // Mixage en mono (moyenne des canaux)
    let mono: Vec<f32> = if channels == 1 {
        interleaved
    } else {
        interleaved
            .chunks_exact(channels)
            .map(|f| f.iter().sum::<f32>() / channels as f32)
            .collect()
    };

    if spec.sample_rate == WHISPER_SAMPLE_RATE {
        Ok(mono)
    } else {
        resample(&mono, spec.sample_rate, WHISPER_SAMPLE_RATE)
    }
}

/// Rééchantillonnage de bonne qualité (FFT, rubato).
pub fn resample(input: &[f32], from: u32, to: u32) -> Result<Vec<f32>> {
    if input.is_empty() || from == to {
        return Ok(input.to_vec());
    }
    let chunk = 1024;
    let mut rs = FftFixedIn::<f32>::new(from as usize, to as usize, chunk, 2, 1)?;
    let mut out = Vec::with_capacity(input.len() * to as usize / from as usize + chunk);
    let mut pos = 0;
    while pos + chunk <= input.len() {
        let res = rs.process(&[&input[pos..pos + chunk]], None)?;
        out.extend_from_slice(&res[0]);
        pos += chunk;
    }
    // Dernier bloc incomplet + vidage du retard interne
    let rest = &input[pos..];
    let res = rs.process_partial(Some(&[rest]), None)?;
    out.extend_from_slice(&res[0]);
    let res = rs.process_partial::<&[f32]>(None, None)?;
    out.extend_from_slice(&res[0]);

    // Compensation du retard introduit par le filtre, puis coupe à la longueur attendue
    let delay = rs.output_delay();
    let expected = (input.len() as u64 * to as u64 / from as u64) as usize;
    let start = delay.min(out.len());
    let mut out = out.split_off(start);
    out.truncate(expected);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_keeps_duration() {
        let input: Vec<f32> = (0..44_100).map(|i| (i as f32 * 0.01).sin()).collect();
        let out = resample(&input, 44_100, 16_000).unwrap();
        assert_eq!(out.len(), 16_000);
    }
}

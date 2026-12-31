//! WAV loading and mono resampling helpers targeting 16 kHz `f32` PCM.

use std::path::Path;

use rubato::audioadapter::Adapter;
use rubato::audioadapter_buffers::owned::InterleavedOwned;
use rubato::{Fft, FixedSync, Resampler};

use crate::traits::{SpeechError, TARGET_SAMPLE_RATE};

const RESAMPLE_CHUNK_SIZE: usize = 1024;

/// Loads a WAV file from `path`, downmixes multi-channel audio to mono `f32` in `[-1.0, 1.0]`,
/// and resamples to [`TARGET_SAMPLE_RATE`] (`16_000` Hz).
pub fn load_wav_mono_16k(path: &Path) -> Result<Vec<f32>, SpeechError> {
    let mut reader = hound::WavReader::open(path)
        .map_err(|err| SpeechError::Wav(format!("failed to open {}: {err}", path.display())))?;
    let spec = reader.spec();
    if spec.channels == 0 {
        return Err(SpeechError::Wav("WAV file reports 0 channels".to_string()));
    }
    if spec.sample_rate == 0 {
        return Err(SpeechError::Wav(
            "WAV file reports 0 Hz sample rate".to_string(),
        ));
    }

    let interleaved = match spec.sample_format {
        hound::SampleFormat::Float => {
            if spec.bits_per_sample != 32 {
                return Err(SpeechError::Wav(format!(
                    "unsupported float bit depth: {}",
                    spec.bits_per_sample
                )));
            }
            reader
                .samples::<f32>()
                .collect::<Result<Vec<_>, _>>()
                .map_err(|err| SpeechError::Wav(format!("failed to decode float samples: {err}")))?
        }
        hound::SampleFormat::Int => {
            if spec.bits_per_sample == 0 || spec.bits_per_sample > 32 {
                return Err(SpeechError::Wav(format!(
                    "unsupported integer bit depth: {}",
                    spec.bits_per_sample
                )));
            }
            let scale = (1_i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|res| {
                    res.map(|s| s as f32 / scale).map_err(|err| {
                        SpeechError::Wav(format!("failed to decode int sample: {err}"))
                    })
                })
                .collect::<Result<Vec<_>, _>>()?
        }
    };

    let channels = spec.channels as usize;
    let frames = interleaved.len() / channels;
    let mut mono = Vec::with_capacity(frames);
    let inv_channels = 1.0_f32 / channels as f32;
    for frame in interleaved.chunks_exact(channels) {
        let sum: f32 = frame.iter().copied().sum();
        mono.push(sum * inv_channels);
    }

    resample_mono(&mono, spec.sample_rate, TARGET_SAMPLE_RATE)
}

/// Resamples mono `f32` samples from `source_sample_rate` to [`TARGET_SAMPLE_RATE`] (`16_000` Hz).
pub fn resample_mono_to_16k(
    samples: &[f32],
    source_sample_rate: u32,
) -> Result<Vec<f32>, SpeechError> {
    resample_mono(samples, source_sample_rate, TARGET_SAMPLE_RATE)
}

/// Resamples mono `f32` audio from `source_rate` Hz to `target_rate` Hz using `rubato::Fft`.
pub(crate) fn resample_mono(
    samples: &[f32],
    source_rate: u32,
    target_rate: u32,
) -> Result<Vec<f32>, SpeechError> {
    if source_rate == 0 || target_rate == 0 {
        return Err(SpeechError::Resample(
            "source and target sample rates must be > 0".to_string(),
        ));
    }
    if samples.is_empty() || source_rate == target_rate {
        return Ok(samples.to_vec());
    }

    let mut resampler = Fft::<f32>::new(
        source_rate as usize,
        target_rate as usize,
        RESAMPLE_CHUNK_SIZE,
        1,
        FixedSync::Both,
    )
    .map_err(|err| SpeechError::Resample(format!("failed to create FFT resampler: {err}")))?;

    let input_buf = InterleavedOwned::new_from(samples.to_vec(), 1, samples.len())
        .map_err(|err| SpeechError::Resample(format!("invalid input buffer: {err}")))?;
    let out_adapter = resampler
        .process_all(&input_buf, samples.len(), None)
        .map_err(|err| SpeechError::Resample(format!("resampling failed: {err}")))?;

    let mut out = vec![0.0_f32; out_adapter.frames()];
    out_adapter.copy_from_channel_to_slice(0, 0, &mut out);
    Ok(out)
}

//! Shared traits, sample-rate constant, and error type for `emi-speech`.

use std::fmt;

use emi_core::Language;

/// Target sample rate (Hz) used by VAD, wake ASR, command ASR, and the pipeline.
pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Errors produced by audio capture, resampling, WAV loading, enrollment, ASR, VAD, or TTS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeechError {
    AudioDevice(String),
    AudioStream(String),
    Resample(String),
    Wav(String),
    Enrollment(String),
    Vad(String),
    Asr(String),
    Tts(String),
    Config(String),
}

impl fmt::Display for SpeechError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AudioDevice(msg) => write!(f, "audio device error: {msg}"),
            Self::AudioStream(msg) => write!(f, "audio stream error: {msg}"),
            Self::Resample(msg) => write!(f, "resample error: {msg}"),
            Self::Wav(msg) => write!(f, "wav error: {msg}"),
            Self::Enrollment(msg) => write!(f, "wake enrollment error: {msg}"),
            Self::Vad(msg) => write!(f, "vad error: {msg}"),
            Self::Asr(msg) => write!(f, "asr error: {msg}"),
            Self::Tts(msg) => write!(f, "tts error: {msg}"),
            Self::Config(msg) => write!(f, "speech config error: {msg}"),
        }
    }
}

impl std::error::Error for SpeechError {}

/// Synthesized mono floating-point audio returned by local TTS engines.
#[derive(Debug, Clone, PartialEq)]
pub struct SynthesizedAudio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

/// Voice activity detector accepting 16 kHz mono `f32` PCM samples.
pub trait VadEngine: Send {
    /// Feeds audio samples into the detector.
    fn accept_waveform(&mut self, samples: &[f32]);

    /// Returns `true` if speech is currently active.
    fn is_speech(&self) -> bool;

    /// Pops the next completed speech segment, if available.
    fn pop_segment(&mut self) -> Option<Vec<f32>>;

    /// Clears internal detector state and buffered segments.
    fn reset(&mut self);
}

/// Speech-to-text engine transcribing mono `f32` PCM audio.
pub trait AsrEngine: Send {
    /// Transcribes `samples` sampled at `sample_rate` Hz.
    ///
    /// When `language` is `Some`, decoders hint or enforce that language; when `None`,
    /// multilingual wake decoders may auto-detect.
    fn transcribe(
        &mut self,
        samples: &[f32],
        sample_rate: u32,
        language: Option<Language>,
    ) -> Result<String, SpeechError>;
}

/// Text-to-speech engine speaking assistant responses in English or Spanish.
pub trait TtsEngine: Send {
    /// Speaks `text` in `language`.
    ///
    /// Implementations must block synchronously until playback completes (or times out / fails)
    /// so callers such as `SpeechPipeline::speak_reply` preserve strict half-duplex mic muting
    /// for the full utterance duration.
    fn speak(&mut self, text: &str, language: Language) -> Result<(), SpeechError>;

    /// Stops any in-flight utterance if supported by the backend.
    fn stop(&mut self) -> Result<(), SpeechError> {
        Ok(())
    }

    /// Returns `true` if the backend reports active playback.
    fn is_speaking(&self) -> bool {
        false
    }
}

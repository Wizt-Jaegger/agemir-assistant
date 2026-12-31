//! `sherpa-onnx` v2 adapters for Silero VAD, Whisper ONNX ASR, and Supertonic 3 TTS.

use std::collections::HashMap;

use emi_core::Language;
use serde_json::Value;
pub use sherpa_onnx::{
    GenerationConfig, OfflineModelConfig, OfflineRecognizer, OfflineRecognizerConfig, OfflineTts,
    OfflineTtsConfig, OfflineTtsModelConfig, OfflineTtsSupertonicModelConfig,
    OfflineWhisperModelConfig, SileroVadModelConfig, VadModelConfig, VoiceActivityDetector,
};

use crate::audio::play_mono_pcm;
use crate::traits::{
    AsrEngine, SpeechError, SynthesizedAudio, TtsEngine, VadEngine, TARGET_SAMPLE_RATE,
};
use crate::wake::normalize_supertonic_text;

/// [`VadEngine`] wrapper around `sherpa_onnx::VoiceActivityDetector`.
pub struct SherpaVad {
    inner: VoiceActivityDetector,
}

impl SherpaVad {
    /// Creates a `VoiceActivityDetector` from `config`.
    pub fn new(config: &VadModelConfig, buffer_size_in_seconds: f32) -> Result<Self, SpeechError> {
        let inner = VoiceActivityDetector::create(config, buffer_size_in_seconds)
            .ok_or_else(|| SpeechError::Vad("failed to create VoiceActivityDetector".into()))?;
        Ok(Self { inner })
    }
}

impl VadEngine for SherpaVad {
    fn accept_waveform(&mut self, samples: &[f32]) {
        self.inner.accept_waveform(samples);
    }

    fn is_speech(&self) -> bool {
        self.inner.detected()
    }

    fn pop_segment(&mut self) -> Option<Vec<f32>> {
        let segment = self.inner.front()?;
        let samples = segment.samples().to_vec();
        self.inner.pop();
        Some(samples)
    }

    fn reset(&mut self) {
        self.inner.reset();
    }
}

/// [`AsrEngine`] wrapper around `sherpa_onnx::OfflineRecognizer` configured for Whisper ONNX.
pub struct SherpaWhisperAsr {
    recognizer: OfflineRecognizer,
}

impl SherpaWhisperAsr {
    /// Creates an offline Whisper recognizer from `OfflineWhisperModelConfig`.
    pub fn new(
        whisper: OfflineWhisperModelConfig,
        tokens: Option<String>,
        num_threads: i32,
    ) -> Result<Self, SpeechError> {
        let mut config = OfflineRecognizerConfig::default();
        config.feat_config.sample_rate = TARGET_SAMPLE_RATE as i32;
        config.decoding_method = Some("greedy_search".to_string());
        config.model_config = OfflineModelConfig {
            whisper,
            tokens,
            num_threads: num_threads.max(1),
            ..OfflineModelConfig::default()
        };
        let recognizer = OfflineRecognizer::create(&config).ok_or_else(|| {
            SpeechError::Asr("failed to create Whisper OfflineRecognizer".to_string())
        })?;
        Ok(Self { recognizer })
    }
}

impl AsrEngine for SherpaWhisperAsr {
    fn transcribe(
        &mut self,
        samples: &[f32],
        sample_rate: u32,
        _language: Option<Language>,
    ) -> Result<String, SpeechError> {
        if sample_rate == 0 {
            return Err(SpeechError::Asr("sample rate must be > 0".to_string()));
        }
        let stream = self.recognizer.create_stream();
        stream.accept_waveform(sample_rate as i32, samples);
        self.recognizer.decode(&stream);
        let result = stream
            .get_result()
            .ok_or_else(|| SpeechError::Asr("recognizer returned no result".to_string()))?;
        Ok(result.text.trim().to_string())
    }
}

/// [`TtsEngine`] wrapper around `sherpa_onnx::OfflineTts` configured for Supertonic 3.
///
/// Always applies [`normalize_supertonic_text`] before synthesis so Spanish `ñ`/`Ñ`
/// are preserved as precomposed codepoints rather than decomposed `n` + combining tilde.
pub struct SherpaSupertonicTts {
    tts: OfflineTts,
    speed: f32,
    sid: i32,
    num_steps: i32,
}

impl SherpaSupertonicTts {
    /// Creates a Supertonic 3 TTS engine from `OfflineTtsSupertonicModelConfig`.
    pub fn new(
        supertonic: OfflineTtsSupertonicModelConfig,
        num_threads: i32,
    ) -> Result<Self, SpeechError> {
        let config = OfflineTtsConfig {
            model: OfflineTtsModelConfig {
                supertonic,
                num_threads: num_threads.max(1),
                ..OfflineTtsModelConfig::default()
            },
            ..OfflineTtsConfig::default()
        };
        let tts = OfflineTts::create(&config).ok_or_else(|| {
            SpeechError::Tts("failed to create Supertonic OfflineTts".to_string())
        })?;
        Ok(Self {
            tts,
            speed: 1.0,
            sid: 0,
            num_steps: 5,
        })
    }

    /// Synthesizes `text` into mono PCM samples after normalizing Spanish `ñ`/`Ñ`.
    pub fn synthesize(
        &self,
        text: &str,
        language: Language,
    ) -> Result<SynthesizedAudio, SpeechError> {
        let normalized = normalize_supertonic_text(text);
        if normalized.contains('\0') {
            return Err(SpeechError::Tts("text contains NUL byte".to_string()));
        }
        let mut extra = HashMap::new();
        extra.insert(
            "lang".to_string(),
            Value::String(language.as_str().to_string()),
        );
        let gen_config = GenerationConfig {
            speed: self.speed,
            sid: self.sid,
            num_steps: self.num_steps,
            extra: Some(extra),
            ..GenerationConfig::default()
        };
        let audio = self
            .tts
            .generate_with_config::<fn(&[f32], f32) -> bool>(&normalized, &gen_config, None)
            .ok_or_else(|| SpeechError::Tts("Supertonic synthesis failed".to_string()))?;
        let sr = audio.sample_rate();
        if sr <= 0 {
            return Err(SpeechError::Tts(format!(
                "invalid output sample rate: {sr}"
            )));
        }
        Ok(SynthesizedAudio {
            samples: audio.samples().to_vec(),
            sample_rate: sr as u32,
        })
    }
}

impl TtsEngine for SherpaSupertonicTts {
    fn speak(&mut self, text: &str, language: Language) -> Result<(), SpeechError> {
        let audio = self.synthesize(text, language)?;
        play_mono_pcm(&audio.samples, audio.sample_rate)
    }
}

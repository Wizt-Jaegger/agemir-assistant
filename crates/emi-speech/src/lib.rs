//! Audio capture, fuzzy wake matcher, `sherpa-onnx` v2 adapters, and half-duplex speech pipeline.

pub mod audio;
pub mod fake;
#[cfg(feature = "os-tts")]
pub mod os_tts;
pub mod pipeline;
#[cfg(feature = "sherpa")]
pub mod sherpa;
pub mod traits;
pub mod wake;
pub mod wav;

pub use audio::{
    list_input_devices, AudioCapture, AudioCaptureConfig, DEFAULT_RING_CAPACITY_SAMPLES,
};
pub use fake::{FakeAsr, FakeAsrCall, FakeTts, FakeVad};
#[cfg(feature = "os-tts")]
pub use os_tts::OsTtsEngine;
pub use pipeline::{
    CommandAsrFactory, PipelineEvent, PipelineState, SpeechPipeline, COMMAND_MAX_DURATION,
    COMMAND_SILENCE_TIMEOUT, CONFIRM_TIMEOUT, FOLLOWUP_TIMEOUT,
};
#[cfg(feature = "sherpa")]
pub use sherpa::{
    OfflineTtsSupertonicModelConfig, OfflineWhisperModelConfig, SherpaSupertonicTts, SherpaVad,
    SherpaWhisperAsr, SileroVadModelConfig, VadModelConfig, VoiceActivityDetector,
};
pub use traits::{
    AsrEngine, SpeechError, SynthesizedAudio, TtsEngine, VadEngine, TARGET_SAMPLE_RATE,
};
pub use wake::{
    enroll_wake_variants, normalize_supertonic_text, normalize_wake, parse_voice_confirmation,
    WakeMatch, WakeMatcher, DEFAULT_WAKE_THRESHOLD,
};
pub use wav::{load_wav_mono_16k, resample_mono_to_16k};

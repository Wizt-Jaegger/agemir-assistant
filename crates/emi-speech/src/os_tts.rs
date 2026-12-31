//! OS native TTS fallback wrapping `tts::Tts` (MIT).

use std::time::{Duration, Instant};

use emi_core::Language;

use crate::traits::{SpeechError, TtsEngine};

const POLL_INTERVAL: Duration = Duration::from_millis(25);
const START_GRACE: Duration = Duration::from_millis(200);
const MIN_WAIT_TIMEOUT_SECS: u64 = 5;
const MAX_WAIT_TIMEOUT_SECS: u64 = 120;

/// Native OS text-to-speech engine (`speech-dispatcher` on Linux, WinRT on Windows).
pub struct OsTtsEngine {
    inner: tts::Tts,
}

impl OsTtsEngine {
    /// Initializes the platform's default OS TTS backend.
    pub fn new() -> Result<Self, SpeechError> {
        let inner = tts::Tts::default().map_err(|err| SpeechError::Tts(err.to_string()))?;
        Ok(Self { inner })
    }

    fn select_voice_for_language(&mut self, language: Language) {
        let target = language.as_str();
        let Ok(voices) = self.inner.voices() else {
            return;
        };
        if let Some(voice) = voices
            .iter()
            .find(|v| v.language().primary_language().eq_ignore_ascii_case(target))
        {
            let _ = self.inner.set_voice(voice);
        }
    }

    /// Waits synchronously until asynchronous OS TTS backends report playback complete,
    /// bounded by a length-derived safety timeout so `SpeechPipeline::speak_reply` keeps
    /// half-duplex mic muting active throughout playback.
    fn wait_until_finished(&self, text: &str) {
        if !self.inner.supported_features().is_speaking {
            return;
        }
        let now = Instant::now();
        let start_grace = now + START_GRACE;
        let timeout_secs =
            (text.chars().count() as u64 / 8).clamp(MIN_WAIT_TIMEOUT_SECS, MAX_WAIT_TIMEOUT_SECS);
        let deadline = now + Duration::from_secs(timeout_secs);
        let mut saw_speaking = false;

        while Instant::now() < deadline {
            match self.inner.is_speaking() {
                Ok(true) => saw_speaking = true,
                Ok(false) if saw_speaking || Instant::now() >= start_grace => break,
                Ok(false) => {}
                Err(_) => break,
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }
}

impl TtsEngine for OsTtsEngine {
    fn speak(&mut self, text: &str, language: Language) -> Result<(), SpeechError> {
        self.select_voice_for_language(language);
        self.inner
            .speak(text, true)
            .map_err(|err| SpeechError::Tts(err.to_string()))?;
        self.wait_until_finished(text);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), SpeechError> {
        if self.inner.supported_features().stop {
            self.inner
                .stop()
                .map(|_| ())
                .map_err(|err| SpeechError::Tts(err.to_string()))
        } else {
            Ok(())
        }
    }

    fn is_speaking(&self) -> bool {
        self.inner.is_speaking().unwrap_or(false)
    }
}

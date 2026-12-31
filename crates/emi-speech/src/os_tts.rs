//! OS native TTS fallback wrapping `tts::Tts` (MIT).

use emi_core::Language;

use crate::traits::{SpeechError, TtsEngine};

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
}

impl TtsEngine for OsTtsEngine {
    fn speak(&mut self, text: &str, language: Language) -> Result<(), SpeechError> {
        self.select_voice_for_language(language);
        self.inner
            .speak(text, true)
            .map(|_| ())
            .map_err(|err| SpeechError::Tts(err.to_string()))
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

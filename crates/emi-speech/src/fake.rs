//! Deterministic offline fake VAD, ASR, and TTS implementations for unit and simulation tests.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use emi_core::Language;

use crate::traits::{AsrEngine, SpeechError, TtsEngine, VadEngine};

#[derive(Debug, Default)]
struct FakeVadState {
    is_speech: bool,
    segments: VecDeque<Vec<f32>>,
    accepted_samples: usize,
    reset_count: usize,
}

/// Scriptable, cloneable fake VAD sharing state via `Arc<Mutex<...>>` so tests can
/// inspect accepted samples and inject segments after moving a clone into `SpeechPipeline`.
#[derive(Debug, Clone, Default)]
pub struct FakeVad {
    state: Arc<Mutex<FakeVadState>>,
}

impl FakeVad {
    /// Creates an idle `FakeVad` with no queued speech segments.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets whether [`VadEngine::is_speech`] currently reports active speech.
    pub fn set_speech(&self, active: bool) {
        self.state.lock().expect("fake vad lock").is_speech = active;
    }

    /// Enqueues a speech segment to be returned by the next [`VadEngine::pop_segment`].
    pub fn push_segment(&self, segment: Vec<f32>) {
        self.state
            .lock()
            .expect("fake vad lock")
            .segments
            .push_back(segment);
    }

    /// Returns the total number of samples passed to [`VadEngine::accept_waveform`].
    pub fn accepted_samples(&self) -> usize {
        self.state.lock().expect("fake vad lock").accepted_samples
    }

    /// Returns the number of times [`VadEngine::reset`] was called.
    pub fn reset_count(&self) -> usize {
        self.state.lock().expect("fake vad lock").reset_count
    }
}

impl VadEngine for FakeVad {
    fn accept_waveform(&mut self, samples: &[f32]) {
        self.state.lock().expect("fake vad lock").accepted_samples += samples.len();
    }

    fn is_speech(&self) -> bool {
        self.state.lock().expect("fake vad lock").is_speech
    }

    fn pop_segment(&mut self) -> Option<Vec<f32>> {
        self.state
            .lock()
            .expect("fake vad lock")
            .segments
            .pop_front()
    }

    fn reset(&mut self) {
        let mut guard = self.state.lock().expect("fake vad lock");
        guard.is_speech = false;
        guard.segments.clear();
        guard.reset_count += 1;
    }
}

/// Recorded invocation against [`FakeAsr`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeAsrCall {
    pub sample_len: usize,
    pub sample_rate: u32,
    pub language: Option<Language>,
}

/// Scriptable fake ASR returning queued transcripts and recording invocations.
#[derive(Debug, Default)]
pub struct FakeAsr {
    transcripts: VecDeque<String>,
    calls: Vec<FakeAsrCall>,
    error: Option<SpeechError>,
}

impl FakeAsr {
    /// Creates a `FakeAsr` yielding the provided transcripts in FIFO order.
    pub fn with_transcripts<I, S>(transcripts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            transcripts: transcripts.into_iter().map(Into::into).collect(),
            calls: Vec::new(),
            error: None,
        }
    }

    /// Creates a `FakeAsr` that fails every transcription with `error`.
    pub fn failing(error: SpeechError) -> Self {
        Self {
            transcripts: VecDeque::new(),
            calls: Vec::new(),
            error: Some(error),
        }
    }

    /// Returns recorded transcription requests.
    pub fn calls(&self) -> &[FakeAsrCall] {
        &self.calls
    }
}

impl AsrEngine for FakeAsr {
    fn transcribe(
        &mut self,
        samples: &[f32],
        sample_rate: u32,
        language: Option<Language>,
    ) -> Result<String, SpeechError> {
        self.calls.push(FakeAsrCall {
            sample_len: samples.len(),
            sample_rate,
            language,
        });
        if let Some(err) = &self.error {
            return Err(err.clone());
        }
        Ok(self.transcripts.pop_front().unwrap_or_default())
    }
}

/// Recording fake TTS engine for offline tests.
#[derive(Debug, Default)]
pub struct FakeTts {
    spoken: Vec<(String, Language)>,
    speaking: bool,
    stop_count: usize,
}

impl FakeTts {
    /// Creates a new `FakeTts`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns all `(text, language)` utterances spoken so far.
    pub fn spoken(&self) -> &[(String, Language)] {
        &self.spoken
    }

    /// Returns how many times [`TtsEngine::stop`] was called.
    pub fn stop_count(&self) -> usize {
        self.stop_count
    }
}

impl TtsEngine for FakeTts {
    fn speak(&mut self, text: &str, language: Language) -> Result<(), SpeechError> {
        self.speaking = true;
        self.spoken.push((text.to_string(), language));
        self.speaking = false;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), SpeechError> {
        self.speaking = false;
        self.stop_count += 1;
        Ok(())
    }

    fn is_speaking(&self) -> bool {
        self.speaking
    }
}

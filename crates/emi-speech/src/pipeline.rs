//! Half-duplex voice listener state machine.
//!
//! States:
//! - `Idle`: VAD + resident tiny wake ASR; fuzzy match wakes either directly into
//!   `AgentBusy` (when trailing command remainder is present) or into `CommandCapture`
//!   emitting `PlayAck`.
//! - `CommandCapture`: buffers RAM-only audio until `0.8 s` trailing silence (after speech)
//!   or `15 s` hard cap, then loads an on-demand command ASR, transcribes, and drops it.
//! - `AgentBusy`: ignores overlapping wake triggers and emits `BusyTone`.
//! - `Speaking`: strict half-duplex gating — drops/ignores all microphone chunks.
//! - `FollowUp`: listens for `8 s` with no wake word required; speech emits
//!   `CommandReady { is_followup: true }`, silence past `8 s` returns to `Idle`.
//! - `ConfirmWait`: listens for `20 s` for localized voice yes/no; timeout resolves `false`.

use std::time::Duration;

use emi_core::{Language, CONFIRM_TIMEOUT_SECS, FOLLOWUP_WINDOW_SECS};

use crate::traits::{AsrEngine, SpeechError, TtsEngine, VadEngine, TARGET_SAMPLE_RATE};
use crate::wake::{parse_voice_confirmation, WakeMatcher};

/// Trailing silence duration required to end command capture once speech has been heard.
pub const COMMAND_SILENCE_TIMEOUT: Duration = Duration::from_millis(800);
/// Hard cap on command recording duration.
pub const COMMAND_MAX_DURATION: Duration = Duration::from_secs(15);
/// Duration of the wake-word-free follow-up listening window after TTS completes.
pub const FOLLOWUP_TIMEOUT: Duration = Duration::from_secs(FOLLOWUP_WINDOW_SECS);
/// Timeout waiting for voice confirmation before denying (`false`).
pub const CONFIRM_TIMEOUT: Duration = Duration::from_secs(CONFIRM_TIMEOUT_SECS);

/// Factory creating an on-demand command ASR engine that is dropped immediately after transcription.
pub type CommandAsrFactory = Box<dyn FnMut() -> Result<Box<dyn AsrEngine>, SpeechError> + Send>;

/// Current state of [`SpeechPipeline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineState {
    Idle,
    CommandCapture,
    AgentBusy,
    Speaking,
    FollowUp,
    ConfirmWait,
}

/// Events emitted by [`SpeechPipeline`] transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipelineEvent {
    PlayAck,
    CommandReady {
        transcript: String,
        language: Language,
        is_followup: bool,
    },
    BusyTone,
    ConfirmResolved(bool),
    ReturnedToIdle,
}

/// Deterministic half-duplex speech pipeline state machine.
pub struct SpeechPipeline {
    state: PipelineState,
    vad: Box<dyn VadEngine>,
    wake_asr: Box<dyn AsrEngine>,
    command_asr_factory: CommandAsrFactory,
    wake_matcher: WakeMatcher,
    language: Language,
    command_buffer: Vec<f32>,
    capture_elapsed: Duration,
    silence_elapsed: Duration,
    heard_speech: bool,
    followup_elapsed: Duration,
    confirm_elapsed: Duration,
}

impl SpeechPipeline {
    /// Constructs a new pipeline starting in [`PipelineState::Idle`].
    pub fn new(
        vad: Box<dyn VadEngine>,
        wake_asr: Box<dyn AsrEngine>,
        command_asr_factory: CommandAsrFactory,
        wake_matcher: WakeMatcher,
        language: Language,
    ) -> Self {
        Self {
            state: PipelineState::Idle,
            vad,
            wake_asr,
            command_asr_factory,
            wake_matcher,
            language,
            command_buffer: Vec::new(),
            capture_elapsed: Duration::ZERO,
            silence_elapsed: Duration::ZERO,
            heard_speech: false,
            followup_elapsed: Duration::ZERO,
            confirm_elapsed: Duration::ZERO,
        }
    }

    /// Returns the current pipeline state.
    pub fn state(&self) -> PipelineState {
        self.state
    }

    /// Returns the active assistant language.
    pub fn language(&self) -> Language {
        self.language
    }

    /// Updates the active assistant language (`en` or `es`).
    pub fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    /// Replaces the wake matcher (e.g., after re-enrollment or threshold change).
    pub fn set_wake_matcher(&mut self, wake_matcher: WakeMatcher) {
        self.wake_matcher = wake_matcher;
    }

    /// Transitions explicitly to [`PipelineState::Idle`], clearing transient buffers and timers.
    pub fn enter_idle(&mut self) {
        self.state = PipelineState::Idle;
        self.reset_transient();
    }

    /// Transitions explicitly to [`PipelineState::AgentBusy`].
    pub fn enter_agent_busy(&mut self) {
        self.state = PipelineState::AgentBusy;
        self.reset_transient();
    }

    /// Transitions explicitly to [`PipelineState::Speaking`] (enables half-duplex mic muting).
    pub fn enter_speaking(&mut self) {
        self.state = PipelineState::Speaking;
        self.reset_transient();
    }

    /// Ends TTS playback and opens the `8 s` [`PipelineState::FollowUp`] window.
    pub fn finish_speaking(&mut self) {
        self.state = PipelineState::FollowUp;
        self.reset_transient();
    }

    /// Enters [`PipelineState::ConfirmWait`] with a fresh `20 s` timeout.
    pub fn enter_confirm_wait(&mut self) {
        self.state = PipelineState::ConfirmWait;
        self.reset_transient();
    }

    /// Speaks `text` under strict half-duplex gating, entering [`PipelineState::FollowUp`]
    /// on success or returning to [`PipelineState::Idle`] if TTS returns an error.
    pub fn speak_reply(&mut self, text: &str, tts: &mut dyn TtsEngine) -> Result<(), SpeechError> {
        self.enter_speaking();
        match tts.speak(text, self.language) {
            Ok(()) => {
                self.finish_speaking();
                Ok(())
            }
            Err(err) => {
                self.enter_idle();
                Err(err)
            }
        }
    }

    /// Processes a chunk of 16 kHz mono `f32` PCM samples and emits any resulting events.
    pub fn process_frame(&mut self, samples: &[f32]) -> Result<Vec<PipelineEvent>, SpeechError> {
        let frame_dur = samples_to_duration(samples.len());
        let mut events = Vec::new();

        match self.state {
            PipelineState::Speaking => {
                // Half-duplex: drop/mute all microphone chunks while TTS is active.
            }
            PipelineState::Idle => {
                self.vad.accept_waveform(samples);
                while let Some(segment) = self.vad.pop_segment() {
                    let transcript =
                        self.wake_asr
                            .transcribe(&segment, TARGET_SAMPLE_RATE, None)?;
                    if let Some(matched) = self.wake_matcher.match_transcript(&transcript) {
                        if let Some(cmd) = matched.remainder {
                            self.enter_agent_busy();
                            events.push(PipelineEvent::CommandReady {
                                transcript: cmd,
                                language: self.language,
                                is_followup: false,
                            });
                        } else {
                            self.state = PipelineState::CommandCapture;
                            self.reset_transient();
                            events.push(PipelineEvent::PlayAck);
                        }
                        break;
                    }
                }
            }
            PipelineState::CommandCapture => {
                self.command_buffer.extend_from_slice(samples);
                self.capture_elapsed += frame_dur;
                self.vad.accept_waveform(samples);

                let saw_segment = self.drain_vad_segments();
                if self.vad.is_speech() || saw_segment {
                    self.heard_speech = true;
                    self.silence_elapsed = Duration::ZERO;
                } else {
                    self.silence_elapsed += frame_dur;
                }

                self.maybe_finalize_command(&mut events)?;
            }
            PipelineState::AgentBusy => {
                self.vad.accept_waveform(samples);
                while let Some(segment) = self.vad.pop_segment() {
                    let transcript =
                        self.wake_asr
                            .transcribe(&segment, TARGET_SAMPLE_RATE, None)?;
                    if self.wake_matcher.match_transcript(&transcript).is_some() {
                        events.push(PipelineEvent::BusyTone);
                        break;
                    }
                }
            }
            PipelineState::FollowUp => {
                self.followup_elapsed += frame_dur;
                self.vad.accept_waveform(samples);
                if let Some(segment) = self.vad.pop_segment() {
                    let transcript = self.transcribe_on_demand(&segment)?;
                    if !transcript.is_empty() {
                        self.enter_agent_busy();
                        events.push(PipelineEvent::CommandReady {
                            transcript,
                            language: self.language,
                            is_followup: true,
                        });
                        return Ok(events);
                    }
                }
                if self.followup_elapsed >= FOLLOWUP_TIMEOUT && !self.vad.is_speech() {
                    self.enter_idle();
                    events.push(PipelineEvent::ReturnedToIdle);
                }
            }
            PipelineState::ConfirmWait => {
                self.confirm_elapsed += frame_dur;
                self.vad.accept_waveform(samples);
                if let Some(segment) = self.vad.pop_segment() {
                    let transcript = self.transcribe_on_demand(&segment)?;
                    if let Some(approved) = parse_voice_confirmation(&transcript, self.language) {
                        self.enter_idle();
                        events.push(PipelineEvent::ConfirmResolved(approved));
                        return Ok(events);
                    }
                }
                if self.confirm_elapsed >= CONFIRM_TIMEOUT {
                    self.enter_idle();
                    events.push(PipelineEvent::ConfirmResolved(false));
                }
            }
        }

        Ok(events)
    }

    /// Advances active state timers without feeding audio samples (for silence/timeout progression).
    pub fn advance_time(&mut self, elapsed: Duration) -> Result<Vec<PipelineEvent>, SpeechError> {
        let mut events = Vec::new();
        match self.state {
            PipelineState::CommandCapture => {
                self.capture_elapsed += elapsed;
                if !self.vad.is_speech() {
                    self.silence_elapsed += elapsed;
                }
                self.maybe_finalize_command(&mut events)?;
            }
            PipelineState::FollowUp => {
                self.followup_elapsed += elapsed;
                if self.followup_elapsed >= FOLLOWUP_TIMEOUT && !self.vad.is_speech() {
                    self.enter_idle();
                    events.push(PipelineEvent::ReturnedToIdle);
                }
            }
            PipelineState::ConfirmWait => {
                self.confirm_elapsed += elapsed;
                if self.confirm_elapsed >= CONFIRM_TIMEOUT {
                    self.enter_idle();
                    events.push(PipelineEvent::ConfirmResolved(false));
                }
            }
            PipelineState::Idle | PipelineState::AgentBusy | PipelineState::Speaking => {}
        }
        Ok(events)
    }

    fn reset_transient(&mut self) {
        self.command_buffer.clear();
        self.capture_elapsed = Duration::ZERO;
        self.silence_elapsed = Duration::ZERO;
        self.heard_speech = false;
        self.followup_elapsed = Duration::ZERO;
        self.confirm_elapsed = Duration::ZERO;
        self.vad.reset();
    }

    fn drain_vad_segments(&mut self) -> bool {
        let mut any = false;
        while self.vad.pop_segment().is_some() {
            any = true;
        }
        any
    }

    fn maybe_finalize_command(
        &mut self,
        events: &mut Vec<PipelineEvent>,
    ) -> Result<(), SpeechError> {
        let silence_done = self.heard_speech && self.silence_elapsed >= COMMAND_SILENCE_TIMEOUT;
        let max_reached = self.capture_elapsed >= COMMAND_MAX_DURATION;
        if !silence_done && !max_reached {
            return Ok(());
        }

        let audio = std::mem::take(&mut self.command_buffer);
        if audio.is_empty() || !self.heard_speech {
            self.enter_idle();
            events.push(PipelineEvent::ReturnedToIdle);
            return Ok(());
        }

        let transcript = match self.transcribe_on_demand(&audio) {
            Ok(text) => text,
            Err(err) => {
                self.enter_idle();
                return Err(err);
            }
        };
        if transcript.is_empty() {
            self.enter_idle();
            events.push(PipelineEvent::ReturnedToIdle);
        } else {
            self.enter_agent_busy();
            events.push(PipelineEvent::CommandReady {
                transcript,
                language: self.language,
                is_followup: false,
            });
        }
        Ok(())
    }

    /// Loads the command ASR on demand, transcribes `samples` with the active language,
    /// and immediately drops the ASR instance to release RAM.
    fn transcribe_on_demand(&mut self, samples: &[f32]) -> Result<String, SpeechError> {
        let mut asr = (self.command_asr_factory)()?;
        let transcript = asr.transcribe(samples, TARGET_SAMPLE_RATE, Some(self.language))?;
        drop(asr);
        Ok(transcript.trim().to_string())
    }
}

fn samples_to_duration(num_samples: usize) -> Duration {
    Duration::from_secs_f64(num_samples as f64 / f64::from(TARGET_SAMPLE_RATE))
}

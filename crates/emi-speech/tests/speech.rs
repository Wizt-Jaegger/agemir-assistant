use std::f32::consts::TAU;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use emi_core::Language;
use emi_speech::{
    enroll_wake_variants, load_wav_mono_16k, normalize_supertonic_text, normalize_wake,
    parse_voice_confirmation, AsrEngine, FakeAsr, FakeTts, FakeVad, PipelineEvent, PipelineState,
    SpeechPipeline, WakeMatcher, DEFAULT_WAKE_THRESHOLD, TARGET_SAMPLE_RATE,
};

struct TempWav(PathBuf);

impl Drop for TempWav {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn test_wake_prefix_and_diacritics() {
    let matcher = WakeMatcher::new(["ok emi"], DEFAULT_WAKE_THRESHOLD);

    let exact = matcher
        .match_transcript("OK, Emi!")
        .expect("exact punctuated match");
    assert_eq!(exact.matched_variant, "ok emi");
    assert!((exact.score - 1.0).abs() < 1e-5);
    assert_eq!(exact.remainder, None);

    let diacritic = matcher
        .match_transcript("¡OK, Émí!")
        .expect("diacritics should normalize");
    assert_eq!(diacritic.matched_variant, "ok emi");
    assert_eq!(diacritic.remainder, None);

    let fuzzy = matcher
        .match_transcript("okay emmy")
        .expect("fuzzy variant should match");
    assert_eq!(fuzzy.matched_variant, "ok emi");
    assert!(fuzzy.score >= 0.80, "expected >= 0.80, got {}", fuzzy.score);
    assert_eq!(fuzzy.remainder, None);

    let prefixed = matcher
        .match_transcript("OK Emi pause Spotify")
        .expect("leading prefix should match");
    assert_eq!(prefixed.matched_variant, "ok emi");
    assert_eq!(prefixed.remainder.as_deref(), Some("pause Spotify"));

    assert_eq!(matcher.match_transcript("what time is it"), None);
    assert_eq!(matcher.match_transcript("ok bye"), None);
    assert_eq!(normalize_wake("  ¡OK,  Émi!  "), "ok emi");

    // Verify 5-take enrollment deduplicates normalized transcripts and rejects empty takes.
    let takes = vec![vec![0.1_f32; 160]; 5];
    let mut enroll_asr =
        FakeAsr::with_transcripts(["OK, Emi!", "ok emi", "¡OK, Émí!", "Okay, Emi", "ok emi."]);
    let variants = enroll_wake_variants(&takes, &mut enroll_asr).expect("enroll succeeds");
    assert_eq!(variants, vec!["ok emi", "okay emi"]);
    assert!(enroll_wake_variants(&[Vec::new()], &mut enroll_asr).is_err());
}

#[test]
fn test_supertonic_spanish_ntilde_preserved() {
    let normalized = normalize_supertonic_text("mañana Español niño");
    assert!(
        normalized.contains('\u{00F1}'),
        "expected precomposed lowercase ñ (U+00F1) in {normalized:?}"
    );
    assert!(
        !normalized.contains('\u{0303}'),
        "must not leave detached combining tilde U+0303 in {normalized:?}"
    );
    assert_eq!(normalized.matches('\u{00F1}').count(), 3);

    // Already-decomposed NFD input should also recompose ñ and Ñ.
    let nfd_input = "man\u{0303}ana EN\u{0303}E";
    let recomposed = normalize_supertonic_text(nfd_input);
    assert!(recomposed.contains('\u{00F1}'));
    assert!(recomposed.contains('\u{00D1}'));
    assert!(!recomposed.contains('\u{0303}'));
}

#[test]
fn test_voice_confirmation_bilingual() {
    for phrase in ["yes", "Yeah!", "confirm", "OK", "yes please"] {
        assert_eq!(
            parse_voice_confirmation(phrase, Language::En),
            Some(true),
            "EN yes failed for {phrase:?}"
        );
    }
    for phrase in ["no", "Cancel!", "stop", "no thanks"] {
        assert_eq!(
            parse_voice_confirmation(phrase, Language::En),
            Some(false),
            "EN no failed for {phrase:?}"
        );
    }
    for phrase in ["sí", "si", "¡Dale!", "Confirma.", "sí claro"] {
        assert_eq!(
            parse_voice_confirmation(phrase, Language::Es),
            Some(true),
            "ES yes failed for {phrase:?}"
        );
    }
    for phrase in ["no", "cancela", "para", "no gracias"] {
        assert_eq!(
            parse_voice_confirmation(phrase, Language::Es),
            Some(false),
            "ES no failed for {phrase:?}"
        );
    }
    assert_eq!(
        parse_voice_confirmation("what time is it", Language::En),
        None
    );
    assert_eq!(
        parse_voice_confirmation("para abrir spotify", Language::Es),
        None
    );
    assert_eq!(parse_voice_confirmation("yes wait no", Language::En), None);
}

#[test]
fn test_pipeline_half_duplex_and_followup_expiry() {
    let wake_asr = Box::new(FakeAsr::with_transcripts([
        "OK Emi",
        "OK Emi pause Spotify",
    ]));
    let cmd_loads = Arc::new(Mutex::new(0usize));
    let cmd_loads_ref = Arc::clone(&cmd_loads);
    let cmd_queue = Arc::new(Mutex::new(
        vec!["open browser", "volume down", "yes"]
            .into_iter()
            .map(String::from)
            .collect::<std::collections::VecDeque<_>>(),
    ));
    let cmd_queue_ref = Arc::clone(&cmd_queue);
    let cmd_factory = Box::new(
        move || -> Result<Box<dyn AsrEngine>, emi_speech::SpeechError> {
            *cmd_loads_ref.lock().expect("lock loads") += 1;
            let next = cmd_queue_ref
                .lock()
                .expect("lock queue")
                .pop_front()
                .unwrap_or_default();
            Ok(Box::new(FakeAsr::with_transcripts([next])))
        },
    );

    let vad = FakeVad::new();
    let mut pipeline = SpeechPipeline::new(
        Box::new(vad.clone()),
        wake_asr,
        cmd_factory,
        WakeMatcher::new(["ok emi"], DEFAULT_WAKE_THRESHOLD),
        Language::En,
    );

    // 1. Half-duplex: while Speaking, mic frames must be dropped and never trigger wake/command.
    pipeline.enter_speaking();
    assert_eq!(pipeline.state(), PipelineState::Speaking);
    let events = pipeline
        .process_frame(&vec![0.5_f32; 1600])
        .expect("process during speaking");
    assert!(events.is_empty());
    assert_eq!(pipeline.state(), PipelineState::Speaking);
    assert_eq!(vad.accepted_samples(), 0);

    let mut tts = FakeTts::new();
    pipeline
        .speak_reply("Done.", &mut tts)
        .expect("speak reply succeeds");
    assert_eq!(tts.spoken(), &[("Done.".to_string(), Language::En)]);
    assert_eq!(pipeline.state(), PipelineState::FollowUp);

    // 2. Follow-up speech inside 8 s produces CommandReady { is_followup: true }.
    pipeline
        .advance_time(Duration::from_secs(3))
        .expect("advance 3s");
    assert_eq!(pipeline.state(), PipelineState::FollowUp);
    vad.push_segment(vec![0.2_f32; 320]);
    let events = pipeline
        .process_frame(&vec![0.0_f32; 160])
        .expect("process follow-up");
    assert_eq!(
        events,
        vec![PipelineEvent::CommandReady {
            transcript: "open browser".to_string(),
            language: Language::En,
            is_followup: true,
        }]
    );
    assert_eq!(pipeline.state(), PipelineState::AgentBusy);
    assert_eq!(*cmd_loads.lock().expect("lock loads"), 1);

    // 3. Follow-up silence past 8 s transitions cleanly to Idle.
    pipeline.enter_speaking();
    pipeline.finish_speaking();
    assert_eq!(pipeline.state(), PipelineState::FollowUp);
    let events = pipeline
        .advance_time(Duration::from_secs(8))
        .expect("expire followup");
    assert_eq!(events, vec![PipelineEvent::ReturnedToIdle]);
    assert_eq!(pipeline.state(), PipelineState::Idle);

    // 4. Idle wake without remainder emits PlayAck and enters CommandCapture; 0.8s silence finishes.
    vad.push_segment(vec![0.2_f32; 320]);
    let events = pipeline
        .process_frame(&vec![0.0_f32; 160])
        .expect("wake without command");
    assert_eq!(events, vec![PipelineEvent::PlayAck]);
    assert_eq!(pipeline.state(), PipelineState::CommandCapture);

    vad.set_speech(true);
    let events = pipeline
        .process_frame(&vec![0.2_f32; 3200])
        .expect("capture speech");
    assert!(events.is_empty());
    vad.set_speech(false);
    let events = pipeline
        .process_frame(&vec![0.0_f32; 12_800])
        .expect("capture 0.8s silence");
    assert_eq!(
        events,
        vec![PipelineEvent::CommandReady {
            transcript: "volume down".to_string(),
            language: Language::En,
            is_followup: false,
        }]
    );
    assert_eq!(pipeline.state(), PipelineState::AgentBusy);

    // 5. ConfirmWait resolves voice confirmation and times out to false after 20 s.
    pipeline.enter_confirm_wait();
    assert_eq!(pipeline.state(), PipelineState::ConfirmWait);
    vad.push_segment(vec![0.2_f32; 320]);
    let events = pipeline
        .process_frame(&vec![0.0_f32; 160])
        .expect("confirm yes by voice");
    assert_eq!(events, vec![PipelineEvent::ConfirmResolved(true)]);
    assert_eq!(pipeline.state(), PipelineState::Idle);

    pipeline.enter_confirm_wait();
    let events = pipeline
        .advance_time(Duration::from_secs(20))
        .expect("confirm timeout");
    assert_eq!(events, vec![PipelineEvent::ConfirmResolved(false)]);
    assert_eq!(pipeline.state(), PipelineState::Idle);

    // 6. One-breath wake + remainder emits CommandReady directly without CommandCapture.
    vad.push_segment(vec![0.2_f32; 320]);
    let events = pipeline
        .process_frame(&vec![0.0_f32; 160])
        .expect("one-breath wake");
    assert_eq!(
        events,
        vec![PipelineEvent::CommandReady {
            transcript: "pause Spotify".to_string(),
            language: Language::En,
            is_followup: false,
        }]
    );
    assert_eq!(pipeline.state(), PipelineState::AgentBusy);
}

#[test]
fn test_pipeline_busy_ignores_overlapping_trigger() {
    let wake_asr = Box::new(FakeAsr::with_transcripts(["OK Emi pause Spotify"]));
    let vad = FakeVad::new();
    let mut pipeline = SpeechPipeline::new(
        Box::new(vad.clone()),
        wake_asr,
        Box::new(|| Ok(Box::new(FakeAsr::with_transcripts(["ignored"])))),
        WakeMatcher::new(["ok emi"], DEFAULT_WAKE_THRESHOLD),
        Language::En,
    );

    pipeline.enter_agent_busy();
    assert_eq!(pipeline.state(), PipelineState::AgentBusy);
    vad.push_segment(vec![0.3_f32; 320]);
    let events = pipeline
        .process_frame(&vec![0.1_f32; 160])
        .expect("process while busy");
    assert_eq!(events, vec![PipelineEvent::BusyTone]);
    assert_eq!(pipeline.state(), PipelineState::AgentBusy);
}

#[test]
fn test_wav_loader_resamples_to_16k_mono() {
    let unique = format!(
        "emi-speech-test-{}-{}.wav",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    );
    let path = TempWav(std::env::temp_dir().join(unique));

    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 44_100,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path.0, spec).expect("create wav");
    for i in 0..44_100usize {
        let t = i as f32 / 44_100.0;
        let sample = ((TAU * 440.0 * t).sin() * 16_000.0) as i16;
        writer.write_sample(sample).expect("write left");
        writer.write_sample(sample).expect("write right");
    }
    writer.finalize().expect("finalize wav");

    let samples = load_wav_mono_16k(&path.0).expect("load wav");
    let expected = TARGET_SAMPLE_RATE as usize;
    let diff = samples.len().abs_diff(expected);
    assert!(
        diff <= 1,
        "expected length within 1 sample of {expected}, got {} (diff {diff})",
        samples.len()
    );
    // Sanity check amplitude wasn't zeroed out or clipped.
    let peak = samples.iter().fold(0.0_f32, |m, &s| m.max(s.abs()));
    assert!(peak > 0.3 && peak < 0.7, "unexpected peak amplitude {peak}");
}

#[test]
fn test_pipeline_command_asr_error_returns_idle() {
    let vad = FakeVad::new();
    let wake_asr = Box::new(FakeAsr::with_transcripts(["OK Emi"]));
    let cmd_loads = Arc::new(Mutex::new(0usize));
    let cmd_loads_ref = Arc::clone(&cmd_loads);
    let cmd_factory = Box::new(
        move || -> Result<Box<dyn AsrEngine>, emi_speech::SpeechError> {
            *cmd_loads_ref.lock().expect("lock loads") += 1;
            Ok(Box::new(FakeAsr::failing(emi_speech::SpeechError::Asr(
                "boom".to_string(),
            ))))
        },
    );

    let mut pipeline = SpeechPipeline::new(
        Box::new(vad.clone()),
        wake_asr,
        cmd_factory,
        WakeMatcher::new(["ok emi"], DEFAULT_WAKE_THRESHOLD),
        Language::En,
    );

    vad.push_segment(vec![0.2_f32; 320]);
    let events = pipeline.process_frame(&vec![0.0_f32; 160]).expect("wake");
    assert_eq!(events, vec![PipelineEvent::PlayAck]);
    assert_eq!(pipeline.state(), PipelineState::CommandCapture);

    vad.set_speech(true);
    let _ = pipeline
        .process_frame(&vec![0.2_f32; 1600])
        .expect("capture speech");
    vad.set_speech(false);
    let err = pipeline
        .process_frame(&vec![0.0_f32; 12_800])
        .expect_err("command ASR error should propagate");
    assert!(err.to_string().contains("boom"));
    assert_eq!(pipeline.state(), PipelineState::Idle);
    assert_eq!(*cmd_loads.lock().expect("lock loads"), 1);

    // Subsequent silent frames must not retry command ASR in a tight loop.
    let events = pipeline
        .process_frame(&vec![0.0_f32; 1600])
        .expect("post-error silence");
    assert!(events.is_empty());
    assert_eq!(pipeline.state(), PipelineState::Idle);
    assert_eq!(*cmd_loads.lock().expect("lock loads"), 1);
}

#[test]
fn test_pipeline_pure_silence_cap_skips_command_asr() {
    let vad = FakeVad::new();
    let wake_asr = Box::new(FakeAsr::with_transcripts(["OK Emi"]));
    let cmd_loads = Arc::new(Mutex::new(0usize));
    let cmd_loads_ref = Arc::clone(&cmd_loads);
    let cmd_factory = Box::new(
        move || -> Result<Box<dyn AsrEngine>, emi_speech::SpeechError> {
            *cmd_loads_ref.lock().expect("lock loads") += 1;
            Ok(Box::new(FakeAsr::with_transcripts(["should not run"])))
        },
    );

    let mut pipeline = SpeechPipeline::new(
        Box::new(vad.clone()),
        wake_asr,
        cmd_factory,
        WakeMatcher::new(["ok emi"], DEFAULT_WAKE_THRESHOLD),
        Language::En,
    );

    vad.push_segment(vec![0.2_f32; 320]);
    let events = pipeline.process_frame(&vec![0.0_f32; 160]).expect("wake");
    assert_eq!(events, vec![PipelineEvent::PlayAck]);
    assert_eq!(pipeline.state(), PipelineState::CommandCapture);

    // 15 s of pure silence reaches COMMAND_MAX_DURATION without loading command ASR.
    let events = pipeline
        .process_frame(&vec![0.0_f32; TARGET_SAMPLE_RATE as usize * 15])
        .expect("15s pure silence");
    assert_eq!(events, vec![PipelineEvent::ReturnedToIdle]);
    assert_eq!(pipeline.state(), PipelineState::Idle);
    assert_eq!(*cmd_loads.lock().expect("lock loads"), 0);
}

//! `cpal` + `rubato` audio capture into a RAM-only 16 kHz mono ring buffer,
//! with disconnect detection & device re-enumeration recovery (mitigating `cpal#373`).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, SampleFormat, Stream, StreamConfig};
use rubato::audioadapter::Adapter;
use rubato::audioadapter_buffers::owned::InterleavedOwned;
use rubato::{Fft, FixedSync, Resampler};

use crate::traits::{SpeechError, TARGET_SAMPLE_RATE};

/// Default RAM-only ring buffer capacity (30 seconds at 16 kHz mono, ~1.92 MB).
pub const DEFAULT_RING_CAPACITY_SAMPLES: usize = TARGET_SAMPLE_RATE as usize * 30;
const STREAM_RESAMPLE_CHUNK: usize = 1024;

/// Configuration for [`AudioCapture`].
#[derive(Debug, Clone)]
pub struct AudioCaptureConfig {
    /// Optional preferred microphone name; falls back to the system default input device.
    pub device_name: Option<String>,
    /// Maximum number of 16 kHz mono `f32` samples retained in RAM.
    pub ring_capacity_samples: usize,
}

impl Default for AudioCaptureConfig {
    fn default() -> Self {
        Self {
            device_name: None,
            ring_capacity_samples: DEFAULT_RING_CAPACITY_SAMPLES,
        }
    }
}

/// Lists available input device display names from the default `cpal` host.
pub fn list_input_devices() -> Result<Vec<String>, SpeechError> {
    let host = cpal::default_host();
    let devices = host
        .input_devices()
        .map_err(|err| SpeechError::AudioDevice(format!("failed to enumerate inputs: {err}")))?;
    Ok(devices.map(|d| d.to_string()).collect())
}

struct StreamingResampler {
    resampler: Fft<f32>,
    pending: Vec<f32>,
    chunk_buf: Vec<f32>,
    out_buf: InterleavedOwned<f32>,
    scratch: Vec<f32>,
}

impl StreamingResampler {
    fn new(input_rate: u32) -> Result<Self, SpeechError> {
        let resampler = Fft::<f32>::new(
            input_rate as usize,
            TARGET_SAMPLE_RATE as usize,
            STREAM_RESAMPLE_CHUNK,
            1,
            FixedSync::Input,
        )
        .map_err(|err| SpeechError::Resample(format!("failed to init stream resampler: {err}")))?;
        let max_in = resampler.input_frames_max();
        let out_max = resampler.output_frames_max();
        Ok(Self {
            resampler,
            pending: Vec::with_capacity(max_in * 2),
            chunk_buf: Vec::with_capacity(max_in),
            out_buf: InterleavedOwned::new(0.0, 1, out_max),
            scratch: vec![0.0_f32; out_max],
        })
    }

    /// Resamples `mono` into `output` without touching the shared ring-buffer mutex.
    fn push_and_drain(&mut self, mono: &[f32], output: &mut Vec<f32>) {
        output.clear();
        self.pending.extend_from_slice(mono);
        let needed = self.resampler.input_frames_next();
        while self.pending.len() >= needed {
            let mut chunk = std::mem::take(&mut self.chunk_buf);
            chunk.clear();
            chunk.extend(self.pending.drain(..needed));
            let Ok(in_buf) = InterleavedOwned::new_from(chunk, 1, needed) else {
                break;
            };
            let res = self
                .resampler
                .process_into_buffer(&in_buf, &mut self.out_buf, None);
            let mut reused = in_buf.take_data();
            reused.clear();
            self.chunk_buf = reused;
            let Ok((_, produced)) = res else {
                break;
            };
            let out_slice = &mut self.scratch[..produced];
            let copied = self.out_buf.copy_from_channel_to_slice(0, 0, out_slice);
            output.extend_from_slice(&out_slice[..copied]);
        }
    }
}

fn push_ring(ring: &mut VecDeque<f32>, samples: &[f32], capacity: usize) {
    if capacity == 0 || samples.is_empty() {
        return;
    }
    if samples.len() >= capacity {
        ring.clear();
        ring.extend(&samples[samples.len() - capacity..]);
        return;
    }
    let overflow = (ring.len() + samples.len()).saturating_sub(capacity);
    if overflow > 0 {
        ring.drain(..overflow);
    }
    ring.extend(samples);
}

fn should_reconnect(kind: ErrorKind) -> bool {
    !matches!(
        kind,
        ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged
    )
}

/// Live microphone capture backed by `cpal` and `rubato`, keeping audio strictly in RAM.
pub struct AudioCapture {
    config: AudioCaptureConfig,
    ring: Arc<Mutex<VecDeque<f32>>>,
    reconnect_needed: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    active_device: Option<String>,
    stream: Option<Stream>,
}

impl AudioCapture {
    /// Creates and starts capturing from the preferred or default input device.
    pub fn start(config: AudioCaptureConfig) -> Result<Self, SpeechError> {
        let ring = Arc::new(Mutex::new(VecDeque::with_capacity(
            config
                .ring_capacity_samples
                .min(TARGET_SAMPLE_RATE as usize * 5),
        )));
        let reconnect_needed = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));

        let mut capture = Self {
            config,
            ring,
            reconnect_needed,
            paused,
            active_device: None,
            stream: None,
        };
        capture.open_stream()?;
        Ok(capture)
    }

    /// Returns the name of the currently opened input device, if any.
    pub fn active_device(&self) -> Option<&str> {
        self.active_device.as_deref()
    }

    /// Returns `true` if the stream error callback signaled a disconnect requiring reconnect.
    pub fn needs_reconnect(&self) -> bool {
        self.reconnect_needed.load(Ordering::Acquire)
    }

    /// Re-enumerates input devices and reopens the stream if a disconnect occurred.
    ///
    /// Clears `reconnect_needed` with `AcqRel` before reopening so concurrent error callbacks
    /// are never lost, and restores the flag if reopening fails.
    ///
    /// Returns `Ok(true)` if a reconnect was performed, `Ok(false)` otherwise.
    pub fn poll_reconnect(&mut self) -> Result<bool, SpeechError> {
        if !self.reconnect_needed.swap(false, Ordering::AcqRel) {
            return Ok(false);
        }
        self.stream = None;
        self.active_device = None;
        if let Err(err) = self.open_stream() {
            self.reconnect_needed.store(true, Ordering::Release);
            return Err(err);
        }
        Ok(true)
    }

    /// Returns the number of 16 kHz mono samples currently buffered in RAM.
    pub fn buffered_len(&self) -> usize {
        self.ring.lock().map(|g| g.len()).unwrap_or(0)
    }

    /// Drains up to `max_samples` oldest 16 kHz mono samples from the RAM ring buffer.
    pub fn drain_samples(&self, max_samples: usize) -> Vec<f32> {
        let Ok(mut guard) = self.ring.lock() else {
            return Vec::new();
        };
        let n = max_samples.min(guard.len());
        guard.drain(..n).collect()
    }

    /// Pauses audio capture (used during half-duplex TTS playback or user mute).
    pub fn pause(&self) -> Result<(), SpeechError> {
        self.paused.store(true, Ordering::Release);
        if let Some(stream) = &self.stream {
            stream.pause().map_err(|err| {
                SpeechError::AudioStream(format!("failed to pause stream: {err}"))
            })?;
        }
        Ok(())
    }

    /// Resumes audio capture after pause.
    pub fn resume(&self) -> Result<(), SpeechError> {
        self.paused.store(false, Ordering::Release);
        if let Some(stream) = &self.stream {
            stream.play().map_err(|err| {
                SpeechError::AudioStream(format!("failed to resume stream: {err}"))
            })?;
        }
        Ok(())
    }

    fn open_stream(&mut self) -> Result<(), SpeechError> {
        let host = cpal::default_host();
        let device = select_input_device(&host, self.config.device_name.as_deref())?;
        let device_name = device.to_string();
        let supported = device.default_input_config().map_err(|err| {
            SpeechError::AudioDevice(format!("no default input config for {device_name}: {err}"))
        })?;
        let sample_format = supported.sample_format();
        let stream_config: StreamConfig = supported.into();
        let channels = stream_config.channels as usize;
        let sample_rate = stream_config.sample_rate;

        let mut resampler = if sample_rate == TARGET_SAMPLE_RATE {
            None
        } else {
            Some(StreamingResampler::new(sample_rate)?)
        };
        let mut mono_scratch = Vec::with_capacity(STREAM_RESAMPLE_CHUNK);
        let mut resampled_scratch = Vec::with_capacity(STREAM_RESAMPLE_CHUNK);

        let ring = Arc::clone(&self.ring);
        let paused = Arc::clone(&self.paused);
        let reconnect_flag = Arc::clone(&self.reconnect_needed);
        let capacity = self.config.ring_capacity_samples;

        let mut push_mono = move |mono: &[f32]| {
            if paused.load(Ordering::Acquire) || mono.is_empty() {
                return;
            }
            // Perform FFT resampling strictly outside the ring-buffer lock.
            let samples_to_push: &[f32] = if let Some(res) = &mut resampler {
                res.push_and_drain(mono, &mut resampled_scratch);
                &resampled_scratch
            } else {
                mono
            };
            if samples_to_push.is_empty() {
                return;
            }
            if let Ok(mut guard) = ring.lock() {
                push_ring(&mut guard, samples_to_push, capacity);
            }
        };

        let err_cb = move |err: cpal::Error| {
            if should_reconnect(err.kind()) {
                reconnect_flag.store(true, Ordering::Release);
            }
        };

        let timeout = Some(Duration::from_secs(2));
        let stream = match sample_format {
            SampleFormat::F32 => device.build_input_stream(
                stream_config,
                move |data: &[f32], _| {
                    downmix_into(data, channels, |s| s, &mut mono_scratch);
                    push_mono(&mono_scratch);
                },
                err_cb,
                timeout,
            ),
            SampleFormat::I16 => device.build_input_stream(
                stream_config,
                move |data: &[i16], _| {
                    downmix_into(
                        data,
                        channels,
                        |s| f32::from(s) / 32_768.0,
                        &mut mono_scratch,
                    );
                    push_mono(&mono_scratch);
                },
                err_cb,
                timeout,
            ),
            SampleFormat::I32 => device.build_input_stream(
                stream_config,
                move |data: &[i32], _| {
                    downmix_into(
                        data,
                        channels,
                        |s| s as f32 / 2_147_483_648.0,
                        &mut mono_scratch,
                    );
                    push_mono(&mono_scratch);
                },
                err_cb,
                timeout,
            ),
            SampleFormat::U16 => device.build_input_stream(
                stream_config,
                move |data: &[u16], _| {
                    downmix_into(
                        data,
                        channels,
                        |s| (f32::from(s) - 32_768.0) / 32_768.0,
                        &mut mono_scratch,
                    );
                    push_mono(&mono_scratch);
                },
                err_cb,
                timeout,
            ),
            other => {
                return Err(SpeechError::AudioStream(format!(
                    "unsupported input sample format: {other:?}"
                )));
            }
        }
        .map_err(|err| SpeechError::AudioStream(format!("failed to build input stream: {err}")))?;

        if !self.paused.load(Ordering::Acquire) {
            stream.play().map_err(|err| {
                SpeechError::AudioStream(format!("failed to start input stream: {err}"))
            })?;
        }
        self.active_device = Some(device_name);
        self.stream = Some(stream);
        Ok(())
    }
}

fn select_input_device(
    host: &cpal::Host,
    preferred: Option<&str>,
) -> Result<cpal::Device, SpeechError> {
    if let Some(target) = preferred {
        if let Ok(mut devices) = host.input_devices() {
            if let Some(matched) = devices.find(|d| d.to_string() == target) {
                return Ok(matched);
            }
        }
    }
    host.default_input_device()
        .ok_or_else(|| SpeechError::AudioDevice("no default input device available".to_string()))
}

fn downmix_into<T: Copy>(
    data: &[T],
    channels: usize,
    to_f32: impl Fn(T) -> f32,
    out: &mut Vec<f32>,
) {
    out.clear();
    if channels == 0 {
        return;
    }
    if channels == 1 {
        out.extend(data.iter().copied().map(to_f32));
        return;
    }
    let inv = 1.0_f32 / channels as f32;
    out.extend(
        data.chunks_exact(channels)
            .map(|frame| frame.iter().copied().map(&to_f32).sum::<f32>() * inv),
    );
}

#[cfg(feature = "sherpa")]
fn f32_to_i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
}

#[cfg(feature = "sherpa")]
fn f32_to_i32(s: f32) -> i32 {
    (f64::from(s.clamp(-1.0, 1.0)) * f64::from(i32::MAX)) as i32
}

#[cfg(feature = "sherpa")]
fn f32_to_u16(s: f32) -> u16 {
    (s.clamp(-1.0, 1.0) * 32_768.0 + 32_768.0)
        .round()
        .clamp(0.0, f32::from(u16::MAX)) as u16
}

/// Plays mono `f32` PCM samples through the default output device, resampling if needed.
#[cfg(feature = "sherpa")]
pub(crate) fn play_mono_pcm(samples: &[f32], sample_rate: u32) -> Result<(), SpeechError> {
    use std::sync::Condvar;

    if samples.is_empty() {
        return Ok(());
    }
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| SpeechError::AudioDevice("no default output device available".into()))?;
    let supported = device
        .default_output_config()
        .map_err(|err| SpeechError::AudioDevice(format!("no default output config: {err}")))?;
    let sample_format = supported.sample_format();
    let stream_config: StreamConfig = supported.into();
    let channels = stream_config.channels as usize;
    let out_rate = stream_config.sample_rate;

    let resampled = crate::wav::resample_mono(samples, sample_rate, out_rate)?;
    let duration = Duration::from_secs_f64(resampled.len() as f64 / f64::from(out_rate.max(1)));
    let playback_buf = Arc::new(Mutex::new(VecDeque::from(resampled)));
    let done = Arc::new((Mutex::new(false), Condvar::new()));

    let buf_ref = Arc::clone(&playback_buf);
    let done_ref = Arc::clone(&done);
    let fill = move |out_len: usize, write_sample: &mut dyn FnMut(usize, f32)| {
        let mut drained_empty = false;
        if let Ok(mut queue) = buf_ref.lock() {
            let frames = out_len / channels.max(1);
            for frame_idx in 0..frames {
                let sample = queue.pop_front().unwrap_or(0.0);
                for ch in 0..channels.max(1) {
                    write_sample(frame_idx * channels.max(1) + ch, sample);
                }
            }
            drained_empty = queue.is_empty();
        }
        if drained_empty {
            let (lock, cv) = &*done_ref;
            if let Ok(mut finished) = lock.lock() {
                *finished = true;
                cv.notify_all();
            }
        }
    };

    let err_done = Arc::clone(&done);
    let err_cb = move |_err: cpal::Error| {
        let (lock, cv) = &*err_done;
        if let Ok(mut finished) = lock.lock() {
            *finished = true;
            cv.notify_all();
        }
    };

    let stream = match sample_format {
        SampleFormat::F32 => device.build_output_stream(
            stream_config,
            move |data: &mut [f32], _| {
                let out_len = data.len();
                let mut writer = |idx: usize, s: f32| data[idx] = s;
                fill(out_len, &mut writer);
            },
            err_cb,
            Some(Duration::from_secs(2)),
        ),
        SampleFormat::I16 => device.build_output_stream(
            stream_config,
            move |data: &mut [i16], _| {
                let out_len = data.len();
                let mut writer = |idx: usize, s: f32| data[idx] = f32_to_i16(s);
                fill(out_len, &mut writer);
            },
            err_cb,
            Some(Duration::from_secs(2)),
        ),
        SampleFormat::I32 => device.build_output_stream(
            stream_config,
            move |data: &mut [i32], _| {
                let out_len = data.len();
                let mut writer = |idx: usize, s: f32| data[idx] = f32_to_i32(s);
                fill(out_len, &mut writer);
            },
            err_cb,
            Some(Duration::from_secs(2)),
        ),
        SampleFormat::U16 => device.build_output_stream(
            stream_config,
            move |data: &mut [u16], _| {
                let out_len = data.len();
                let mut writer = |idx: usize, s: f32| data[idx] = f32_to_u16(s);
                fill(out_len, &mut writer);
            },
            err_cb,
            Some(Duration::from_secs(2)),
        ),
        other => {
            return Err(SpeechError::AudioStream(format!(
                "unsupported output sample format: {other:?}"
            )));
        }
    }
    .map_err(|err| SpeechError::AudioStream(format!("failed to build output stream: {err}")))?;

    stream
        .play()
        .map_err(|err| SpeechError::AudioStream(format!("failed to start output stream: {err}")))?;

    let (lock, cv) = &*done;
    let guard = lock
        .lock()
        .map_err(|_| SpeechError::AudioStream("playback condvar poisoned".into()))?;
    let wait_timeout = duration + Duration::from_secs(2);
    let _ = cv.wait_timeout_while(guard, wait_timeout, |finished| !*finished);
    drop(stream);
    Ok(())
}

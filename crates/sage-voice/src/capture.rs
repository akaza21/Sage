use std::any::Any;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, SampleFormat, Stream, StreamConfig, SupportedStreamConfig};

use crate::error::VoiceError;
use crate::permission::ensure_microphone_permission_for_capture;
use crate::protocol::VoiceInputDevice;
use crate::resample::StreamResampler;
use crate::ring_buffer::{
    AudioRingConsumer, AudioRingProducer, MAX_AUDIO_RING_SAMPLES, audio_ring,
};

pub(crate) const MAX_INPUT_DEVICES: usize = 32;

/// Classifies a cpal stream-callback error: `None` for recoverable glitches the stream keeps
/// running through (WASAPI reports every `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY` as `Xrun`),
/// or the fatal [`VoiceError`] that must end the dictation session.
pub fn capture_stream_error(err: &cpal::Error) -> Option<VoiceError> {
    match err.kind() {
        ErrorKind::Xrun | ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => None,
        _ => Some(capture_device_error(err, VoiceError::CaptureStream)),
    }
}

/// Maps a cpal device/stream error to an actionable [`VoiceError`], or to `other`.
fn capture_device_error(err: &cpal::Error, other: fn(String) -> VoiceError) -> VoiceError {
    match err.kind() {
        ErrorKind::PermissionDenied => VoiceError::MicrophonePermissionDenied,
        ErrorKind::DeviceBusy => VoiceError::MicrophoneBusy,
        ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated => {
            VoiceError::MicrophoneDisconnected
        }
        _ => other(err.to_string()),
    }
}

pub fn list_input_devices() -> Result<Vec<VoiceInputDevice>, VoiceError> {
    let default_id = cpal::default_host()
        .default_input_device()
        .and_then(|device| device_identity(&device))
        .map(|(id, _)| id);
    Ok(input_devices()?
        .filter_map(|device| device_identity(&device))
        .take(MAX_INPUT_DEVICES)
        .map(|(id, name)| VoiceInputDevice {
            is_default: default_id.as_ref() == Some(&id),
            id,
            name,
        })
        .collect())
}

fn input_devices() -> Result<impl Iterator<Item = cpal::Device>, VoiceError> {
    cpal::default_host()
        .input_devices()
        .map_err(|err| VoiceError::EnumerateMicrophones(err.to_string()))
}

fn device_identity(device: &cpal::Device) -> Option<(String, String)> {
    let desc = device.description().ok()?;
    let name = desc.name().trim().to_owned();
    if name.is_empty() {
        return None;
    }
    let id = device
        .id()
        .map(|id| id.to_string())
        .unwrap_or_else(|_| name.clone());
    Some((id, name))
}

fn select_input_device(requested_id: Option<&str>) -> Result<cpal::Device, VoiceError> {
    if let Some(target) = requested_id.filter(|id| !id.is_empty() && *id != "default")
        && let Some(device) = input_devices()?.find(|device| {
            device_identity(device).is_some_and(|(id, name)| id == target || name == target)
        })
    {
        return Ok(device);
    }
    cpal::default_host()
        .default_input_device()
        .ok_or(VoiceError::NoMicrophone)
}

fn select_input_config(device: &cpal::Device) -> Result<SupportedStreamConfig, VoiceError> {
    let ok = |f| {
        matches!(
            f,
            SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16 | SampleFormat::I32
        )
    };
    if let Ok(c) = device.default_input_config()
        && ok(c.sample_format())
        && c.channels() > 0
        && c.sample_rate() > 0
    {
        return Ok(c);
    }
    let best = device
        .supported_input_configs()
        .map_err(|e| VoiceError::QueryMicrophoneFormat(e.to_string()))?
        .filter(|r| ok(r.sample_format()) && r.channels() > 0)
        .min_by_key(|r| {
            (
                r.sample_format() == SampleFormat::U16,
                r.channels() > 2,
                r.channels(),
            )
        })
        .ok_or_else(|| VoiceError::QueryMicrophoneFormat("no supported PCM input format".into()))?;
    let (lo, hi) = (best.min_sample_rate(), best.max_sample_rate());
    let rate = [16_000, 48_000]
        .into_iter()
        .find(|r| (lo..=hi).contains(r))
        .unwrap_or(lo);
    Ok(best.with_sample_rate(rate))
}

pub type SoundSource = Box<dyn Any>;

pub type OpenSoundSource = fn(Option<&str>, CaptureFeed) -> Result<SoundSource, VoiceError>;

struct MicrophoneStream(Stream);

impl Drop for MicrophoneStream {
    fn drop(&mut self) {
        let _ = self.0.pause();
    }
}

pub(crate) fn open_microphone(
    device_id: Option<&str>,
    feed: CaptureFeed,
) -> Result<SoundSource, VoiceError> {
    ensure_microphone_permission_for_capture()?;
    let device = select_input_device(device_id)?;
    let supported = select_input_config(&device)?;
    let format = supported.sample_format();
    let stream = build_stream(&device, supported.into(), format, feed)?;
    stream
        .play()
        .map_err(|err| capture_device_error(&err, VoiceError::StartCapture))?;
    Ok(Box::new(MicrophoneStream(stream)))
}

#[derive(Default)]
struct CaptureState {
    rms_bits: AtomicU32,
    peak_rms_bits: AtomicU32,
    fatal_error: OnceLock<String>,
}

impl CaptureState {
    fn record_rms(&self, rms: f32) {
        let bits = if rms.is_finite() { rms } else { 0.0 }.to_bits();
        self.rms_bits.store(bits, Ordering::Relaxed);
        // Bit patterns of non-negative floats order like the floats themselves.
        self.peak_rms_bits.fetch_max(bits, Ordering::Relaxed);
    }
}

pub struct CaptureFeed {
    producer: AudioRingProducer,
    state: Arc<CaptureState>,
}

impl CaptureFeed {
    pub fn callbacks(
        self,
        sample_rate: u32,
        channels: u16,
    ) -> (
        impl FnMut(&[f32]) + Send + 'static,
        impl FnMut(cpal::Error) + Send + 'static,
    ) {
        let Self { producer, state } = self;
        let errors = Arc::clone(&state);
        let mut resampler = StreamResampler::new(sample_rate, channels);
        let mut out_buf: Vec<f32> = Vec::with_capacity(2048);
        let on_samples = move |samples: &[f32]| {
            state.record_rms(resampler.process_f32(samples, &mut out_buf));
            producer.push_slice(&out_buf);
        };
        let on_error = move |err: cpal::Error| {
            if let Some(fatal) = capture_stream_error(&err) {
                tracing::warn!(?err, "microphone input stream error");
                let _ = errors.fatal_error.set(fatal.to_string());
            } else {
                tracing::debug!(?err, "recoverable microphone stream glitch");
            }
        };
        (on_samples, on_error)
    }
}

pub(crate) struct AudioCapture {
    source: Option<SoundSource>,
    consumer: AudioRingConsumer,
    state: Arc<CaptureState>,
}

impl AudioCapture {
    pub(crate) fn start(
        open: OpenSoundSource,
        device_id: Option<&str>,
    ) -> Result<Self, VoiceError> {
        let (producer, consumer) = audio_ring(MAX_AUDIO_RING_SAMPLES);
        let state = Arc::<CaptureState>::default();
        let feed = CaptureFeed {
            producer,
            state: Arc::clone(&state),
        };
        Ok(Self {
            source: Some(open(device_id, feed)?),
            consumer,
            state,
        })
    }

    pub(crate) fn stop(&mut self) {
        self.source = None;
    }

    pub(crate) fn drain(&self, out: &mut [f32]) -> usize {
        self.consumer.pop_slice(out)
    }

    /// Returns the peak RMS observed since the previous call (falling back to the latest RMS
    /// if no new callback fired in the current 33 ms window) so syllable peaks never drop out.
    pub(crate) fn take_peak_rms(&self) -> f32 {
        f32::from_bits(match self.state.peak_rms_bits.swap(0, Ordering::Relaxed) {
            0 => self.state.rms_bits.load(Ordering::Relaxed),
            peak => peak,
        })
    }

    /// Returns the actionable message of the first fatal stream error, if capture has stopped.
    pub(crate) fn fatal_error(&self) -> Option<&str> {
        self.state.fatal_error.get().map(String::as_str)
    }
}

fn build_stream(
    device: &cpal::Device,
    config: StreamConfig,
    format: SampleFormat,
    feed: CaptureFeed,
) -> Result<Stream, VoiceError> {
    let (mut push, err_fn) = feed.callbacks(config.sample_rate, config.channels);
    let stream = match format {
        SampleFormat::F32 => {
            device.build_input_stream(config, move |d: &[f32], _| push(d), err_fn, None)
        }
        SampleFormat::I16 => open_mapped(device, config, err_fn, push, |s: i16| {
            f32::from(s) / 32768.0
        }),
        SampleFormat::U16 => open_mapped(device, config, err_fn, push, |s: u16| {
            (f32::from(s) - 32768.0) / 32768.0
        }),
        SampleFormat::I32 => open_mapped(device, config, err_fn, push, |s: i32| {
            (s as f64 / 2_147_483_648.0) as f32
        }),
        other => return Err(VoiceError::UnsupportedSampleFormat(format!("{other:?}"))),
    };
    stream.map_err(|err| capture_device_error(&err, VoiceError::OpenStream))
}

fn open_mapped<T: cpal::SizedSample + 'static>(
    device: &cpal::Device,
    config: StreamConfig,
    err_fn: impl FnMut(cpal::Error) + Send + 'static,
    mut push: impl FnMut(&[f32]) + Send + 'static,
    to_f32: fn(T) -> f32,
) -> Result<Stream, cpal::Error> {
    let mut scratch = Vec::with_capacity(4096);
    device.build_input_stream(
        config,
        move |d: &[T], _| {
            scratch.clear();
            scratch.extend(d.iter().copied().map(to_f32));
            push(&scratch);
        },
        err_fn,
        None,
    )
}

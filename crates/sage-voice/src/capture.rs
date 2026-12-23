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
        _ => Some(match capture_device_error(err) {
            VoiceError::OpenStream(detail) => VoiceError::CaptureStream(detail),
            mapped => mapped,
        }),
    }
}

/// Maps a cpal device/stream error to an actionable [`VoiceError`].
fn capture_device_error(err: &cpal::Error) -> VoiceError {
    match err.kind() {
        ErrorKind::PermissionDenied => VoiceError::MicrophonePermissionDenied,
        ErrorKind::DeviceBusy => VoiceError::MicrophoneBusy,
        ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated => {
            VoiceError::MicrophoneDisconnected
        }
        _ => VoiceError::OpenStream(err.to_string()),
    }
}

pub fn list_input_devices() -> Result<Vec<VoiceInputDevice>, VoiceError> {
    let host = cpal::default_host();
    let default_id = host
        .default_input_device()
        .and_then(|dev| device_identity(&dev));
    let devices = host
        .input_devices()
        .map_err(|err| VoiceError::EnumerateMicrophones(err.to_string()))?;
    let mut out = Vec::new();
    for device in devices {
        if out.len() >= MAX_INPUT_DEVICES {
            break;
        }
        let Some((id, name)) = device_identity(&device) else {
            continue;
        };
        let is_default = default_id.as_ref().is_some_and(|(def_id, _)| def_id == &id);
        out.push(VoiceInputDevice {
            id,
            name,
            is_default,
        });
    }
    Ok(out)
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
    let host = cpal::default_host();
    if let Some(target) = requested_id.filter(|id| !id.is_empty() && *id != "default") {
        let devices = host
            .input_devices()
            .map_err(|err| VoiceError::EnumerateMicrophones(err.to_string()))?;
        for device in devices {
            if let Some((id, name)) = device_identity(&device)
                && (id == target || name == target)
            {
                return Ok(device);
            }
        }
    }
    host.default_input_device().ok_or(VoiceError::NoMicrophone)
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
        .map_err(|err| match capture_device_error(&err) {
            VoiceError::OpenStream(detail) => VoiceError::StartCapture(detail),
            mapped => mapped,
        })?;
    Ok(Box::new(MicrophoneStream(stream)))
}

pub struct CaptureFeed {
    producer: AudioRingProducer,
    rms_bits: Arc<AtomicU32>,
    peak_rms_bits: Arc<AtomicU32>,
    fatal_error: Arc<OnceLock<String>>,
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
        let Self {
            producer,
            rms_bits,
            peak_rms_bits,
            fatal_error,
        } = self;
        let mut resampler = StreamResampler::new(sample_rate, channels);
        let mut out_buf: Vec<f32> = Vec::with_capacity(2048);
        let on_samples = move |samples: &[f32]| {
            update_rms_meters(
                &rms_bits,
                &peak_rms_bits,
                resampler.process_f32(samples, &mut out_buf),
            );
            producer.push_slice(&out_buf);
        };
        let on_error = move |err: cpal::Error| {
            if let Some(fatal) = capture_stream_error(&err) {
                tracing::warn!(?err, "microphone input stream error");
                let _ = fatal_error.set(fatal.to_string());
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
    rms_bits: Arc<AtomicU32>,
    peak_rms_bits: Arc<AtomicU32>,
    fatal_error: Arc<OnceLock<String>>,
}

impl AudioCapture {
    pub(crate) fn start(
        open: OpenSoundSource,
        device_id: Option<&str>,
    ) -> Result<Self, VoiceError> {
        let (producer, consumer) = audio_ring(MAX_AUDIO_RING_SAMPLES);
        let rms_bits = Arc::new(AtomicU32::new(0.0f32.to_bits()));
        let peak_rms_bits = Arc::new(AtomicU32::new(0.0f32.to_bits()));
        let fatal_error = Arc::new(OnceLock::new());
        let source = open(
            device_id,
            CaptureFeed {
                producer,
                rms_bits: Arc::clone(&rms_bits),
                peak_rms_bits: Arc::clone(&peak_rms_bits),
                fatal_error: Arc::clone(&fatal_error),
            },
        )?;
        Ok(Self {
            source: Some(source),
            consumer,
            rms_bits,
            peak_rms_bits,
            fatal_error,
        })
    }

    pub(crate) fn stop(&mut self) {
        self.source = None;
        self.rms_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
        self.peak_rms_bits
            .store(0.0f32.to_bits(), Ordering::Relaxed);
    }

    pub(crate) fn drain(&self, out: &mut [f32]) -> usize {
        self.consumer.pop_slice(out)
    }

    /// Returns the peak RMS observed since the previous call (falling back to the latest RMS
    /// if no new callback fired in the current 33 ms window) so syllable peaks never drop out.
    pub(crate) fn take_peak_rms(&self) -> f32 {
        let peak = f32::from_bits(self.peak_rms_bits.swap(0.0f32.to_bits(), Ordering::Relaxed));
        if peak > 0.0 {
            peak
        } else {
            f32::from_bits(self.rms_bits.load(Ordering::Relaxed))
        }
    }

    /// Returns the actionable message of the first fatal stream error, if capture has stopped.
    pub(crate) fn fatal_error(&self) -> Option<&str> {
        self.fatal_error.get().map(String::as_str)
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

fn update_rms_meters(rms_bits: &AtomicU32, peak_rms_bits: &AtomicU32, rms: f32) {
    let clamped = if rms.is_finite() {
        rms.clamp(0.0, 1.0)
    } else {
        0.0
    };
    rms_bits.store(clamped.to_bits(), Ordering::Relaxed);
    let mut cur_bits = peak_rms_bits.load(Ordering::Relaxed);
    loop {
        let cur = f32::from_bits(cur_bits);
        if clamped <= cur {
            break;
        }
        match peak_rms_bits.compare_exchange_weak(
            cur_bits,
            clamped.to_bits(),
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(next) => cur_bits = next,
        }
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
    stream.map_err(|err| capture_device_error(&err))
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

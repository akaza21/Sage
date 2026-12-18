use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, SampleFormat, Stream, StreamConfig};

use crate::error::VoiceError;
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

pub(crate) struct AudioCapture {
    _stream: Stream,
    consumer: AudioRingConsumer,
    rms_bits: Arc<AtomicU32>,
    peak_rms_bits: Arc<AtomicU32>,
    fatal_error: Arc<OnceLock<String>>,
}

impl AudioCapture {
    pub(crate) fn start(device_id: Option<&str>) -> Result<Self, VoiceError> {
        let device = select_input_device(device_id)?;
        let supported = device
            .default_input_config()
            .map_err(|err| VoiceError::QueryMicrophoneFormat(err.to_string()))?;
        let sample_format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let sample_rate = config.sample_rate;
        let channels = config.channels;
        let (producer, consumer) = audio_ring(MAX_AUDIO_RING_SAMPLES);
        let rms_bits = Arc::new(AtomicU32::new(0.0f32.to_bits()));
        let peak_rms_bits = Arc::new(AtomicU32::new(0.0f32.to_bits()));
        let fatal_error = Arc::new(OnceLock::new());
        let stream = build_stream(
            &device,
            config,
            sample_format,
            sample_rate,
            channels,
            producer,
            Arc::clone(&rms_bits),
            Arc::clone(&peak_rms_bits),
            Arc::clone(&fatal_error),
        )?;
        stream
            .play()
            .map_err(|err| match capture_device_error(&err) {
                VoiceError::OpenStream(detail) => VoiceError::StartCapture(detail),
                mapped => mapped,
            })?;
        Ok(Self {
            _stream: stream,
            consumer,
            rms_bits,
            peak_rms_bits,
            fatal_error,
        })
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

#[expect(
    clippy::too_many_arguments,
    reason = "distinct required inputs; a parameter struct would only rename them"
)]
fn build_stream(
    device: &cpal::Device,
    config: StreamConfig,
    format: SampleFormat,
    sample_rate: u32,
    channels: u16,
    producer: AudioRingProducer,
    rms_bits: Arc<AtomicU32>,
    peak_rms_bits: Arc<AtomicU32>,
    fatal_error: Arc<OnceLock<String>>,
) -> Result<Stream, VoiceError> {
    let err_fn = move |err: cpal::Error| match capture_stream_error(&err) {
        None => tracing::debug!(?err, "recoverable microphone stream glitch"),
        Some(fatal) => {
            tracing::warn!(?err, "microphone input stream error");
            let _ = fatal_error.set(fatal.to_string());
        }
    };
    let mut resampler = StreamResampler::new(sample_rate, channels);
    let mut scratch_in: Vec<f32> = Vec::with_capacity(4096);
    let mut scratch_out: Vec<f32> = Vec::with_capacity(2048);

    let stream = match format {
        SampleFormat::F32 => device.build_input_stream(
            config,
            move |data: &[f32], _| {
                let rms = resampler.process_f32(data, &mut scratch_out);
                update_rms_meters(&rms_bits, &peak_rms_bits, rms);
                producer.push_slice(&scratch_out);
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            config,
            move |data: &[i16], _| {
                scratch_in.clear();
                scratch_in.extend(data.iter().map(|&s| f32::from(s) / 32768.0));
                let rms = resampler.process_f32(&scratch_in, &mut scratch_out);
                update_rms_meters(&rms_bits, &peak_rms_bits, rms);
                producer.push_slice(&scratch_out);
            },
            err_fn,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            config,
            move |data: &[u16], _| {
                scratch_in.clear();
                scratch_in.extend(data.iter().map(|&s| (f32::from(s) - 32768.0) / 32768.0));
                let rms = resampler.process_f32(&scratch_in, &mut scratch_out);
                update_rms_meters(&rms_bits, &peak_rms_bits, rms);
                producer.push_slice(&scratch_out);
            },
            err_fn,
            None,
        ),
        SampleFormat::I32 => device.build_input_stream(
            config,
            move |data: &[i32], _| {
                scratch_in.clear();
                scratch_in.extend(data.iter().map(|&s| (s as f64 / 2_147_483_648.0) as f32));
                let rms = resampler.process_f32(&scratch_in, &mut scratch_out);
                update_rms_meters(&rms_bits, &peak_rms_bits, rms);
                producer.push_slice(&scratch_out);
            },
            err_fn,
            None,
        ),
        other => {
            return Err(VoiceError::UnsupportedSampleFormat(format!("{other:?}")));
        }
    };
    stream.map_err(|err| capture_device_error(&err))
}

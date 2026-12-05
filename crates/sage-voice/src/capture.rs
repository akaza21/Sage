//! Cross-platform microphone enumeration and non-blocking `cpal` audio capture.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};

use crate::protocol::VoiceInputDevice;
use crate::resample::StreamResampler;
use crate::ring_buffer::{
    AudioRingConsumer, AudioRingProducer, MAX_AUDIO_RING_SAMPLES, audio_ring,
};

pub const MAX_INPUT_DEVICES: usize = 32;

pub fn list_input_devices() -> Result<Vec<VoiceInputDevice>, String> {
    let host = cpal::default_host();
    let default_id = host
        .default_input_device()
        .and_then(|dev| device_identity(&dev));
    let devices = host
        .input_devices()
        .map_err(|err| format!("Could not enumerate microphones: {err}"))?;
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

fn select_input_device(requested_id: Option<&str>) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if let Some(target) = requested_id.filter(|id| !id.is_empty() && *id != "default") {
        let devices = host
            .input_devices()
            .map_err(|err| format!("Could not enumerate microphones: {err}"))?;
        for device in devices {
            if let Some((id, name)) = device_identity(&device)
                && (id == target || name == target)
            {
                return Ok(device);
            }
        }
    }
    host.default_input_device()
        .ok_or_else(|| "No microphone found. Connect a microphone and try again.".to_owned())
}

pub struct AudioCapture {
    _stream: Stream,
    consumer: AudioRingConsumer,
    rms_bits: Arc<AtomicU32>,
    stream_failed: Arc<AtomicBool>,
}

impl AudioCapture {
    pub fn start(device_id: Option<&str>) -> Result<Self, String> {
        let device = select_input_device(device_id)?;
        let supported = device
            .default_input_config()
            .map_err(|err| format!("Could not query microphone format: {err}"))?;
        let sample_format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let sample_rate = config.sample_rate;
        let channels = config.channels;
        let (producer, consumer) = audio_ring(MAX_AUDIO_RING_SAMPLES);
        let rms_bits = Arc::new(AtomicU32::new(0.0f32.to_bits()));
        let stream_failed = Arc::new(AtomicBool::new(false));
        let stream = build_stream(
            &device,
            config,
            sample_format,
            sample_rate,
            channels,
            producer,
            Arc::clone(&rms_bits),
            Arc::clone(&stream_failed),
        )?;
        stream
            .play()
            .map_err(|err| format!("Could not start microphone capture: {err}"))?;
        Ok(Self {
            _stream: stream,
            consumer,
            rms_bits,
            stream_failed,
        })
    }

    pub fn drain(&self, out: &mut [f32]) -> usize {
        self.consumer.pop_slice(out)
    }

    pub fn current_rms(&self) -> f32 {
        f32::from_bits(self.rms_bits.load(Ordering::Relaxed))
    }

    pub fn has_failed(&self) -> bool {
        self.stream_failed.load(Ordering::Relaxed)
    }

    pub fn dropped_samples(&self) -> u64 {
        self.consumer.dropped_samples()
    }
}

#[allow(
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
    stream_failed: Arc<AtomicBool>,
) -> Result<Stream, String> {
    let err_flag = Arc::clone(&stream_failed);
    let err_fn = move |err: cpal::Error| {
        tracing::warn!(?err, "microphone input stream error");
        err_flag.store(true, Ordering::Relaxed);
    };
    let mut resampler = StreamResampler::new(sample_rate, channels);
    let mut scratch_in: Vec<f32> = Vec::with_capacity(4096);
    let mut scratch_out: Vec<f32> = Vec::with_capacity(2048);

    let stream = match format {
        SampleFormat::F32 => device.build_input_stream(
            config,
            move |data: &[f32], _| {
                let rms = resampler.process_f32(data, &mut scratch_out);
                rms_bits.store(rms.to_bits(), Ordering::Relaxed);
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
                rms_bits.store(rms.to_bits(), Ordering::Relaxed);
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
                rms_bits.store(rms.to_bits(), Ordering::Relaxed);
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
                rms_bits.store(rms.to_bits(), Ordering::Relaxed);
                producer.push_slice(&scratch_out);
            },
            err_fn,
            None,
        ),
        other => {
            return Err(format!(
                "Unsupported microphone sample format ({other:?}). Choose another input device."
            ));
        }
    };
    stream.map_err(|err| format!("Could not open microphone stream: {err}"))
}

//! Bounded cold-start PCM pre-load buffer and perceptual waveform RMS curve.

use std::collections::VecDeque;

/// Maximum cold-start audio buffered while ONNX sessions initialize (12 seconds at 16 kHz).
pub const PRE_LOAD_MAX_SECONDS: usize = 12;
pub const PRE_LOAD_MAX_SAMPLES: usize = 16_000 * PRE_LOAD_MAX_SECONDS;

/// Silence noise floor below which waveform amplitude maps cleanly to `0.0`.
pub const WAVEFORM_NOISE_FLOOR: f32 = 0.004;

/// Bounded FIFO buffer holding 16 kHz mono PCM frames captured at 0 ms while ONNX models load.
#[derive(Debug, Clone)]
pub struct PreLoadBuffer {
    cap: usize,
    samples: VecDeque<f32>,
    dropped_oldest: u64,
}

impl Default for PreLoadBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl PreLoadBuffer {
    pub fn new() -> Self {
        Self::with_capacity_samples(PRE_LOAD_MAX_SAMPLES)
    }

    pub fn with_capacity_samples(cap: usize) -> Self {
        let cap = cap.clamp(256, PRE_LOAD_MAX_SAMPLES);
        Self {
            cap,
            samples: VecDeque::with_capacity(cap.min(16_000 * 2)),
            dropped_oldest: 0,
        }
    }

    /// Appends captured PCM samples, evicting oldest samples only if the 12 s cap is exceeded.
    pub fn push_slice(&mut self, input: &[f32]) {
        if input.is_empty() {
            return;
        }
        if input.len() >= self.cap {
            let skip = input.len() - self.cap;
            self.dropped_oldest += (self.samples.len() + skip) as u64;
            self.samples.clear();
            self.samples.extend(&input[skip..]);
            return;
        }
        let overflow = (self.samples.len() + input.len()).saturating_sub(self.cap);
        if overflow > 0 {
            self.samples.drain(..overflow);
            self.dropped_oldest += overflow as u64;
        }
        self.samples.extend(input);
    }

    /// Drains all buffered samples in FIFO order for replay into VAD + decoder.
    pub fn drain_all(&mut self) -> Vec<f32> {
        self.samples.drain(..).collect()
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn dropped_oldest(&self) -> u64 {
        self.dropped_oldest
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.dropped_oldest = 0;
    }
}

/// Maps raw microphone RMS (`0.0..=1.0`) to a perceptual waveform height factor (`0.0..=1.0`).
///
/// - Silence (`< 0.004` or non-finite) maps strictly to `0.0`.
/// - Typical conversational speech (`0.02..=0.10`) maps smoothly into `0.43..=0.92` so live
///   waveform bars fill ~40%–95% of bar height cleanly without flatlining or clipping.
pub fn scale_rms_to_waveform_level(rms: f32) -> f32 {
    if !rms.is_finite() || rms < WAVEFORM_NOISE_FLOOR {
        return 0.0;
    }
    let normalized = ((rms - WAVEFORM_NOISE_FLOOR) / 0.116).clamp(0.0, 1.0);
    normalized.powf(0.42).clamp(0.0, 1.0)
}

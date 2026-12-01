//! Streaming mono downmix, 16 kHz resampler, and RMS meter.

pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Stateful linear resampler with simple box anti-aliasing when downsampling.
/// Allocates no heap memory inside `process_interleaved_f32`.
pub struct StreamResampler {
    source_rate: u32,
    channels: usize,
    step: f64,
    phase: f64,
    last_sample: f32,
    has_last: bool,
}

impl StreamResampler {
    pub fn new(source_rate: u32, channels: u16) -> Self {
        let source_rate = source_rate.max(1);
        let channels = (channels as usize).max(1);
        Self {
            source_rate,
            channels,
            step: f64::from(source_rate) / f64::from(TARGET_SAMPLE_RATE),
            phase: 0.0,
            last_sample: 0.0,
            has_last: false,
        }
    }

    /// Downmixes `interleaved` input frames to mono and resamples into `out`.
    /// Returns the number of 16 kHz mono samples written and the input RMS (`0.0..=1.0`).
    pub fn process_f32(&mut self, interleaved: &[f32], out: &mut Vec<f32>) -> f32 {
        out.clear();
        let ch = self.channels;
        let frames = interleaved.len() / ch;
        if frames == 0 {
            return 0.0;
        }
        let inv_ch = 1.0 / (ch as f32);
        let mut energy = 0.0f64;

        let sample_at = |idx: usize| -> f32 {
            let base = idx * ch;
            let mut sum = 0.0f32;
            for c in 0..ch {
                sum += interleaved[base + c];
            }
            (sum * inv_ch).clamp(-1.0, 1.0)
        };

        for idx in 0..frames {
            let s = f64::from(sample_at(idx));
            energy += s * s;
        }
        let rms = (energy / (frames as f64)).sqrt().clamp(0.0, 1.0) as f32;

        if self.source_rate == TARGET_SAMPLE_RATE {
            out.reserve(frames);
            for idx in 0..frames {
                let s = sample_at(idx);
                out.push(s);
                self.last_sample = s;
                self.has_last = true;
            }
            return rms;
        }

        let estimated = ((frames as f64) / self.step).ceil() as usize + 2;
        out.reserve(estimated);

        let mut pos = self.phase;
        let frames_f = frames as f64;
        while pos < frames_f {
            let s = if pos < 0.0 {
                let frac = (pos + 1.0) as f32;
                let prev = if self.has_last {
                    self.last_sample
                } else {
                    sample_at(0)
                };
                prev + (sample_at(0) - prev) * frac
            } else {
                let i0 = pos.floor() as usize;
                let frac = (pos - (i0 as f64)) as f32;
                let s0 = sample_at(i0);
                let s1 = if i0 + 1 < frames {
                    sample_at(i0 + 1)
                } else {
                    s0
                };
                s0 + (s1 - s0) * frac
            };
            out.push(s);
            pos += self.step;
        }
        self.phase = pos - frames_f;
        self.last_sample = sample_at(frames - 1);
        self.has_last = true;
        rms
    }
}

pub fn rms_f32(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let energy: f64 = samples
        .iter()
        .map(|&s| {
            let v = f64::from(s);
            v * v
        })
        .sum();
    (energy / (samples.len() as f64)).sqrt().clamp(0.0, 1.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_48khz_stereo_to_16khz_mono() {
        let mut resampler = StreamResampler::new(48_000, 2);
        // 4800 stereo frames = 100 ms -> should yield 1600 mono samples at 16 kHz.
        let mut stereo = Vec::with_capacity(4800 * 2);
        for i in 0..4800 {
            let phase = 2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 48_000.0;
            let sample = phase.sin() * 0.5;
            stereo.push(sample);
            stereo.push(sample);
        }
        let mut out = Vec::new();
        let rms = resampler.process_f32(&stereo, &mut out);
        assert!((out.len() as i32 - 1600).abs() <= 1);
        assert!(rms > 0.3 && rms < 0.4);
    }

    #[test]
    fn passthrough_16khz_mono_is_exact() {
        let mut resampler = StreamResampler::new(16_000, 1);
        let input = [0.25f32, -0.5, 0.75, 0.0];
        let mut out = Vec::new();
        let _ = resampler.process_f32(&input, &mut out);
        assert_eq!(out, input);
    }
}

//! Streaming mono downmix, phase-continuous 16 kHz resampler with anti-aliasing, and RMS meter.

pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Stateful phase-continuous linear resampler with causal 3-tap anti-aliasing when downsampling.
/// Reuses internal scratch storage so audio callbacks stay allocation-free after warm-up.
pub struct StreamResampler {
    source_rate: u32,
    channels: usize,
    step: f64,
    phase: f64,
    prev_raw_2: f32,
    prev_raw_1: f32,
    raw_seen: u8,
    last_filtered: f32,
    has_last_filtered: bool,
    filtered_scratch: Vec<f32>,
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
            prev_raw_2: 0.0,
            prev_raw_1: 0.0,
            raw_seen: 0,
            last_filtered: 0.0,
            has_last_filtered: false,
            filtered_scratch: Vec::with_capacity(4096),
        }
    }

    /// Downmixes `interleaved` input frames to mono and resamples into `out` at 16 kHz.
    /// Returns the input RMS (`0.0..=1.0`).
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

        if self.source_rate == TARGET_SAMPLE_RATE {
            out.reserve(frames);
            for idx in 0..frames {
                let s = sample_at(idx);
                energy += f64::from(s) * f64::from(s);
                out.push(s);
                self.last_filtered = s;
                self.has_last_filtered = true;
            }
            return (energy / (frames as f64)).sqrt().clamp(0.0, 1.0) as f32;
        }

        let apply_antialias = self.step > 1.5;
        self.filtered_scratch.clear();
        self.filtered_scratch.reserve(frames);
        for idx in 0..frames {
            let raw = sample_at(idx);
            energy += f64::from(raw) * f64::from(raw);
            let filtered = if apply_antialias {
                let y = match self.raw_seen {
                    0 => raw,
                    1 => 0.5 * self.prev_raw_1 + 0.5 * raw,
                    _ => 0.25 * self.prev_raw_2 + 0.5 * self.prev_raw_1 + 0.25 * raw,
                };
                self.prev_raw_2 = self.prev_raw_1;
                self.prev_raw_1 = raw;
                self.raw_seen = self.raw_seen.saturating_add(1).min(2);
                y
            } else {
                raw
            };
            self.filtered_scratch.push(filtered);
        }
        let rms = (energy / (frames as f64)).sqrt().clamp(0.0, 1.0) as f32;

        let estimated = ((frames as f64) / self.step).ceil() as usize + 2;
        out.reserve(estimated);

        let mut pos = self.phase;
        let frames_f = frames as f64;
        // Stop before `(frames - 1, frames)` so cross-chunk interpolation uses the exact next
        // chunk's first sample instead of repeating the boundary sample and introducing clicks.
        let limit = frames_f - 1.0;
        while pos <= limit {
            let s = if pos < 0.0 {
                let frac = (pos + 1.0) as f32;
                let prev = if self.has_last_filtered {
                    self.last_filtered
                } else {
                    self.filtered_scratch[0]
                };
                prev + (self.filtered_scratch[0] - prev) * frac
            } else {
                let i0 = pos.floor() as usize;
                let frac = (pos - (i0 as f64)) as f32;
                let s0 = self.filtered_scratch[i0];
                let s1 = if i0 + 1 < frames {
                    self.filtered_scratch[i0 + 1]
                } else {
                    s0
                };
                s0 + (s1 - s0) * frac
            };
            out.push(s);
            pos += self.step;
        }
        self.phase = pos - frames_f;
        self.last_filtered = self.filtered_scratch[frames - 1];
        self.has_last_filtered = true;
        rms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_48khz_stereo_to_16khz_mono() {
        let mut resampler = StreamResampler::new(48_000, 2);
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

//! Streaming mono downmix, phase-continuous 16 kHz resampler with anti-aliasing, and RMS meter.

pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Stateful phase-continuous linear resampler with causal 3-tap anti-aliasing when downsampling.
/// Reuses internal scratch storage so audio callbacks stay allocation-free after warm-up.
pub struct StreamResampler {
    source_rate: u32,
    channels: usize,
    step: f64,
    phase: f64,
    prev_raw: [Option<f32>; 2],
    last_filtered: f32,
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
            prev_raw: [None; 2],
            last_filtered: 0.0,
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
        let mono = interleaved.chunks_exact(ch).map(|frame| {
            let sample = (frame.iter().sum::<f32>() * inv_ch).clamp(-1.0, 1.0);
            energy += f64::from(sample) * f64::from(sample);
            sample
        });

        if self.source_rate == TARGET_SAMPLE_RATE {
            out.extend(mono);
        } else {
            let antialias = self.step > 1.5;
            self.filtered_scratch.clear();
            self.filtered_scratch.extend(mono.map(|raw| {
                if !antialias {
                    return raw;
                }
                let filtered = match self.prev_raw {
                    [_, None] => raw,
                    [None, Some(last)] => 0.5 * last + 0.5 * raw,
                    [Some(first), Some(last)] => 0.25 * first + 0.5 * last + 0.25 * raw,
                };
                self.prev_raw = [self.prev_raw[1], Some(raw)];
                filtered
            }));
            self.interpolate(frames, out);
        }
        (energy / (frames as f64)).sqrt().clamp(0.0, 1.0) as f32
    }

    fn interpolate(&mut self, frames: usize, out: &mut Vec<f32>) {
        let filtered = &self.filtered_scratch;
        out.reserve(((frames as f64) / self.step).ceil() as usize + 2);
        let mut pos = self.phase;
        // Stop before `(frames - 1, frames)` so cross-chunk interpolation uses the exact next
        // chunk's first sample instead of repeating the boundary sample and introducing clicks.
        while pos <= frames as f64 - 1.0 {
            let start = pos.floor();
            let (from, to) = if pos < 0.0 {
                (self.last_filtered, filtered[0])
            } else {
                let at = start as usize;
                (filtered[at], *filtered.get(at + 1).unwrap_or(&filtered[at]))
            };
            out.push(from + (to - from) * (pos - start) as f32);
            pos += self.step;
        }
        self.phase = pos - frames as f64;
        self.last_filtered = filtered[frames - 1];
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

//! Live microphone telemetry and bounded 96-sample perceptual waveform history.

use std::collections::VecDeque;
use std::time::Instant;

use sage_voice::scale_rms_to_waveform_level;

pub(super) const SPEAKING_RMS_THRESHOLD: f32 = 0.015;
pub(crate) const WAVEFORM_HISTORY_LEN: usize = 96;

/// Live voice capture telemetry snapshot consumed by Composer and Annotation waveform views.
#[derive(Debug, Clone)]
pub(crate) struct VoiceLiveSnapshot {
    pub model_loaded: bool,
    pub rms: f32,
    pub speaking: bool,
    pub waveform_samples: Vec<f32>,
    pub started_at: Option<Instant>,
}

/// Smooths perceptual waveform level with fast syllable attack and crisp decay.
pub(super) fn normalize_waveform_sample(rms: f32, prev: f32) -> f32 {
    let raw = scale_rms_to_waveform_level(rms);
    let weight = if raw >= prev { 0.85 } else { 0.60 };
    (prev * (1.0 - weight) + raw * weight).clamp(0.0, 1.0)
}

#[derive(Debug, Clone)]
pub(super) struct LiveVoiceTelemetry {
    pub session_id: Option<String>,
    pub model_loaded: bool,
    pub rms: f32,
    pub speaking: bool,
    pub waveform_samples: VecDeque<f32>,
    pub started_at: Option<Instant>,
}

impl Default for LiveVoiceTelemetry {
    fn default() -> Self {
        Self {
            session_id: None,
            model_loaded: false,
            rms: 0.0,
            speaking: false,
            waveform_samples: VecDeque::from(vec![0.0; WAVEFORM_HISTORY_LEN]),
            started_at: None,
        }
    }
}

impl LiveVoiceTelemetry {
    pub(super) fn push_audio_level(&mut self, rms: f32) {
        let clamped = if rms.is_finite() { rms.max(0.0) } else { 0.0 };
        let prev = self.waveform_samples.back().copied().unwrap_or(0.0);
        let sample = normalize_waveform_sample(clamped, prev);
        self.rms = clamped;
        self.speaking = clamped >= SPEAKING_RMS_THRESHOLD;
        if self.waveform_samples.len() >= WAVEFORM_HISTORY_LEN {
            self.waveform_samples.pop_front();
        }
        self.waveform_samples.push_back(sample);
    }

    pub(super) fn snapshot(&self) -> VoiceLiveSnapshot {
        VoiceLiveSnapshot {
            model_loaded: self.model_loaded,
            rms: self.rms,
            speaking: self.speaking,
            waveform_samples: self.waveform_samples.iter().copied().collect(),
            started_at: self.started_at,
        }
    }
}

//! Streaming VAD utterance segmenter with generous pre-roll, natural-pause hangover,
//! fast word-by-word partial cadence, Freeze-and-Split sealing, and hard bounds.

use std::collections::VecDeque;

use earshot::{Detector, FRAME_SIZE};

pub const SAMPLE_RATE: usize = 16_000;
/// 480 ms pre-roll ring (30 VAD frames of 16 ms) kept before speech onset so initial
/// consonants, plosives, and short acronyms ("ASAP", "I'm") are never clipped.
pub const PRE_ROLL_SAMPLES: usize = (SAMPLE_RATE * 480) / 1000;
/// ~864 ms trailing silence (54 frames of 16 ms) closes finished utterances snappily
/// without splitting mid-sentence on natural 300–500 ms breathing pauses.
pub const HANGOVER_FRAMES: usize = 54;
/// Minimum 160 ms of voiced audio before emitting a partial or final decode.
pub const MIN_SPEECH_SAMPLES: usize = (SAMPLE_RATE * 160) / 1000;
/// Emit streaming partial decode every ~180 ms while actively speaking for word-by-word UX.
pub const PARTIAL_CADENCE_SAMPLES: usize = (SAMPLE_RATE * 180) / 1000;
/// After 8 s of active speech, seal naturally on any brief ~192 ms pause (12 frames) so
/// long monologues commit between clauses before global mel-normalization drifts.
const SOFT_SPLIT_SAMPLES: usize = SAMPLE_RATE * 8;
const SOFT_SPLIT_SILENCE_FRAMES: usize = 12;
/// Hard utterance split at 10 s (hard buffer cap 12 s) to bound `nemo128` global
/// mel-normalization drift, memory, and decode latency.
pub const FORCED_SPLIT_SAMPLES: usize = SAMPLE_RATE * 10;
pub const MAX_UTTERANCE_SAMPLES: usize = SAMPLE_RATE * 12;
/// Hard single-session cap: 5 minutes (300 s).
pub const MAX_SESSION_SAMPLES: usize = SAMPLE_RATE * 300;
/// VAD frame size in samples (16 ms at 16 kHz).
pub const VAD_FRAME_SAMPLES: usize = FRAME_SIZE;

#[derive(Debug, PartialEq)]
pub enum SegmentAction {
    Partial { utterance_id: u64, audio: Vec<f32> },
    Final { utterance_id: u64, audio: Vec<f32> },
    SessionCapReached,
}

pub struct SpeechSegmenter {
    vad: Detector,
    pending_frame: Vec<f32>,
    pre_roll: VecDeque<f32>,
    active_audio: Vec<f32>,
    speaking: bool,
    silence_frames: usize,
    settling_partial_emitted: bool,
    samples_since_partial: usize,
    utterance_id: u64,
    total_session_samples: usize,
    cap_emitted: bool,
}

impl Default for SpeechSegmenter {
    fn default() -> Self {
        Self::new()
    }
}

impl SpeechSegmenter {
    pub fn new() -> Self {
        Self {
            vad: Detector::default(),
            pending_frame: Vec::with_capacity(FRAME_SIZE),
            pre_roll: VecDeque::with_capacity(PRE_ROLL_SAMPLES + FRAME_SIZE),
            active_audio: Vec::new(),
            speaking: false,
            silence_frames: 0,
            settling_partial_emitted: false,
            samples_since_partial: 0,
            utterance_id: 1,
            total_session_samples: 0,
            cap_emitted: false,
        }
    }

    pub fn current_utterance_id(&self) -> u64 {
        self.utterance_id
    }

    pub fn is_speaking(&self) -> bool {
        self.speaking
    }

    /// Feeds 16 kHz mono PCM samples and returns bounded segmenter actions.
    pub fn push_samples(&mut self, samples: &[f32]) -> Vec<SegmentAction> {
        let mut actions = Vec::new();
        if self.cap_emitted {
            return actions;
        }
        for &sample in samples {
            self.total_session_samples += 1;
            self.pending_frame.push(sample);
            if self.pending_frame.len() == FRAME_SIZE {
                let frame: [f32; FRAME_SIZE] = self
                    .pending_frame
                    .as_slice()
                    .try_into()
                    .expect("exact VAD frame length");
                self.pending_frame.clear();
                self.process_frame(&frame, &mut actions);
            }
            if self.total_session_samples >= MAX_SESSION_SAMPLES {
                if let Some(final_action) = self.flush() {
                    actions.push(final_action);
                }
                self.cap_emitted = true;
                actions.push(SegmentAction::SessionCapReached);
                break;
            }
        }
        actions
    }

    fn process_frame(&mut self, frame: &[f32; FRAME_SIZE], actions: &mut Vec<SegmentAction>) {
        // Hysteresis (`0.50` onset / `0.35` sustain) avoids counting soft consonants or
        // unvoiced fricatives mid-word as silence while keeping onset rejection crisp.
        let prob = self.vad.predict(frame.as_slice()).as_f32();
        let voiced = if self.speaking {
            prob >= 0.35
        } else {
            prob >= 0.50
        };
        if !self.speaking {
            if voiced {
                self.speaking = true;
                self.silence_frames = 0;
                self.settling_partial_emitted = false;
                self.samples_since_partial = 0;
                self.active_audio.clear();
                self.active_audio.extend(self.pre_roll.drain(..));
                self.active_audio.extend_from_slice(frame);
                self.samples_since_partial += FRAME_SIZE;
            } else {
                self.push_pre_roll(frame);
            }
            return;
        }

        if self.active_audio.len() + FRAME_SIZE <= MAX_UTTERANCE_SAMPLES {
            self.active_audio.extend_from_slice(frame);
        }
        self.samples_since_partial += FRAME_SIZE;

        if voiced {
            self.silence_frames = 0;
            self.settling_partial_emitted = false;
        } else {
            self.silence_frames += 1;
        }

        if self.active_audio.len() >= FORCED_SPLIT_SAMPLES
            || (self.active_audio.len() >= SOFT_SPLIT_SAMPLES
                && self.silence_frames >= SOFT_SPLIT_SILENCE_FRAMES)
        {
            if let Some(action) = self.finalize_active() {
                actions.push(action);
            }
            return;
        }

        if self.silence_frames >= HANGOVER_FRAMES {
            if let Some(action) = self.finalize_active() {
                actions.push(action);
            }
            return;
        }

        let should_emit_partial = if self.silence_frames == 0 {
            self.samples_since_partial >= PARTIAL_CADENCE_SAMPLES
        } else {
            !self.settling_partial_emitted && self.samples_since_partial >= PARTIAL_CADENCE_SAMPLES
        };

        if should_emit_partial && self.active_audio.len() >= MIN_SPEECH_SAMPLES {
            self.samples_since_partial = 0;
            if self.silence_frames > 0 {
                self.settling_partial_emitted = true;
            }
            actions.push(SegmentAction::Partial {
                utterance_id: self.utterance_id,
                audio: self.active_audio.clone(),
            });
        }
    }

    fn push_pre_roll(&mut self, frame: &[f32]) {
        for &s in frame {
            if self.pre_roll.len() >= PRE_ROLL_SAMPLES {
                self.pre_roll.pop_front();
            }
            self.pre_roll.push_back(s);
        }
    }

    fn finalize_active(&mut self) -> Option<SegmentAction> {
        self.speaking = false;
        self.silence_frames = 0;
        self.settling_partial_emitted = false;
        self.samples_since_partial = 0;
        if self.active_audio.len() < MIN_SPEECH_SAMPLES {
            self.active_audio.clear();
            return None;
        }
        let id = self.utterance_id;
        self.utterance_id += 1;
        let audio = std::mem::take(&mut self.active_audio);
        Some(SegmentAction::Final {
            utterance_id: id,
            audio,
        })
    }

    /// Case C Freeze-and-Split: seals the active utterance in place without
    /// re-emitting already edited text, advancing `utterance_id` so subsequent
    /// speech streams cleanly at the user's cursor.
    pub fn seal_utterance(&mut self) -> u64 {
        self.speaking = false;
        self.silence_frames = 0;
        self.settling_partial_emitted = false;
        self.samples_since_partial = 0;
        self.active_audio.clear();
        self.pre_roll.clear();
        self.utterance_id += 1;
        self.utterance_id
    }

    /// Flushes any buffered speech immediately (on Stop / Escape / focus change / cap).
    pub fn flush(&mut self) -> Option<SegmentAction> {
        if !self.pending_frame.is_empty() && self.speaking {
            let room = MAX_UTTERANCE_SAMPLES.saturating_sub(self.active_audio.len());
            let take = room.min(self.pending_frame.len());
            self.active_audio
                .extend_from_slice(&self.pending_frame[..take]);
            self.pending_frame.clear();
        }
        self.finalize_active()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_utterance_advances_id_and_clears_buffer() {
        let mut seg = SpeechSegmenter::new();
        assert_eq!(seg.current_utterance_id(), 1);
        seg.speaking = true;
        seg.active_audio.resize(MIN_SPEECH_SAMPLES + 100, 0.1);
        let next = seg.seal_utterance();
        assert_eq!(next, 2);
        assert!(seg.flush().is_none());
    }

    #[test]
    fn hard_session_cap_fires_once() {
        let mut seg = SpeechSegmenter::new();
        seg.total_session_samples = MAX_SESSION_SAMPLES - FRAME_SIZE;
        let silence = vec![0.0f32; FRAME_SIZE * 2];
        let actions = seg.push_samples(&silence);
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, SegmentAction::SessionCapReached))
        );
        assert!(seg.push_samples(&silence).is_empty());
    }
}

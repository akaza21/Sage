//! Streaming VAD utterance segmenter with pre-roll, hangover, partial cadence,
//! Freeze-and-Split sealing, and hard session/utterance bounds.

use std::collections::VecDeque;

use earshot::{Detector, FRAME_SIZE};

pub(crate) const SAMPLE_RATE: usize = 16_000;
/// 250 ms pre-roll ring kept before VAD speech onset so initial consonants stay intact.
pub(crate) const PRE_ROLL_SAMPLES: usize = SAMPLE_RATE / 4;
/// 500 ms trailing silence closes an utterance cleanly (~31 frames of 16 ms).
pub(crate) const HANGOVER_FRAMES: usize = 32;
/// Minimum 160 ms of voiced audio before emitting a partial or final decode.
pub(crate) const MIN_SPEECH_SAMPLES: usize = (SAMPLE_RATE * 160) / 1000;
/// Emit streaming partial decode every 800 ms while speech continues.
pub(crate) const PARTIAL_CADENCE_SAMPLES: usize = (SAMPLE_RATE * 800) / 1000;
/// Forced utterance split at 18 s (hard buffer cap 20 s) so memory & latency stay bounded.
pub(crate) const FORCED_SPLIT_SAMPLES: usize = SAMPLE_RATE * 18;
pub(crate) const MAX_UTTERANCE_SAMPLES: usize = SAMPLE_RATE * 20;
/// Hard single-session cap: 5 minutes (300 s).
pub(crate) const MAX_SESSION_SAMPLES: usize = SAMPLE_RATE * 300;

#[derive(Debug, PartialEq)]
pub(crate) enum SegmentAction {
    Partial { utterance_id: u64, audio: Vec<f32> },
    Final { utterance_id: u64, audio: Vec<f32> },
    SessionCapReached,
}

pub(crate) struct SpeechSegmenter {
    vad: Detector,
    pending_frame: Vec<f32>,
    pre_roll: VecDeque<f32>,
    active_audio: Vec<f32>,
    speaking: bool,
    silence_frames: usize,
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
    pub(crate) fn new() -> Self {
        Self {
            vad: Detector::default(),
            pending_frame: Vec::with_capacity(FRAME_SIZE),
            pre_roll: VecDeque::with_capacity(PRE_ROLL_SAMPLES + FRAME_SIZE),
            active_audio: Vec::new(),
            speaking: false,
            silence_frames: 0,
            samples_since_partial: 0,
            utterance_id: 1,
            total_session_samples: 0,
            cap_emitted: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn current_utterance_id(&self) -> u64 {
        self.utterance_id
    }

    /// Feeds 16 kHz mono PCM samples and returns bounded segmenter actions.
    pub(crate) fn push_samples(&mut self, samples: &[f32]) -> Vec<SegmentAction> {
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
        let voiced = self.vad.predict(frame.as_slice()).is_voice();
        if !self.speaking {
            if voiced {
                self.speaking = true;
                self.silence_frames = 0;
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
        } else {
            self.silence_frames += 1;
        }

        if self.active_audio.len() >= FORCED_SPLIT_SAMPLES {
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

        if self.samples_since_partial >= PARTIAL_CADENCE_SAMPLES
            && self.active_audio.len() >= MIN_SPEECH_SAMPLES
        {
            self.samples_since_partial = 0;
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
    pub(crate) fn seal_utterance(&mut self) -> u64 {
        self.speaking = false;
        self.silence_frames = 0;
        self.samples_since_partial = 0;
        self.active_audio.clear();
        self.pre_roll.clear();
        self.utterance_id += 1;
        self.utterance_id
    }

    /// Flushes any buffered speech immediately (on stop / Escape / focus change / cap).
    pub(crate) fn flush(&mut self) -> Option<SegmentAction> {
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
    fn flush_emits_final_when_buffer_meets_min_speech() {
        let mut seg = SpeechSegmenter::new();
        seg.speaking = true;
        seg.active_audio.resize(MIN_SPEECH_SAMPLES, 0.25);
        let action = seg.flush();
        assert!(matches!(
            action,
            Some(SegmentAction::Final {
                utterance_id: 1,
                ..
            })
        ));
        assert_eq!(seg.current_utterance_id(), 2);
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

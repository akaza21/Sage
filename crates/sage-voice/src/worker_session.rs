//! Active dictation session audio flushing and transcription emission helpers.

use std::time::Duration;

use crate::capture::AudioCapture;
use crate::engine::VoiceTranscriber;
use crate::error::VoiceError;
use crate::pipeline::PreLoadBuffer;
use crate::protocol::WorkerEvent;
use crate::segmenter::{SegmentAction, SpeechSegmenter};
use crate::stabilizer::{LocalAgreementStabilizer, StabilizedPartial};
use crate::worker_loader::{LoaderState, emit_event as emit};

const STOP_LOAD_WAIT_BUDGET: Duration = Duration::from_millis(1200);
const STOP_DRAIN_SETTLE: Duration = Duration::from_millis(24);

pub(crate) struct ActiveSession {
    pub(crate) session_id: String,
    pub(crate) capture: AudioCapture,
    pub(crate) pre_load: PreLoadBuffer,
    pub(crate) segmenter: SpeechSegmenter,
    pub(crate) stabilizer: LocalAgreementStabilizer,
    pub(crate) last_partial_emitted: Option<(u64, StabilizedPartial)>,
}

impl ActiveSession {
    pub(crate) fn new(session_id: String, capture: AudioCapture) -> Self {
        Self {
            session_id,
            capture,
            pre_load: PreLoadBuffer::new(),
            segmenter: SpeechSegmenter::new(),
            stabilizer: LocalAgreementStabilizer::new(),
            last_partial_emitted: None,
        }
    }
}

pub(crate) fn flush_session_on_stop(
    active: &mut ActiveSession,
    loader: &mut LoaderState,
    drain_buf: &mut [f32],
) -> Result<(), VoiceError> {
    std::thread::sleep(STOP_DRAIN_SETTLE);
    while let read @ 1.. = active.capture.drain(drain_buf) {
        active.pre_load.push_slice(&drain_buf[..read]);
    }
    // Release mic handle before ONNX decode so CoreAudio stops immediately.
    active.capture.stop();
    if loader.is_loading() {
        let _ = loader.wait_ready_bounded(STOP_LOAD_WAIT_BUDGET)?;
    }
    let Some(eng) = loader.engine_mut() else {
        return Ok(());
    };
    let mut actions = active.segmenter.push_samples(&active.pre_load.drain_all());
    actions.extend(active.segmenter.flush());
    for action in actions {
        if let SegmentAction::Final {
            utterance_id,
            audio,
        } = action
        {
            emit_final(active, eng, utterance_id, &audio)?;
        }
    }
    Ok(())
}

pub(crate) fn dispatch_segment_actions(
    active: &mut ActiveSession,
    eng: &mut dyn VoiceTranscriber,
    actions: Vec<SegmentAction>,
) -> Result<Option<(String, &'static str)>, VoiceError> {
    let mut latest_partial: Option<(u64, Vec<f32>)> = None;
    let mut ended_reason = None;
    for action in actions {
        match action {
            SegmentAction::Partial {
                utterance_id,
                audio,
            } => {
                latest_partial = Some((utterance_id, audio));
            }
            SegmentAction::Final {
                utterance_id,
                audio,
            } => {
                latest_partial = None;
                emit_final(active, eng, utterance_id, &audio)?;
            }
            SegmentAction::SessionCapReached => {
                ended_reason = Some((active.session_id.clone(), "duration_cap"));
            }
        }
    }
    if ended_reason.is_none()
        && let Some((utterance_id, audio)) = latest_partial
    {
        emit_partial(active, eng, utterance_id, &audio)?;
    }
    Ok(ended_reason)
}

fn emit_partial(
    active: &mut ActiveSession,
    engine: &mut dyn VoiceTranscriber,
    utterance_id: u64,
    audio: &[f32],
) -> Result<(), VoiceError> {
    match engine.transcribe(audio) {
        Ok(text) if !text.is_empty() => {
            let stabilized = active.stabilizer.update(&text);
            if active
                .last_partial_emitted
                .as_ref()
                .is_some_and(|(id, prev)| *id == utterance_id && prev == &stabilized)
            {
                return Ok(());
            }
            active.last_partial_emitted = Some((utterance_id, stabilized.clone()));
            emit(&WorkerEvent::Partial {
                session_id: active.session_id.clone(),
                utterance_id,
                text: stabilized.full_text,
                stable_text: stabilized.stable_text,
                unstable_tail: stabilized.unstable_tail,
            })
        }
        Ok(_) => Ok(()),
        Err(err) => emit(&WorkerEvent::Error {
            session_id: Some(active.session_id.clone()),
            message: err.to_string(),
        }),
    }
}

fn emit_final(
    active: &mut ActiveSession,
    engine: &mut dyn VoiceTranscriber,
    utterance_id: u64,
    audio: &[f32],
) -> Result<(), VoiceError> {
    active.last_partial_emitted = None;
    match engine.transcribe(audio) {
        Ok(raw_text) => {
            let text = active.stabilizer.finalize(&raw_text);
            if text.is_empty() {
                Ok(())
            } else {
                emit(&WorkerEvent::Final {
                    session_id: active.session_id.clone(),
                    utterance_id,
                    text,
                })
            }
        }
        Err(err) => {
            active.stabilizer.reset();
            emit(&WorkerEvent::Error {
                session_id: Some(active.session_id.clone()),
                message: err.to_string(),
            })
        }
    }
}

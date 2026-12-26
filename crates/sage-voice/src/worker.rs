use std::io;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::capture::{AudioCapture, OpenSoundSource, open_microphone};
use crate::decoder::ParakeetEngine;
use crate::error::VoiceError;
use crate::pipeline::PreLoadBuffer;
use crate::protocol::{VOICE_WORKER_ARG, WorkerCommand, WorkerEvent, read_frame};
use crate::segmenter::{SegmentAction, SpeechSegmenter};
use crate::stabilizer::{LocalAgreementStabilizer, StabilizedPartial};
use crate::worker_loader::{LoaderState, emit_event as emit};

const TICK_INTERVAL: Duration = Duration::from_millis(16);
const LEVEL_EMIT_INTERVAL: Duration = Duration::from_millis(33);
const STOP_LOAD_WAIT_BUDGET: Duration = Duration::from_millis(1200);
const STOP_DRAIN_SETTLE: Duration = Duration::from_millis(24);
const COMMAND_QUEUE_CAP: usize = 16;

pub fn run_stdio_worker_if_requested() {
    run_stdio_worker_with_source_if_requested(open_microphone);
}

pub fn run_stdio_worker_with_source_if_requested(open: OpenSoundSource) {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(VOICE_WORKER_ARG)) {
        return;
    }
    let code = match run_worker_loop(open) {
        Ok(()) => 0,
        Err(err) => {
            let _ = emit_error(None, &err);
            1
        }
    };
    std::process::exit(code);
}

struct ActiveSession {
    session_id: String,
    capture: AudioCapture,
    pre_load: PreLoadBuffer,
    segmenter: SpeechSegmenter,
    stabilizer: LocalAgreementStabilizer,
    last_partial_emitted: Option<(u64, StabilizedPartial)>,
}

impl ActiveSession {
    fn buffer_captured(&mut self, drain_buf: &mut [f32]) {
        while let read @ 1.. = self.capture.drain(drain_buf) {
            self.pre_load.push_slice(&drain_buf[..read]);
        }
    }
}

fn emit_error(session_id: Option<&str>, message: impl ToString) -> Result<(), VoiceError> {
    emit(&WorkerEvent::Error {
        session_id: session_id.map(str::to_owned),
        message: message.to_string(),
    })
}

fn emit_ended(session_id: String, reason: &str) -> Result<(), VoiceError> {
    emit(&WorkerEvent::SessionEnded {
        session_id,
        reason: reason.to_owned(),
    })
}

fn run_worker_loop(open: OpenSoundSource) -> Result<(), VoiceError> {
    let (cmd_tx, cmd_rx) = mpsc::sync_channel::<WorkerCommand>(COMMAND_QUEUE_CAP);
    std::thread::Builder::new()
        .name("sage-voice-stdin".into())
        .spawn(move || {
            let mut locked = io::stdin().lock();
            while let Ok(Some(cmd)) = read_frame(&mut locked) {
                if cmd_tx.send(cmd).is_err() {
                    return;
                }
            }
        })
        .map_err(VoiceError::StartStdinThread)?;

    let mut loader = LoaderState::Idle;
    let mut session: Option<ActiveSession> = None;
    let mut drain_buf = vec![0.0f32; 4096];
    let mut last_level_emit = Instant::now();

    loop {
        let cmd = if session.is_some() || loader.is_loading() {
            cmd_rx.recv_timeout(TICK_INTERVAL)
        } else {
            cmd_rx.recv().map_err(Into::into)
        };
        match cmd {
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) | Ok(WorkerCommand::Shutdown) => return Ok(()),
            Ok(WorkerCommand::Load {
                model_dir,
                ort_lib_path,
            }) => loader.start_load(model_dir, ort_lib_path)?,
            Ok(WorkerCommand::StartSession {
                session_id,
                device_id,
            }) => {
                if let Some(prev) = session.take() {
                    emit_ended(prev.session_id, "replaced")?;
                }
                // Open microphone at 0 ms before/while ONNX loads so initial speech buffers
                // cleanly into `PreLoadBuffer` and is never dropped.
                match AudioCapture::start(open, device_id.as_deref()) {
                    Ok(capture) => {
                        session = Some(ActiveSession {
                            session_id,
                            capture,
                            pre_load: PreLoadBuffer::new(),
                            segmenter: SpeechSegmenter::new(),
                            stabilizer: LocalAgreementStabilizer::new(),
                            last_partial_emitted: None,
                        });
                        last_level_emit = Instant::now();
                    }
                    Err(err) => {
                        emit_error(Some(&session_id), err)?;
                        emit_ended(session_id, "error")?;
                    }
                }
            }
            Ok(WorkerCommand::StopSession { session_id, flush }) => {
                if let Some(mut active) = session.take_if(|active| active.session_id == session_id)
                {
                    if flush {
                        flush_session_on_stop(&mut active, &mut loader, &mut drain_buf)?;
                    }
                    emit_ended(session_id, if flush { "stopped" } else { "cancelled" })?;
                }
            }
        }

        loader.poll(Duration::ZERO)?;

        let Some(active) = &mut session else {
            continue;
        };
        let ended = if let Some(message) = active.capture.fatal_error() {
            emit_error(Some(&active.session_id), message)?;
            Some("error")
        } else {
            if last_level_emit.elapsed() >= LEVEL_EMIT_INTERVAL {
                last_level_emit = Instant::now();
                emit(&WorkerEvent::AudioLevel {
                    rms: active.capture.take_peak_rms(),
                })?;
            }
            if let Some(engine) = loader.engine_mut() {
                let mut actions = active.segmenter.push_samples(&active.pre_load.drain_all());
                while let read @ 1.. = active.capture.drain(&mut drain_buf) {
                    actions.extend(active.segmenter.push_samples(&drain_buf[..read]));
                }
                dispatch_segment_actions(active, engine, actions)?
            } else {
                active.buffer_captured(&mut drain_buf);
                None
            }
        };
        if let Some(reason) = ended
            && let Some(session_id) = session.take().map(|active| active.session_id)
        {
            emit_ended(session_id, reason)?;
        }
    }
}

fn flush_session_on_stop(
    active: &mut ActiveSession,
    loader: &mut LoaderState,
    drain_buf: &mut [f32],
) -> Result<(), VoiceError> {
    std::thread::sleep(STOP_DRAIN_SETTLE);
    active.buffer_captured(drain_buf);
    // Release mic handle before ONNX decode so CoreAudio stops immediately.
    active.capture.stop();
    loader.poll(STOP_LOAD_WAIT_BUDGET)?;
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

fn dispatch_segment_actions(
    active: &mut ActiveSession,
    eng: &mut ParakeetEngine,
    actions: Vec<SegmentAction>,
) -> Result<Option<&'static str>, VoiceError> {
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
                ended_reason = Some("duration_cap");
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
    engine: &mut ParakeetEngine,
    utterance_id: u64,
    audio: &[f32],
) -> Result<(), VoiceError> {
    let text = match engine.transcribe(audio) {
        Ok(text) => text,
        Err(err) => return emit_error(Some(&active.session_id), err),
    };
    if text.is_empty() {
        return Ok(());
    }
    let latest = (utterance_id, active.stabilizer.update(&text));
    if active.last_partial_emitted.as_ref() == Some(&latest) {
        return Ok(());
    }
    active.last_partial_emitted = Some(latest.clone());
    emit(&WorkerEvent::Partial {
        session_id: active.session_id.clone(),
        utterance_id,
        text: latest.1.full_text,
        stable_text: latest.1.stable_text,
        unstable_tail: latest.1.unstable_tail,
    })
}

fn emit_final(
    active: &mut ActiveSession,
    engine: &mut ParakeetEngine,
    utterance_id: u64,
    audio: &[f32],
) -> Result<(), VoiceError> {
    active.last_partial_emitted = None;
    let text = match engine.transcribe(audio) {
        Ok(raw) => active.stabilizer.finalize(&raw),
        Err(err) => {
            active.stabilizer.reset();
            return emit_error(Some(&active.session_id), err);
        }
    };
    if text.is_empty() {
        return Ok(());
    }
    emit(&WorkerEvent::Final {
        session_id: active.session_id.clone(),
        utterance_id,
        text,
    })
}

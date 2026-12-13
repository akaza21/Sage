use std::io;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::capture::{AudioCapture, list_input_devices};
use crate::decoder::ParakeetEngine;
use crate::error::VoiceError;
use crate::pipeline::PreLoadBuffer;
use crate::protocol::{VOICE_WORKER_ARG, WorkerCommand, WorkerEvent, read_frame, write_frame};
use crate::segmenter::{SegmentAction, SpeechSegmenter};
use crate::stabilizer::{LocalAgreementStabilizer, StabilizedPartial};
use crate::worker_loader::{LoaderState, emit_event as emit};

const TICK_INTERVAL: Duration = Duration::from_millis(16);
const LEVEL_EMIT_INTERVAL: Duration = Duration::from_millis(33);
const STOP_LOAD_WAIT_BUDGET: Duration = Duration::from_millis(1200);
const STOP_DRAIN_SETTLE: Duration = Duration::from_millis(24);
const COMMAND_QUEUE_CAP: usize = 16;

pub fn run_stdio_worker_if_requested() {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(VOICE_WORKER_ARG)) {
        return;
    }
    let code = match run_worker_loop() {
        Ok(()) => 0,
        Err(err) => {
            let _ = write_frame(
                &mut io::stdout().lock(),
                &WorkerEvent::Error {
                    session_id: None,
                    message: err.to_string(),
                },
            );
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

fn run_worker_loop() -> Result<(), VoiceError> {
    let (cmd_tx, cmd_rx) = mpsc::sync_channel::<Option<WorkerCommand>>(COMMAND_QUEUE_CAP);
    std::thread::Builder::new()
        .name("sage-voice-stdin".into())
        .spawn(move || {
            let stdin = io::stdin();
            let mut locked = stdin.lock();
            loop {
                match read_frame::<WorkerCommand>(&mut locked) {
                    Ok(Some(cmd)) => {
                        if cmd_tx.send(Some(cmd)).is_err() {
                            break;
                        }
                    }
                    Ok(None) | Err(_) => {
                        let _ = cmd_tx.send(None);
                        break;
                    }
                }
            }
        })
        .map_err(VoiceError::StartStdinThread)?;

    let mut loader = LoaderState::Idle;
    let mut session: Option<ActiveSession> = None;
    let mut mic_test: Option<AudioCapture> = None;
    let mut drain_buf = vec![0.0f32; 4096];
    let mut last_level_emit = Instant::now();

    loop {
        let active_poll = session.is_some() || mic_test.is_some() || loader.is_loading();
        let cmd = if active_poll {
            match cmd_rx.recv_timeout(TICK_INTERVAL) {
                Ok(Some(cmd)) => Some(cmd),
                Ok(None) => break,
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match cmd_rx.recv() {
                Ok(Some(cmd)) => Some(cmd),
                Ok(None) | Err(_) => break,
            }
        };

        if let Some(cmd) = cmd {
            match cmd {
                WorkerCommand::Shutdown => {
                    drop(session);
                    drop(mic_test);
                    break;
                }
                WorkerCommand::ListDevices => match list_input_devices() {
                    Ok(devices) => emit(&WorkerEvent::Devices { devices })?,
                    Err(err) => emit(&WorkerEvent::Error {
                        session_id: None,
                        message: err.to_string(),
                    })?,
                },
                WorkerCommand::Load {
                    model_dir,
                    ort_lib_path,
                } => {
                    loader.start_load(model_dir, ort_lib_path)?;
                }
                WorkerCommand::StartMicTest { device_id } => {
                    mic_test = None;
                    if session.is_none() {
                        match AudioCapture::start(device_id.as_deref()) {
                            Ok(capture) => {
                                mic_test = Some(capture);
                                last_level_emit = Instant::now();
                            }
                            Err(err) => emit(&WorkerEvent::Error {
                                session_id: None,
                                message: err.to_string(),
                            })?,
                        }
                    }
                }
                WorkerCommand::StopMicTest => {
                    mic_test = None;
                }
                WorkerCommand::StartSession {
                    session_id,
                    device_id,
                } => {
                    mic_test = None;
                    if let Some(prev) = session.take() {
                        emit(&WorkerEvent::SessionEnded {
                            session_id: prev.session_id,
                            reason: "replaced".into(),
                        })?;
                    }
                    // Open microphone at 0 ms before/while ONNX loads so initial speech buffers
                    // cleanly into `PreLoadBuffer` and is never dropped.
                    match AudioCapture::start(device_id.as_deref()) {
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
                            emit(&WorkerEvent::Error {
                                session_id: Some(session_id.clone()),
                                message: err.to_string(),
                            })?;
                            emit(&WorkerEvent::SessionEnded {
                                session_id,
                                reason: "error".into(),
                            })?;
                        }
                    }
                }
                WorkerCommand::SealUtterance { session_id } => {
                    if let Some(active) = session.as_mut()
                        && active.session_id == session_id
                    {
                        active.segmenter.seal_utterance();
                        active.stabilizer.reset();
                        active.last_partial_emitted = None;
                    }
                }
                WorkerCommand::StopSession { session_id, flush } => {
                    if let Some(mut active) = session.take() {
                        if active.session_id == session_id {
                            if flush {
                                flush_session_on_stop(&mut active, &mut loader, &mut drain_buf)?;
                            }
                            emit(&WorkerEvent::SessionEnded {
                                session_id,
                                reason: if flush { "stopped" } else { "cancelled" }.into(),
                            })?;
                        } else {
                            session = Some(active);
                        }
                    }
                }
            }
        }

        let _ = loader.poll_ready()?;

        if let Some(test_cap) = mic_test.as_ref() {
            while test_cap.drain(&mut drain_buf) > 0 {}
            if last_level_emit.elapsed() >= LEVEL_EMIT_INTERVAL {
                last_level_emit = Instant::now();
                emit(&WorkerEvent::AudioLevel {
                    rms: test_cap.take_peak_rms(),
                })?;
            }
        }

        let mut ended_reason: Option<(String, &'static str)> = None;
        if let Some(active) = session.as_mut() {
            if active.capture.has_failed() {
                let id = active.session_id.clone();
                emit(&WorkerEvent::Error {
                    session_id: Some(id.clone()),
                    message: "Microphone disconnected or audio stream interrupted.".into(),
                })?;
                ended_reason = Some((id, "error"));
            } else {
                if last_level_emit.elapsed() >= LEVEL_EMIT_INTERVAL {
                    last_level_emit = Instant::now();
                    emit(&WorkerEvent::AudioLevel {
                        rms: active.capture.take_peak_rms(),
                    })?;
                }
                if let Some(eng) = loader.engine_mut() {
                    let mut actions = Vec::new();
                    if !active.pre_load.is_empty() {
                        let buffered = active.pre_load.drain_all();
                        actions.extend(active.segmenter.push_samples(&buffered));
                    }
                    loop {
                        let read = active.capture.drain(&mut drain_buf);
                        if read == 0 {
                            break;
                        }
                        actions.extend(active.segmenter.push_samples(&drain_buf[..read]));
                    }
                    ended_reason = dispatch_segment_actions(active, eng, actions)?;
                } else {
                    loop {
                        let read = active.capture.drain(&mut drain_buf);
                        if read == 0 {
                            break;
                        }
                        active.pre_load.push_slice(&drain_buf[..read]);
                    }
                }
            }
        }
        if let Some((id, reason)) = ended_reason {
            session = None;
            emit(&WorkerEvent::SessionEnded {
                session_id: id,
                reason: reason.into(),
            })?;
        }
    }

    Ok(())
}

fn flush_session_on_stop(
    active: &mut ActiveSession,
    loader: &mut LoaderState,
    drain_buf: &mut [f32],
) -> Result<(), VoiceError> {
    if loader.is_loading() {
        let _ = loader.wait_ready_bounded(STOP_LOAD_WAIT_BUDGET)?;
    }
    std::thread::sleep(STOP_DRAIN_SETTLE);
    let Some(eng) = loader.engine_mut() else {
        return Ok(());
    };
    let mut actions = Vec::new();
    if !active.pre_load.is_empty() {
        let buffered = active.pre_load.drain_all();
        actions.extend(active.segmenter.push_samples(&buffered));
    }
    loop {
        let read = active.capture.drain(drain_buf);
        if read == 0 {
            break;
        }
        actions.extend(active.segmenter.push_samples(&drain_buf[..read]));
    }
    if let Some(final_action) = active.segmenter.flush() {
        actions.push(final_action);
    }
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
    engine: &mut ParakeetEngine,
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
    engine: &mut ParakeetEngine,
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

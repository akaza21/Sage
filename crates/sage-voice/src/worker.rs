use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::capture::{AudioCapture, OpenSoundSource, open_microphone};
use crate::engine::load_voice_engine;
use crate::error::VoiceError;
use crate::protocol::{VOICE_WORKER_ARG, WorkerCommand, WorkerEvent, read_frame, write_frame};
use crate::worker_loader::{LoaderState, OpenModelLoader, emit_event as emit};
use crate::worker_session::{ActiveSession, dispatch_segment_actions, flush_session_on_stop};

const TICK_INTERVAL: Duration = Duration::from_millis(16);
const LEVEL_EMIT_INTERVAL: Duration = Duration::from_millis(33);
const SHUTDOWN_LOAD_BUDGET: Duration = Duration::from_millis(250);
const COMMAND_QUEUE_CAP: usize = 16;

pub fn run_stdio_worker_if_requested() {
    run_stdio_worker_with_source_if_requested(open_microphone);
}

pub fn run_stdio_worker_with_source_if_requested(open: OpenSoundSource) {
    run_stdio_worker_inner(open, load_voice_engine);
}

pub fn run_stdio_worker_with_harness_if_requested(
    open: OpenSoundSource,
    open_model: OpenModelLoader,
) {
    run_stdio_worker_inner(open, open_model);
}

fn run_stdio_worker_inner(open: OpenSoundSource, open_model: OpenModelLoader) {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(VOICE_WORKER_ARG)) {
        return;
    }
    let code = match run_worker_loop(open, open_model) {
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

#[derive(Clone)]
struct LoadSpec {
    model_id: String,
    model_dir: PathBuf,
    ort_lib_path: PathBuf,
}

fn next_command(
    cmd_rx: &mpsc::Receiver<Option<WorkerCommand>>,
    session_active: bool,
    loader: &mut LoaderState,
    idle_timeout: Option<Duration>,
    idle_since: &mut Option<Instant>,
) -> Option<Option<WorkerCommand>> {
    if session_active || loader.is_loading() {
        return match cmd_rx.recv_timeout(TICK_INTERVAL) {
            Ok(Some(cmd)) => Some(Some(cmd)),
            Err(RecvTimeoutError::Timeout) => Some(None),
            Ok(None) | Err(RecvTimeoutError::Disconnected) => None,
        };
    }
    if loader.is_ready()
        && let Some(ttl) = idle_timeout
    {
        let started = *idle_since.get_or_insert_with(Instant::now);
        let remaining = ttl.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            loader.unload();
            *idle_since = None;
            return Some(None);
        }
        return match cmd_rx.recv_timeout(remaining) {
            Ok(Some(cmd)) => Some(Some(cmd)),
            Err(RecvTimeoutError::Timeout) => {
                loader.unload();
                *idle_since = None;
                Some(None)
            }
            Ok(None) | Err(RecvTimeoutError::Disconnected) => None,
        };
    }
    match cmd_rx.recv() {
        Ok(Some(cmd)) => Some(Some(cmd)),
        Ok(None) | Err(_) => None,
    }
}

fn run_worker_loop(open: OpenSoundSource, open_model: OpenModelLoader) -> Result<(), VoiceError> {
    let (cmd_tx, cmd_rx) = mpsc::sync_channel::<Option<WorkerCommand>>(COMMAND_QUEUE_CAP);
    std::thread::Builder::new()
        .name("sage-voice-stdin".into())
        .spawn(move || {
            let mut locked = io::stdin().lock();
            while let Ok(Some(cmd)) = read_frame::<WorkerCommand>(&mut locked) {
                if cmd_tx.send(Some(cmd)).is_err() {
                    return;
                }
            }
            let _ = cmd_tx.send(None);
        })
        .map_err(VoiceError::StartStdinThread)?;

    let mut loader = LoaderState::Idle;
    let mut session: Option<ActiveSession> = None;
    let mut drain_buf = vec![0.0f32; 4096];
    let mut last_level_emit = Instant::now();
    let mut last_load: Option<LoadSpec> = None;
    let mut idle_timeout: Option<Duration> = None;
    let mut idle_since: Option<Instant> = None;
    let mut unload_after_session = false;

    while let Some(cmd) = next_command(
        &cmd_rx,
        session.is_some(),
        &mut loader,
        idle_timeout,
        &mut idle_since,
    ) {
        if let Some(cmd) = cmd {
            match cmd {
                WorkerCommand::Shutdown => {
                    drop(session);
                    loader.shutdown_bounded(SHUTDOWN_LOAD_BUDGET);
                    break;
                }
                WorkerCommand::Unload => {
                    if session.is_some() {
                        // Never discard an active dictation session; release on finish.
                        unload_after_session = true;
                    } else {
                        loader.unload();
                        idle_since = None;
                    }
                }
                WorkerCommand::SetIdleTimeout { timeout_ms } => {
                    idle_timeout = timeout_ms.map(Duration::from_millis);
                    if session.is_none() && loader.is_ready() {
                        idle_since.get_or_insert_with(Instant::now);
                    }
                }
                WorkerCommand::Load {
                    model_id,
                    model_dir,
                    ort_lib_path,
                } => {
                    unload_after_session = false;
                    last_load = Some(LoadSpec {
                        model_id: model_id.clone(),
                        model_dir: model_dir.clone(),
                        ort_lib_path: ort_lib_path.clone(),
                    });
                    loader.start_load(open_model, model_id, model_dir, ort_lib_path)?;
                    if session.is_none() && loader.is_ready() {
                        idle_since = Some(Instant::now());
                    }
                }
                WorkerCommand::StartSession {
                    session_id,
                    device_id,
                } => {
                    idle_since = None;
                    unload_after_session = false;
                    if let Some(prev) = session.take() {
                        emit(&WorkerEvent::SessionEnded {
                            session_id: prev.session_id,
                            reason: "replaced".into(),
                        })?;
                    }
                    // Cold-to-warm wake if the model was unloaded during a prior idle window.
                    if loader.is_idle()
                        && let Some(spec) = last_load.clone()
                    {
                        loader.start_load(
                            open_model,
                            spec.model_id,
                            spec.model_dir,
                            spec.ort_lib_path,
                        )?;
                    }
                    // Open microphone at 0 ms before/while ONNX loads so initial speech buffers
                    // cleanly into `PreLoadBuffer` and is never dropped.
                    match AudioCapture::start(open, device_id.as_deref()) {
                        Ok(capture) => {
                            session = Some(ActiveSession::new(session_id, capture));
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
                            if loader.is_ready() {
                                idle_since = Some(Instant::now());
                            }
                        }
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
                            finish_idle_transition(
                                &mut loader,
                                &mut unload_after_session,
                                &mut idle_since,
                            );
                        } else {
                            session = Some(active);
                        }
                    }
                }
            }
        }

        if loader.poll_ready()? && session.is_none() {
            finish_idle_transition(&mut loader, &mut unload_after_session, &mut idle_since);
        }

        let mut ended_reason: Option<(String, &'static str)> = None;
        if let Some(active) = session.as_mut() {
            if let Some(message) = active.capture.fatal_error() {
                let id = active.session_id.clone();
                emit(&WorkerEvent::Error {
                    session_id: Some(id.clone()),
                    message: message.to_owned(),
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
                    let mut actions = active.segmenter.push_samples(&active.pre_load.drain_all());
                    while let read @ 1.. = active.capture.drain(&mut drain_buf) {
                        actions.extend(active.segmenter.push_samples(&drain_buf[..read]));
                    }
                    ended_reason = dispatch_segment_actions(active, eng, actions)?;
                } else {
                    while let read @ 1.. = active.capture.drain(&mut drain_buf) {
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
            finish_idle_transition(&mut loader, &mut unload_after_session, &mut idle_since);
        }
    }

    loader.shutdown_bounded(SHUTDOWN_LOAD_BUDGET);
    Ok(())
}

fn finish_idle_transition(
    loader: &mut LoaderState,
    unload_after_session: &mut bool,
    idle_since: &mut Option<Instant>,
) {
    if *unload_after_session {
        loader.unload();
        *unload_after_session = false;
        *idle_since = None;
    } else if loader.is_ready() {
        *idle_since = Some(Instant::now());
    }
}

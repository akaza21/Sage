//! Out-of-process `--voice-worker` main loop over bounded stdin/stdout frames.

use std::io;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::capture::{AudioCapture, list_input_devices};
use crate::decoder::{ParakeetEngine, load_wav_pcm16_mono_16k};
use crate::protocol::{VOICE_WORKER_ARG, WorkerCommand, WorkerEvent, read_frame, write_frame};
use crate::segmenter::{SegmentAction, SpeechSegmenter};

const TICK_INTERVAL: Duration = Duration::from_millis(20);
const LEVEL_EMIT_INTERVAL: Duration = Duration::from_millis(66); // ~15 Hz
const COMMAND_QUEUE_CAP: usize = 16;

/// Runs the voice worker and exits the process when invoked with `--voice-worker`.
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
                    message: err,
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
    segmenter: SpeechSegmenter,
}

fn run_worker_loop() -> Result<(), String> {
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
        .map_err(|err| format!("failed to start voice stdin thread: {err}"))?;

    let mut engine: Option<ParakeetEngine> = None;
    let mut session: Option<ActiveSession> = None;
    let mut mic_test: Option<AudioCapture> = None;
    let mut drain_buf = vec![0.0f32; 4096];
    let mut last_level_emit = Instant::now();

    loop {
        let cmd = if session.is_some() || mic_test.is_some() {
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
                    Err(message) => emit(&WorkerEvent::Error {
                        session_id: None,
                        message,
                    })?,
                },
                WorkerCommand::Load {
                    model_dir,
                    ort_lib_path,
                } => {
                    if engine.is_none() {
                        match ParakeetEngine::load(&model_dir, &ort_lib_path) {
                            Ok(loaded) => {
                                let model_id = loaded.model_id().to_owned();
                                engine = Some(loaded);
                                emit(&WorkerEvent::Loaded { model_id })?;
                            }
                            Err(message) => {
                                emit(&WorkerEvent::Error {
                                    session_id: None,
                                    message,
                                })?;
                            }
                        }
                    } else if let Some(loaded) = engine.as_ref() {
                        emit(&WorkerEvent::Loaded {
                            model_id: loaded.model_id().to_owned(),
                        })?;
                    }
                }
                WorkerCommand::StartMicTest { device_id } => {
                    mic_test = None;
                    if session.is_none() {
                        match AudioCapture::start(device_id.as_deref()) {
                            Ok(capture) => {
                                mic_test = Some(capture);
                                last_level_emit = Instant::now();
                            }
                            Err(message) => emit(&WorkerEvent::Error {
                                session_id: None,
                                message,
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
                    if engine.is_none() {
                        emit(&WorkerEvent::Error {
                            session_id: Some(session_id.clone()),
                            message: "Voice model is not loaded yet.".into(),
                        })?;
                        emit(&WorkerEvent::SessionEnded {
                            session_id,
                            reason: "error".into(),
                        })?;
                        continue;
                    }
                    match AudioCapture::start(device_id.as_deref()) {
                        Ok(capture) => {
                            session = Some(ActiveSession {
                                session_id,
                                capture,
                                segmenter: SpeechSegmenter::new(),
                            });
                            last_level_emit = Instant::now();
                        }
                        Err(message) => {
                            emit(&WorkerEvent::Error {
                                session_id: Some(session_id.clone()),
                                message,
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
                    }
                }
                WorkerCommand::StopSession { session_id, flush } => {
                    if let Some(mut active) = session.take() {
                        if active.session_id == session_id {
                            if flush {
                                drain_remaining(&mut active, &mut drain_buf);
                                if let Some(SegmentAction::Final {
                                    utterance_id,
                                    audio,
                                }) = active.segmenter.flush()
                                    && let Some(eng) = engine.as_mut()
                                {
                                    emit_decode(
                                        eng,
                                        &active.session_id,
                                        utterance_id,
                                        &audio,
                                        true,
                                    )?;
                                }
                            }
                            emit(&WorkerEvent::SessionEnded {
                                session_id,
                                reason: if flush { "stopped" } else { "cancelled" }.into(),
                            })?;
                        } else {
                            // Restore unrelated session if stop targeted a stale id.
                            session = Some(active);
                        }
                    }
                }
                WorkerCommand::TranscribeWav { wav_path } => {
                    let Some(eng) = engine.as_mut() else {
                        emit(&WorkerEvent::Error {
                            session_id: None,
                            message: "Voice model is not loaded.".into(),
                        })?;
                        continue;
                    };
                    let started = Instant::now();
                    match load_wav_pcm16_mono_16k(&wav_path).and_then(|pcm| eng.transcribe(&pcm)) {
                        Ok(text) => emit(&WorkerEvent::TranscribedWav {
                            text,
                            elapsed_ms: started.elapsed().as_millis() as u64,
                        })?,
                        Err(message) => emit(&WorkerEvent::Error {
                            session_id: None,
                            message,
                        })?,
                    }
                }
            }
        }

        if let Some(test_cap) = mic_test.as_ref() {
            while test_cap.drain(&mut drain_buf) > 0 {}
            if last_level_emit.elapsed() >= LEVEL_EMIT_INTERVAL {
                last_level_emit = Instant::now();
                emit(&WorkerEvent::AudioLevel {
                    rms: test_cap.current_rms(),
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
                let mut actions = Vec::new();
                loop {
                    let read = active.capture.drain(&mut drain_buf);
                    if read == 0 {
                        break;
                    }
                    actions.extend(active.segmenter.push_samples(&drain_buf[..read]));
                }
                if last_level_emit.elapsed() >= LEVEL_EMIT_INTERVAL {
                    last_level_emit = Instant::now();
                    emit(&WorkerEvent::AudioLevel {
                        rms: active.capture.current_rms(),
                    })?;
                }
                // Collapse any queued partials so inference stays single-flight.
                let mut latest_partial: Option<(u64, Vec<f32>)> = None;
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
                            if let Some(eng) = engine.as_mut() {
                                emit_decode(eng, &active.session_id, utterance_id, &audio, true)?;
                            }
                        }
                        SegmentAction::SessionCapReached => {
                            ended_reason = Some((active.session_id.clone(), "duration_cap"));
                        }
                    }
                }
                if ended_reason.is_none()
                    && let Some((utterance_id, audio)) = latest_partial
                    && let Some(eng) = engine.as_mut()
                {
                    emit_decode(eng, &active.session_id, utterance_id, &audio, false)?;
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

fn drain_remaining(active: &mut ActiveSession, buf: &mut [f32]) {
    loop {
        let read = active.capture.drain(buf);
        if read == 0 {
            break;
        }
        let _ = active.segmenter.push_samples(&buf[..read]);
    }
}

fn emit_decode(
    engine: &mut ParakeetEngine,
    session_id: &str,
    utterance_id: u64,
    audio: &[f32],
    is_final: bool,
) -> Result<(), String> {
    match engine.transcribe(audio) {
        Ok(text) if !text.is_empty() => {
            let event = if is_final {
                WorkerEvent::Final {
                    session_id: session_id.to_owned(),
                    utterance_id,
                    text,
                }
            } else {
                WorkerEvent::Partial {
                    session_id: session_id.to_owned(),
                    utterance_id,
                    text,
                }
            };
            emit(&event)
        }
        Ok(_) => Ok(()),
        Err(message) => emit(&WorkerEvent::Error {
            session_id: Some(session_id.to_owned()),
            message,
        }),
    }
}

fn emit(event: &WorkerEvent) -> Result<(), String> {
    let stdout = io::stdout();
    let mut locked = stdout.lock();
    write_frame(&mut locked, event)
        .map_err(|err| format!("voice worker stdout write failed: {err}"))
}

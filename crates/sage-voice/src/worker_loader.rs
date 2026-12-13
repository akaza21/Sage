//! Background ONNX model loader for `--voice-worker`.
//!
//! Keeps `ParakeetEngine::load` completely off the worker's main audio loop so microphone
//! capture starts at 0 ms while ONNX sessions initialize asynchronously.

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::time::Duration;

use crate::decoder::ParakeetEngine;
use crate::error::VoiceError;
use crate::protocol::{WorkerEvent, write_frame};

pub(crate) enum LoaderState {
    Idle,
    Loading(Receiver<Result<ParakeetEngine, VoiceError>>),
    Ready(ParakeetEngine),
}

impl LoaderState {
    pub(crate) fn engine_mut(&mut self) -> Option<&mut ParakeetEngine> {
        match self {
            Self::Ready(eng) => Some(eng),
            Self::Idle | Self::Loading(_) => None,
        }
    }

    pub(crate) fn is_loading(&self) -> bool {
        matches!(self, Self::Loading(_))
    }

    pub(crate) fn start_load(
        &mut self,
        model_dir: PathBuf,
        ort_lib_path: PathBuf,
    ) -> Result<(), VoiceError> {
        match self {
            Self::Ready(loaded) => emit_event(&WorkerEvent::Loaded {
                model_id: loaded.model_id().to_owned(),
            }),
            Self::Loading(_) => Ok(()),
            Self::Idle => {
                let (tx, rx) = mpsc::sync_channel(1);
                std::thread::Builder::new()
                    .name("sage-voice-load".into())
                    .spawn(move || {
                        let _ = tx.send(ParakeetEngine::load(&model_dir, &ort_lib_path));
                    })
                    .map_err(VoiceError::StartStdinThread)?;
                *self = Self::Loading(rx);
                Ok(())
            }
        }
    }

    pub(crate) fn poll_ready(&mut self) -> Result<bool, VoiceError> {
        let Self::Loading(rx) = self else {
            return Ok(false);
        };
        match rx.try_recv() {
            Ok(Ok(loaded)) => {
                let model_id = loaded.model_id().to_owned();
                *self = Self::Ready(loaded);
                emit_event(&WorkerEvent::Loaded { model_id })?;
                Ok(true)
            }
            Ok(Err(err)) => {
                *self = Self::Idle;
                emit_event(&WorkerEvent::Error {
                    session_id: None,
                    message: err.to_string(),
                })?;
                Ok(false)
            }
            Err(TryRecvError::Empty) => Ok(false),
            Err(TryRecvError::Disconnected) => {
                *self = Self::Idle;
                emit_event(&WorkerEvent::Error {
                    session_id: None,
                    message: "Voice model loader terminated unexpectedly.".into(),
                })?;
                Ok(false)
            }
        }
    }

    pub(crate) fn wait_ready_bounded(&mut self, budget: Duration) -> Result<bool, VoiceError> {
        let Self::Loading(rx) = self else {
            return Ok(matches!(self, Self::Ready(_)));
        };
        match rx.recv_timeout(budget) {
            Ok(Ok(loaded)) => {
                let model_id = loaded.model_id().to_owned();
                *self = Self::Ready(loaded);
                emit_event(&WorkerEvent::Loaded { model_id })?;
                Ok(true)
            }
            Ok(Err(err)) => {
                *self = Self::Idle;
                emit_event(&WorkerEvent::Error {
                    session_id: None,
                    message: err.to_string(),
                })?;
                Ok(false)
            }
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => Ok(false),
        }
    }
}

pub(crate) fn emit_event(event: &WorkerEvent) -> Result<(), VoiceError> {
    let stdout = io::stdout();
    let mut locked = stdout.lock();
    write_frame(&mut locked, event).map_err(VoiceError::WriteStdoutFrame)
}

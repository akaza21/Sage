//! Background ONNX model loader for `--voice-worker`.
//!
//! Keeps `ParakeetEngine::load` completely off the worker's main audio loop so microphone
//! capture starts at 0 ms while ONNX sessions initialize asynchronously.

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

use crate::decoder::ParakeetEngine;
use crate::error::VoiceError;
use crate::manifest::PARAKEET_TDT_V3_MODEL_ID;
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
            Self::Ready(_) => emit_event(&loaded()),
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

    pub(crate) fn poll(&mut self, budget: Duration) -> Result<(), VoiceError> {
        let Self::Loading(rx) = self else {
            return Ok(());
        };
        let result = match rx.recv_timeout(budget) {
            Ok(result) => result.map_err(|err| err.to_string()),
            Err(RecvTimeoutError::Timeout) => return Ok(()),
            Err(RecvTimeoutError::Disconnected) => {
                Err("Voice model loader terminated unexpectedly.".to_owned())
            }
        };
        let (state, event) = match result {
            Ok(engine) => (Self::Ready(engine), loaded()),
            Err(message) => (
                Self::Idle,
                WorkerEvent::Error {
                    session_id: None,
                    message,
                },
            ),
        };
        *self = state;
        emit_event(&event)
    }
}

fn loaded() -> WorkerEvent {
    WorkerEvent::Loaded {
        model_id: PARAKEET_TDT_V3_MODEL_ID.to_owned(),
    }
}

pub(crate) fn emit_event(event: &WorkerEvent) -> Result<(), VoiceError> {
    write_frame(&mut io::stdout().lock(), event).map_err(VoiceError::WriteStdoutFrame)
}

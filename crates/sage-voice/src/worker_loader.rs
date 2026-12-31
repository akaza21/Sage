//! Background ONNX model loader for `--voice-worker`.
//!
//! Keeps `VoiceEngine::load` completely off the worker's main audio loop so microphone
//! capture starts at 0 ms while ONNX sessions initialize asynchronously.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::engine::VoiceTranscriber;
use crate::error::VoiceError;
use crate::protocol::{WorkerEvent, write_frame};

pub type OpenModelLoader = fn(&str, &Path, &Path) -> Result<Box<dyn VoiceTranscriber>, VoiceError>;

pub(crate) struct PendingLoad {
    model_id: String,
    cancelled: Arc<AtomicBool>,
    rx: Receiver<Result<Box<dyn VoiceTranscriber>, VoiceError>>,
    handle: Option<JoinHandle<()>>,
}

impl PendingLoad {
    fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }

    fn finish_join(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub(crate) enum LoaderState {
    Idle,
    Loading(PendingLoad),
    Ready(Box<dyn VoiceTranscriber>),
}

impl LoaderState {
    pub(crate) fn engine_mut(&mut self) -> Option<&mut dyn VoiceTranscriber> {
        match self {
            Self::Ready(eng) => Some(eng.as_mut()),
            Self::Idle | Self::Loading(_) => None,
        }
    }

    pub(crate) fn is_loading(&self) -> bool {
        matches!(self, Self::Loading(_))
    }

    pub(crate) fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub(crate) fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }

    pub(crate) fn start_load(
        &mut self,
        open_model: OpenModelLoader,
        model_id: String,
        model_dir: PathBuf,
        ort_lib_path: PathBuf,
    ) -> Result<(), VoiceError> {
        match self {
            Self::Ready(loaded) if loaded.model_id() == model_id => {
                return emit_event(&WorkerEvent::Loaded {
                    model_id: loaded.model_id().to_owned(),
                });
            }
            Self::Loading(pending) if pending.model_id == model_id => return Ok(()),
            Self::Ready(_) => {
                *self = Self::Idle;
            }
            Self::Loading(pending) => {
                pending.cancel();
                *self = Self::Idle;
            }
            Self::Idle => {}
        }

        let (tx, rx) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let load_id = model_id.clone();
        let handle = std::thread::Builder::new()
            .name("sage-voice-load".into())
            .spawn(move || {
                if worker_cancelled.load(Ordering::Acquire) {
                    return;
                }
                let result = open_model(&load_id, &model_dir, &ort_lib_path);
                if !worker_cancelled.load(Ordering::Acquire) {
                    let _ = tx.send(result);
                }
            })
            .map_err(VoiceError::StartStdinThread)?;
        *self = Self::Loading(PendingLoad {
            model_id,
            cancelled,
            rx,
            handle: Some(handle),
        });
        Ok(())
    }

    /// Drops a loaded model or cancels an in-flight load, returning to `Idle`.
    pub(crate) fn unload(&mut self) {
        if let Self::Loading(pending) = self {
            pending.cancel();
        }
        *self = Self::Idle;
    }

    /// Cancels any in-flight load (waiting up to `budget` for its completion) and
    /// drops any loaded model cleanly before worker exit.
    pub(crate) fn shutdown_bounded(&mut self, budget: Duration) {
        let prev = std::mem::replace(self, Self::Idle);
        match prev {
            Self::Idle | Self::Ready(_) => {}
            Self::Loading(mut pending) => {
                pending.cancel();
                let deadline = Instant::now() + budget;
                while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
                    match pending.rx.recv_timeout(rem.min(Duration::from_millis(20))) {
                        Ok(_) | Err(RecvTimeoutError::Disconnected) => {
                            pending.finish_join();
                            break;
                        }
                        Err(RecvTimeoutError::Timeout) => {
                            if pending.handle.as_ref().is_some_and(JoinHandle::is_finished) {
                                pending.finish_join();
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    fn finish_load(
        &mut self,
        result: Result<Box<dyn VoiceTranscriber>, VoiceError>,
        mut finished_handle: Option<JoinHandle<()>>,
    ) -> Result<bool, VoiceError> {
        if let Some(handle) = finished_handle.take() {
            let _ = handle.join();
        }
        match result {
            Ok(loaded) => {
                let model_id = loaded.model_id().to_owned();
                *self = Self::Ready(loaded);
                emit_event(&WorkerEvent::Loaded { model_id })?;
                Ok(true)
            }
            Err(err) => {
                *self = Self::Idle;
                emit_event(&WorkerEvent::Error {
                    session_id: None,
                    message: err.to_string(),
                })?;
                Ok(false)
            }
        }
    }

    pub(crate) fn poll_ready(&mut self) -> Result<bool, VoiceError> {
        let Self::Loading(pending) = self else {
            return Ok(false);
        };
        match pending.rx.try_recv() {
            Ok(result) => {
                let handle = pending.handle.take();
                self.finish_load(result, handle)
            }
            Err(TryRecvError::Empty) => Ok(false),
            Err(TryRecvError::Disconnected) => {
                pending.finish_join();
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
        let Self::Loading(pending) = self else {
            return Ok(matches!(self, Self::Ready(_)));
        };
        match pending.rx.recv_timeout(budget) {
            Ok(result) => {
                let handle = pending.handle.take();
                self.finish_load(result, handle)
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

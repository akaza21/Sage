use std::fs::File;
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use crate::redaction::{SafeDiagnostic, SafeStderrDiagnostic, StderrRing};
use crate::transport::{
    Frame, FrameError, FrameWriteOutcome, IncrementalFrameDecoder, OutboundFrame,
    write_json_line_blocking,
};
use sage_core::limits::LIMITS;

use sage_process::error::LaunchError;

/// Independently owned stdin authority. Blocking writes never hold the tree
/// control lock, so cancellation can always dispatch concurrently.
pub struct StdinEndpoint(Option<File>);

impl StdinEndpoint {
    pub(super) fn new(file: File) -> Self {
        Self(Some(file))
    }

    pub fn write_frame(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
        let Some(output) = self.0.as_mut() else {
            return FrameWriteOutcome::ZeroByteFailure;
        };
        write_json_line_blocking(output, frame)
    }

    pub fn close(&mut self) {
        self.0.take();
    }
}

/// Independently owned bounded stdout reader.
pub struct StdoutEndpoint {
    input: File,
    decoder: IncrementalFrameDecoder,
}

impl StdoutEndpoint {
    pub(super) fn new(file: File) -> Self {
        Self {
            input: file,
            decoder: IncrementalFrameDecoder::new(),
        }
    }

    pub fn read(&mut self, target: &mut [u8]) -> Result<usize, LaunchError> {
        if target.len() as u64 > LIMITS.wire.frame_bytes {
            return Err(LaunchError::StdioLimit);
        }
        self.input.read(target).map_err(|_| LaunchError::Io)
    }

    /// Reads exactly one bounded frame while preserving any additional frames
    /// already present in the same native pipe chunk for the next call.
    pub fn read_frame(&mut self) -> Result<Option<Frame>, FrameError> {
        let mut chunk = [0_u8; 8 * 1024];
        loop {
            if let Some(frame) = self.decoder.drain_pending()? {
                return Ok(Some(frame));
            }
            let read = self.input.read(&mut chunk).map_err(|_| FrameError::Io)?;
            if read == 0 {
                return self.decoder.finish();
            }
            if let Some(frame) = self.decoder.push_chunk(&chunk[..read])? {
                return Ok(Some(frame));
            }
        }
    }
}

pub(super) struct StderrDrain {
    ring: Arc<Mutex<StderrRing>>,
    thread: Mutex<DrainThread>,
}

struct DrainThread {
    handle: Option<JoinHandle<()>>,
    completion: mpsc::Receiver<bool>,
    terminal: Option<Result<(), LaunchError>>,
}

impl StderrDrain {
    pub(super) fn spawn(mut stderr: File) -> Result<Self, LaunchError> {
        let ring = Arc::new(Mutex::new(StderrRing::new(
            usize::try_from(LIMITS.process.stderr_ring_bytes).unwrap_or(usize::MAX),
            usize::try_from(LIMITS.process.stderr_line_bytes).unwrap_or(usize::MAX),
        )));
        let drain_ring = Arc::clone(&ring);
        let thread = DrainThread::spawn(move || {
            let mut buffer = [0_u8; 8 * 1024];
            loop {
                let read = match stderr.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => read,
                };
                let Ok(mut ring) = drain_ring.lock() else {
                    break;
                };
                ring.ingest(&buffer[..read]);
            }
        })?;
        Ok(Self {
            ring,
            thread: Mutex::new(thread),
        })
    }

    pub(super) fn summary(&self) -> Result<SafeDiagnostic, LaunchError> {
        self.ring
            .lock()
            .map(|ring| ring.safe_summary())
            .map_err(|_| LaunchError::ContainmentFailure)
    }

    pub(super) fn diagnostic(&self) -> Result<SafeStderrDiagnostic, LaunchError> {
        self.ring
            .lock()
            .map(|ring| ring.safe_diagnostic())
            .map_err(|_| LaunchError::ContainmentFailure)
    }

    pub(super) fn diagnostic_since(
        &self,
        watermark: u64,
    ) -> Result<SafeStderrDiagnostic, LaunchError> {
        self.ring
            .lock()
            .map(|ring| ring.safe_diagnostic_since(watermark))
            .map_err(|_| LaunchError::ContainmentFailure)
    }

    pub(super) fn watermark(&self) -> Result<u64, LaunchError> {
        self.ring
            .lock()
            .map(|ring| ring.watermark())
            .map_err(|_| LaunchError::ContainmentFailure)
    }

    pub(super) fn wait_until(&self, deadline: Instant) -> Result<(), LaunchError> {
        self.thread
            .lock()
            .map_err(|_| LaunchError::ContainmentFailure)?
            .wait_until(deadline)
    }
}

impl DrainThread {
    fn spawn(task: impl FnOnce() + Send + 'static) -> Result<Self, LaunchError> {
        let (completed, completion) = mpsc::sync_channel(1);
        let handle = thread::Builder::new()
            .name("sage-acp-stderr".to_owned())
            .spawn(move || {
                let clean = catch_unwind(AssertUnwindSafe(task)).is_ok();
                let _ = completed.send(clean);
            })
            .map_err(|_| LaunchError::Io)?;
        Ok(Self {
            handle: Some(handle),
            completion,
            terminal: None,
        })
    }

    fn wait_until(&mut self, deadline: Instant) -> Result<(), LaunchError> {
        if let Some(result) = self.terminal {
            return result;
        }
        let result = match self
            .completion
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(true) => {
                self.handle.take();
                Ok(())
            }
            Ok(false) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.handle.take();
                Err(LaunchError::ContainmentFailure)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(LaunchError::Deadline),
        };
        if !matches!(result, Err(LaunchError::Deadline)) {
            self.terminal = Some(result);
        }
        result
    }
}

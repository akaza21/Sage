use std::{
    fs::File,
    io::Read,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Instant,
};

use sage_core::limits::LIMITS;
use sage_process::error::LaunchError;

use crate::redaction::StderrRing;

pub(super) struct StderrDrain {
    ring: Arc<Mutex<StderrRing>>,
    running: Mutex<Option<mpsc::Receiver<()>>>,
}

impl StderrDrain {
    pub(super) fn spawn(mut stderr: File) -> Result<Self, LaunchError> {
        let ring = Arc::new(Mutex::new(StderrRing::new(
            usize::try_from(LIMITS.process.stderr_ring_bytes).unwrap_or(usize::MAX),
            usize::try_from(LIMITS.process.stderr_line_bytes).unwrap_or(usize::MAX),
        )));
        let (done, running) = mpsc::sync_channel(1);
        let filled = Arc::clone(&ring);
        thread::Builder::new()
            .name("sage-acp-stderr".to_owned())
            .spawn(move || {
                let mut chunk = [0_u8; 8 * 1024];
                while let Ok(read @ 1..) = stderr.read(&mut chunk)
                    && let Ok(mut ring) = filled.lock()
                {
                    ring.ingest(&chunk[..read]);
                }
                let _ = done.send(());
            })
            .map_err(|_| LaunchError::Io)?;
        Ok(Self {
            ring,
            running: Mutex::new(Some(running)),
        })
    }

    pub(super) fn read<T>(&self, read: impl FnOnce(&StderrRing) -> T) -> Result<T, LaunchError> {
        Ok(read(&*self.ring.lock()?))
    }

    pub(super) fn wait_until(&self, deadline: Instant) -> Result<(), LaunchError> {
        let mut running = self.running.lock()?;
        if let Some(done) = running.as_ref() {
            done.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|error| match error {
                    mpsc::RecvTimeoutError::Timeout => LaunchError::Deadline,
                    mpsc::RecvTimeoutError::Disconnected => LaunchError::ContainmentFailure,
                })?;
            *running = None;
        }
        Ok(())
    }
}

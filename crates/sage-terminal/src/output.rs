use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::watch;

use crate::types::{
    OUTPUT_BYTES, OUTPUT_CHUNK_BYTES, OUTPUT_LINES, OUTPUT_PAGE_BYTES, TerminalError,
    TerminalOutputPage,
};

#[derive(Clone)]
pub struct TerminalOutputBuffer {
    ring: Arc<Mutex<OutputRing>>,
    changed: watch::Sender<u64>,
    stopped: Arc<AtomicBool>,
    exited: Arc<AtomicBool>,
}

#[derive(Default)]
struct OutputRing {
    bytes: VecDeque<u8>,
    lines: usize,
    truncations: u64,
}

impl Default for TerminalOutputBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalOutputBuffer {
    pub fn new() -> Self {
        let (changed, _) = watch::channel(0);
        Self {
            ring: Arc::new(Mutex::new(OutputRing::default())),
            changed,
            stopped: Arc::new(AtomicBool::new(false)),
            exited: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn append(&self, chunk: &[u8]) -> Result<(), TerminalError> {
        if chunk.len() > OUTPUT_CHUNK_BYTES {
            return Err(TerminalError::Backend);
        }
        let mut ring = self.ring.lock().map_err(|_| TerminalError::Backend)?;
        for &byte in chunk {
            if byte == b'\n' {
                ring.lines += 1;
            }
            ring.bytes.push_back(byte);
            while ring.bytes.len() > OUTPUT_BYTES || ring.lines >= OUTPUT_LINES {
                if let Some(removed) = ring.bytes.pop_front() {
                    if removed == b'\n' {
                        ring.lines -= 1;
                    }
                    ring.truncations = ring.truncations.saturating_add(1);
                }
            }
        }
        let end = ring.truncations.saturating_add(ring.bytes.len() as u64);
        self.changed.send_replace(end);
        Ok(())
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn wake(&self) {
        self.changed.send_modify(|_| {});
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.wake();
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    pub fn mark_exited(&self) {
        self.exited.store(true, Ordering::Release);
        self.wake();
    }

    pub fn is_exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    pub fn page(&self, cursor: u64) -> Result<TerminalOutputPage, TerminalError> {
        // Read `exited` (Acquire) before locking `ring` so any final chunk
        // appended before `mark_exited()` (Release) is already visible in `ring`.
        let process_exited = self.is_exited();
        let ring = self.ring.lock().map_err(|_| TerminalError::Backend)?;
        let end = ring
            .truncations
            .checked_add(ring.bytes.len() as u64)
            .ok_or(TerminalError::Backend)?;
        if cursor > end {
            return Err(TerminalError::InvalidInput);
        }
        let truncated = cursor < ring.truncations;
        let start = cursor.max(ring.truncations);
        let offset = (start - ring.truncations) as usize;
        let bytes = ring
            .bytes
            .iter()
            .skip(offset)
            .take(OUTPUT_PAGE_BYTES)
            .copied()
            .collect::<Vec<_>>();
        let next_cursor = start + bytes.len() as u64;
        Ok(TerminalOutputPage {
            next_cursor,
            bytes,
            truncations: ring.truncations,
            truncated,
            exited: process_exited && next_cursor >= end,
        })
    }
}

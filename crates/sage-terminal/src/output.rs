use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::watch;

use crate::types::{
    OUTPUT_BYTES, OUTPUT_CHUNK_BYTES, OUTPUT_LINES, OUTPUT_PAGE_BYTES, TerminalError,
    TerminalOutputPage,
};

const UNREAD_BYTES: u64 = 48 * 1024;
const LONGEST_WAIT: Duration = Duration::from_millis(250);
const BETWEEN_LOOKS: Duration = Duration::from_millis(1);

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
    read_to: u64,
    gave_up_at: Option<u64>,
}

impl OutputRing {
    fn end(&self) -> u64 {
        self.truncations.saturating_add(self.bytes.len() as u64)
    }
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
        if self.is_stopped() {
            return Ok(());
        }
        self.wait_for_reader()?;
        if self.is_stopped() {
            return Ok(());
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
        self.changed.send_replace(ring.end());
        Ok(())
    }

    fn wait_for_reader(&self) -> Result<(), TerminalError> {
        let started = Instant::now();
        loop {
            if self.is_stopped() {
                return Ok(());
            }
            let mut ring = self.ring.lock().map_err(|_| TerminalError::Backend)?;
            let is_behind = ring.end().saturating_sub(ring.read_to) > UNREAD_BYTES;
            if !is_behind || ring.gave_up_at == Some(ring.read_to) {
                return Ok(());
            }
            if started.elapsed() >= LONGEST_WAIT {
                ring.gave_up_at = Some(ring.read_to);
                return Ok(());
            }
            drop(ring);
            std::thread::sleep(BETWEEN_LOOKS);
        }
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn wake(&self) {
        self.changed.send_modify(|_| {});
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Ok(mut ring) = self.ring.lock() {
            ring.truncations = ring.end();
            ring.bytes.clear();
            ring.bytes.shrink_to_fit();
            ring.lines = 0;
        }
        self.wake();
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    pub fn buffered_bytes(&self) -> usize {
        self.ring.lock().map_or(0, |ring| ring.bytes.len())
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
        let mut ring = self.ring.lock().map_err(|_| TerminalError::Backend)?;
        let end = ring.end();
        if cursor > end {
            return Err(TerminalError::InvalidInput);
        }
        ring.read_to = cursor;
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

//! Leaf terminal batching and coalesced-resize types shared across `session_mux` and
//! `session_terminals` without introducing module cycles (`#1417`, `#1418`).

use tokio::sync::watch;
use tokio::task::JoinHandle;

/// Legacy single-write PTY slice ceiling for peers without `terminal_write_batch`.
pub const LEGACY_TERMINAL_WRITE_CHUNK_BYTES: usize = 4_096;
/// Quarter-window terminal credit replenishment threshold (64 KiB of 256 KiB window, `#1418`).
pub const TERMINAL_CREDIT_BATCH_BYTES: u32 = 65_536;

/// Handle for decoupled, coalesced terminal `Resize` requests sent on `RpcLane::Control` (`#1417`).
pub struct TerminalResizeSender {
    tx: watch::Sender<Option<(u16, u16)>>,
    task: JoinHandle<()>,
}

impl TerminalResizeSender {
    pub(crate) fn from_parts(tx: watch::Sender<Option<(u16, u16)>>, task: JoinHandle<()>) -> Self {
        Self { tx, task }
    }

    /// Overwrites the pending desired size; rapid resizes coalesce to the latest `(cols, rows)`.
    pub fn resize(&self, cols: u16, rows: u16) {
        self.tx.send_replace(Some((cols, rows)));
    }
}

impl Drop for TerminalResizeSender {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Splits `slice` to at most `max_len` bytes without cutting inside a multibyte UTF-8 scalar.
pub fn next_utf8_safe_slice(slice: &[u8], max_len: usize) -> &[u8] {
    if slice.len() <= max_len {
        return slice;
    }
    let mut end = max_len;
    let min_end = max_len.saturating_sub(3);
    while end > min_end && (slice[end] & 0b1100_0000) == 0b1000_0000 {
        end -= 1;
    }
    if end == 0 {
        return &slice[..max_len];
    }
    &slice[..end]
}

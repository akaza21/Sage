//! One background task's output, read a bounded tail at a time.
//!
//! Each adapter names where a task's output is, from what its harness
//! reported: Claude Code the `output_file` of the task's last notification,
//! Codex the command row Sage stored for the terminal's process. The WebView
//! names only a task; it never names a path. The registry is bounded and a
//! runtime forgets its sessions when it ends.

use std::{
    collections::VecDeque,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

use serde::Serialize;

/// Bytes one read answers at most.
pub(crate) const READ_BYTES: usize = 64 * 1024;
/// A task's output Sage serves: its latest bytes, up to this many.
pub(crate) const TASK_WINDOW_BYTES: u64 = 1024 * 1024;
const MAX_SESSIONS: usize = 64;
const MAX_TASKS_PER_SESSION: usize = 64;
const KEY_BYTES: usize = 512;

/// Where a task's output is, as its harness reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OutputSource {
    /// The file Claude Code named, as it was then.
    File {
        path: PathBuf,
        identity: FileIdentity,
    },
    /// The command row Sage stored for a Codex terminal, by its native item id.
    CommandItem { external_item_id: String },
}

/// One read: `text` holds the output from byte `start` up to `next`, the
/// cursor for the next read. `dropped` counts the bytes between the cursor
/// asked for and `start` that fell out of the task's window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OutputChunk {
    pub(crate) text: String,
    pub(crate) start: u64,
    pub(crate) next: u64,
    pub(crate) dropped: u64,
    pub(crate) size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum OutputReadError {
    /// No harness reported output for this task, or it is gone.
    #[error("no output is known for this task")]
    Unknown,
    /// The file is missing, is not a plain file, or is no longer the one named.
    #[error("the task's output file is no longer the one its harness named")]
    Changed,
}

type Tasks = VecDeque<(String, OutputSource)>;
static REGISTRY: Mutex<VecDeque<(String, Tasks)>> = Mutex::new(VecDeque::new());

fn registry() -> std::sync::MutexGuard<'static, VecDeque<(String, Tasks)>> {
    REGISTRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Remembers where `task` of the native `session` keeps its output; the
/// oldest session or task past the bounds is forgotten.
pub(crate) fn remember(session: &str, task: &str, source: OutputSource) {
    if session.is_empty() || task.is_empty() || session.len() > KEY_BYTES || task.len() > KEY_BYTES
    {
        return;
    }
    let mut sessions = registry();
    let index = match sessions.iter().position(|(id, _)| id == session) {
        Some(index) => index,
        None => {
            if sessions.len() == MAX_SESSIONS {
                sessions.pop_front();
            }
            sessions.push_back((session.to_owned(), VecDeque::new()));
            sessions.len() - 1
        }
    };
    let tasks = &mut sessions[index].1;
    tasks.retain(|(id, _)| id != task);
    if tasks.len() == MAX_TASKS_PER_SESSION {
        tasks.pop_front();
    }
    tasks.push_back((task.to_owned(), source));
}

/// A runtime that ends takes its tasks' outputs with it.
pub(crate) fn forget_session(session: &str) {
    registry().retain(|(id, _)| id != session);
}

pub(crate) fn source(session: &str, task: &str) -> Option<OutputSource> {
    registry()
        .iter()
        .find(|(id, _)| id == session)
        .and_then(|(_, tasks)| tasks.iter().find(|(id, _)| id == task))
        .map(|(_, source)| source.clone())
}

/// What marks a named file as the same one later: when it was created and
/// how long it was. A finished task's output only grows, and Windows can
/// give a file made again under the same name its old creation time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileIdentity {
    created: Option<SystemTime>,
    len: u64,
}

impl FileIdentity {
    fn holds(self, now: Self) -> bool {
        self.created == now.created && now.len >= self.len
    }
}

/// The plain file at the absolute `path`, or none for anything else.
pub(crate) fn file_identity(path: &Path) -> Option<FileIdentity> {
    if !path.is_absolute() {
        return None;
    }
    let metadata = std::fs::symlink_metadata(path).ok()?;
    metadata.is_file().then(|| FileIdentity {
        created: metadata.created().ok(),
        len: metadata.len(),
    })
}

/// The bytes a read from `cursor` covers within a window of `size` bytes.
fn span(size: u64, cursor: u64) -> (u64, u64) {
    let floor = size.saturating_sub(TASK_WINDOW_BYTES);
    let start = cursor.clamp(floor, size);
    (start, (start + READ_BYTES as u64).min(size))
}

/// Text from `bytes`, which start at `start`; a character cut at the end is
/// left for the next read.
fn chunk(bytes: &[u8], start: u64, cursor: u64, size: u64, at_end: bool) -> OutputChunk {
    let keep = match std::str::from_utf8(bytes) {
        Ok(_) => bytes.len(),
        Err(error) if error.error_len().is_none() && !at_end => error.valid_up_to(),
        Err(_) => bytes.len(),
    };
    OutputChunk {
        text: String::from_utf8_lossy(&bytes[..keep]).into_owned(),
        start,
        next: start + keep as u64,
        dropped: start.saturating_sub(cursor),
        size,
    }
}

/// Reads from the file a harness named, failing closed when it is no
/// longer that plain file.
pub(crate) fn read_file(
    path: &Path,
    named: FileIdentity,
    cursor: u64,
) -> Result<OutputChunk, OutputReadError> {
    let now = file_identity(path).ok_or(OutputReadError::Changed)?;
    if !named.holds(now) {
        return Err(OutputReadError::Changed);
    }
    let mut file = std::fs::File::open(path).map_err(|_| OutputReadError::Changed)?;
    let size = file.metadata().map_err(|_| OutputReadError::Changed)?.len();
    let (start, end) = span(size, cursor);
    file.seek(SeekFrom::Start(start))
        .map_err(|_| OutputReadError::Changed)?;
    let mut bytes = Vec::with_capacity((end - start) as usize);
    file.take(end - start)
        .read_to_end(&mut bytes)
        .map_err(|_| OutputReadError::Changed)?;
    Ok(chunk(&bytes, start, cursor, size, end == size))
}

/// Reads from output Sage holds in full, such as a stored command row.
pub(crate) fn read_text(text: &str, cursor: u64) -> OutputChunk {
    let size = text.len() as u64;
    let (start, end) = span(size, cursor);
    chunk(
        &text.as_bytes()[start as usize..end as usize],
        start,
        cursor,
        size,
        end == size,
    )
}

#[cfg(test)]
#[path = "background_output_tests.rs"]
mod tests;

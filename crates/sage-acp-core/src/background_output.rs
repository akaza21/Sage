//! One background task's output, read a bounded tail at a time.
//!
//! Each adapter names where a task's output is, from what its harness
//! reported: Claude Code the `output_file` of the task's last notification,
//! Codex the command row Sage stored for the terminal's process. The WebView
//! names only a task; it never names a path. The registry is bounded and a
//! runtime forgets its sessions when it ends.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

use serde::Serialize;

const MAX_SESSIONS: usize = 64;
const MAX_TASKS_PER_SESSION: usize = 64;
const KEY_BYTES: usize = 512;

/// Where a task's output is, as its harness reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputSource {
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
pub struct OutputChunk {
    pub text: String,
    pub start: u64,
    pub next: u64,
    pub dropped: u64,
    pub size: u64,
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
pub fn remember(session: &str, task: &str, source: OutputSource) {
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
pub fn forget_session(session: &str) {
    registry().retain(|(id, _)| id != session);
}

pub fn source(session: &str, task: &str) -> Option<OutputSource> {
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
pub struct FileIdentity {
    created: Option<SystemTime>,
    len: u64,
}

/// The plain file at the absolute `path`, or none for anything else.
pub fn file_identity(path: &Path) -> Option<FileIdentity> {
    if !path.is_absolute() {
        return None;
    }
    let metadata = std::fs::symlink_metadata(path).ok()?;
    metadata.is_file().then(|| FileIdentity {
        created: metadata.created().ok(),
        len: metadata.len(),
    })
}

use std::{collections::BTreeMap, path::Path};

pub(crate) const MAX_TURN_WORKSPACE_CHANGES: usize = 300;
pub(crate) const CAPTURE_BUDGET_MILLIS: u64 = capture_budget_millis();

#[cfg(not(test))]
const fn capture_budget_millis() -> u64 {
    2_000
}

#[cfg(test)]
const fn capture_budget_millis() -> u64 {
    sage_test_support::test_wait::BUDGET.as_millis() as u64
}
pub(crate) const MAX_CONCURRENT_CAPTURES: usize = 4;
mod background;
mod capture;
mod edit_scope;
mod shell_classify;
pub use edit_scope::{TurnUntrackedEditScope, classify_edit_scope, turn_untracked_edit_scope};
mod directory;
mod history;
mod ledger;
mod terminal_capture;
pub use background::{
    cancel_background_capture, is_background_capture_active, publish_captured_baseline,
    spawn_background_capture,
};
pub use sage_acp_store::store::workspace_settle::{
    TurnWorkspaceChange, TurnWorkspaceChanges, TurnWorkspaceOperation,
};
pub const FAILED_BASELINE_JSON: &str = r#"{"captureFailed":true}"#;
pub const PENDING_BASELINE_JSON: &str = r#"{"capturePending":true}"#;
#[cfg(any(test, feature = "test-support"))]
pub use capture::capture;
#[cfg(test)]
pub(crate) use capture::capture_baseline;
pub use capture::{
    BaselineCapture, capture_after, capture_uncached_baseline, try_capture_cached_baseline,
};
pub(crate) use ledger::publish_baseline;
pub use ledger::{
    forget_unprepared, load, publish_baseline_failure, remember, remember_pending,
    turn_workspace_changes,
};
pub use sage_acp_store::store::workspace_settle::invalidate_active;
#[cfg(test)]
pub(crate) use sage_acp_store::store::workspace_settle::settle_terminal;
pub use terminal_capture::prepare_terminal;
#[cfg(test)]
pub(crate) use terminal_capture::test_support::freeze_session_for_test;
pub(crate) use terminal_capture::{discard_rejected_staging, needs_terminal_capture};

#[cfg(any(test, feature = "test-support"))]
pub fn capture_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Fingerprint {
    status: String,
    len: Option<u64>,
    modified_nanos: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceMark {
    root_identity: Option<[u8; 24]>,
    entries: BTreeMap<String, Fingerprint>,
    truncated: bool,
    #[serde(default)]
    head: Option<history::HeadMark>,
    #[serde(default)]
    committed: BTreeMap<String, TurnWorkspaceOperation>,
    #[serde(default)]
    terminal_presence: BTreeMap<String, bool>,
}

fn parse_mark(
    anchor: &directory::Directory,
    stdout: &[u8],
    stdout_truncated: bool,
) -> Option<WorkspaceMark> {
    let mut entries = BTreeMap::new();
    let mut truncated = stdout_truncated;
    for record in stdout.split(|byte| *byte == 0) {
        if record.len() < 4 || record[2] != b' ' {
            continue;
        }
        let Ok(path) = std::str::from_utf8(&record[3..]) else {
            continue;
        };
        if excluded_path(path) {
            continue;
        }
        if entries.len() == MAX_TURN_WORKSPACE_CHANGES {
            truncated = true;
            break;
        }
        let status = String::from_utf8_lossy(&record[..2]).into_owned();
        let entry = anchor.entry_status(Path::new(path))?;
        entries.insert(
            path.to_owned(),
            Fingerprint {
                status,
                len: entry.map(|entry| entry.len),
                modified_nanos: entry.and_then(|entry| entry.modified_nanos),
            },
        );
    }
    Some(WorkspaceMark {
        root_identity: anchor.identity(),
        entries,
        truncated,
        head: None,
        committed: BTreeMap::new(),
        terminal_presence: BTreeMap::new(),
    })
}

fn excluded_path(path: &str) -> bool {
    path.split('/')
        .any(|part| part.eq_ignore_ascii_case("node_modules") || part.eq_ignore_ascii_case(".git"))
}

pub fn diff_marks(before: &WorkspaceMark, after: &WorkspaceMark) -> TurnWorkspaceChanges {
    if before.root_identity != after.root_identity || before.root_identity.is_none() {
        return TurnWorkspaceChanges::untracked();
    }
    if before.truncated || after.truncated {
        return TurnWorkspaceChanges {
            truncated: true,
            ..TurnWorkspaceChanges::untracked()
        };
    }
    let mut changes = Vec::new();
    let mut truncated = before.truncated || after.truncated;
    let mut push = |relative_path: &str, operation| {
        if changes.len() == MAX_TURN_WORKSPACE_CHANGES {
            truncated = true;
        } else {
            changes.push(TurnWorkspaceChange {
                relative_path: relative_path.to_owned(),
                operation,
            });
        }
    };
    for (path, now) in &after.entries {
        if before.entries.get(path) == Some(now) {
            continue;
        }
        let operation = if now.len.is_none() || now.status.contains('D') {
            TurnWorkspaceOperation::Deleted
        } else if now.status == "??" || now.status.starts_with('A') {
            TurnWorkspaceOperation::Created
        } else {
            TurnWorkspaceOperation::Updated
        };
        push(path, operation);
    }
    for path in before.entries.keys() {
        if !after.entries.contains_key(path) {
            let operation = after
                .committed
                .get(path)
                .copied()
                .or_else(|| {
                    after.terminal_presence.get(path).map(|present| {
                        if *present {
                            TurnWorkspaceOperation::Updated
                        } else {
                            TurnWorkspaceOperation::Deleted
                        }
                    })
                })
                .unwrap_or(TurnWorkspaceOperation::Updated);
            push(path, operation);
        }
    }
    for (path, operation) in &after.committed {
        let reported = match after.entries.get(path) {
            Some(now) => before.entries.get(path) != Some(now),
            None => before.entries.contains_key(path),
        };
        if !reported {
            push(path, *operation);
        }
    }
    TurnWorkspaceChanges {
        tracked: true,
        truncated,
        changes,
    }
}

pub fn filter_touched_paths(
    mut result: TurnWorkspaceChanges,
    touched: &std::collections::HashSet<String>,
) -> TurnWorkspaceChanges {
    result.changes.retain(|change| {
        let normalized = change.relative_path.replace('\\', "/");
        touched.contains(&normalized)
    });
    result
}

#[cfg(test)]
#[path = "turn_workspace_tests.rs"]
mod tests;

use serde::{Deserialize, Serialize};

use super::{SafeResourceLocation, SafeText};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileChangeOperation {
    #[default]
    Updated,
    Created,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChangeFacts {
    pub resource: SafeResourceLocation,
    pub summary: SafeText<65536>,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub operation: FileChangeOperation,
}

impl FileChangeOperation {
    pub fn describe(self, location: &SafeResourceLocation) -> String {
        let verb = match self {
            Self::Created => "Created",
            Self::Updated => "Edited",
            Self::Deleted => "Deleted",
        };
        let display = location
            .named()
            .map(|resource| resource.relative_path.as_str())
            .filter(|path| path.len() <= 480 && !path.chars().any(char::is_control))
            .unwrap_or("file");
        format!("{verb} {display}")
    }
}

/// Added and deleted line counts between two whole-file texts, outside their
/// shared leading and trailing lines. Exact for one contiguous change, the
/// shape every single-hunk edit tool produces, and linear in the text size.
pub fn line_delta(old: &str, new: &str) -> (u64, u64) {
    let old: Vec<&str> = old.split_inclusive('\n').collect();
    let new: Vec<&str> = new.split_inclusive('\n').collect();
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (
        (new.len() - head - tail) as u64,
        (old.len() - head - tail) as u64,
    )
}

impl super::NormalizedPayload {
    /// Summary-only file change: no pair is retained. `truncated` marks an
    /// over-cap admission; legacy rows decode with `truncated == false` and
    /// render as typed unavailable, never fabricated text.
    pub fn file_summary_only(facts: FileChangeFacts, truncated: bool) -> Self {
        Self::FileChangeDiff {
            resource: facts.resource,
            summary: facts.summary,
            additions: facts.additions,
            deletions: facts.deletions,
            truncated,
            snapshot_revision: 0,
            old_bytes: 0,
            new_bytes: 0,
            content_digest: String::new(),
            pair_available: false,
            operation: facts.operation,
            by_command: false,
        }
    }

    /// Admitted pair metadata. The texts live as BLOBs in
    /// `acp_file_change_snapshots`; only lengths and digest stay inline.
    pub fn file_admitted(
        facts: FileChangeFacts,
        snapshot_revision: u64,
        side_bytes: (u64, u64),
        content_digest: String,
    ) -> Self {
        Self::FileChangeDiff {
            resource: facts.resource,
            summary: facts.summary,
            additions: facts.additions,
            deletions: facts.deletions,
            truncated: false,
            snapshot_revision,
            old_bytes: side_bytes.0,
            new_bytes: side_bytes.1,
            content_digest,
            pair_available: true,
            operation: facts.operation,
            by_command: false,
        }
    }

    pub fn found_by_command(mut self, found: bool) -> Self {
        if let Self::FileChangeDiff { by_command, .. } = &mut self {
            *by_command = found;
        }
        self
    }
}

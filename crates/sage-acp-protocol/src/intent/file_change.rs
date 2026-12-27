use sage_core::text::clip_utf8;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{SafeResourceLocation, SafeText};

const MAX_NAME_BYTES: usize = 255;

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
        let display = location
            .named()
            .map(|resource| resource.relative_path.as_str())
            .filter(|path| path.len() <= 480 && !path.chars().any(char::is_control))
            .unwrap_or("file");
        format!("{} {display}", self.verb())
    }

    /// The stored summary of a change at `path`. For a file outside the project it has the name
    /// without the folders, and a second line that only tells apart files of the same name.
    /// [`outside_file`] reads it, and a Sage that does not know this form ignores it.
    pub fn summary(self, location: &SafeResourceLocation, path: &str) -> String {
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/');
        let name = path.rsplit('/').next().unwrap_or_default();
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        let name = clip_utf8(name.trim(), MAX_NAME_BYTES);
        if location.named().is_some() || name.is_empty() {
            return self.describe(location);
        }
        let place = format!("{:x}", Sha256::digest(path));
        format!("{} {name}\n{}", self.verb(), &place[..16])
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Created => "Created",
            Self::Updated => "Edited",
            Self::Deleted => "Deleted",
        }
    }
}

/// The name of a file outside the project and the mark of its place.
pub fn outside_file(summary: &str) -> Option<(&str, &str)> {
    let (change, place) = summary.split_once('\n')?;
    Some((change.split_once(' ')?.1, place))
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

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
        let resource = match location {
            SafeResourceLocation::Resource { resource } => Some(resource),
            SafeResourceLocation::Unavailable {
                display_resource, ..
            } => display_resource.as_ref(),
        };
        let display = resource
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

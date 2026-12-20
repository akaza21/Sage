//! Pure `"Changes since your last review"` snapshot types and honest authorship classification.

use std::collections::{HashMap, HashSet};

use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Worst-case total excerpt footprint in `settings.db`: 32 x 512 KiB = 16 MiB.
pub const MAX_REVIEW_CHECKPOINTS: usize = 32;
pub const MAX_REVIEW_SNAPSHOT_FILES: usize = 300;
pub const MAX_REVIEW_SNAPSHOT_FILE_BYTES: usize = 32 * 1024;
pub const MAX_REVIEW_SNAPSHOT_TOTAL_BYTES: usize = 512 * 1024;
const MAX_ID_BYTES: usize = 512;
const MAX_HASH_BYTES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeAuthorship {
    Agent,
    User,
    Mixed,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSnapshotFileInput {
    pub resource: ResourceRef,
    pub content_sha256: Option<String>,
    pub excerpt: Option<String>,
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSnapshotFile {
    pub resource: ResourceRef,
    pub content_sha256: Option<String>,
    pub excerpt: Option<String>,
    pub deleted: bool,
    pub excerpt_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewCheckpoint {
    pub project_id: String,
    pub chat_id: String,
    pub checkpoint_seq: u64,
    pub last_turn_id: Option<String>,
    pub marked_at_ms: i64,
    pub files: Vec<ReviewSnapshotFile>,
    pub files_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkReviewedResult {
    pub checkpoint: ReviewCheckpoint,
    pub changed: bool,
}

/// One agent turn's before/after digest pair for a file edited since the last review checkpoint.
/// `turn_ordinal` orders pairs chronologically (ascending = oldest-first) regardless of whether
/// callers pass store rows newest-first or oldest-first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnFileEditPair {
    pub resource: ResourceRef,
    pub turn_id: String,
    #[serde(default)]
    pub turn_ordinal: u64,
    pub before_sha256: Option<String>,
    pub after_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentReviewFileState {
    pub resource: ResourceRef,
    pub exists: bool,
    pub content_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeSinceLastReview {
    pub resource: ResourceRef,
    pub authorship: ChangeAuthorship,
    pub checkpoint_sha256: Option<String>,
    pub current_sha256: Option<String>,
    pub checkpoint_excerpt: Option<String>,
    pub deleted_now: bool,
    pub created_since_review: bool,
    pub agent_turn_ids: Vec<String>,
}

pub fn content_sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Computes `"Changes since your last review"` against an optional `checkpoint` and classifies
/// each changed file's authorship honestly (`Agent` / `User` / `Mixed` / `Unknown`).
///
/// `turn_pairs_since_checkpoint` may be supplied in any order (including Sage's newest-first
/// store order): pairs for each file are stably sorted ascending by `turn_ordinal` (oldest-first)
/// before verifying the `checkpoint -> before -> after -> ... -> current` hash chain.
pub fn compute_changes_since_last_review(
    checkpoint: Option<&ReviewCheckpoint>,
    current_files: &[CurrentReviewFileState],
    turn_pairs_since_checkpoint: &[TurnFileEditPair],
) -> Vec<ChangeSinceLastReview> {
    let cp_by_res: HashMap<(&str, &str), &ReviewSnapshotFile> = checkpoint
        .map(|cp| {
            cp.files
                .iter()
                .map(|f| {
                    (
                        (
                            f.resource.root_id.as_str(),
                            f.resource.relative_path.as_str(),
                        ),
                        f,
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    let mut pairs_by_res: HashMap<(&str, &str), Vec<&TurnFileEditPair>> = HashMap::new();
    for pair in turn_pairs_since_checkpoint {
        pairs_by_res
            .entry((
                pair.resource.root_id.as_str(),
                pair.resource.relative_path.as_str(),
            ))
            .or_default()
            .push(pair);
    }
    for pairs in pairs_by_res.values_mut() {
        pairs.sort_by_key(|p| p.turn_ordinal);
    }

    let mut out = Vec::new();
    let mut seen: HashSet<(&str, &str)> = HashSet::with_capacity(current_files.len());
    for cur in current_files {
        let key = (
            cur.resource.root_id.as_str(),
            cur.resource.relative_path.as_str(),
        );
        if !seen.insert(key) {
            continue;
        }
        let cp_file = cp_by_res.get(&key).copied();
        let cur_sha = cur
            .exists
            .then_some(cur.content_sha256.as_deref())
            .flatten();
        let cp_exists = cp_file.is_some_and(|f| !f.deleted);
        let cp_sha = cp_file
            .filter(|f| !f.deleted)
            .and_then(|f| f.content_sha256.as_deref());

        if checkpoint.is_some() {
            if !cp_exists && !cur.exists {
                continue;
            }
            if cp_exists && cur.exists && cp_sha.is_some() && cp_sha == cur_sha {
                continue;
            }
        }

        let pairs = pairs_by_res.get(&key).map(Vec::as_slice).unwrap_or(&[]);
        let authorship = classify_authorship(
            checkpoint.is_some(),
            cp_exists,
            cp_sha,
            cur.exists,
            cur_sha,
            pairs,
        );
        let mut agent_turn_ids = Vec::new();
        for p in pairs {
            if !agent_turn_ids.iter().any(|id| id == &p.turn_id) {
                agent_turn_ids.push(p.turn_id.clone());
            }
        }
        out.push(ChangeSinceLastReview {
            resource: cur.resource.clone(),
            authorship,
            checkpoint_sha256: cp_sha.map(str::to_owned),
            current_sha256: cur_sha.map(str::to_owned),
            checkpoint_excerpt: cp_file.and_then(|f| f.excerpt.clone()),
            deleted_now: !cur.exists,
            created_since_review: checkpoint.is_some() && !cp_exists && cur.exists,
            agent_turn_ids,
        });
    }
    out
}

fn classify_authorship(
    has_checkpoint: bool,
    cp_exists: bool,
    cp_sha: Option<&str>,
    cur_exists: bool,
    cur_sha: Option<&str>,
    pairs: &[&TurnFileEditPair],
) -> ChangeAuthorship {
    let cur_known = !cur_exists || cur_sha.is_some();
    let baseline_known = has_checkpoint && (!cp_exists || cp_sha.is_some());

    if pairs.is_empty() {
        return if baseline_known && cur_known {
            ChangeAuthorship::User
        } else {
            ChangeAuthorship::Unknown
        };
    }

    let last_after = pairs.last().and_then(|p| p.after_sha256.as_deref());
    let post_agent_diverged = cur_known && last_after.is_some() && last_after != cur_sha;

    if !baseline_known || !cur_known {
        return if post_agent_diverged {
            ChangeAuthorship::Mixed
        } else {
            ChangeAuthorship::Unknown
        };
    }

    let first_before = pairs[0].before_sha256.as_deref();
    if cp_exists && first_before.is_none() {
        return if post_agent_diverged {
            ChangeAuthorship::Mixed
        } else {
            ChangeAuthorship::Unknown
        };
    }
    if cur_exists && last_after.is_none() {
        return ChangeAuthorship::Unknown;
    }

    let mut expected = cp_sha;
    for pair in pairs {
        if expected != pair.before_sha256.as_deref() {
            return ChangeAuthorship::Mixed;
        }
        expected = pair.after_sha256.as_deref();
    }
    if expected == cur_sha {
        ChangeAuthorship::Agent
    } else {
        ChangeAuthorship::Mixed
    }
}

pub(super) fn bound_excerpt(
    raw: Option<&str>,
    remaining_total: &mut usize,
) -> (Option<String>, bool) {
    let Some(text) = raw else {
        return (None, false);
    };
    if text.as_bytes().contains(&0) {
        return (None, true);
    }
    let cap = MAX_REVIEW_SNAPSHOT_FILE_BYTES.min(*remaining_total);
    if cap == 0 {
        return (None, !text.is_empty());
    }
    if text.len() <= cap {
        *remaining_total -= text.len();
        return (Some(text.to_owned()), false);
    }
    let mut end = cap;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    *remaining_total -= end;
    (Some(text[..end].to_owned()), true)
}

pub(super) fn validate_id(field: &str, value: &str) -> AppResult<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_ID_BYTES || trimmed.chars().any(char::is_control) {
        return Err(AppError::InvalidRequest(format!("invalid {field}")));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn validate_relative_path(value: &str) -> AppResult<String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_ID_BYTES
        || trimmed.starts_with('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(char::is_control)
        || trimmed.split('/').any(|seg| seg == ".." || seg.is_empty())
    {
        return Err(AppError::InvalidRequest("invalid relative_path".into()));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn validate_hash(value: &str) -> AppResult<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_HASH_BYTES || trimmed.chars().any(char::is_control)
    {
        return Err(AppError::InvalidRequest("invalid content_sha256".into()));
    }
    Ok(trimmed.to_owned())
}

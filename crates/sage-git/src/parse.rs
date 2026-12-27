use std::collections::HashMap;

use sage_core::error::{AppError, AppResult};

use sage_domain::{repository::FileChange, resource::ResourceRef};

/// Status change cap: per root, and across every root of a project (`AGENTS.md` Git changes 300).
pub const MAX_CHANGES: usize = 300;

pub(crate) type NumstatByPath = HashMap<String, (Option<u64>, Option<u64>)>;

pub(crate) struct ParsedStatus {
    pub(crate) branch: Option<String>,
    pub(crate) branch_oid: Option<String>,
    pub(crate) upstream: Option<String>,
    pub(crate) ahead: u64,
    pub(crate) behind: u64,
    pub(crate) changes: Vec<FileChange>,
    /// The change cap was hit or Git output was cut short.
    pub(crate) truncated: bool,
    /// More than `max_changes` exist: another change followed the full list.
    pub(crate) overflowed: bool,
    pub(crate) names_all: bool,
}

pub(crate) fn parse_status(
    root_id: &str,
    bytes: &[u8],
    output_truncated: bool,
    max_changes: usize,
) -> AppResult<ParsedStatus> {
    let bytes = complete_nul_records(bytes, output_truncated);
    let fields = bytes.split(|byte| *byte == 0).collect::<Vec<_>>();
    let mut branch_head = None;
    let mut branch_oid = None;
    let mut upstream = None;
    let mut ahead = 0_u64;
    let mut behind = 0_u64;
    let mut changes = Vec::new();
    let mut truncated = output_truncated;
    let mut overflowed = false;
    let mut names_all = true;
    let mut index = 0;

    while index < fields.len() {
        let raw_record = fields[index];
        index += 1;
        // A rename owns the next NUL field even when its new path cannot decode.
        let original_path = if raw_record.starts_with(b"2 ") {
            let original = fields.get(index).copied().unwrap_or_default();
            if original.is_empty() {
                if output_truncated {
                    truncated = true;
                    break;
                }
                return Err(AppError::Git("rename record is incomplete".into()));
            }
            index += 1;
            let Ok(original) = std::str::from_utf8(original) else {
                names_all = false;
                continue;
            };
            Some(original)
        } else {
            None
        };
        let record = match std::str::from_utf8(raw_record) {
            Ok(record) => record,
            // ResourceRef paths are strings: never invent a lossy file identity.
            Err(_) if !raw_record.starts_with(b"# ") => {
                names_all = false;
                continue;
            }
            Err(_) => return Err(AppError::Git("Git returned a non-UTF-8 header".into())),
        };
        if record.is_empty() {
            continue;
        }
        if let Some(value) = record.strip_prefix("# branch.oid ") {
            if value != "(initial)" {
                branch_oid = Some(value.to_owned());
            }
            continue;
        }
        if let Some(value) = record.strip_prefix("# branch.head ") {
            branch_head = Some(value.to_owned());
            continue;
        }
        if let Some(value) = record.strip_prefix("# branch.upstream ") {
            let trimmed = value.trim();
            if !trimmed.is_empty() && trimmed.len() <= 512 && !trimmed.chars().any(char::is_control)
            {
                upstream = Some(trimmed.to_owned());
            }
            continue;
        }
        if let Some(value) = record.strip_prefix("# branch.ab ") {
            let mut parts = value.split_whitespace();
            if let (Some(a), Some(b)) = (parts.next(), parts.next())
                && let (Some(a), Some(b)) = (a.strip_prefix('+'), b.strip_prefix('-'))
                && let (Ok(a), Ok(b)) = (a.parse::<u64>(), b.parse::<u64>())
            {
                ahead = a;
                behind = b;
            }
            continue;
        }
        if record.starts_with("# ") || record.starts_with("! ") {
            continue;
        }
        // Git outputs a trailing-slash `? dir/` entry when an untracked
        // directory is an embedded/nested repository (`--untracked-files=all`
        // stops at its `.git` boundary). Skip it here so root status does not
        // send a trailing-slash directory path into file-identity validation;
        // nested repositories are discovered and inspected independently.
        if record
            .strip_prefix("? ")
            .is_some_and(|path| path.ends_with('/'))
        {
            names_all = false;
            continue;
        }
        if changes.len() == max_changes {
            truncated = true;
            overflowed = true;
            let need = record_need(record);
            if need == Need::Other {
                continue;
            }
            let least_needed = changes
                .iter()
                .enumerate()
                .map(|(place, change)| (change_need(change), place))
                .max();
            let Some((_, place)) = least_needed.filter(|(least, _)| need < *least) else {
                continue;
            };
            changes.remove(place);
        }

        let change = if let Some(path) = record.strip_prefix("? ") {
            Some(FileChange {
                resource: resource(root_id, path),
                original_resource: None,
                index_status: "unchanged".into(),
                worktree_status: "untracked".into(),
                additions: None,
                deletions: None,
                blob_hash: None,
                by_command: false,
            })
        } else if record.starts_with("1 ") {
            parse_ordinary_change(root_id, record)?
        } else if let Some(original_path) = original_path {
            parse_renamed_change(root_id, record, original_path)?
        } else if record.starts_with("u ") {
            parse_unmerged_change(root_id, record)?
        } else {
            None
        };

        if let Some(change) = change {
            changes.push(change);
        }
    }

    let branch = match branch_head.as_deref() {
        Some("(detached)") => Some(match branch_oid.as_deref() {
            Some(oid) => format!("{} (detached)", &oid[..oid.len().min(8)]),
            None => "HEAD (detached)".into(),
        }),
        Some(head) => Some(head.into()),
        None => None,
    };
    Ok(ParsedStatus {
        branch,
        branch_oid,
        upstream,
        ahead,
        behind,
        changes,
        truncated,
        overflowed,
        names_all,
    })
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Need {
    Conflict,
    Staged,
    Other,
}

pub(crate) fn change_need(change: &FileChange) -> Need {
    if is_conflicted(change) {
        Need::Conflict
    } else if change.index_status != "unchanged" {
        Need::Staged
    } else {
        Need::Other
    }
}

fn record_need(record: &str) -> Need {
    match record.as_bytes() {
        [b'u', ..] => Need::Conflict,
        [b'1' | b'2', b' ', index, ..] if *index != b'.' => Need::Staged,
        _ => Need::Other,
    }
}

pub(crate) fn is_conflicted(change: &FileChange) -> bool {
    change.index_status == "conflicted" || change.worktree_status == "conflicted"
}

fn parse_ordinary_change(root_id: &str, record: &str) -> AppResult<Option<FileChange>> {
    let parts = record.splitn(9, ' ').collect::<Vec<_>>();
    if parts.len() != 9 {
        return Err(AppError::Git("ordinary status record is malformed".into()));
    }
    let blob_hash = Some(format!("{}:{}", parts[6], parts[7]));
    Ok(Some(change_from_xy(
        root_id, parts[8], None, parts[1], blob_hash,
    )?))
}

fn parse_renamed_change(
    root_id: &str,
    record: &str,
    original_path: &str,
) -> AppResult<Option<FileChange>> {
    let parts = record.splitn(10, ' ').collect::<Vec<_>>();
    if parts.len() != 10 {
        return Err(AppError::Git("rename status record is malformed".into()));
    }
    let blob_hash = Some(format!("{}:{}", parts[6], parts[7]));
    Ok(Some(change_from_xy(
        root_id,
        parts[9],
        Some(original_path.into()),
        parts[1],
        blob_hash,
    )?))
}

fn parse_unmerged_change(root_id: &str, record: &str) -> AppResult<Option<FileChange>> {
    let parts = record.splitn(11, ' ').collect::<Vec<_>>();
    if parts.len() != 11 {
        return Err(AppError::Git("unmerged status record is malformed".into()));
    }
    Ok(Some(FileChange {
        resource: resource(root_id, parts[10]),
        original_resource: None,
        index_status: "conflicted".into(),
        worktree_status: "conflicted".into(),
        additions: None,
        deletions: None,
        blob_hash: Some(format!("{}:{}:{}", parts[7], parts[8], parts[9])),
        by_command: false,
    }))
}

fn change_from_xy(
    root_id: &str,
    path: &str,
    original_path: Option<String>,
    xy: &str,
    blob_hash: Option<String>,
) -> AppResult<FileChange> {
    let mut codes = xy.chars();
    let index = codes
        .next()
        .ok_or_else(|| AppError::Git("status record has no index state".into()))?;
    let worktree = codes
        .next()
        .ok_or_else(|| AppError::Git("status record has no worktree state".into()))?;
    Ok(FileChange {
        resource: resource(root_id, path),
        original_resource: original_path.map(|path| resource(root_id, &path)),
        index_status: status_name(index).into(),
        worktree_status: status_name(worktree).into(),
        additions: None,
        deletions: None,
        blob_hash,
        by_command: false,
    })
}

fn status_name(code: char) -> &'static str {
    match code {
        '.' | ' ' => "unchanged",
        'M' => "modified",
        'T' => "typeChanged",
        'A' => "added",
        'D' => "deleted",
        'R' => "renamed",
        'C' => "copied",
        'U' => "conflicted",
        '?' => "untracked",
        _ => "unknown",
    }
}

pub(crate) fn merge_numstat(
    stats: &mut NumstatByPath,
    bytes: &[u8],
    output_truncated: bool,
) -> AppResult<bool> {
    let bytes = complete_nul_records(bytes, output_truncated);
    let fields = bytes.split(|byte| *byte == 0).collect::<Vec<_>>();
    let mut index = 0;
    while index < fields.len() {
        let raw_record = fields[index];
        index += 1;
        let Ok(record) = std::str::from_utf8(raw_record) else {
            continue;
        };
        if record.is_empty() {
            continue;
        }
        let mut parts = record.splitn(3, '\t');
        let additions = parse_count(parts.next());
        let deletions = parse_count(parts.next());
        let mut path = parts.next().unwrap_or_default();
        if path.is_empty() {
            let new_path = fields.get(index + 1).copied().unwrap_or_default();
            if new_path.is_empty() {
                if output_truncated {
                    return Ok(true);
                }
                return Err(AppError::Git("rename numstat record is incomplete".into()));
            }
            let original_path = fields[index];
            index += 2;
            let (Ok(_), Ok(new_path)) = (
                std::str::from_utf8(original_path),
                std::str::from_utf8(new_path),
            ) else {
                continue;
            };
            path = new_path;
        }
        if path.is_empty() {
            continue;
        }
        let current = stats.entry(path.into()).or_insert((Some(0), Some(0)));
        current.0 = add_optional(current.0, additions);
        current.1 = add_optional(current.1, deletions);
    }
    Ok(output_truncated)
}

pub(crate) fn trim_trailing_newlines(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &bytes[..end]
}

pub(crate) fn require_nul_records<'a>(
    bytes: &'a [u8],
    output_truncated: bool,
    list: &str,
) -> AppResult<&'a [u8]> {
    if !output_truncated && !bytes.is_empty() && !bytes.ends_with(&[0]) {
        return Err(AppError::Git(format!(
            "Git {list} list record is incomplete"
        )));
    }
    Ok(complete_nul_records(bytes, output_truncated))
}

fn complete_nul_records(bytes: &[u8], output_truncated: bool) -> &[u8] {
    if !output_truncated {
        return bytes;
    }
    bytes
        .iter()
        .rposition(|byte| *byte == 0)
        .map_or(&[], |last| &bytes[..=last])
}

fn parse_count(value: Option<&str>) -> Option<u64> {
    value.and_then(|value| value.parse().ok())
}

fn add_optional(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    left.zip(right).map(|(left, right)| left + right)
}

fn resource(root_id: &str, relative_path: &str) -> ResourceRef {
    ResourceRef {
        root_id: root_id.into(),
        relative_path: relative_path.into(),
    }
}

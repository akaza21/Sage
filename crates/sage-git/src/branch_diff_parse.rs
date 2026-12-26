use std::collections::HashMap;

use sage_core::error::{AppError, AppResult};
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_workspace::Workspace;

use crate::parse::{MAX_CHANGES, merge_numstat};
use crate::{run_git, status_cache};

const MAX_REF_BYTES: usize = 255;
pub(crate) const MAX_NAME_STATUS_BYTES: usize = 2 * 1024 * 1024;
const MAX_NUMSTAT_BYTES: usize = 2 * 1024 * 1024;

/// The tracked files that `git diff` lists for `diff_target`, with their line counts.
pub(crate) async fn collect_tracked_entries(
    workspace: &Workspace,
    diff_target: &str,
    resource_of: impl Fn(&str) -> Option<ResourceRef>,
) -> AppResult<(Vec<FileChange>, bool)> {
    let ns_args = [
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--name-status",
        "-z",
        diff_target,
        "--",
    ];
    let num_args = [
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--numstat",
        "-z",
        diff_target,
        "--",
    ];

    let (ns_res, num_res, ref_stamp) = tokio::join!(
        run_git(workspace.root(), &ns_args, MAX_NAME_STATUS_BYTES),
        run_git(workspace.root(), &num_args, MAX_NUMSTAT_BYTES),
        status_cache::current_ref_stamp(workspace.root()),
    );

    let ns_out = ns_res?;
    crate::ensure_success(&ns_out)?;
    let renames = parse_renames(&ns_out.stdout, ns_out.stdout_truncated);
    status_cache::put_branch_renames(
        workspace.root(),
        ref_stamp,
        diff_target.to_owned(),
        !ns_out.stdout_truncated,
        renames,
    );
    let (mut changes, truncated) =
        parse_name_status(resource_of, &ns_out.stdout, ns_out.stdout_truncated)?;

    let mut stats: HashMap<String, (Option<u64>, Option<u64>)> = HashMap::new();
    if let Ok(num_out) = num_res
        && num_out.status.success()
    {
        let _ = merge_numstat(&mut stats, &num_out.stdout, num_out.stdout_truncated);
    }

    for ch in &mut changes {
        if let Some(&(adds, dels)) = stats.get(&ch.resource.relative_path) {
            ch.additions = adds;
            ch.deletions = dels;
        }
    }
    Ok((changes, truncated))
}

pub(crate) fn parse_renames(bytes: &[u8], output_truncated: bool) -> HashMap<String, String> {
    let fields: Vec<&[u8]> = complete_nul(bytes, output_truncated)
        .split(|&b| b == 0)
        .collect();
    let mut renames = HashMap::new();
    let mut i = 0;
    while i < fields.len() {
        let code = fields[i];
        i += 1;
        if code.is_empty() {
            continue;
        }
        if code.starts_with(b"R") || code.starts_with(b"C") {
            let (Some(&old), Some(&new)) = (fields.get(i), fields.get(i + 1)) else {
                break;
            };
            i += 2;
            if code.starts_with(b"R")
                && let (Ok(old), Ok(new)) = (std::str::from_utf8(old), std::str::from_utf8(new))
            {
                renames.insert(new.to_owned(), old.to_owned());
            }
        } else {
            if i >= fields.len() {
                break;
            }
            i += 1;
        }
    }
    renames
}

pub(crate) fn parse_name_status(
    resource_of: impl Fn(&str) -> Option<ResourceRef>,
    bytes: &[u8],
    output_truncated: bool,
) -> AppResult<(Vec<FileChange>, bool)> {
    let bytes = complete_nul(bytes, output_truncated);
    let fields: Vec<&[u8]> = bytes.split(|&b| b == 0).collect();
    let mut changes = Vec::new();
    let mut truncated = output_truncated;
    let mut i = 0;
    while i < fields.len() {
        let code_raw = fields[i];
        i += 1;
        if code_raw.is_empty() {
            continue;
        }
        let Ok(code) = std::str::from_utf8(code_raw) else {
            return Err(AppError::Git("non-UTF-8 diff status code".into()));
        };
        let is_pair = code.starts_with('R') || code.starts_with('C');
        let (orig_opt, path_raw) = if is_pair {
            let (Some(&old), Some(&new)) = (fields.get(i), fields.get(i + 1)) else {
                truncated = true;
                break;
            };
            i += 2;
            (Some(old), new)
        } else {
            let Some(&p) = fields.get(i) else {
                truncated = true;
                break;
            };
            i += 1;
            (None, p)
        };
        let Ok(path) = std::str::from_utf8(path_raw) else {
            continue;
        };
        let Some(resource) = resource_of(path) else {
            continue;
        };
        let original_resource = orig_opt
            .and_then(|o| std::str::from_utf8(o).ok())
            .and_then(&resource_of);
        if changes.len() >= MAX_CHANGES {
            truncated = true;
            break;
        }
        changes.push(FileChange {
            resource,
            original_resource,
            index_status: "unchanged".into(),
            worktree_status: status_word(code).into(),
            additions: None,
            deletions: None,
            blob_hash: None,
            by_command: false,
        });
    }
    Ok((changes, truncated))
}

fn status_word(code: &str) -> &'static str {
    match code.as_bytes().first().copied() {
        Some(b'A') => "added",
        Some(b'D') => "deleted",
        Some(b'R') => "renamed",
        Some(b'C') => "copied",
        Some(b'T') => "typeChanged",
        Some(b'U') => "conflicted",
        _ => "modified",
    }
}

fn complete_nul(bytes: &[u8], output_truncated: bool) -> &[u8] {
    if !output_truncated {
        return bytes;
    }
    bytes
        .iter()
        .rposition(|&b| b == 0)
        .map_or(&[], |pos| &bytes[..=pos])
}

pub(crate) fn valid_ref_arg(value: &str) -> bool {
    if value.is_empty() || value.len() > MAX_REF_BYTES {
        return false;
    }
    if value.starts_with(['-', '/']) || value.ends_with(['/', '.']) {
        return false;
    }
    if value.contains("..") || value.contains("@{") || value.contains('\\') || value.contains("//")
    {
        return false;
    }
    !value
        .chars()
        .any(|c| c.is_control() || c.is_ascii_whitespace() || "~^:?*[".contains(c))
}

/// What `head` changed since it left `base`, as one argument for `git diff`.
pub(crate) fn since_base(base: &str, head: &str) -> AppResult<String> {
    if !valid_ref_arg(base) || !valid_ref_arg(head) {
        return Err(AppError::InvalidRequest("this is not a branch name".into()));
    }
    Ok(format!("{base}...{head}"))
}

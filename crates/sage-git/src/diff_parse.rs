use std::io::Read as _;

use sage_core::error::{AppError, AppResult};
use sage_domain::{
    editor::{DiffHunk, DiffLine, DiffWindow, FileDiff},
    repository::FileChange,
    resource::ResourceRef,
};
use sage_workspace::{Workspace, open_workspace_text_file};

use crate::parse::NumstatByPath;

pub const MAX_DIFF_LINES: usize = 16_000;
pub(crate) const MAX_DIFF_BYTES: usize = 10 * 1024 * 1024;
const MAX_COUNTED_NEW_FILES: usize = 200;
const MAX_SINGLE_UNTRACKED_BYTES: u64 = 512 * 1024;
const BINARY_SNIFF_BYTES: usize = 8_192;

pub(crate) fn read_untracked_diff_prefix(
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<(String, bool, bool)> {
    let file = open_workspace_text_file(
        workspace.root(),
        workspace.root_identity(),
        &resource.relative_path,
        None,
    )?;
    let mut bytes = Vec::new();
    file.take(MAX_DIFF_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let truncated = bytes.len() > MAX_DIFF_BYTES;
    if truncated {
        bytes.truncate(MAX_DIFF_BYTES);
    }
    if bytes.iter().take(BINARY_SNIFF_BYTES).any(|&b| b == 0) {
        return Ok((String::new(), true, truncated));
    }
    let content = if truncated {
        let mut end = bytes.len();
        while end > 0 && std::str::from_utf8(&bytes[..end]).is_err() && bytes.len() - end < 4 {
            end -= 1;
        }
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Ok((content, false, truncated))
}

pub(crate) async fn untracked_line_counts(
    workspace: Workspace,
    changes: Vec<FileChange>,
) -> NumstatByPath {
    let count = move || {
        let mut sized: Vec<(u64, &FileChange)> = changes
            .iter()
            .filter(|c| c.worktree_status == "untracked")
            .filter_map(|c| {
                let path = workspace.root().join(&c.resource.relative_path);
                let size = std::fs::metadata(path).ok()?.len();
                (size <= MAX_SINGLE_UNTRACKED_BYTES).then_some((size, c))
            })
            .collect();
        sized.sort_by(|(a_sz, a), (b_sz, b)| {
            a_sz.cmp(b_sz)
                .then_with(|| a.resource.relative_path.cmp(&b.resource.relative_path))
        });
        let mut bytes_left = MAX_DIFF_BYTES as u64;
        sized
            .into_iter()
            .take(MAX_COUNTED_NEW_FILES)
            .filter_map(|(size, change)| {
                bytes_left = bytes_left.checked_sub(size)?;
                let (content, is_binary, _) =
                    read_untracked_diff_prefix(&workspace, &change.resource).ok()?;
                let lines = content.lines().count() as u64;
                (!is_binary).then(|| {
                    (
                        change.resource.relative_path.clone(),
                        (Some(lines), Some(0)),
                    )
                })
            })
            .collect()
    };
    tokio::task::spawn_blocking(count).await.unwrap_or_default()
}

pub(crate) async fn exceeds_whole_diff_budget(
    workspace: &Workspace,
    resource: &ResourceRef,
) -> bool {
    let path = workspace.root().join(&resource.relative_path);
    tokio::task::spawn_blocking(move || {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        if meta.len() > MAX_DIFF_BYTES as u64 {
            return true;
        }
        let Ok(mut file) = std::fs::File::open(&path) else {
            return false;
        };
        let mut buf = [0_u8; 16 * 1024];
        let mut lines = 0_usize;
        loop {
            match file.read(&mut buf) {
                Ok(0) => return false,
                Ok(n) => {
                    lines += buf[..n].iter().filter(|&&b| b == b'\n').count();
                    if lines > MAX_DIFF_LINES {
                        return true;
                    }
                }
                Err(_) => return false,
            }
        }
    })
    .await
    .unwrap_or(false)
}

pub(crate) fn parse_unified_diff(
    resource: &ResourceRef,
    raw: &str,
    output_truncated: bool,
) -> AppResult<FileDiff> {
    parse_unified_diff_window(resource, raw, output_truncated, 0, MAX_DIFF_LINES)
        .map(|window| window.diff)
}

pub(crate) fn parse_unified_diff_window(
    resource: &ResourceRef,
    raw: &str,
    output_truncated: bool,
    start_line: usize,
    max_lines: usize,
) -> AppResult<DiffWindow> {
    let mut hunks = Vec::new();
    let mut current: Option<DiffHunk> = None;
    let mut old_line = 0;
    let mut new_line = 0;
    let mut line_count = 0;
    let mut truncated = output_truncated;
    let binary = raw.lines().any(|line| line.starts_with("Binary files "));
    let window_limit = max_lines.min(MAX_DIFF_LINES);
    let window_end = start_line.saturating_add(window_limit).min(MAX_DIFF_LINES);

    for line in raw.lines() {
        if let Some(header) = line.strip_prefix("@@ ") {
            if let Some(hunk) = current.take()
                && !hunk.lines.is_empty()
            {
                hunks.push(hunk);
            }
            let (old_start, new_start) = parse_hunk_starts(header)?;
            old_line = old_start;
            new_line = new_start;
            current = Some(DiffHunk {
                header: format!("@@ {header}"),
                lines: Vec::new(),
            });
            continue;
        }
        let Some(hunk) = &mut current else {
            continue;
        };
        if line_count == MAX_DIFF_LINES {
            truncated = true;
            break;
        }

        let (kind, old_number, new_number, text) = if let Some(text) = line.strip_prefix('+') {
            let number = new_line;
            new_line += 1;
            ("added", None, Some(number), text)
        } else if let Some(text) = line.strip_prefix('-') {
            let number = old_line;
            old_line += 1;
            ("removed", Some(number), None, text)
        } else if let Some(text) = line.strip_prefix(' ') {
            let old_number = old_line;
            let new_number = new_line;
            old_line += 1;
            new_line += 1;
            ("context", Some(old_number), Some(new_number), text)
        } else {
            ("meta", None, None, line)
        };
        if line_count >= start_line && line_count < window_end {
            hunk.lines.push(DiffLine {
                kind: kind.into(),
                old_line: old_number,
                new_line: new_number,
                text: text.into(),
            });
        }
        line_count += 1;
    }
    if let Some(hunk) = current
        && !hunk.lines.is_empty()
    {
        hunks.push(hunk);
    }

    let next_line = (window_end < line_count).then_some(window_end);
    Ok(DiffWindow {
        diff: FileDiff {
            resource: resource.clone(),
            hunks,
            binary,
            truncated,
        },
        start_line: start_line.min(line_count),
        total_lines: line_count,
        next_line,
    })
}

fn parse_hunk_starts(header: &str) -> AppResult<(u32, u32)> {
    let mut parts = header.split_whitespace();
    let old = parts
        .next()
        .and_then(|value| value.strip_prefix('-'))
        .and_then(|value| value.split(',').next())
        .and_then(|value| value.parse().ok());
    let new = parts
        .next()
        .and_then(|value| value.strip_prefix('+'))
        .and_then(|value| value.split(',').next())
        .and_then(|value| value.parse().ok());
    old.zip(new)
        .ok_or_else(|| AppError::Git("diff hunk header is malformed".into()))
}

pub(crate) fn added_file_diff(
    resource: ResourceRef,
    content: &str,
    content_truncated: bool,
) -> FileDiff {
    added_file_diff_window(resource, content, content_truncated, 0, MAX_DIFF_LINES).diff
}

pub(crate) fn added_file_diff_window(
    resource: ResourceRef,
    content: &str,
    content_truncated: bool,
    start_line: usize,
    max_lines: usize,
) -> DiffWindow {
    let mut total_lines = 0usize;
    let mut overflowed = false;
    let window_limit = max_lines.min(MAX_DIFF_LINES);
    let window_end = start_line.saturating_add(window_limit).min(MAX_DIFF_LINES);
    let mut lines = Vec::new();
    for (index, text) in content.lines().enumerate() {
        if index >= MAX_DIFF_LINES {
            overflowed = true;
            break;
        }
        total_lines += 1;
        if index >= start_line && index < window_end {
            lines.push(DiffLine {
                kind: "added".into(),
                old_line: None,
                new_line: Some(index as u32 + 1),
                text: text.into(),
            });
        }
    }
    let clamped_start = start_line.min(total_lines);
    let header_start = if total_lines == 0 {
        1
    } else {
        clamped_start + 1
    };
    let hunks = if clamped_start == 0 || !lines.is_empty() {
        vec![DiffHunk {
            header: format!("@@ -0,0 +{header_start},{} @@", lines.len()),
            lines,
        }]
    } else {
        Vec::new()
    };
    let next_line = (window_end < total_lines).then_some(window_end);
    DiffWindow {
        diff: FileDiff {
            resource,
            hunks,
            binary: false,
            truncated: content_truncated || overflowed,
        },
        start_line: clamped_start,
        total_lines,
        next_line,
    }
}

use sage_core::error::{AppError, AppResult};
use sage_domain::{
    editor::{DiffHunk, DiffLine, DiffWindow, FileDiff},
    resource::ResourceRef,
};

pub const MAX_DIFF_LINES: usize = 16_000;
pub const DEFAULT_DIFF_WINDOW_LINES: usize = 2_000;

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

#[cfg(test)]
mod tests {
    use super::*;

    fn test_resource() -> ResourceRef {
        ResourceRef {
            root_id: "root-test".into(),
            relative_path: "src/large.rs".into(),
        }
    }

    #[test]
    fn parses_unified_diff_into_numbered_lines() {
        let raw = concat!(
            "diff --git a/src/main.rs b/src/main.rs\n",
            "--- a/src/main.rs\n",
            "+++ b/src/main.rs\n",
            "@@ -1,2 +1,2 @@\n",
            "-fn old() {}\n",
            "+fn new() {}\n",
            " context\n",
        );
        let diff = parse_unified_diff(
            &ResourceRef {
                root_id: "root-test".into(),
                relative_path: "src/main.rs".into(),
            },
            raw,
            false,
        )
        .unwrap();

        assert_eq!(diff.hunks.len(), 1);
        assert_eq!(diff.hunks[0].lines[0].old_line, Some(1));
        assert_eq!(diff.hunks[0].lines[1].new_line, Some(1));
        assert_eq!(diff.hunks[0].lines[2].new_line, Some(2));
    }

    #[test]
    fn parses_unified_diff_beyond_1200_lines_and_pages_cleanly() {
        let mut raw =
            String::from("diff --git a/src/large.rs b/src/large.rs\n@@ -1,2500 +1,2500 @@\n");
        for i in 1..=2500 {
            raw.push_str(&format!("+line {i}\n"));
        }
        let full = parse_unified_diff(&test_resource(), &raw, false).unwrap();
        assert!(!full.truncated);
        assert_eq!(full.hunks[0].lines.len(), 2500);
        assert_eq!(full.hunks[0].lines[2499].new_line, Some(2500));

        let page1 = parse_unified_diff_window(&test_resource(), &raw, false, 0, 1000).unwrap();
        assert_eq!(page1.total_lines, 2500);
        assert_eq!(page1.next_line, Some(1000));
        assert_eq!(page1.diff.hunks[0].lines.len(), 1000);
        assert_eq!(page1.diff.hunks[0].lines[0].new_line, Some(1));

        let page2 = parse_unified_diff_window(&test_resource(), &raw, false, 1000, 1000).unwrap();
        assert_eq!(page2.start_line, 1000);
        assert_eq!(page2.next_line, Some(2000));
        assert_eq!(page2.diff.hunks[0].lines.len(), 1000);
        assert_eq!(page2.diff.hunks[0].lines[0].new_line, Some(1001));

        let page3 = parse_unified_diff_window(&test_resource(), &raw, false, 2000, 1000).unwrap();
        assert_eq!(page3.next_line, None);
        assert_eq!(page3.diff.hunks[0].lines.len(), 500);
        assert_eq!(page3.diff.hunks[0].lines[499].new_line, Some(2500));
    }

    #[test]
    fn caps_unified_and_added_diffs_at_max_diff_lines() {
        let mut raw = String::from("@@ -1,1 +1,16050 @@\n");
        for i in 1..=16_050 {
            raw.push_str(&format!("+l{i}\n"));
        }
        let full = parse_unified_diff(&test_resource(), &raw, false).unwrap();
        assert!(full.truncated);
        assert_eq!(full.hunks[0].lines.len(), MAX_DIFF_LINES);

        let added_content = "row\n".repeat(MAX_DIFF_LINES + 5);
        let added = added_file_diff(test_resource(), &added_content, false);
        assert!(added.truncated);
        assert_eq!(added.hunks[0].lines.len(), MAX_DIFF_LINES);
    }
}

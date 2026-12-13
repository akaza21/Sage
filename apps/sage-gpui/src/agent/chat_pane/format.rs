//! Pure transcript formatting & grouping helpers: work durations, 6-line prompt clamping,
//! relative timestamps, and adjacent tool-call family grouping.

use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_store::{
    FileChangeProjection, FileOperation, ItemContent, ItemProjection, ToolPresentation,
};

const MAX_COLLAPSED_PROMPT_LINES: usize = 6;
const MAX_COLLAPSED_PROMPT_CHARS: usize = 420;
const MAX_TURN_FILE_CHANGES: usize = 32;

/// Formats elapsed milliseconds as `"Xs"` or `"Xm Ys"`; returns `None` when `< 1s` or invalid.
pub fn format_work_duration(started_ms: i64, ended_ms: i64) -> Option<String> {
    let delta_secs = ended_ms.checked_sub(started_ms)? / 1000;
    if delta_secs <= 0 {
        return None;
    }
    let mins = delta_secs / 60;
    let secs = delta_secs % 60;
    if mins > 0 {
        Some(format!("{mins}m {secs}s"))
    } else {
        Some(format!("{secs}s"))
    }
}

/// Formats an epoch millisecond timestamp relative to now (`"Just now"`, `"3m ago"`, etc.).
pub fn format_relative_clock(ts_ms: i64) -> String {
    if ts_ms <= 0 {
        return String::new();
    }
    let now = sage_core::time::now_millis();
    let secs = (now.saturating_sub(ts_ms)) / 1000;
    if secs < 60 {
        "Just now".to_owned()
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

/// Clamps long user prompts to at most 6 lines / 420 chars for collapsed bubble display.
pub fn clamp_prompt_preview(text: &str) -> (String, bool) {
    let mut lines = Vec::new();
    let mut total_chars = 0usize;
    let mut clamped = false;
    for (idx, line) in text.lines().enumerate() {
        if idx >= MAX_COLLAPSED_PROMPT_LINES {
            clamped = true;
            break;
        }
        let remaining = MAX_COLLAPSED_PROMPT_CHARS.saturating_sub(total_chars);
        let line_chars = line.chars().count();
        if line_chars > remaining {
            let cut: String = line.chars().take(remaining).collect();
            lines.push(format!("{}…", cut.trim_end()));
            clamped = true;
            break;
        }
        lines.push(line.to_owned());
        total_chars += line_chars + 1;
    }
    if clamped {
        (lines.join("\n"), true)
    } else {
        (text.to_owned(), false)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolFamily {
    Edited,
    Explored,
    Web,
    Shell,
    Subagents,
    Mcp,
    Other,
}

impl ToolFamily {
    pub fn group_label(self, count: usize) -> String {
        match self {
            Self::Edited => {
                if count == 1 {
                    "Edited 1 file".to_owned()
                } else {
                    format!("Edited {count} files")
                }
            }
            Self::Explored => {
                if count == 1 {
                    "Explored 1 file".to_owned()
                } else {
                    format!("Explored {count} files")
                }
            }
            Self::Web => {
                if count == 1 {
                    "Searched the web".to_owned()
                } else {
                    format!("Searched the web ({count})")
                }
            }
            Self::Shell => {
                if count == 1 {
                    "Ran 1 command".to_owned()
                } else {
                    format!("Ran {count} commands")
                }
            }
            Self::Subagents => {
                if count == 1 {
                    "Ran 1 subagent".to_owned()
                } else {
                    format!("Ran {count} subagents")
                }
            }
            Self::Mcp => {
                if count == 1 {
                    "Called 1 MCP tool".to_owned()
                } else {
                    format!("Called {count} MCP tools")
                }
            }
            Self::Other => {
                if count == 1 {
                    "Ran 1 tool".to_owned()
                } else {
                    format!("Ran {count} tools")
                }
            }
        }
    }
}

pub use super::tool_detail::{extract_file_target_hint, format_file_tool_display};

/// Returns `true` when a tool label denotes an MCP tool call (including legacy `Execute`
/// projections whose title starts with `MCP Tool `, `mcp:`, or `mcp/`).
pub fn is_mcp_tool_label(label: &str) -> bool {
    let trimmed = label.trim();
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("mcp tool ")
        || lower.starts_with("mcp:")
        || lower.starts_with("mcp/")
        || lower == "mcp tool"
}

/// Strips a redundant leading `"MCP Tool "` prefix (case-insensitive) from an MCP tool label.
pub fn strip_mcp_prefix(label: &str) -> &str {
    let trimmed = label.trim();
    if trimmed.len() >= 9 && trimmed[..9].eq_ignore_ascii_case("mcp tool ") {
        let rest = trimmed[9..].trim();
        if !rest.is_empty() {
            return rest;
        }
    }
    trimmed
}

/// Formats a single-line header for a shell or MCP-classified `Execute` tool call.
/// Returns `(display_line, is_multiline)`. Never prepends `$ ` for MCP tools.
pub fn format_shell_header_line(label: &str, is_mcp: bool) -> (String, bool) {
    let mut lines = label.lines().map(str::trim).filter(|l| !l.is_empty());
    if is_mcp {
        match (lines.next(), lines.next()) {
            (Some(first), Some(_)) => (format!("{} …", strip_mcp_prefix(first)), true),
            (Some(first), None) => (strip_mcp_prefix(first).to_owned(), false),
            (None, _) => ("MCP tool".to_owned(), false),
        }
    } else {
        match (lines.next(), lines.next()) {
            (Some(first), Some(_)) => {
                let cmd = first.strip_prefix("$ ").unwrap_or(first);
                (format!("$ {cmd} …"), true)
            }
            (Some(first), None) => {
                let cmd = first.strip_prefix("$ ").unwrap_or(first);
                (format!("$ {cmd}"), false)
            }
            (None, _) => ("$ (command)".to_owned(), false),
        }
    }
}

pub fn tool_family(p: &ToolPresentation) -> ToolFamily {
    match p {
        ToolPresentation::Edit { .. }
        | ToolPresentation::Delete { .. }
        | ToolPresentation::Move { .. } => ToolFamily::Edited,
        ToolPresentation::Read { .. }
        | ToolPresentation::Search { .. }
        | ToolPresentation::ImageView { .. } => ToolFamily::Explored,
        ToolPresentation::WebSearch { .. } | ToolPresentation::Fetch { .. } => ToolFamily::Web,
        ToolPresentation::Execute { label, .. } if is_mcp_tool_label(label.as_str()) => {
            ToolFamily::Mcp
        }
        ToolPresentation::Execute { .. } => ToolFamily::Shell,
        ToolPresentation::Subagent { .. } => ToolFamily::Subagents,
        ToolPresentation::Mcp { .. } => ToolFamily::Mcp,
        ToolPresentation::Other { label, .. } if is_mcp_tool_label(label.as_str()) => {
            ToolFamily::Mcp
        }
        ToolPresentation::Think { .. }
        | ToolPresentation::SwitchMode { .. }
        | ToolPresentation::Other { .. } => ToolFamily::Other,
    }
}

pub struct ToolRunGroup<'a> {
    pub family: ToolFamily,
    pub items: Vec<&'a ItemProjection>,
}

/// Groups consecutive tool-call items belonging to the same family while preserving order
/// (including consecutive shell commands into `"Ran N commands"`).
pub fn group_tool_runs<'a>(items: &[&'a ItemProjection]) -> Vec<ToolRunGroup<'a>> {
    let mut groups: Vec<ToolRunGroup<'a>> = Vec::new();
    for &item in items {
        let ItemContent::ToolCall { presentation, .. } = &item.content else {
            continue;
        };
        let fam = tool_family(presentation);
        if let Some(last) = groups.last_mut()
            && last.family == fam
        {
            last.items.push(item);
            continue;
        }
        groups.push(ToolRunGroup {
            family: fam,
            items: vec![item],
        });
    }
    groups
}

fn change_key(loc: &SafeResourceLocation) -> (bool, &str, &str) {
    match loc {
        SafeResourceLocation::Resource { resource } => (
            true,
            resource.root_id.as_str(),
            resource.relative_path.as_str(),
        ),
        SafeResourceLocation::Unavailable { label, .. } => (false, "", label.as_str()),
    }
}

fn merge_counts(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.saturating_add(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

/// Collects and deduplicates all `FileChangeDiff` entries across a turn (including
/// `HarnessActivity` items), capping at 32 unique files and reporting truncation.
pub fn collect_turn_file_changes(items: &[ItemProjection]) -> (Vec<FileChangeProjection>, bool) {
    let mut merged: Vec<FileChangeProjection> = Vec::new();
    let mut any_truncated = false;
    for item in items {
        let ItemContent::FileChangeDiff { changes, truncated } = &item.content else {
            continue;
        };
        any_truncated |= *truncated;
        for ch in changes.as_slice() {
            let key = change_key(&ch.resource);
            if let Some(existing) = merged.iter_mut().find(|e| change_key(&e.resource) == key) {
                existing.additions = merge_counts(existing.additions, ch.additions);
                existing.deletions = merge_counts(existing.deletions, ch.deletions);
                existing.operation = match (existing.operation, ch.operation) {
                    (FileOperation::Created, FileOperation::Updated) => FileOperation::Created,
                    (_, next) => next,
                };
                existing.resource = ch.resource.clone();
            } else if merged.len() < MAX_TURN_FILE_CHANGES {
                merged.push(ch.clone());
            } else {
                any_truncated = true;
            }
        }
    }
    (merged, any_truncated)
}

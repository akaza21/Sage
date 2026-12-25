//! Pure transcript formatting & grouping helpers: work durations, 6-line prompt clamping,
//! relative timestamps, and adjacent tool-call family grouping.

use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{
    FileChangeProjection, FileOperation, ItemContent, ItemProjection, PlanEntry, PlanEntryState,
    ToolPresentation, TurnProjection,
};

const MAX_COLLAPSED_PROMPT_LINES: usize = 6;
const MAX_COLLAPSED_PROMPT_CHARS: usize = 420;
const MAX_TURN_FILE_CHANGES: usize = 32;
const MAX_PROCEED_STEPS: usize = 16;
const MAX_PROCEED_STEP_CHARS: usize = 180;
const MAX_PROCEED_PROMPT_BYTES: usize = 2048;

/// Canonical `(started_ms, ended_ms)` bounds for a completed or active turn's work duration.
pub const fn turn_work_bounds(
    created_at: i64,
    terminal_at: Option<i64>,
    fallback_end_ms: i64,
) -> (i64, i64) {
    let ended_at = match terminal_at {
        Some(t) => t,
        None if created_at == 0 => 0,
        None => fallback_end_ms,
    };
    (created_at, ended_at)
}

/// Resolves `(started_ms, ended_ms)` for a turn using `terminal_at`, falling back for legacy
/// terminal rows with `terminal_at == None` to the max item `terminal_at` (never `updated_at`,
/// which can move after the turn completes). Running turns use `now_ms`,
/// unless their start is unknown (`0`), which leaves no time to show.
pub fn resolved_turn_work_bounds(turn: &TurnProjection, now_ms: i64) -> (i64, i64) {
    let ended_at = if let Some(t) = turn.terminal_at {
        t
    } else if turn.state.is_terminal() {
        turn.items
            .as_slice()
            .iter()
            .filter_map(|item| item.terminal_at)
            .max()
            .unwrap_or(turn.created_at)
    } else if turn.created_at == 0 {
        0
    } else {
        now_ms
    };
    (turn.created_at, ended_at)
}

/// Formats elapsed milliseconds as `"Xs"` or `"Xm Ys"` with consistent half-up rounding;
/// returns `None` when `< 1s` or invalid.
pub fn format_work_duration(started_ms: i64, ended_ms: i64) -> Option<String> {
    let delta_ms = ended_ms.checked_sub(started_ms)?;
    if delta_ms < 1000 {
        return None;
    }
    let delta_secs = delta_ms.saturating_add(500) / 1000;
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
    Artifact,
    Mcp,
    Other,
}

impl ToolFamily {
    pub fn group_label(self, count: usize) -> String {
        let plural = |one: &str, many: &str| {
            if count == 1 {
                one.to_owned()
            } else {
                format!("{many} ({count})")
            }
        };
        let counted = |verb: &str, one: &str, many: &str| {
            if count == 1 {
                format!("{verb} 1 {one}")
            } else {
                format!("{verb} {count} {many}")
            }
        };
        match self {
            Self::Edited => counted("Edited", "file", "files"),
            Self::Explored => counted("Explored", "file", "files"),
            Self::Web => plural("Searched the web", "Searched the web"),
            Self::Shell => counted("Ran", "command", "commands"),
            Self::Subagents => counted("Ran", "subagent", "subagents"),
            Self::Artifact => "Artifact".to_owned(),
            Self::Mcp => counted("Called", "MCP tool", "MCP tools"),
            Self::Other => counted("Ran", "tool", "tools"),
        }
    }
}

pub use super::super::composer::attachment_names::AttachmentNameCache;
pub use super::super::composer::dispatch::{
    HarnessAccessSwitchOutcome, resolve_harness_switch_access_mode,
};
pub use super::tool_detail::{extract_file_target_hint, format_file_tool_display};
pub use super::tool_wording::file_tool_line;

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

/// Strips redundant leading shell prompt markers (`$ `, `> `, `PS> `) so command rows showing a
/// terminal glyph never render two prompt marks (`S-118`).
pub fn strip_leading_shell_prompt(raw: &str) -> &str {
    let mut cur = raw.trim();
    loop {
        if let Some(rest) = cur.strip_prefix("$ ") {
            cur = rest.trim_start();
        } else if let Some(rest) = cur.strip_prefix("> ") {
            cur = rest.trim_start();
        } else if cur.len() >= 4 && cur[..4].eq_ignore_ascii_case("ps> ") {
            cur = cur[4..].trim_start();
        } else {
            break;
        }
    }
    cur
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
                let cmd = strip_leading_shell_prompt(first);
                (format!("{cmd} …"), true)
            }
            (Some(first), None) => {
                let cmd = strip_leading_shell_prompt(first);
                (cmd.to_owned(), false)
            }
            (None, _) => ("(command)".to_owned(), false),
        }
    }
}

/// Detects a Sage artifact mutation tool (`sage_create_artifact`, `sage_update_artifact`, or
/// `sage_patch_artifact`) across Claude, Codex, Antigravity/ACP, and Pi without harness branching.
pub fn canonical_artifact_mutation_tool(p: &ToolPresentation) -> Option<&'static str> {
    let check = |raw: &str| {
        let stripped = strip_mcp_prefix(raw);
        sage_acp_core::canonical_artifact_tool_name(stripped)
            .or_else(|| sage_acp_core::canonical_artifact_tool_name(raw))
    };
    match p {
        ToolPresentation::Mcp {
            tool_label,
            display_title,
            label,
            ..
        } => check(tool_label.as_str())
            .or_else(|| display_title.as_ref().and_then(|t| check(t.as_str())))
            .or_else(|| check(label.as_str())),
        ToolPresentation::Other { label, .. } => check(label.as_str()),
        _ => None,
    }
}

pub fn tool_family(p: &ToolPresentation) -> ToolFamily {
    if canonical_artifact_mutation_tool(p).is_some() {
        return ToolFamily::Artifact;
    }
    match p {
        ToolPresentation::Edit { .. }
        | ToolPresentation::Create { .. }
        | ToolPresentation::Delete { .. }
        | ToolPresentation::Move { .. } => ToolFamily::Edited,
        ToolPresentation::Read { .. }
        | ToolPresentation::List { .. }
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
/// (including consecutive shell commands into `"Ran N commands"`). Artifact mutations always stay
/// standalone so each renders its own clickable summary card.
pub fn group_tool_runs<'a>(items: &[&'a ItemProjection]) -> Vec<ToolRunGroup<'a>> {
    let mut groups: Vec<ToolRunGroup<'a>> = Vec::new();
    for &item in items {
        let ItemContent::ToolCall { presentation, .. } = &item.content else {
            continue;
        };
        let fam = tool_family(presentation);
        if fam != ToolFamily::Artifact
            && let Some(last) = groups.last_mut()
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

fn change_key(location: &SafeResourceLocation) -> (Option<&str>, &str) {
    (
        location.named().map(|file| file.root_id.as_str()),
        changed_file_name(location),
    )
}

pub fn changed_file_name(location: &SafeResourceLocation) -> &str {
    match location {
        SafeResourceLocation::Unavailable {
            label,
            display_resource: None,
            ..
        } => label.as_str(),
        SafeResourceLocation::Resource { resource }
        | SafeResourceLocation::Unavailable {
            display_resource: Some(resource),
            ..
        } => resource.relative_path.as_str(),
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
        if !crate::state::is_edit_made(item) {
            continue;
        }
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
                existing.by_command |= ch.by_command;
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

/// Turn/plan state inputs controlling whether Overview `Tasks` renders a plan `Proceed` button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanProceedGate {
    pub is_latest_prompt: bool,
    pub chat_running: bool,
    pub vm_failed: bool,
    pub vm_stopped: bool,
    pub has_failure_item: bool,
    pub turn_state: TurnState,
    pub has_terminal_reason: bool,
    pub done: usize,
    pub total: usize,
}

/// Returns `true` only when the turn of the latest prompt completed cleanly with remaining plan steps.
pub fn should_show_plan_proceed(gate: PlanProceedGate) -> bool {
    gate.is_latest_prompt
        && !gate.chat_running
        && !gate.vm_failed
        && !gate.vm_stopped
        && !gate.has_failure_item
        && gate.turn_state == TurnState::Completed
        && !gate.has_terminal_reason
        && gate.total > 0
        && gate.done < gate.total
}

/// Builds a concise, bounded prompt carrying the plan's remaining step titles when clicking `Proceed`.
pub fn build_plan_proceed_prompt(entries: &[PlanEntry]) -> String {
    let mut labels: Vec<String> = entries
        .iter()
        .filter(|e| !matches!(e.state, PlanEntryState::Completed | PlanEntryState::Skipped))
        .map(|e| normalize_plan_step_label(e.label.as_str()))
        .filter(|s| !s.is_empty())
        .collect();
    if labels.is_empty() {
        labels = entries
            .iter()
            .map(|e| normalize_plan_step_label(e.label.as_str()))
            .filter(|s| !s.is_empty())
            .collect();
    }
    if labels.is_empty() {
        return "Proceed with this plan.".to_owned();
    }
    let mut out = String::from("Proceed with this plan:");
    let mut included = 0usize;
    for label in &labels {
        if included >= MAX_PROCEED_STEPS {
            break;
        }
        let line = format!("\n- {label}");
        if out.len() + line.len() > MAX_PROCEED_PROMPT_BYTES.saturating_sub(32) {
            break;
        }
        out.push_str(&line);
        included += 1;
    }
    let omitted = labels.len().saturating_sub(included);
    if omitted > 0 {
        out.push_str(&format!(
            "\n- … (+{omitted} more {})",
            if omitted == 1 { "step" } else { "steps" }
        ));
    }
    out
}

fn normalize_plan_step_label(raw: &str) -> String {
    let compact: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= MAX_PROCEED_STEP_CHARS {
        compact
    } else {
        let cut: String = compact.chars().take(MAX_PROCEED_STEP_CHARS).collect();
        format!("{}…", cut.trim_end())
    }
}

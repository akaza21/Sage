//! Times, changed files and shortened texts of a chat.

use sage_acp_protocol::contract::SafeText;
use sage_acp_protocol::intent::{SafeResourceLocation, UnavailableResourceReason, outside_file};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{
    FileChangeProjection, FileOperation, ItemContent, ItemProjection, PlanEntry, PlanEntryState,
    TurnProjection,
};
use sage_core::text::clip_chars;
use sage_domain::resource::ResourceRef;

const MAX_COLLAPSED_PROMPT_LINES: usize = 6;
const MAX_COLLAPSED_PROMPT_CHARS: usize = 420;
const MAX_LINES_WITH_QUOTES: usize = 9;
const MAX_OWN_LINES: usize = 3;
const MAX_QUOTED_LINE_CHARS: usize = 80;
const MAX_TURN_FILE_CHANGES: usize = 32;
const MAX_PROCEED_STEPS: usize = 16;
const MAX_PROCEED_STEP_CHARS: usize = 180;
const MAX_PROCEED_PROMPT_BYTES: usize = 2048;

pub(super) fn opt_str<const N: usize>(value: &Option<SafeText<N>>) -> Option<&str> {
    value.as_ref().map(SafeText::as_str)
}

/// How long something took. One that never ended counts up to `last_change`.
pub fn work_time(created_at: i64, terminal_at: Option<i64>, last_change: i64) -> Option<String> {
    let last_change = if created_at == 0 { 0 } else { last_change };
    format_work_duration(created_at, terminal_at.unwrap_or(last_change))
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

/// What a long prompt shows until it is opened, and whether something was left out.
pub fn clamp_prompt_preview(text: &str) -> (String, bool) {
    let (start, is_cut) = clamp_lines(text);
    let quotes = is_cut.then(|| quotes_and_own_words(text)).flatten();
    (quotes.unwrap_or(start), is_cut)
}

/// One line of every quote with its comment, and the start of what was written below them.
fn quotes_and_own_words(text: &str) -> Option<String> {
    let is_quote = |line: &str| line.starts_with("> ");
    let mut lines: Vec<String> = Vec::new();
    let mut own_words = None;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        if is_quote(line) {
            let next = lines.len() + 1;
            own_words = Some(next);
            if let Some(first) = lines.last_mut().filter(|last| is_quote(last)) {
                own_words = Some(next - 1);
                if !first.ends_with('…') {
                    first.push('…');
                }
                continue;
            }
        } else if line.starts_with("Comment: ") && own_words == Some(lines.len()) {
            own_words = Some(lines.len() + 1);
        }
        lines.push(clip_chars(line, MAX_QUOTED_LINE_CHARS, "…"));
    }
    let own_words = lines.split_off(own_words?);
    let own_words = first_of(own_words, MAX_OWN_LINES);
    let quotes = first_of(lines, MAX_LINES_WITH_QUOTES - own_words.len());
    Some([quotes, own_words].concat().join("\n"))
}

fn first_of(mut lines: Vec<String>, most: usize) -> Vec<String> {
    if lines.len() > most {
        lines.truncate(most - 1);
        lines.push("…".to_owned());
    }
    lines
}

fn clamp_lines(text: &str) -> (String, bool) {
    let mut left = MAX_COLLAPSED_PROMPT_CHARS;
    let mut lines = Vec::new();
    for (nth, line) in text.lines().enumerate() {
        if nth == MAX_COLLAPSED_PROMPT_LINES {
            return (lines.join("\n"), true);
        }
        let length = line.chars().count();
        if length > left {
            lines.push(clip_chars(line, left, "…"));
            return (lines.join("\n"), true);
        }
        lines.push(line.to_owned());
        left = left.saturating_sub(length + 1);
    }
    (text.to_owned(), false)
}

pub use super::super::composer::dispatch::{
    HarnessAccessSwitchOutcome, resolve_harness_switch_access_mode,
};

/// Two changes with the same key are changes to one file. Without a name nobody can tell.
fn change_key(change: &FileChangeProjection) -> Option<(Option<&str>, &str, &str)> {
    if let Some(file) = change.resource.named() {
        return Some((Some(file.root_id.as_str()), file.relative_path.as_str(), ""));
    }
    outside_file(change.summary.as_str()).map(|(name, place)| (None, name, place))
}

/// The file at `location`, if Sage can open it.
pub(super) fn file_to_open(location: &SafeResourceLocation) -> Option<ResourceRef> {
    match location {
        SafeResourceLocation::Resource { resource } => Some(ResourceRef {
            root_id: resource.root_id.as_str().to_owned(),
            relative_path: resource.relative_path.as_str().to_owned(),
        }),
        SafeResourceLocation::Unavailable { .. } => None,
    }
}

pub(super) fn is_outside_project(location: &SafeResourceLocation) -> bool {
    use UnavailableResourceReason::{Foreign, Missing};
    matches!(
        location,
        SafeResourceLocation::Unavailable {
            reason: Foreign | Missing,
            display_resource: None,
            ..
        }
    )
}

/// What a row calls the file, and a note when Sage does not open it.
pub fn changed_file_name(change: &FileChangeProjection) -> (&str, Option<&str>) {
    if let Some(file) = change.resource.named() {
        return (file.relative_path.as_str(), None);
    }
    let (note, unnamed) = if is_outside_project(&change.resource) {
        ("outside the project", "File outside the project")
    } else {
        ("cannot be opened here", "File that cannot be opened here")
    };
    outside_file(change.summary.as_str()).map_or((unnamed, None), |(name, _)| (name, Some(note)))
}

fn merge_counts(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.saturating_add(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

/// Collects and deduplicates all `FileChangeDiff` entries across a turn (including
/// `HarnessActivity` items), capping at 32 unique files and reporting whether there were more.
pub fn collect_turn_file_changes(items: &[ItemProjection]) -> (Vec<FileChangeProjection>, bool) {
    let mut merged: Vec<FileChangeProjection> = Vec::new();
    let mut more_files = false;
    for item in items {
        let ItemContent::FileChangeDiff { changes, .. } = &item.content else {
            continue;
        };
        if !sage_gpui_core::state::is_edit_made(item) {
            continue;
        }
        for ch in changes.as_slice() {
            let key = change_key(ch);
            let known = merged
                .iter_mut()
                .find(|known| key.is_some() && change_key(known) == key);
            if let Some(existing) = known {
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
                more_files = true;
            }
        }
    }
    (merged, more_files)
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
    let is_open = |entry: &&PlanEntry| {
        let state = entry.state;
        !matches!(state, PlanEntryState::Completed | PlanEntryState::Skipped)
    };
    let mut labels = step_labels(entries.iter().filter(is_open));
    if labels.is_empty() {
        labels = step_labels(entries.iter());
    }
    if labels.is_empty() {
        return "Proceed with this plan.".to_owned();
    }
    let mut out = String::from("Proceed with this plan:");
    let mut included = 0;
    for label in labels.iter().take(MAX_PROCEED_STEPS) {
        if out.len() + label.len() + "\n- ".len() > MAX_PROCEED_PROMPT_BYTES - 32 {
            break;
        }
        out.push_str("\n- ");
        out.push_str(label);
        included += 1;
    }
    match labels.len() - included {
        0 => {}
        1 => out.push_str("\n- … (+1 more step)"),
        omitted => out.push_str(&format!("\n- … (+{omitted} more steps)")),
    }
    out
}

fn step_labels<'a>(entries: impl Iterator<Item = &'a PlanEntry>) -> Vec<String> {
    let labels = entries.map(|entry| {
        let words: Vec<_> = entry.label.as_str().split_whitespace().collect();
        clip_chars(&words.join(" "), MAX_PROCEED_STEP_CHARS, "…")
    });
    labels.filter(|label| !label.is_empty()).collect()
}

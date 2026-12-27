//! Strictly chat-scoped edited-file extraction from ACP turn projections
//! plus shared `sage-git` status classifiers (handling word & single-char codes).

use gpui::Hsla;
use sage_domain::repository::FileChange;
pub(crate) use sage_host_runtime::edited_files::{
    ChatEditedFile, EditedFiles, edited_files_in_turns, is_edit_made,
};

use crate::theme::SagePalette;

use super::LoadedChat;
use super::async_refresh::EarlierEdits;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitStatusTone {
    Success,
    Danger,
    Accent,
    Warning,
}

impl GitStatusTone {
    pub fn color(self, p: &SagePalette) -> Hsla {
        match self {
            Self::Success => p.success,
            Self::Danger => p.danger,
            Self::Accent => p.accent_text,
            Self::Warning => p.warning,
        }
    }
}

/// True when a `sage-git` `index_status` represents a staged change (not empty, `"unchanged"`, `"untracked"`, or `"?"`).
pub fn git_status_is_staged(index_status: &str) -> bool {
    let s = index_status.trim();
    !s.is_empty()
        && !s.eq_ignore_ascii_case("unchanged")
        && !s.eq_ignore_ascii_case("untracked")
        && s != "?"
        && s != "??"
}

/// True when a `sage-git` `worktree_status` represents an unstaged/untracked working-tree change.
pub fn git_status_is_unstaged(worktree_status: &str) -> bool {
    let s = worktree_status.trim();
    !s.is_empty() && !s.eq_ignore_ascii_case("unchanged")
}

/// Maps a single `sage-git` word or porcelain status field to the shared Git badge letter and tone:
/// `U` (green) = untracked, `A` (green) = added, `D` (red) = deleted, `!` (red) = conflicted,
/// `R`/`C` (accent) = renamed/copied, `M` (warning) = modified.
pub fn git_status_badge_for_field(status: &str) -> (&'static str, GitStatusTone) {
    match status.trim().to_ascii_lowercase().as_str() {
        "conflicted" | "u" | "!" => ("!", GitStatusTone::Danger),
        "added" | "a" => ("A", GitStatusTone::Success),
        "deleted" | "d" => ("D", GitStatusTone::Danger),
        "renamed" | "r" => ("R", GitStatusTone::Accent),
        "copied" | "c" => ("C", GitStatusTone::Accent),
        "untracked" | "?" | "??" => ("U", GitStatusTone::Success),
        _ => ("M", GitStatusTone::Warning),
    }
}

/// Normalizes a `(worktree_status, index_status)` pair to the shared Git badge letter and tone.
pub fn git_status_badge(
    worktree_status: &str,
    index_status: &str,
) -> (&'static str, GitStatusTone) {
    let pick = if git_status_is_unstaged(worktree_status) {
        worktree_status
    } else if git_status_is_staged(index_status) {
        index_status
    } else {
        ""
    };
    git_status_badge_for_field(pick)
}

/// Extracts file changes strictly written by `loaded`'s turns (never repo-wide).
///
/// Single rule shared by Overview, the Changes lens, the title bar, editor change lists (`Y2`),
/// and the merged Artifacts catalog (`AR1`):
/// 1. A `FileChangeDiff` item is included only when `item.lifecycle == ItemLifecycle::Completed`
///    and `item.tool_state` is not `Pending` / `InProgress` / `WaitingForApproval` / `Declined` /
///    `Failed` (so Codex pending-approval and declined diffs are excluded, while a completed diff
///    written before cancellation stays included).
/// 2. A `ToolCall` (`Edit`/`Create`/`Delete`/`Move`) is included only when `item.tool_state` is
///    `Some(ToolState::Completed)` or `None` (legacy pre-state rows), and is skipped for any
///    file already counted from a `FileChangeDiff` in the same turn so store-enriched counts are
///    never double-counted when Git `repo_changes` has no counts.
/// 3. Distinct completed writes accumulate fallback `+/-` counts only when Git `repo_changes`
///    does not already provide authoritative working-tree counts.
///
/// `loaded.page.turns` is ordered newest-first; `last_turn_only` selects `LatestEditingTurn`
/// (the newest turn with completed file edits), never falling back to repo-wide changes.
pub fn chat_edited_files(
    _project_id: &str,
    loaded: &LoadedChat,
    last_turn_only: bool,
    repo_changes: &[FileChange],
) -> Vec<FileChange> {
    let filter = if last_turn_only {
        ChatTurnFilter::LatestEditingTurn
    } else {
        ChatTurnFilter::AllTurns
    };
    chat_edited_files_for_filter(loaded.page.turns.as_slice(), filter, repo_changes, None)
        .1
        .into_iter()
        .map(|entry| entry.change)
        .collect()
}

/// Selects which turns contribute to chat-scoped edited-file extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatTurnFilter<'a> {
    AllTurns,
    TurnId(&'a str),
    LatestEditingTurn,
}

/// Extracts completed edited files for `filter`, returning `(resolved_turn_id, files)`.
/// Never falls back to repo-wide changes when the selected turn has no edits.
pub(crate) fn chat_edited_files_for_filter(
    turns: &[sage_acp_store::TurnProjection],
    filter: ChatTurnFilter<'_>,
    repo_changes: &[FileChange],
    earlier: Option<&EarlierEdits>,
) -> (Option<String>, Vec<ChatEditedFile>) {
    let total_turns = turns.len();
    match filter {
        ChatTurnFilter::AllTurns => {
            let files = collect_edits_from_turns(turns, total_turns, repo_changes, earlier);
            let latest_id = files
                .first()
                .map(|f| f.turn_id.clone())
                .or_else(|| turns.first().map(|t| t.id.as_str().to_owned()));
            (latest_id, files)
        }
        ChatTurnFilter::TurnId(target_id) => {
            let Some((idx, turn)) = turns
                .iter()
                .enumerate()
                .find(|(_, t)| t.id.as_str() == target_id)
            else {
                return (Some(target_id.to_owned()), Vec::new());
            };
            let files = collect_edits_from_turn_with_offset(turn, idx, total_turns, repo_changes);
            (Some(target_id.to_owned()), files)
        }
        ChatTurnFilter::LatestEditingTurn => {
            for (idx, turn) in turns.iter().enumerate() {
                let files =
                    collect_edits_from_turn_with_offset(turn, idx, total_turns, repo_changes);
                if !files.is_empty() {
                    return (Some(turn.id.as_str().to_owned()), files);
                }
            }
            (turns.first().map(|t| t.id.as_str().to_owned()), Vec::new())
        }
    }
}

fn collect_edits_from_turn_with_offset(
    turn: &sage_acp_store::TurnProjection,
    t_idx: usize,
    total_turns: usize,
    repo_changes: &[FileChange],
) -> Vec<ChatEditedFile> {
    let mut edited = EditedFiles::default();
    collect_edits_for_single_turn(turn, t_idx, total_turns, repo_changes, &mut edited);
    edited.files
}

fn collect_edits_from_turns(
    turns: &[sage_acp_store::TurnProjection],
    total_turns: usize,
    repo_changes: &[FileChange],
    earlier: Option<&EarlierEdits>,
) -> Vec<ChatEditedFile> {
    let mut edited = EditedFiles::default();
    let earlier = earlier.filter(|earlier| earlier.fits(turns));
    let newer_turns = match earlier {
        Some(_) => turns.len().saturating_sub(1),
        None => turns.len(),
    };
    for (t_idx, turn) in turns[..newer_turns].iter().enumerate() {
        collect_edits_for_single_turn(turn, t_idx, total_turns, repo_changes, &mut edited);
    }
    let earlier_files = earlier.into_iter().flat_map(EarlierEdits::files);
    edited.add_files(earlier_files, repo_changes);
    edited.files
}

fn collect_edits_for_single_turn(
    turn: &sage_acp_store::TurnProjection,
    t_idx: usize,
    total_turns: usize,
    repo_changes: &[FileChange],
    edited: &mut EditedFiles,
) {
    let turn_num = if turn.ordinal > 0 {
        turn.ordinal as usize
    } else {
        total_turns.saturating_sub(t_idx).max(1)
    };
    let items = turn.items.as_slice();
    edited.add_items(items, turn_num, turn.id.as_str(), repo_changes);
}

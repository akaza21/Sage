//! Strictly chat-scoped edited-file extraction from ACP turn projections
//! plus shared `sage-git` status classifiers (handling word & single-char codes).

use std::collections::{HashMap, HashSet};

use gpui::Hsla;
use sage_acp_protocol::contract::SageTurnId;
use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState};
use sage_acp_store::{FileOperation, ItemContent, ItemProjection, ToolPresentation};
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;

use crate::theme::SagePalette;

use super::LoadedChat;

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

/// Chat-scoped completed file edit paired with the chronological 1-based turn number and turn id
/// that produced it, shared by `chat_edited_files` and the merged Artifacts catalog (`AR1`, `Y2`).
#[derive(Debug, Clone)]
pub(crate) struct ChatEditedFile {
    pub change: FileChange,
    pub turn_num: usize,
    pub turn_id: String,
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
    collect_edits_from_items(items, turn_num, turn.id.as_str(), repo_changes, edited);
}

pub(crate) struct EarlierEdits {
    pub(super) oldest_turn: SageTurnId,
    pub(super) in_oldest_turn: Vec<FileChange>,
    pub(super) before_page: Vec<FileChange>,
    pub(super) count: Option<gpui::Task<()>>,
}

impl EarlierEdits {
    fn files(&self) -> impl Iterator<Item = &FileChange> {
        self.in_oldest_turn.iter().chain(&self.before_page)
    }

    pub(super) fn fits(&self, turns: &[sage_acp_store::TurnProjection]) -> bool {
        turns.last().is_some_and(|turn| turn.id == self.oldest_turn)
    }
}

#[derive(Default)]
pub(super) struct EditedFiles {
    seen: HashMap<(String, String), (usize, bool)>,
    files: Vec<ChatEditedFile>,
}

impl EditedFiles {
    pub(super) fn add_turn(&mut self, items: &[ItemProjection]) {
        collect_edits_from_items(items, 0, "", &[], self);
    }

    pub(super) fn add_files<'a>(
        &mut self,
        files: impl Iterator<Item = &'a FileChange>,
        repo_changes: &[FileChange],
    ) {
        for file in files {
            push_edited_file(
                self,
                &file.resource.root_id,
                &file.resource.relative_path,
                &file.worktree_status,
                file.additions,
                file.deletions,
                file.by_command,
                0,
                "",
                repo_changes,
            );
        }
    }

    pub(super) fn into_changes(self) -> Vec<FileChange> {
        self.files.into_iter().map(|entry| entry.change).collect()
    }
}

pub(super) fn edited_files_in_turns<'a>(
    turns: impl IntoIterator<Item = &'a [ItemProjection]>,
) -> Vec<FileChange> {
    let mut edited = EditedFiles::default();
    turns.into_iter().for_each(|items| edited.add_turn(items));
    edited.into_changes()
}

pub(crate) fn is_edit_made(item: &ItemProjection) -> bool {
    item.lifecycle == ItemLifecycle::Completed
        && !matches!(
            item.tool_state,
            Some(
                ToolState::Pending
                    | ToolState::InProgress
                    | ToolState::WaitingForApproval
                    | ToolState::Declined
                    | ToolState::Failed
            )
        )
}

fn collect_edits_from_items(
    items: &[ItemProjection],
    turn_num: usize,
    turn_id: &str,
    repo_changes: &[FileChange],
    edited: &mut EditedFiles,
) {
    let mut turn_diff_files: HashSet<(String, String)> = HashSet::new();
    for item in items {
        let ItemContent::FileChangeDiff { changes, .. } = &item.content else {
            continue;
        };
        if !is_edit_made(item) {
            continue;
        }
        for ch in changes.as_slice() {
            let Some(resource) = ch.resource.named() else {
                continue;
            };
            let status = match ch.operation {
                FileOperation::Created => "added",
                FileOperation::Deleted => "deleted",
                FileOperation::Updated => "modified",
            };
            turn_diff_files.insert((
                resource.root_id.as_str().to_owned(),
                resource.relative_path.as_str().to_owned(),
            ));
            push_edited_file(
                edited,
                resource.root_id.as_str(),
                resource.relative_path.as_str(),
                status,
                ch.additions.map(u64::from),
                ch.deletions.map(u64::from),
                ch.by_command,
                turn_num,
                turn_id,
                repo_changes,
            );
        }
    }
    for item in items {
        let ItemContent::ToolCall { presentation, .. } = &item.content else {
            continue;
        };
        if !matches!(item.tool_state, None | Some(ToolState::Completed)) {
            continue;
        }
        let (status, resources, counts) = match presentation {
            ToolPresentation::Edit {
                resources,
                additions,
                deletions,
                ..
            } => ("modified", resources.as_slice(), (*additions, *deletions)),
            ToolPresentation::Create {
                resources,
                additions,
                deletions,
                ..
            } => ("added", resources.as_slice(), (*additions, *deletions)),
            ToolPresentation::Delete {
                resources,
                additions,
                deletions,
                ..
            } => ("deleted", resources.as_slice(), (*additions, *deletions)),
            ToolPresentation::Move { resources, .. } => {
                ("renamed", resources.as_slice(), (None, None))
            }
            _ => continue,
        };
        for loc in resources {
            let Some(resource) = loc.named() else {
                continue;
            };
            if turn_diff_files.contains(&(
                resource.root_id.as_str().to_owned(),
                resource.relative_path.as_str().to_owned(),
            )) {
                continue;
            }
            push_edited_file(
                edited,
                resource.root_id.as_str(),
                resource.relative_path.as_str(),
                status,
                counts.0,
                counts.1,
                false,
                turn_num,
                turn_id,
                repo_changes,
            );
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal deduplicating accumulator for chat-scoped file edits"
)]
fn push_edited_file(
    edited: &mut EditedFiles,
    root_id: &str,
    rel: &str,
    fallback_status: &str,
    fallback_adds: Option<u64>,
    fallback_dels: Option<u64>,
    by_command: bool,
    turn_num: usize,
    turn_id: &str,
    repo_changes: &[FileChange],
) {
    let EditedFiles { seen, files: out } = edited;
    let key = (root_id.to_owned(), rel.to_owned());
    if let Some(&(idx, from_repo_counts)) = seen.get(&key) {
        let entry = &mut out[idx].change;
        entry.by_command |= by_command;
        if !from_repo_counts {
            if let Some(a) = fallback_adds {
                entry.additions = Some(entry.additions.unwrap_or(0).saturating_add(a));
            }
            if let Some(d) = fallback_dels {
                entry.deletions = Some(entry.deletions.unwrap_or(0).saturating_add(d));
            }
        }
        return;
    }
    let idx = out.len();
    let mut listed = repo_changes
        .iter()
        .filter(|c| c.resource.root_id == root_id && c.resource.relative_path == rel);
    let only_listed = listed.next().filter(|_| listed.next().is_none());
    let (change, has_repo_counts) = if let Some(existing) = only_listed {
        let mut entry = existing.clone();
        entry.by_command = by_command;
        let has_repo = entry.additions.is_some() || entry.deletions.is_some();
        if entry.additions.is_none() {
            entry.additions = fallback_adds;
        }
        if entry.deletions.is_none() {
            entry.deletions = fallback_dels;
        }
        (entry, has_repo)
    } else {
        (
            FileChange {
                resource: ResourceRef {
                    root_id: root_id.to_owned(),
                    relative_path: rel.to_owned(),
                },
                original_resource: None,
                index_status: "unchanged".into(),
                worktree_status: fallback_status.into(),
                additions: fallback_adds,
                deletions: fallback_dels,
                blob_hash: None,
                by_command,
            },
            false,
        )
    };
    out.push(ChatEditedFile {
        change,
        turn_num,
        turn_id: turn_id.to_owned(),
    });
    seen.insert(key, (idx, has_repo_counts));
}

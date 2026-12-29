//! The files a chat edited, collected from the items of its turns.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState};
use sage_acp_store::{
    EditedFileTexts, FileOperation, ItemContent, ItemProjection, ToolPresentation,
};
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_ui_model::{TranscriptSubagent, add_older_subagents, transcript_subagents};
use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};

const DIFF_TIME: Duration = Duration::from_millis(100);

#[derive(Debug, Clone)]
pub struct ChatEditedFile {
    pub change: FileChange,
    pub turn_num: usize,
    pub turn_id: String,
}

/// What a chat's saved edits of one file come to, taken together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditedLines {
    pub root_id: String,
    pub relative_path: String,
    pub additions: u64,
    pub deletions: u64,
    pub is_created: bool,
    pub is_deleted: bool,
}

impl EditedLines {
    /// `None` when the texts take too long to compare for a right count.
    pub fn count(file: EditedFileTexts) -> Option<Self> {
        let (mut additions, mut deletions) = (0, 0);
        let until = Instant::now() + DIFF_TIME;
        for edit in &file.edits {
            let diff = TextDiff::configure()
                .deadline(until)
                .diff_lines(&edit.old_text, &edit.new_text);
            if Instant::now() >= until {
                return None;
            }
            for line in diff.iter_all_changes() {
                match line.tag() {
                    ChangeTag::Insert => additions += 1,
                    ChangeTag::Delete => deletions += 1,
                    ChangeTag::Equal => {}
                }
            }
        }
        Some(Self {
            root_id: file.root_id,
            relative_path: file.relative_path,
            additions,
            deletions,
            is_created: file.is_created,
            is_deleted: file.is_deleted,
        })
    }

    /// Shows these counts, sorted by file, on `files`, and leaves out a file the chat both made and deleted.
    pub fn show_on(lines: &[Self], files: &mut Vec<FileChange>) {
        files.retain_mut(|file| {
            let of_file = (&file.resource.root_id, &file.resource.relative_path);
            let place = lines.binary_search_by(|it| (&it.root_id, &it.relative_path).cmp(&of_file));
            let Some(lines) = place.ok().and_then(|at| lines.get(at)) else {
                return true;
            };
            file.additions = Some(lines.additions);
            file.deletions = Some(lines.deletions);
            if lines.is_created && file.worktree_status == "modified" {
                file.worktree_status = "added".into();
            } else if lines.is_deleted && file.worktree_status == "modified" {
                file.worktree_status = "deleted".into();
            }
            !(lines.is_created && lines.is_deleted)
        });
    }
}

/// What turns that are no longer loaded did: their edited files and their subagents.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EarlierWork {
    pub files: Vec<FileChange>,
    pub subagents: Vec<TranscriptSubagent>,
}

impl EarlierWork {
    pub fn add_subagents(&mut self, items: &[ItemProjection]) {
        let older = transcript_subagents([items], HashSet::new());
        add_older_subagents(&mut self.subagents, older);
    }
}

#[derive(Default)]
pub struct EditedFiles {
    seen: HashMap<(String, String), (usize, bool)>,
    pub files: Vec<ChatEditedFile>,
}

impl EditedFiles {
    pub fn add_turn(&mut self, items: &[ItemProjection]) {
        self.add_items(items, 0, "", &[]);
    }

    pub fn add_items(
        &mut self,
        items: &[ItemProjection],
        turn_num: usize,
        turn_id: &str,
        repo_changes: &[FileChange],
    ) {
        collect_edits_from_items(items, turn_num, turn_id, repo_changes, self);
    }

    pub fn add_files<'a>(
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

    pub fn into_changes(self) -> Vec<FileChange> {
        self.files.into_iter().map(|entry| entry.change).collect()
    }
}

pub fn edited_files_in_turns<'a>(
    turns: impl IntoIterator<Item = &'a [ItemProjection]>,
) -> Vec<FileChange> {
    let mut edited = EditedFiles::default();
    turns.into_iter().for_each(|items| edited.add_turn(items));
    edited.into_changes()
}

pub fn is_edit_made(item: &ItemProjection) -> bool {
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

//! Pure Source Control classification, grouping, branch validation, and transport rules.

use std::collections::HashMap;

use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::project::ProjectRootSummary;
use sage_domain::repository::{FileChange, RootRepositoryStatus};
use sage_domain::resource::ResourceRef;

use crate::state::{git_status_is_staged, git_status_is_unstaged};

#[derive(Clone)]
pub(super) struct Resolution {
    pub(super) file: ResourceRef,
    pub(super) action: GitFileMutationAction,
    pub(super) version: &'static str,
    pub(super) trash_name: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Fetch,
    Push,
    Sync,
}

pub const MAX_VISIBLE_REMOTES: usize = 16;
pub const MAX_LOCAL_BRANCHES: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExclusiveSequence {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl ExclusiveSequence {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
        }
    }

    pub const fn progress_text(self) -> &'static str {
        match self {
            Self::Merge => "Merge in progress.",
            Self::Rebase => "Rebase in progress.",
            Self::CherryPick => "Cherry-pick in progress.",
            Self::Revert => "Revert in progress.",
        }
    }

    pub const fn conflict_group_title(self) -> &'static str {
        match self {
            Self::Merge => "Merge Conflicts",
            Self::Rebase => "Rebase Conflicts",
            Self::CherryPick => "Cherry-pick Conflicts",
            Self::Revert => "Revert Conflicts",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrimaryTransport {
    Publish { remote: String },
    Push { remote: String, ahead: u64 },
    Pull { behind: u64 },
    SyncDiverged { ahead: u64, behind: u64 },
}

pub struct PartitionedChanges<'a> {
    pub conflicts: Vec<&'a FileChange>,
    pub staged: Vec<&'a FileChange>,
    pub unstaged: Vec<&'a FileChange>,
}

pub fn is_conflicted(c: &FileChange) -> bool {
    c.index_status.eq_ignore_ascii_case("conflicted")
        || c.worktree_status.eq_ignore_ascii_case("conflicted")
}

pub fn is_staged(c: &FileChange) -> bool {
    !is_conflicted(c) && git_status_is_staged(&c.index_status)
}

pub fn is_untracked(c: &FileChange) -> bool {
    !is_conflicted(c)
        && (c.worktree_status.eq_ignore_ascii_case("untracked")
            || matches!(c.worktree_status.trim(), "?" | "??"))
}

pub fn is_unstaged(c: &FileChange) -> bool {
    !is_conflicted(c) && git_status_is_unstaged(&c.worktree_status)
}

pub fn is_safe_discard(c: &FileChange) -> bool {
    !is_conflicted(c)
        && c.original_resource.is_none()
        && !matches!(c.index_status.as_str(), "renamed" | "copied")
        && matches!(
            c.worktree_status.as_str(),
            "modified" | "typeChanged" | "deleted"
        )
}

pub fn partition_root_changes(changes: &[FileChange]) -> PartitionedChanges<'_> {
    let mut conflicts = Vec::new();
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    for ch in changes {
        if is_conflicted(ch) {
            conflicts.push(ch);
            continue;
        }
        if is_staged(ch) {
            staged.push(ch);
        }
        if is_unstaged(ch) {
            unstaged.push(ch);
        }
    }
    PartitionedChanges {
        conflicts,
        staged,
        unstaged,
    }
}

/// The names of the two sides of a conflict, and which version each one keeps.
pub const fn conflict_sides(
    sequence: Option<ExclusiveSequence>,
) -> [(&'static str, &'static str); 2] {
    let ours = "the version of your branch";
    match sequence {
        Some(ExclusiveSequence::Merge) => [
            ("Ours", ours),
            ("Theirs", "the version of the other branch"),
        ],
        Some(ExclusiveSequence::Rebase) => [
            ("Base", "the version of the branch you rebase onto"),
            ("My Commit", "the version of your commit"),
        ],
        Some(ExclusiveSequence::CherryPick) => [
            ("Current", ours),
            ("Picked", "the version of the picked commit"),
        ],
        Some(ExclusiveSequence::Revert) => [
            ("Current", ours),
            ("Reverted", "the version from before the reverted commit"),
        ],
        None => [("Current", ours), ("Stash", "the version from the stash")],
    }
}

pub fn exclusive_sequence(root: &RootRepositoryStatus) -> Option<ExclusiveSequence> {
    let flags = [
        (root.merge_in_progress, ExclusiveSequence::Merge),
        (root.rebase_in_progress, ExclusiveSequence::Rebase),
        (root.cherry_pick_in_progress, ExclusiveSequence::CherryPick),
        (root.revert_in_progress, ExclusiveSequence::Revert),
    ];
    let mut active = flags.into_iter().filter(|(is_on, _)| *is_on);
    let (_, sequence) = active.next()?;
    active.next().is_none().then_some(sequence)
}

/// A rebase, cherry-pick or revert, which goes on with Continue. A merge ends with a commit.
pub fn unfinished_sequence(root: &RootRepositoryStatus) -> Option<ExclusiveSequence> {
    exclusive_sequence(root).filter(|sequence| *sequence != ExclusiveSequence::Merge)
}

pub fn has_conflicts(root: &RootRepositoryStatus) -> bool {
    root.changes.iter().any(is_conflicted)
}

pub fn has_staged_changes(root: &RootRepositoryStatus) -> bool {
    root.state == "repository" && !has_conflicts(root) && root.changes.iter().any(is_staged)
}

pub fn can_complete_merge(root: &RootRepositoryStatus) -> bool {
    exclusive_sequence(root) == Some(ExclusiveSequence::Merge)
        && root.state == "repository"
        && !root.truncated
        && !has_conflicts(root)
}

pub fn can_commit_root(root: &RootRepositoryStatus) -> bool {
    !root.rebase_in_progress
        && !root.cherry_pick_in_progress
        && !root.revert_in_progress
        && (has_staged_changes(root) || can_complete_merge(root))
}

pub fn can_start_commit(root: &RootRepositoryStatus) -> bool {
    can_commit_root(root)
        || (exclusive_sequence(root).is_none()
            && !has_conflicts(root)
            && root.changes.iter().any(is_unstaged))
}

pub fn can_change_last_commit(root: &RootRepositoryStatus) -> bool {
    root.state == "repository"
        && !root.recent_commits.is_empty()
        && current_local_branch(root.branch.as_deref()).is_some()
        && exclusive_sequence(root).is_none()
        && !has_conflicts(root)
}

pub fn current_local_branch(branch: Option<&str>) -> Option<&str> {
    let b = branch?;
    (!b.is_empty() && !b.ends_with(" (detached)")).then_some(b)
}

pub(super) fn message_placeholder(branch: Option<&str>, fits: impl Fn(&str) -> bool) -> String {
    let keys = crate::platform::label("Cmd+Enter", "Ctrl+Enter");
    let on_branch = current_local_branch(branch)
        .map(|branch| format!("Message ({keys} to commit on “{branch}”)"));
    let hints = on_branch
        .into_iter()
        .chain([format!("Message ({keys} to commit)")]);
    hints
        .into_iter()
        .find(|hint| fits(hint))
        .unwrap_or_else(|| "Message".to_owned())
}

pub fn visible_remotes(remotes: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in remotes {
        let trimmed = raw.trim();
        let invalid = trimmed.is_empty()
            || trimmed.len() > 255
            || trimmed.starts_with(['-', '.', '/'])
            || trimmed.ends_with(['.', '/'])
            || trimmed.contains("..")
            || trimmed.chars().any(|c| {
                c.is_whitespace() || matches!(c, '\\' | '@' | '~' | '^' | ':' | '?' | '*' | '[')
            });
        if !invalid && !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_owned());
            if out.len() >= MAX_VISIBLE_REMOTES {
                break;
            }
        }
    }
    out
}

pub fn usual_remote(root: &RootRepositoryStatus) -> Option<String> {
    let mut remotes = visible_remotes(&root.remotes);
    let upstream = root.upstream.as_deref().unwrap_or_default();
    let of_upstream = |remote: &String| {
        let branch = upstream.strip_prefix(remote.as_str());
        branch.is_some_and(|branch| branch.starts_with('/'))
    };
    let usual = remotes
        .iter()
        .position(of_upstream)
        .or_else(|| remotes.iter().position(|remote| remote == "origin"))
        .or_else(|| (remotes.len() == 1).then_some(0))?;
    Some(remotes.swap_remove(usual))
}

pub fn primary_transport_action(root: &RootRepositoryStatus) -> Option<PrimaryTransport> {
    if root.state != "repository" || exclusive_sequence(root).is_some() || has_conflicts(root) {
        return None;
    }
    let named = current_local_branch(root.branch.as_deref());
    if root.behind > 0 {
        if root.ahead > 0 {
            return Some(PrimaryTransport::SyncDiverged {
                ahead: root.ahead,
                behind: root.behind,
            });
        }
        if root.upstream.is_some() && named.is_some() && !root.truncated && root.changes.is_empty()
        {
            return Some(PrimaryTransport::Pull {
                behind: root.behind,
            });
        }
        return None;
    }
    let remote = push_remote(root)?;
    match root.upstream {
        Some(_) => (root.ahead > 0).then_some(PrimaryTransport::Push {
            remote,
            ahead: root.ahead,
        }),
        None => (!root.truncated).then_some(PrimaryTransport::Publish { remote }),
    }
}

pub fn can_sync(root: &RootRepositoryStatus) -> bool {
    exclusive_sequence(root).is_none() && !has_conflicts(root) && push_remote(root).is_some()
}

pub fn push_remote(root: &RootRepositoryStatus) -> Option<String> {
    let branch = current_local_branch(root.branch.as_deref())?;
    let remotes = visible_remotes(&root.remotes);
    let is_target = |remote: &&String| match &root.upstream {
        Some(upstream) => *upstream == format!("{remote}/{branch}"),
        None => *remote == "origin" || remotes.len() == 1,
    };
    remotes.iter().find(is_target).cloned()
}

pub fn admit_local_branch_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 255 {
        return false;
    }
    if trimmed.starts_with(['-', '/', '.'])
        || trimmed.ends_with(['/', '.'])
        || trimmed.ends_with(".lock")
        || trimmed.contains("..")
        || trimmed.contains("//")
        || trimmed.contains("@{")
        || trimmed.contains('\\')
    {
        return false;
    }
    !trimmed.chars().any(|c| {
        c.is_control() || c.is_whitespace() || matches!(c, '~' | '^' | ':' | '?' | '*' | '[')
    })
}

pub fn root_display_labels(roots: &[ProjectRootSummary]) -> HashMap<String, String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for r in roots {
        *counts.entry(r.name.as_str()).or_insert(0) += 1;
    }
    roots
        .iter()
        .map(|r| {
            let label = if counts.get(r.name.as_str()).copied().unwrap_or(0) > 1 {
                format!("{} (root {})", r.name, r.ordinal + 1)
            } else {
                r.name.clone()
            };
            (r.id.clone(), label)
        })
        .collect()
}

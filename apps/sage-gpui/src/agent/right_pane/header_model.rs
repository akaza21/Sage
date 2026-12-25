//! Which tabs the Agent right pane shows, when a new artifact may take its place, and the scopes
//! of `Changes` (`S-11`, `S-20`).

use sage_domain::repository::FileChange;

use crate::runtime::MAX_GIT_CHANGES;
use crate::state::{RightPaneLens, WorkbenchState, git_status_is_staged, git_status_is_unstaged};

/// The open tabs, and the active one when it is not among them, so a tab always names what the
/// pane shows.
pub fn shown_tabs(open_tabs: &[RightPaneLens], active: RightPaneLens) -> Vec<RightPaneLens> {
    let mut tabs = open_tabs.to_vec();
    tabs.retain(|lens| *lens != RightPaneLens::NewTab);
    if !tabs.contains(&active) {
        tabs.push(active);
    }
    tabs
}

/// The lens to show after a new artifact arrived. It opens `Artifacts` when the person clicked it,
/// or when the pane was closed or empty. A tab in use stays, and `Artifacts` gets a dot instead.
pub fn lens_after_artifact(
    prev_open: bool,
    prev_lens: RightPaneLens,
    current_lens: RightPaneLens,
    was_clicked: bool,
) -> RightPaneLens {
    let in_use = prev_open
        && matches!(
            prev_lens,
            RightPaneLens::Browser(_)
                | RightPaneLens::Changes
                | RightPaneLens::Files
                | RightPaneLens::Terminal
        );
    if was_clicked {
        RightPaneLens::Artifacts
    } else if in_use && current_lens == RightPaneLens::Artifacts {
        prev_lens
    } else {
        current_lens
    }
}

/// Tracks previous right-pane visibility, lens, and artifact revision for non-focus-stealing badges.
pub(super) struct RightPaneFocusTracker {
    pub(super) unread_artifacts: bool,
    pub(super) last_open: bool,
    pub(super) last_lens: RightPaneLens,
    pub(super) last_artifacts_rev: u64,
    pub(super) last_chat_id: Option<String>,
}

impl RightPaneFocusTracker {
    pub(super) fn new(
        open: bool,
        lens: RightPaneLens,
        artifacts_rev: u64,
        chat_id: Option<String>,
    ) -> Self {
        Self {
            unread_artifacts: false,
            last_open: open,
            last_lens: lens,
            last_artifacts_rev: artifacts_rev,
            last_chat_id: chat_id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum ChangeScope {
    ThisTurn,
    #[default]
    ThisChat,
    Unstaged,
    Staged,
}

impl ChangeScope {
    pub(super) const ALL: [Self; 4] =
        [Self::ThisTurn, Self::ThisChat, Self::Unstaged, Self::Staged];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::ThisTurn => "This turn",
            Self::ThisChat => "This chat",
            Self::Unstaged => "Unstaged",
            Self::Staged => "Staged",
        }
    }

    pub(super) const fn empty_message(self) -> &'static str {
        match self {
            Self::ThisTurn => "No files edited in this turn yet.",
            Self::ThisChat => "No files edited in this chat yet.",
            Self::Unstaged => "No unstaged changes in this workspace.",
            Self::Staged => "No staged changes in this workspace.",
        }
    }
}

/// Collects file changes for `scope`.
///
/// `ThisTurn` and `ThisChat` are strictly chat-scoped via `chat_edited_files` and never fall back
/// to workspace-wide Git status. Only `Unstaged` and `Staged` read repository status entries.
pub(super) fn collect_changes(s: &WorkbenchState, scope: ChangeScope) -> Vec<FileChange> {
    let mut changes = match scope {
        ChangeScope::ThisTurn => s.right_pane_this_turn().1,
        ChangeScope::ThisChat => s.active_chat_edited_files(false),
        ChangeScope::Unstaged | ChangeScope::Staged => {
            let listed = |change: &&FileChange| match scope {
                ChangeScope::Staged => git_status_is_staged(&change.index_status),
                _ => git_status_is_unstaged(&change.worktree_status),
            };
            let repos = s.repositories.roots.iter();
            let changes = repos.flat_map(|repo| &repo.changes).filter(listed);
            changes.take(MAX_GIT_CHANGES).cloned().collect()
        }
    };
    changes.truncate(MAX_GIT_CHANGES);
    changes
}

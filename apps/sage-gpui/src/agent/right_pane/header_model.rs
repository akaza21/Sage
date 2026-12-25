//! Pure view-model helpers for the Agent right-pane header strip, toolbar tooltips,
//! and non-focus-stealing background artifact notifications (`S-11`, `S-20`).

use sage_domain::repository::FileChange;

use crate::runtime::MAX_GIT_CHANGES;
use crate::state::{RightPaneLens, WorkbenchState, git_status_is_staged, git_status_is_unstaged};

/// One rendered tab pill in the right-pane header strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RightPaneTabSpec {
    pub lens: RightPaneLens,
    pub label: String,
    pub active: bool,
    pub closable: bool,
    pub has_unread_badge: bool,
}

/// Canonical tooltips for the right-pane top toolbar icon buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RightPaneToolbarTooltips {
    pub new_tab: &'static str,
    pub follow: &'static str,
    pub expand: &'static str,
    pub close: &'static str,
}

/// Returns accurate tooltips for the right-pane toolbar buttons (`+`, follow, expand, close).
pub const fn right_pane_toolbar_tooltips(
    expanded: bool,
    follow_latest: bool,
) -> RightPaneToolbarTooltips {
    RightPaneToolbarTooltips {
        new_tab: "New tab",
        follow: if follow_latest {
            "Following latest change (click to pause)"
        } else {
            "Follow latest change"
        },
        expand: if expanded {
            "Restore pane"
        } else {
            "Expand pane"
        },
        close: "Close pane",
    }
}

/// Builds the right-pane header tab list so the active tab ALWAYS accurately names the
/// view currently rendered in the pane body (including `"New tab"` over the launcher,
/// never showing only `"Changes"` while the launcher is active).
pub fn build_right_pane_tabs(
    open_tabs: &[RightPaneLens],
    active_lens: RightPaneLens,
    browser_titles: &[(u64, String)],
    unread_artifacts: bool,
) -> Vec<RightPaneTabSpec> {
    let mut tabs = Vec::with_capacity(open_tabs.len() + 1);
    for &lens in open_tabs {
        if let Some(spec) = tab_spec_for_lens(
            lens,
            lens == active_lens,
            true,
            browser_titles,
            unread_artifacts,
        ) {
            tabs.push(spec);
        }
    }

    if active_lens == RightPaneLens::NewTab {
        let closable = !tabs.is_empty();
        tabs.push(RightPaneTabSpec {
            lens: RightPaneLens::NewTab,
            label: "New tab".to_owned(),
            active: true,
            closable,
            has_unread_badge: false,
        });
    } else if !tabs.iter().any(|t| t.lens == active_lens)
        && let Some(spec) =
            tab_spec_for_lens(active_lens, true, true, browser_titles, unread_artifacts)
    {
        tabs.push(spec);
    }

    tabs
}

fn tab_spec_for_lens(
    lens: RightPaneLens,
    active: bool,
    closable: bool,
    browser_titles: &[(u64, String)],
    unread_artifacts: bool,
) -> Option<RightPaneTabSpec> {
    let label = match lens {
        RightPaneLens::Changes => "Changes".to_owned(),
        RightPaneLens::Files => "Files".to_owned(),
        RightPaneLens::Browser(id) => browser_titles
            .iter()
            .find(|(tid, _)| *tid == id)
            .map(|(_, t)| t.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("New tab")
            .to_owned(),
        RightPaneLens::Artifacts => "Artifacts".to_owned(),
        RightPaneLens::Terminal => "Terminal".to_owned(),
        RightPaneLens::Subagent(_) => "Subagent".to_owned(),
        RightPaneLens::NewTab => return None,
    };
    let has_unread_badge = lens == RightPaneLens::Artifacts && unread_artifacts && !active;
    Some(RightPaneTabSpec {
        lens,
        label,
        active,
        closable,
        has_unread_badge,
    })
}

/// Resolution of a background `ArtifactsChanged` notification against the user's current view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArtifactFocusResolution {
    pub next_lens: RightPaneLens,
    pub mark_unread: bool,
}

/// Decides whether a new artifact should switch focus to `Artifacts` or badge the tab quietly.
///
/// Auto-opens `Artifacts` only when the right pane was closed or on the empty launcher
/// (`NewTab`), or when the user explicitly clicked an artifact (`explicit_artifact_focus`).
/// While the user is actively viewing `Preview`, `Changes`, or `File`, preserves their active
/// lens and marks `Artifacts` with an unread badge instead of stealing focus.
pub fn resolve_artifact_update_focus(
    prev_open: bool,
    prev_lens: RightPaneLens,
    current_lens: RightPaneLens,
    explicit_artifact_focus: bool,
) -> ArtifactFocusResolution {
    if explicit_artifact_focus {
        return ArtifactFocusResolution {
            next_lens: RightPaneLens::Artifacts,
            mark_unread: false,
        };
    }
    let user_viewing_active_lens = prev_open
        && matches!(
            prev_lens,
            RightPaneLens::Browser(_)
                | RightPaneLens::Changes
                | RightPaneLens::Files
                | RightPaneLens::Terminal
        );
    if user_viewing_active_lens && current_lens == RightPaneLens::Artifacts {
        return ArtifactFocusResolution {
            next_lens: prev_lens,
            mark_unread: true,
        };
    }
    ArtifactFocusResolution {
        next_lens: current_lens,
        mark_unread: current_lens != RightPaneLens::Artifacts,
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

#[derive(Clone)]
pub(super) enum LensIcon {
    Icon(gpui_component::IconName),
    Mark(sage_ui_model::HarnessMark),
}

pub(super) fn lens_icon(
    lens: RightPaneLens,
    subagent_mark: Option<sage_ui_model::HarnessMark>,
) -> LensIcon {
    use gpui_component::IconName;
    match lens {
        RightPaneLens::Changes => LensIcon::Icon(IconName::Replace),
        RightPaneLens::Files => LensIcon::Icon(IconName::FolderOpen),
        RightPaneLens::Browser(_) => LensIcon::Icon(IconName::Globe),
        RightPaneLens::Artifacts => LensIcon::Icon(IconName::LayoutDashboard),
        RightPaneLens::Terminal => LensIcon::Icon(IconName::SquareTerminal),
        RightPaneLens::Subagent(_) => LensIcon::Mark(
            subagent_mark
                .unwrap_or_else(|| sage_ui_model::HarnessMark::from_harness(None, "Agent", None)),
        ),
        RightPaneLens::NewTab => LensIcon::Icon(IconName::Plus),
    }
}

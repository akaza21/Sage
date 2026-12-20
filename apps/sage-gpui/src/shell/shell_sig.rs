//! Lightweight fingerprint of shell/titlebar-visible fields on `WorkbenchState` so unrelated
//! notifications (editor cursor moves, draft keystrokes, quota ticks, splitter commits) do not
//! re-render `WorkbenchView` and its TitleBar.

use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::UiTheme;

use crate::state::{ActiveOverlay, WorkbenchState};
use crate::theme::DarkThemePreset;

#[derive(PartialEq, Eq)]
pub(super) struct ShellRenderSig {
    mode: WorkbenchWindowMode,
    theme: UiTheme,
    dark_preset: DarkThemePreset,
    sidebar_collapsed: bool,
    right_pane_open: bool,
    terminal_open: bool,
    overlay: Option<ActiveOverlay>,
    lightbox_open: bool,
    toast_count: usize,
    last_toast_id: Option<u64>,
    undo_archive_chat_id: Option<String>,
    active_project_id: Option<String>,
    active_chat_id: Option<String>,
    is_split: bool,
    nav_cursor: usize,
    nav_len: usize,
    rail_revision: u64,
    agent_projection_rev: u64,
    active_editor_tab_id: Option<String>,
    editor_tabs_len: usize,
    overview_visible: bool,
    overview_badge_inputs: OverviewBadgeInputs,
}

/// Cheap fingerprint of every non-projection input to the Overview badge (background
/// terminals, async artifact catalog, linked PRs, repository changes), so the titlebar count
/// refreshes the moment any of them streams in without recomputing the count per notify.
#[derive(PartialEq, Eq)]
struct OverviewBadgeInputs {
    terminals: usize,
    artifacts: (usize, usize, u64),
    prs: (usize, u64),
    repo_changes: usize,
}

impl OverviewBadgeInputs {
    fn capture(s: &WorkbenchState) -> Self {
        let cid = s.active_chat_id.as_deref();
        let arts = &s.overview_artifacts;
        Self {
            terminals: s.overview_terminals.len(),
            artifacts: (
                arts.db
                    .as_ref()
                    .map_or(0, |(_, _, _, items, _)| items.len()),
                arts.older.as_ref().map_or(0, |(_, _, items)| items.len()),
                s.artifacts_revision,
            ),
            prs: (
                cid.and_then(|c| s.chat_pull_requests.get(c))
                    .map_or(0, Vec::len),
                s.pr_revision,
            ),
            repo_changes: s.repositories.roots.iter().map(|r| r.changes.len()).sum(),
        }
    }
}

impl ShellRenderSig {
    pub(super) fn capture(s: &WorkbenchState) -> Self {
        Self {
            mode: s.window_mode,
            theme: s.theme,
            dark_preset: s.dark_preset,
            sidebar_collapsed: s.sidebar_collapsed,
            right_pane_open: s.right_pane_open,
            terminal_open: s.terminal_open,
            overlay: s.overlay,
            lightbox_open: s.lightbox.is_some(),
            toast_count: s.toasts.len(),
            last_toast_id: s.toasts.last().map(|t| t.id),
            undo_archive_chat_id: s.undo_archive.as_ref().map(|u| u.chat_id.clone()),
            active_project_id: s.active_project.as_ref().map(|p| p.id.clone()),
            active_chat_id: s.active_chat_id.clone(),
            is_split: s.split_chats.is_some(),
            nav_cursor: s.nav_cursor,
            nav_len: s.nav_history.len(),
            rail_revision: s.rail_revision,
            agent_projection_rev: if s.window_mode == WorkbenchWindowMode::Agent {
                s.projection_revision
            } else {
                0
            },
            active_editor_tab_id: s.active_editor_tab_id.clone(),
            editor_tabs_len: s.editor_tabs.len(),
            overview_visible: s.overview_visible(),
            overview_badge_inputs: OverviewBadgeInputs::capture(s),
        }
    }
}

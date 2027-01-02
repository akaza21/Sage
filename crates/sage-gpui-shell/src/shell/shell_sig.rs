//! Lightweight fingerprint of shell/titlebar-visible fields on `WorkbenchState` so unrelated
//! notifications (editor cursor moves, draft keystrokes, quota ticks, splitter commits) do not
//! re-render `WorkbenchView` and its TitleBar.

use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::UiTheme;

use sage_gpui_core::state::{ActiveOverlay, SurfacePage, WorkbenchState};
use sage_gpui_core::theme::{DarkThemePreset, active_ui_zoom_pct};

#[derive(PartialEq, Eq)]
pub(super) struct ShellRenderSig {
    mode: WorkbenchWindowMode,
    theme: UiTheme,
    dark_preset: DarkThemePreset,
    ui_zoom_pct: u16,
    surface_page: SurfacePage,
    sidebar_open: bool,
    right_pane_open: bool,
    terminal_open: bool,
    overlay: Option<ActiveOverlay>,
    lightbox_open: bool,
    signing_in: bool,
    messages_open: bool,
    toast_count: usize,
    last_toast_id: Option<u64>,
    undo_archive_chat_id: Option<String>,
    marked_done_count: usize,
    active_project_id: Option<String>,
    active_chat_id: Option<String>,
    is_split: bool,
    nav_cursor: usize,
    nav_len: usize,
    rail_revision: u64,
    agent_projection_rev: u64,
    active_editor_tab_id: Option<String>,
    editor_tabs_len: usize,
    recording: bool,
}

impl ShellRenderSig {
    pub(super) fn capture(s: &WorkbenchState) -> Self {
        Self {
            mode: s.window_mode,
            theme: s.theme,
            dark_preset: s.dark_preset,
            ui_zoom_pct: active_ui_zoom_pct(),
            surface_page: s.surface_page,
            sidebar_open: s.sidebar_open(),
            right_pane_open: s.right_pane_open,
            terminal_open: s.shows_editor_panel(),
            overlay: s.overlay,
            lightbox_open: s.lightbox.is_some(),
            signing_in: s.is_signing_in(),
            messages_open: s.message_list.is_open,
            toast_count: s.toasts.len(),
            last_toast_id: s.toasts.last().map(|t| t.id),
            undo_archive_chat_id: s.undo_archive.as_ref().map(|u| u.chat_id.clone()),
            marked_done_count: s.marked_done().len(),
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
            recording: s.is_recording(),
        }
    }
}
